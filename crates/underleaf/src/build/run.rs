use super::log::{Place, REREAD, Report, Wrapper, read_blg, read_log};
use super::source::{clean, code, commands, home, read, real};
use super::{Cancel, Error, Finding, Kind, Options, Outcome, Target, root};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RC: &str = r#"if ( ( $ENV{UNDERLEAF_DEPTH} // 0 ) > 1 ) { exit 0; }
$ENV{UNDERLEAF_DEPTH} = ( $ENV{UNDERLEAF_DEPTH} // 0 ) + 1;
$HOME = '';
$pdf_mode = $ENV{UNDERLEAF_ENGINE};
$out_dir = $aux_dir = $ENV{UNDERLEAF_OUT};
set_tex_cmds('-synctex=1 -interaction=nonstopmode -file-line-error %O %S');
unshift @ARGV, "-outdir=$ENV{UNDERLEAF_OUT}", "-auxdir=$ENV{UNDERLEAF_OUT}";
push @ARGV, '-pvc-', '-pv-', '-p-';
"#;
const DRAFT: &str = r"\PassOptionsToPackage{draft}{graphicx}\PassOptionsToPackage{draft}{graphics}";
const PRETEX: &str = "s/%S/%P/g for $pdflatex, $lualatex, $xelatex;";
const GENERATED: &[&str] = &[
    "aux", "bbl", "bcf", "blg", "fdb_latexmk", "fls", "idx", "ilg", "ind", "lof", "log", "lot", "nav", "out",
    "pdf", "run.xml", "snm", "synctex.gz", "thm", "toc", "vrb", "xdv",
];
pub(super) const CPU_SECONDS: libc::rlim_t = 600;
const LIMIT: Duration = Duration::from_secs(600);
pub(super) const WIDE: &[(&str, &str)] = &[("max_print_line", "10000"), ("error_line", "254"), ("half_error_line", "238")];
pub(super) const SANDBOX: &str = "/usr/bin/sandbox-exec";
pub(super) const OFFLINE: &str = r#"(version 1)(allow default)(deny network*)(deny mach-lookup (global-name "com.apple.nsurlsessiond"))"#;
const PROBES: &[&str] = &["", ".tex", ".sty", ".cls", ".bib", ".pdf", ".png", ".jpg", ".jpeg", ".eps"];

pub(super) type Stamp = (u64, u64);

#[derive(Clone, Serialize, Deserialize)]
pub struct State {
    pub outcome: Outcome,
    pub(super) options: Options,
    good: bool,
    published: Stamp,
    sources: Vec<(PathBuf, Stamp)>,
    tried: Option<String>,
}

#[derive(Clone)]
struct Job<'a> {
    latexmk: &'a Path,
    folder: PathBuf,
    source: PathBuf,
    out: PathBuf,
    home: PathBuf,
    stem: String,
    engine: u8,
    options: &'a Options,
    force: bool,
    transcript: PathBuf,
    rc: Option<PathBuf>,
    until: Instant,
    held: RawFd,
}

fn nanos(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map(|time| time.as_nanos() as u64).unwrap_or(0)
}

pub(super) fn stamp(path: &Path) -> Stamp {
    std::fs::metadata(path)
        .and_then(|data| Ok((nanos(data.modified()?), data.len())))
        .unwrap_or((0, 0))
}

pub(super) fn stem(target: &Target) -> String {
    let path = target.figure.as_ref().unwrap_or(&target.root);
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn state_path(target: &Target) -> PathBuf {
    target.folder().join(format!("{}.json", stem(target)))
}

pub fn load(target: &Target) -> Option<State> {
    let mut state: State = serde_json::from_slice(&std::fs::read(state_path(target)).ok()?).ok()?;
    let old = state.outcome.root.parent()?.to_path_buf();
    let new = target.root.parent()?.to_path_buf();
    if old != new {
        let moved = |path: &mut PathBuf| {
            if let Ok(rest) = path.strip_prefix(&old) {
                *path = new.join(rest);
            }
        };
        moved(&mut state.outcome.root);
        state.outcome.findings.iter_mut().for_each(|finding| moved(&mut finding.file));
        state.sources.iter_mut().for_each(|(path, _)| moved(path));
    }
    state.outcome.pdf = state.outcome.pdf.filter(|path| path.is_file());
    state.outcome.synctex = state.outcome.synctex.filter(|path| path.is_file());
    Some(state)
}

pub fn stale(target: &Target) -> bool {
    let Some(state) = load(target) else { return true };
    state.sources.iter().any(|(path, old)| stamp(path) != *old)
}

fn lock_path(target: &Target) -> PathBuf {
    target.folder().join("lock")
}

pub fn building(target: &Target) -> bool {
    let Ok(file) = File::open(lock_path(target)) else { return false };
    match file.try_lock_shared() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(error) => matches!(error, TryLockError::WouldBlock),
    }
}

pub struct Lock(pub File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn stray(path: &Path) {
    let ids: Vec<i32> = read(path).unwrap_or_default().split_whitespace().filter_map(|id| id.parse().ok()).collect();
    let &[parent, group] = ids.as_slice() else { return };
    if parent <= 0 || group <= 1 || unsafe { libc::kill(parent, 0) } == 0 {
        return;
    }
    if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
}

pub fn lock(target: &Target, cancel: &Cancel) -> Result<Lock, Error> {
    let path = lock_path(target);
    let file = File::options().create(true).truncate(false).write(true).open(&path)?;
    loop {
        match file.try_lock() {
            Ok(()) => {
                std::fs::write(&path, std::process::id().to_string())?;
                return Ok(Lock(file));
            }
            Err(TryLockError::WouldBlock) if cancel.cancelled() => return Err(Error::Cancelled),
            Err(TryLockError::WouldBlock) => {
                stray(&path);
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

pub(super) fn find_latexmk() -> Option<PathBuf> {
    let home = home().unwrap_or(PathBuf::from("/"));
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([
            PathBuf::from("/Library/TeX/texbin"),
            home.join("Library/TinyTeX/bin/universal-darwin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ])
        .map(|folder| folder.join("latexmk"))
        .find(|path| path.is_file())
}

fn engine(target: &Target, members: &[PathBuf]) -> u8 {
    let main = read(&target.root).unwrap_or_default();
    for line in main.lines().take(20).filter(|line| line.trim_start().starts_with('%')) {
        let line = line.to_ascii_lowercase();
        if !line.contains("program") {
            continue;
        }
        let Some((_, name)) = line.split_once('=') else { continue };
        match name.trim() {
            "lualatex" => return 4,
            "xelatex" => return 5,
            "pdflatex" => return 1,
            _ => {}
        }
    }
    let mut lua = false;
    for path in members.iter().filter(|path| path.extension().is_some_and(|extension| extension == "tex")) {
        let text = code(&read(path).unwrap_or_default());
        for command in commands(&text, &["usepackage", "RequirePackage", "documentclass"]) {
            for name in command.args.first().map(String::as_str).unwrap_or("").split(',') {
                match name.trim() {
                    "xltxtra" | "mathspec" | "xeCJK" | "ctexart" => return 5,
                    "fontspec" | "unicode-math" | "luacode" | "polyglossia" => lua = true,
                    _ => {}
                }
            }
        }
    }
    if lua { 4 } else { 1 }
}

pub(super) fn offline() -> bool {
    static WORKS: OnceLock<bool> = OnceLock::new();
    *WORKS.get_or_init(|| {
        let mut probe = Command::new(SANDBOX);
        probe.args(["-p", OFFLINE, "/usr/bin/true"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        probe.status().is_ok_and(|status| status.success())
    })
}

pub(super) fn search_path(latexmk: &Path) -> OsString {
    let bin = latexmk.parent().unwrap_or(Path::new("/")).to_path_buf();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let system = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from);
    let folders = std::iter::once(bin).chain(std::env::split_paths(&path)).chain(system);
    let mut seen = HashSet::new();
    std::env::join_paths(folders.filter(|folder| seen.insert(folder.clone()))).unwrap_or(path)
}

fn run(job: &Job, cancel: &Cancel) -> Result<bool, Error> {
    let path = search_path(job.latexmk);
    let rc = job.home.join("latexmkrc");
    std::fs::write(&rc, RC)?;
    let transcript = File::create(&job.transcript)?;

    let mut command = if offline() {
        let mut command = Command::new(SANDBOX);
        command.args(["-p", OFFLINE]).arg(job.latexmk);
        command
    } else {
        Command::new(job.latexmk)
    };
    if let Some(rc) = &job.rc {
        command.arg("-r").arg(rc);
    }
    command
        .current_dir(&job.folder)
        .env("PATH", path)
        .env("LATEXMKRCSYS", &rc)
        .env("UNDERLEAF_ENGINE", job.engine.to_string())
        .env("UNDERLEAF_OUT", &job.out)
        .env_remove("UNDERLEAF_DEPTH")
        .envs(WIDE.iter().copied())
        .arg(format!("-outdir={}", job.out.display()))
        .arg(format!("-auxdir={}", job.out.display()))
        .args(["-synctex=1", "-interaction=nonstopmode", "-file-line-error"])
        .stdin(Stdio::null())
        .stdout(transcript.try_clone()?)
        .stderr(transcript);
    if job.options.stop_at_first_error {
        command.arg("-halt-on-error");
    }
    if job.options.draft {
        command.arg(format!("-pretex={DRAFT}")).args(["-e", PRETEX]);
    }
    if job.force {
        command.arg("-g");
    }
    command.arg(&job.source);
    let held = job.held;
    unsafe {
        command.pre_exec(move || {
            let limit = libc::rlimit { rlim_cur: CPU_SECONDS, rlim_max: CPU_SECONDS };
            libc::setrlimit(libc::RLIMIT_CPU, &limit);
            libc::fcntl(held, libc::F_SETFD, 0);
            Ok(())
        });
    }
    let mark = job.home.join("lock");
    let result = supervise(command, cancel, job.until, Some(&mark));
    let _ = std::fs::write(&mark, std::process::id().to_string());
    result
}

struct Running {
    child: Child,
    group: i32,
    stopped: bool,
}

impl Running {
    fn ended(&self) -> bool {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        let result = unsafe { libc::waitid(libc::P_PID, self.child.id(), &mut info, flags) };
        result != 0 || info.si_signo != 0
    }

    fn stop(&mut self) -> std::io::Result<ExitStatus> {
        let asked = Instant::now();
        if !self.stopped && !self.ended() {
            unsafe { libc::kill(self.group, libc::SIGTERM) };
            while !self.ended() && asked.elapsed() < Duration::from_millis(500) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        while !self.stopped && unsafe { libc::kill(self.group, libc::SIGKILL) } == 0 && asked.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.stopped = true;
        self.child.wait()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

pub fn supervise(mut command: Command, cancel: &Cancel, until: Instant, mark: Option<&Path>) -> Result<bool, Error> {
    if cancel.cancelled() {
        return Err(Error::Cancelled);
    }
    let child = command.process_group(0).spawn()?;
    if let Some(mark) = mark {
        let _ = std::fs::write(mark, format!("{} {}", std::process::id(), child.id()));
    }
    let mut running = Running { group: -(child.id() as i32), child, stopped: false };
    while !running.ended() {
        if cancel.cancelled() {
            return Err(Error::Cancelled);
        }
        if Instant::now() >= until {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(running.stop()?.success())
}

fn wrapper(target: &Target, figure: &Path, home: &Path) -> std::io::Result<Option<Wrapper>> {
    let text = read(figure).unwrap_or_default();
    if root::class(&text).is_some() {
        return Ok(None);
    }
    let main = read(&target.root).unwrap_or_default();
    let plain = code(&main);
    let mut preamble = Vec::new();
    for (line, plain) in main.lines().zip(plain.lines()) {
        let Some(at) = plain.find("\\begin{document}") else {
            preamble.push(line);
            continue;
        };
        preamble.extend((!plain[..at].trim().is_empty()).then_some(&line[..at]));
        break;
    }
    let folder = target.root.parent().unwrap_or(Path::new("/"));
    let input = figure.strip_prefix(folder).unwrap_or(figure).with_extension("");
    let body = format!(
        r"\usepackage[active,tightpage]{{preview}}
\makeatletter
\def\underleaf@float#1{{\renewenvironment{{#1}}[1][]{{\begin{{minipage}}{{\linewidth}}\def\@captype{{#1}}}}{{\end{{minipage}}}}}}
\AtBeginDocument{{\underleaf@float{{figure}}\underleaf@float{{table}}\@namedef{{figure*}}{{\figure}}\@namedef{{endfigure*}}{{\endfigure}}}}
\makeatother
\begin{{document}}
\begin{{preview}}
\input{{{}}}
\end{{preview}}
\end{{document}}
",
        input.display()
    );
    let path = home.join(format!("{}.tex", stem(target)));
    let text = format!("{}\n{body}", preamble.join("\n"));
    if read(&path).as_ref() != Some(&text) {
        std::fs::write(&path, text)?;
    }
    Ok(Some(Wrapper { path, preamble: preamble.len() as u32, figure: figure.to_path_buf() }))
}

fn listed(place: &Place, stem: &str) -> Vec<PathBuf> {
    let mut names = Vec::new();
    if let Some(text) = read(&place.work.join(format!("{stem}.fls"))) {
        names.extend(text.lines().filter_map(|line| line.strip_prefix("INPUT ")).map(str::to_string));
    }
    if let Some(text) = read(&place.work.join(format!("{stem}.fdb_latexmk"))) {
        names.extend(text.lines().filter_map(|line| line.strip_prefix("  \"")?.split_once('"')).map(|(name, _)| name.to_string()));
    }
    let mut seen = HashSet::new();
    let wrapper = place.wrapper.as_ref().map(|wrapper| wrapper.path.clone());
    names
        .iter()
        .map(|name| place.given(Path::new(name)))
        .filter(|path| !path.to_string_lossy().contains("/texmf"))
        .filter(|path| place.work == place.folder || !path.starts_with(&place.work))
        .filter(|path| Some(path) != wrapper.as_ref() && path.is_file())
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

fn is_output(path: &Path, folder: &Path, stem: &str) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.parent() == Some(folder) && GENERATED.iter().any(|extension| *name == format!("{stem}.{extension}"))
        || path.starts_with(folder) && name.ends_with(".aux")
        || path.components().any(|part| part.as_os_str().to_string_lossy().starts_with("_minted"))
}

fn sweep(out: &Path, stem: &str, all: bool) {
    let Ok(entries) = std::fs::read_dir(out) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(extension) = name.strip_prefix(stem).and_then(|rest| rest.strip_prefix('.')) else { continue };
        if extension == "fdb_latexmk" || (all && REREAD.contains(&extension)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

struct Attempt {
    ok: bool,
    report: Report,
    bibliography: bool,
    log: PathBuf,
    sources: Vec<PathBuf>,
}

fn attempt(job: &Job, place: &mut Place, cancel: &Cancel) -> Result<Attempt, Error> {
    let passed = run(job, cancel)?;
    let unsettled = !passed && read(&job.transcript).is_some_and(|text| text.contains("needed too many passes"));
    let pdf = job.out.join(format!("{}.pdf", job.stem));
    let mut sources = place.sources.clone();
    for path in listed(place, &job.stem) {
        if !sources.contains(&path) {
            sources.push(path);
        }
    }
    place.sources = sources.clone();
    place.passed = (passed || unsettled) && pdf.is_file();
    let log = job.out.join(format!("{}.log", job.stem));
    let mut report = read(&log).map(|text| read_log(&text, place)).unwrap_or_default();
    let ok = place.passed && (passed || report.errors == 0);
    place.passed = ok;
    let blg = job.out.join(format!("{}.blg", job.stem));
    let mut bibliography = false;
    let mut shown = log;
    if !ok {
        if let Some(text) = read(&blg) {
            let mut found = read_blg(&text, place);
            bibliography = found.errors > 0;
            report.findings.append(&mut found.findings);
        }
        let transcript = read(&job.transcript).unwrap_or_default();
        if !bibliography && let Some(missing) = transcript.lines().find(|line| line.contains("command not found")) {
            let message = missing.trim().to_string();
            report.findings.push(Finding { file: place.root.clone(), line: 1, start: 0, end: 0, kind: Kind::Error, message });
        }
        if report.errors == 0 {
            shown = if bibliography { blg } else { job.transcript.clone() };
        }
    }
    Ok(Attempt { ok, report, bibliography, log: shown, sources })
}

fn attempts(job: &Job, place: &mut Place, cancel: &Cancel) -> Result<Attempt, Error> {
    let result = attempt(job, place, cancel)?;
    let clean = !result.ok && result.report.errors == 0 && !result.bibliography;
    if result.ok || !(clean || result.report.generated) || Instant::now() >= job.until {
        return Ok(result);
    }
    if job.out.starts_with(&job.home) {
        sweep(&job.out, &job.stem, result.report.generated);
        return attempt(job, place, cancel);
    }
    attempt(&Job { force: true, ..job.clone() }, place, cancel)
}

pub fn copy_folder(from: &Path, to: &Path, log: &Path, cancel: &Cancel, until: Instant) -> Result<bool, Error> {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to)?;
    let log = File::options().create(true).append(true).open(log)?;
    let mut command = Command::new("/bin/cp");
    command.arg("-cR");
    for entry in std::fs::read_dir(from)?.flatten() {
        if entry.file_name() != ".git" {
            command.arg(entry.path());
        }
    }
    command.arg(to).stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
    supervise(command, cancel, until, None)
}

fn works_in_place(job: &Job, cancel: &Cancel) -> Result<bool, Error> {
    let copy = job.home.join("copy");
    let result = trial(job, &copy, cancel);
    let _ = std::fs::remove_dir_all(&copy);
    result
}

fn trial(job: &Job, copy: &Path, cancel: &Cancel) -> Result<bool, Error> {
    if !copy_folder(&job.folder, copy, &job.transcript, cancel, job.until)? {
        return Ok(false);
    }
    let copy = real(copy);
    let trial = Job {
        source: job.source.file_name().map(PathBuf::from).unwrap_or(job.source.clone()),
        folder: copy.clone(),
        out: copy.clone(),
        force: false,
        transcript: job.home.join("trial"),
        ..job.clone()
    };
    let passed = run(&trial, cancel);
    let _ = std::fs::remove_file(&trial.transcript);
    Ok(passed? && copy.join(format!("{}.pdf", job.stem)).is_file())
}

fn publish(from: &Path, to: &Path) -> std::io::Result<()> {
    let part = to.with_extension("part");
    std::fs::copy(from, &part)?;
    std::fs::rename(&part, to)
}

fn save(path: &Path, state: &State) -> std::io::Result<()> {
    let part = path.with_extension("json.part");
    std::fs::write(&part, serde_json::to_vec_pretty(state)?)?;
    std::fs::rename(&part, path)
}

pub fn build(target: &Target, options: &Options, cancel: &Cancel) -> Result<Outcome, Error> {
    build_within(target, options, cancel, LIMIT)
}

pub fn build_within(target: &Target, options: &Options, cancel: &Cancel, limit: Duration) -> Result<Outcome, Error> {
    let latexmk = find_latexmk().ok_or(Error::NoLatexmk)?;
    let home = target.folder();
    if !home.is_absolute() {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput).into());
    }
    let work = home.join("work");
    std::fs::create_dir_all(&work)?;
    let held = lock(target, cancel)?;
    if cancel.cancelled() {
        return Err(Error::Cancelled);
    }
    let (home, work) = (real(&home), real(&work));
    let begun = Instant::now();
    let began = nanos(SystemTime::now());
    let old = load(target);
    let stem = stem(target);
    let folder = target.root.parent().unwrap_or(Path::new("/")).to_path_buf();
    let wrapper = match &target.figure {
        Some(figure) => wrapper(target, figure, &home)?,
        None => None,
    };
    let source = match (&wrapper, &target.figure) {
        (Some(wrapper), _) => wrapper.path.clone(),
        (None, Some(figure)) => figure.clone(),
        (None, None) => target.root.clone(),
    };
    let marker = home.join(format!("{stem}.in-place"));
    let mut in_place = target.figure.is_none() && marker.exists();
    let members = root::members(&target.root);
    let above = || root::ancestors(&folder).iter().skip(1).find_map(|folder| root::latexmkrc(folder));
    let mut job = Job {
        latexmk: &latexmk,
        source: source.strip_prefix(&folder).map(Path::to_path_buf).unwrap_or(source),
        folder: folder.clone(),
        out: if in_place { real(&folder) } else { work.clone() },
        home: home.clone(),
        stem: stem.clone(),
        engine: engine(target, &members),
        options,
        force: old.as_ref().is_some_and(|old| old.options.draft != options.draft),
        transcript: home.join(format!("{stem}.txt")),
        rc: if root::latexmkrc(&folder).is_none() { above() } else { None },
        until: begun + limit,
        held: held.0.as_raw_fd(),
    };
    let mut place = Place {
        root: target.root.clone(),
        real_folder: real(&folder),
        folder: folder.clone(),
        work: if in_place { folder.clone() } else { work.clone() },
        sources: members,
        wrapper,
        passed: false,
    };
    let mut result = attempts(&job, &mut place, cancel)?;
    let mut tried = old.as_ref().and_then(|old| old.tried.clone());
    let hopeful = !result.report.missing.is_empty() || !work.join(format!("{stem}.log")).is_file();
    if !result.ok && !in_place && target.figure.is_none() && hopeful && Instant::now() < job.until {
        let reason = format!("{:?}", result.report.missing);
        if tried.as_ref() != Some(&reason) {
            in_place = works_in_place(&job, cancel)?;
            tried = Some(reason);
        }
        if in_place {
            std::fs::write(&marker, "")?;
            job.out = real(&folder);
            place.work = folder.clone();
            result = attempts(&job, &mut place, cancel)?;
        }
    }
    if result.ok {
        tried = None;
    }

    let made = job.out.join(format!("{stem}.pdf"));
    let map = job.out.join(format!("{stem}.synctex.gz"));
    let (pdf, synctex) = (home.join(format!("{stem}.pdf")), home.join(format!("{stem}.synctex.gz")));
    let mut good = old.as_ref().is_some_and(|old| old.good) && pdf.is_file();
    let mut published = old.as_ref().map(|old| old.published).unwrap_or_default();
    if made.is_file() && (result.ok || !good) {
        let now = stamp(&made);
        if now != published || !pdf.is_file() {
            if map.is_file() {
                publish(&map, &synctex)?;
                super::kept::keep(&synctex, &result.sources, &job.out.join(format!("{stem}.fls")));
            }
            publish(&made, &pdf)?;
            published = now;
        }
        good = result.ok;
    }

    let before: Vec<PathBuf> = old
        .iter()
        .flat_map(|old| old.sources.iter().filter(|(_, stamp)| *stamp == (0, 0)).map(|(path, _)| path.clone()))
        .collect();
    let mut sources: Vec<(PathBuf, Stamp)> = result
        .sources
        .iter()
        .chain(root::latexmkrc(&folder).iter())
        .filter(|path| !(in_place && is_output(path, &folder, &stem)))
        .map(|path| {
            let now = stamp(path);
            let raced = now.0 >= began && !before.contains(path);
            (path.clone(), if raced { (0, 0) } else { now })
        })
        .collect();
    for name in &result.report.missing {
        for extension in PROBES {
            let path = clean(&folder.join(format!("{name}{extension}")));
            if !path.exists() {
                sources.push((path, (0, 0)));
            }
        }
    }
    let outcome = Outcome {
        ok: result.ok,
        root: target.root.clone(),
        pdf: pdf.is_file().then_some(pdf),
        synctex: synctex.is_file().then_some(synctex),
        log: result.log,
        findings: result.report.findings,
        in_place,
        seconds: begun.elapsed().as_secs_f32(),
    };
    let state = State { outcome: outcome.clone(), options: *options, good, published, sources, tried };
    save(&state_path(target), &state)?;
    Ok(outcome)
}
