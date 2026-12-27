use super::kept::Kept;
use super::run::{self, CPU_SECONDS, OFFLINE, SANDBOX, Stamp, WIDE};
use super::source::{BRACED, clean, live, read, real, uncomment};
use super::{Cancel, Options, Target};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

const KEEP: u64 = 2;
const LIMIT: Duration = Duration::from_secs(120);
const MARK: &str = "underleaf-shipped=";
const OWN: &[&str] = &["pdf", "log", "synctex", "synctex.gz", "fls", "fdb_latexmk", "blg"];
const DROPPED: &[&str] = &[
    "output-directory", "aux-directory", "jobname", "synctex", "recorder", "interaction", "halt-on-error",
    "file-line-error", "output-format", "draftmode",
];
const ENGINES: &[&str] = &["pdflatex"];
const SETTINGS: &str = r"\pdfcompresslevel=0\pdfobjcompresslevel=0\AddToHook{begindocument/before}{\nofiles}";
const FROZEN: &str = r"\PassOptionsToPackage{frozencache}{minted}";
#[cfg(not(test))]
const END: &str = "\\immediate\\write-1{underleaf-shipped=\\the\\ReadonlyShipoutCounter}\\end{document}\n";
#[cfg(test)]
const END: &str = "\\immediate\\write-1{underleaf-cut=\\the\\pdfelapsedtime}\\AddToHook{enddocument/end}{\\immediate\\write-1{underleaf-hooks=\\the\\pdfelapsedtime}}\\immediate\\write-1{underleaf-shipped=\\the\\ReadonlyShipoutCounter}\\end{document}\n";
const SKIPPED: &[&str] = &["newif", "let", "def", "gdef", "edef", "xdef", "global", "csname", "expandafter", "newcommand", "renewcommand", "providecommand"];

#[derive(Clone, Debug, PartialEq)]
pub struct Glimpse {
    pub pdf: PathBuf,
    pub synctex: Option<PathBuf>,
    pub pages: usize,
    pub seconds: f32,
    pub texts: Vec<(PathBuf, String)>,
}

type Lines = Vec<Vec<u8>>;
type Pages = HashMap<PathBuf, Vec<u32>>;

#[derive(Clone)]
struct Setup {
    folder: PathBuf,
    root: PathBuf,
    work: PathBuf,
    fast: PathBuf,
    stem: String,
    program: PathBuf,
    args: Vec<String>,
    path: OsString,
    synctex: PathBuf,
    frozen: bool,
}

#[derive(Clone)]
struct Inner {
    path: PathBuf,
    at: usize,
    lines: Lines,
}

#[derive(Clone)]
struct Plan {
    root: Lines,
    child: Option<Inner>,
    point: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Spot {
    Root(usize),
    Child(usize),
}

#[derive(Serialize, Deserialize)]
struct Edit {
    file: PathBuf,
    line: usize,
}

#[derive(Serialize, Deserialize)]
struct Engine {
    program: PathBuf,
    args: Vec<String>,
}

struct Process {
    child: Child,
    reaped: bool,
}

impl Process {
    fn ended(&self) -> bool {
        if self.reaped {
            return true;
        }
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        let result = unsafe { libc::waitid(libc::P_PID, self.child.id(), &mut info, flags) };
        result != 0 || info.si_signo != 0
    }

    fn finish(&mut self) -> bool {
        if self.reaped {
            return false;
        }
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        self.reaped = true;
        self.child.wait().is_ok_and(|status| status.success())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.finish();
    }
}

struct Pipes {
    root: File,
    child: Option<File>,
}

struct Fed {
    pipes: Pipes,
    pages: Pages,
}

struct Running {
    folder: PathBuf,
    process: Process,
    feeder: Option<JoinHandle<Option<Fed>>>,
    stop: Arc<AtomicBool>,
    fifos: Vec<(PathBuf, PathBuf)>,
    #[cfg(test)]
    launched: Instant,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.process.finish();
        if let Some(feeder) = self.feeder.take() {
            let _ = feeder.join();
        }
        for (fifo, _) in &self.fifos {
            let _ = std::fs::remove_file(fifo);
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static COLD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static PHASES: std::cell::RefCell<Vec<(&'static str, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub struct Standby {
    setup: Setup,
    plan: Plan,
    running: Running,
    seeds: Vec<(PathBuf, Stamp)>,
    begun: SystemTime,
}

fn lines(bytes: &[u8]) -> Lines {
    bytes.split_inclusive(|byte| *byte == b'\n').map(<[u8]>::to_vec).collect()
}

fn blank(line: &[u8]) -> bool {
    line.iter().all(u8::is_ascii_whitespace)
}

fn text(lines: &[Vec<u8>]) -> String {
    String::from_utf8_lossy(&lines.concat()).into_owned()
}

fn words(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in command.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut word));
                }
                any = false;
            }
            c => {
                word.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(word);
    }
    out
}

fn option(word: &str) -> Option<(&str, Option<&str>)> {
    let rest = word.strip_prefix('-')?;
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    Some(match rest.split_once('=') {
        Some((name, value)) => (name, Some(value)),
        None => (rest, None),
    })
}

fn engine_of(transcript: &str, source: &str, work: &Path, path: &OsString) -> Option<Engine> {
    let mut found = None;
    for line in transcript.lines() {
        let Some(command) = line.strip_prefix("Running '").and_then(|rest| rest.strip_suffix('\'')) else { continue };
        let words = words(command);
        let Some((program, rest)) = words.split_first() else { continue };
        let Some((last, options)) = rest.split_last() else { continue };
        if last != source || !ENGINES.contains(&program.as_str()) {
            continue;
        }
        let mut args = Vec::new();
        let mut inside = false;
        let mut plain = true;
        for word in options {
            let Some((name, value)) = option(word) else {
                plain = false;
                break;
            };
            if name == "output-directory" {
                inside = value.is_some_and(|value| real(Path::new(value)) == real(work));
            }
            if word.contains('\\') || word.contains('%') {
                plain = false;
            }
            if !DROPPED.contains(&name) && !args.contains(word) {
                args.push(word.clone());
            }
        }
        if !inside || !plain {
            continue;
        }
        let program = std::env::split_paths(path).map(|folder| folder.join(program)).find(|path| path.is_file())?;
        found = Some(Engine { program, args });
    }
    found
}

fn engine_of_log(log: &str, path: &OsString) -> Option<Engine> {
    let mut lines = log.lines();
    if !lines.next()?.starts_with("This is pdfTeX,") {
        return None;
    }
    let mut args = Vec::new();
    for line in lines.take(8) {
        let line = line.trim();
        if line == "\\write18 enabled." {
            args.push("-shell-escape".to_string());
        } else if line == "\\write18 disabled." {
            args.push("-no-shell-escape".to_string());
        }
    }
    let program = std::env::split_paths(path).map(|folder| folder.join("pdflatex")).find(|path| path.is_file())?;
    Some(Engine { program, args })
}

fn setup(target: &Target, options: &Options) -> Option<Setup> {
    if target.figure.is_some() || options.draft || run::building(target) {
        return None;
    }
    let state = run::load(target)?;
    if !state.outcome.ok || state.outcome.in_place {
        return None;
    }
    let stem = run::stem(target);
    let home = clean(&target.folder());
    let synctex = home.join(format!("{stem}.synctex.gz"));
    let work = home.join("work");
    let fast = home.join("fast");
    if !synctex.is_file() || !work.is_dir() {
        return None;
    }
    let folder = target.root.parent()?.to_path_buf();
    let latexmk = run::find_latexmk()?;
    let path = run::search_path(&latexmk);
    std::fs::create_dir_all(&fast).ok()?;
    let saved = fast.join("engine.json");
    let source = target.root.file_name()?.to_string_lossy().into_owned();
    let transcript = read(&home.join(format!("{stem}.txt"))).unwrap_or_default();
    let engine = match engine_of(&transcript, &source, &work, &path) {
        Some(engine) => {
            let _ = std::fs::write(&saved, serde_json::to_vec(&engine).ok()?);
            engine
        }
        None if transcript.contains("All targets") && transcript.contains("up-to-date") => {
            let kept = std::fs::read(&saved).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
            let log = || engine_of_log(&read(&work.join(format!("{stem}.log")))?, &path);
            kept.or_else(log)?
        }
        None => {
            let _ = std::fs::remove_file(&saved);
            return None;
        }
    };
    let frozen = std::fs::read_dir(&work).ok()?.flatten().any(|entry| entry.file_name().to_string_lossy().starts_with("_minted"));
    Some(Setup {
        folder,
        root: target.root.clone(),
        work,
        fast,
        stem,
        program: engine.program,
        args: engine.args,
        path,
        synctex,
        frozen,
    })
}

fn body(root: &[Vec<u8>]) -> Option<usize> {
    let at = root.iter().position(|line| uncomment(&String::from_utf8_lossy(line)).contains("\\begin{document}"))?;
    Some(at + 1)
}

fn included(root: &[Vec<u8>]) -> bool {
    let live = live(&text(root));
    ["\\include{", "\\include ", "\\subfile{", "\\includeonly"].iter().any(|word| live.contains(word))
}

fn input_name(line: &[u8]) -> Option<String> {
    let line = String::from_utf8_lossy(line);
    let line = uncomment(&line).trim();
    let rest = line.strip_prefix("\\input")?;
    let name = if let Some(rest) = rest.strip_prefix('{') {
        rest.strip_suffix('}')?
    } else {
        rest.strip_prefix(' ')?.trim()
    };
    let plain = !name.is_empty() && !name.contains(['{', '}', '\\', ' ', '#']);
    plain.then(|| name.to_string())
}

fn resolve(folder: &Path, name: &str) -> Option<PathBuf> {
    let plain = clean(&folder.join(name));
    let with = PathBuf::from(format!("{}.tex", plain.display()));
    [with, plain].into_iter().find(|path| path.is_file()).map(|path| real(&path))
}

fn input_of(root: &[Vec<u8>], folder: &Path, file: &Path, from: usize) -> Option<usize> {
    let file = real(file);
    (from..root.len()).find(|at| input_name(&root[*at]).and_then(|name| resolve(folder, &name)).is_some_and(|path| path == file))
}

fn word_at(bytes: &[u8], at: usize) -> &str {
    let end = (at..bytes.len()).find(|end| !bytes[*end].is_ascii_alphabetic()).unwrap_or(bytes.len());
    std::str::from_utf8(&bytes[at..end]).unwrap_or("")
}

fn group_name(bytes: &[u8], at: usize) -> Option<&str> {
    if bytes.get(at) != Some(&b'{') {
        return None;
    }
    let end = (at + 1..bytes.len()).find(|end| bytes[*end] == b'}')?;
    std::str::from_utf8(&bytes[at + 1..end]).ok()
}

fn depths(text: &str, start: i32) -> Vec<i32> {
    let live = live(text);
    let bytes = live.as_bytes();
    let mut out = vec![start];
    let mut depth = start;
    let mut skip = false;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\n' => {
                out.push(depth);
                at += 1;
            }
            b'{' => {
                depth += 1;
                at += 1;
            }
            b'}' => {
                depth -= 1;
                at += 1;
            }
            b'$' => {
                let double = bytes.get(at + 1) == Some(&b'$');
                at += 1 + double as usize;
            }
            b'\\' => {
                let word = word_at(bytes, at + 1);
                if word.is_empty() {
                    match bytes.get(at + 1) {
                        Some(b'[') | Some(b'(') => depth += 1,
                        Some(b']') | Some(b')') => depth -= 1,
                        _ => {}
                    }
                    at += 2;
                    continue;
                }
                let after = at + 1 + word.len();
                let was = std::mem::replace(&mut skip, SKIPPED.contains(&word));
                match word {
                    "begin" | "end" => {
                        let name = group_name(bytes, after);
                        if name != Some("document") {
                            depth += if word == "begin" { 1 } else { -1 };
                        }
                        if let Some(name) = name {
                            at = after + name.len() + 2;
                            continue;
                        }
                    }
                    "fi" if !was => depth -= 1,
                    word if word.starts_with("if") && !was && !BRACED.contains(&word) => depth += 1,
                    _ => {}
                }
                at = after;
            }
            _ => at += 1,
        }
    }
    out
}

fn quiet(depths: &[i32], lines: &[Vec<u8>], at: usize) -> bool {
    depths.get(at) == Some(&0) && depths.get(at + 1) == Some(&0) && lines.get(at).is_some_and(|line| blank(line))
}

fn paragraph(lines: &[Vec<u8>], depths: &[i32], line: usize, floor: usize) -> usize {
    let mut at = line.min(lines.len());
    while at > floor {
        if depths.get(at) == Some(&0) && blank(&lines[at - 1]) && depths.get(at - 1) == Some(&0) {
            return at;
        }
        at -= 1;
    }
    floor
}

fn read_lines(path: &Path, given: &[(PathBuf, &str)]) -> Option<Lines> {
    match given.iter().find(|(given, _)| given == path) {
        Some((_, text)) => Some(lines(text.as_bytes())),
        None => Some(lines(&std::fs::read(path).ok()?)),
    }
}

fn plan_for(setup: &Setup, root: Lines, edit: Option<&Edit>, given: &[(PathBuf, &str)]) -> Option<Plan> {
    let begin = body(&root)?;
    let depth = depths(&text(&root), 0);
    let point = Plan { root: root.clone(), child: None, point: begin };
    let Some(edit) = edit else { return Some(point) };
    if real(&edit.file) == real(&setup.root) {
        let at = paragraph(&root, &depth, edit.line, begin);
        return Some(Plan { point: at, ..point });
    }
    let Some(at) = input_of(&root, &setup.folder, &edit.file, begin) else { return Some(point) };
    if depth.get(at) != Some(&0) {
        return Some(point);
    }
    let path = real(&edit.file);
    let child = read_lines(&path, given)?;
    let inner = depths(&text(&child), 0);
    let at_child = paragraph(&child, &inner, edit.line, 0);
    Some(Plan { root, child: Some(Inner { path, at, lines: child }), point: at_child })
}

fn rewritten(line: &[u8], fifo: &Path) -> Vec<u8> {
    let ending = if line.ends_with(b"\n") { "\n" } else { "" };
    format!("\\input{{{}}}{ending}", fifo.display()).into_bytes()
}

fn open(path: &Path, go: impl Fn() -> bool) -> Option<File> {
    loop {
        match File::options().write(true).custom_flags(libc::O_NONBLOCK).open(path) {
            Ok(file) => {
                let fd = file.as_raw_fd();
                unsafe {
                    let flags = libc::fcntl(fd, libc::F_GETFL);
                    libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK);
                }
                return Some(file);
            }
            Err(error) if error.raw_os_error() == Some(libc::ENXIO) && go() => {
                std::thread::sleep(Duration::from_micros(500));
            }
            Err(_) => return None,
        }
    }
}

fn write(file: &mut File, lines: &[Vec<u8>]) -> Option<()> {
    file.write_all(&lines.concat()).ok()
}

fn pages_of(synctex: &Path) -> Pages {
    let mut content = Vec::new();
    let Ok(bytes) = std::fs::read(synctex) else { return Pages::new() };
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let _ = flate2::read::MultiGzDecoder::new(&bytes[..]).take(1 << 28).read_to_end(&mut content);
    } else {
        content = bytes;
    }
    let mut names: HashMap<u32, PathBuf> = HashMap::new();
    let mut found: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut page = 0u32;
    for line in content.split(|byte| *byte == b'\n') {
        let Some((&first, rest)) = line.split_first() else { continue };
        match first {
            b'I' => {
                let Some(rest) = line.strip_prefix(b"Input:") else { continue };
                let text = String::from_utf8_lossy(rest);
                if let Some((tag, path)) = text.split_once(':')
                    && let Ok(tag) = tag.parse()
                {
                    names.insert(tag, PathBuf::from(path));
                }
            }
            b'{' => page = std::str::from_utf8(rest).ok().and_then(|page| page.parse().ok()).unwrap_or(page),
            b'[' | b'(' | b'v' | b'h' | b'x' | b'k' | b'g' | b'$' if page > 0 => {
                let Some(comma) = rest.iter().position(|byte| *byte == b',') else { continue };
                let end = rest[comma + 1..].iter().position(|byte| !byte.is_ascii_digit()).map_or(rest.len(), |end| comma + 1 + end);
                let tag = std::str::from_utf8(&rest[..comma]).ok().and_then(|tag| tag.parse::<u32>().ok());
                let number = std::str::from_utf8(&rest[comma + 1..end]).ok().and_then(|line| line.parse::<usize>().ok());
                let (Some(tag), Some(number)) = (tag, number) else { continue };
                if number == 0 || number > 1 << 22 {
                    continue;
                }
                let list = found.entry(tag).or_default();
                if list.len() <= number {
                    list.resize(number + 1, 0);
                }
                if list[number] == 0 || list[number] > page {
                    list[number] = page;
                }
            }
            _ => {}
        }
    }
    let mut out = Pages::new();
    for (tag, list) in found {
        let Some(path) = names.get(&tag) else { continue };
        let entry = out.entry(real(path)).or_default();
        if entry.len() < list.len() {
            entry.resize(list.len(), 0);
        }
        for (at, page) in list.into_iter().enumerate() {
            if page > 0 && (entry[at] == 0 || entry[at] > page) {
                entry[at] = page;
            }
        }
    }
    out
}

fn copy_tree(from: &Path, to: &Path, top: bool, stem: &str, seeds: &mut Vec<(PathBuf, Stamp)>, base: &Path) {
    let Ok(entries) = std::fs::read_dir(from) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            let _ = std::fs::create_dir_all(to.join(&name));
            copy_tree(&path, &to.join(&name), false, stem, seeds, base);
            continue;
        }
        let own = name.strip_prefix(stem).and_then(|rest| rest.strip_prefix('.')).is_some_and(|rest| OWN.contains(&rest));
        if top && own || !kind.is_file() {
            continue;
        }
        if std::fs::copy(&path, to.join(&name)).is_ok() {
            seeds.push((path.strip_prefix(base).unwrap_or(&path).to_path_buf(), run::stamp(&path)));
        }
    }
}

fn number(entry: &std::fs::DirEntry) -> Option<u64> {
    entry.file_name().to_str()?.parse().ok()
}

fn fresh_folder(fast: &Path) -> Option<PathBuf> {
    let numbers: Vec<u64> = std::fs::read_dir(fast).ok()?.flatten().filter_map(|entry| number(&entry)).collect();
    let mut next = numbers.iter().max().map_or(1, |max| max + 1);
    for old in numbers.iter().filter(|old| **old + KEEP < next) {
        let _ = std::fs::remove_dir_all(fast.join(old.to_string()));
    }
    loop {
        let folder = fast.join(next.to_string());
        match std::fs::create_dir(&folder) {
            Ok(()) => return Some(folder),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => next += 1,
            Err(_) => return None,
        }
    }
}

fn mkfifo(path: &Path) -> Option<()> {
    let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    (unsafe { libc::mkfifo(name.as_ptr(), 0o600) } == 0).then_some(())
}

fn launch(setup: &Setup, plan: &Plan, seeds: &mut Vec<(PathBuf, Stamp)>) -> Option<Running> {
    let folder = fresh_folder(&setup.fast)?;
    copy_tree(&setup.work, &folder, true, &setup.stem, seeds, &setup.work);
    let feed = folder.join("feed");
    std::fs::create_dir(&feed).ok()?;
    let root_fifo = feed.join(setup.root.file_name()?);
    mkfifo(&root_fifo)?;
    let mut fifos = vec![(root_fifo.clone(), setup.root.clone())];
    if let Some(inner) = &plan.child {
        let child_fifo = feed.join(format!("child-{}", inner.path.file_name()?.to_string_lossy()));
        mkfifo(&child_fifo)?;
        fifos.push((child_fifo, inner.path.clone()));
    }
    let mut command = if run::offline() {
        let mut command = Command::new(SANDBOX);
        command.args(["-p", OFFLINE]).arg(&setup.program);
        command
    } else {
        Command::new(&setup.program)
    };
    let first = format!("{SETTINGS}{}\\input{{{}}}", if setup.frozen { FROZEN } else { "" }, root_fifo.display());
    command
        .current_dir(&setup.folder)
        .env("PATH", &setup.path)
        .env_remove("UNDERLEAF_DEPTH")
        .envs(WIDE.iter().copied())
        .args(&setup.args)
        .arg(format!("-jobname={}", setup.stem))
        .arg(format!("-output-directory={}", folder.display()))
        .args(["-interaction=nonstopmode", "-halt-on-error", "-file-line-error", "-recorder", "-synctex=-1"])
        .arg(first)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    unsafe {
        command.pre_exec(|| {
            let limit = libc::rlimit { rlim_cur: CPU_SECONDS, rlim_max: CPU_SECONDS };
            libc::setrlimit(libc::RLIMIT_CPU, &limit);
            Ok(())
        });
    }
    #[cfg(test)]
    let launched = Instant::now();
    let child = command.spawn().ok()?;
    let process = Process { child, reaped: false };
    let stop = Arc::new(AtomicBool::new(false));
    let feeder = {
        let stop = stop.clone();
        let plan = plan.clone();
        let fifos = fifos.clone();
        let synctex = setup.synctex.clone();
        std::thread::Builder::new()
            .name("underleaf-standby".into())
            .spawn(move || {
                let pipes = prefix(&plan, &fifos, &stop)?;
                Some(Fed { pipes, pages: pages_of(&synctex) })
            })
            .ok()?
    };
    Some(Running {
        folder,
        process,
        feeder: Some(feeder),
        stop,
        fifos,
        #[cfg(test)]
        launched,
    })
}

fn prefix(plan: &Plan, fifos: &[(PathBuf, PathBuf)], stop: &AtomicBool) -> Option<Pipes> {
    let go = || !stop.load(Ordering::Relaxed);
    let mut root = open(&fifos[0].0, go)?;
    let Some(inner) = &plan.child else {
        write(&mut root, part(&plan.root, 0, plan.point))?;
        return Some(Pipes { root, child: None });
    };
    write(&mut root, part(&plan.root, 0, inner.at))?;
    root.write_all(&rewritten(&plan.root[inner.at], &fifos[1].0)).ok()?;
    let mut child = open(&fifos[1].0, go)?;
    write(&mut child, part(&inner.lines, 0, plan.point))?;
    Some(Pipes { root, child: Some(child) })
}

fn first_change(old: &[Vec<u8>], new: &[Vec<u8>]) -> Option<usize> {
    let same = old.iter().zip(new).take_while(|(old, new)| old == new).count();
    (same < old.len().max(new.len())).then_some(same)
}

struct Shift {
    same: usize,
    old: usize,
    new: usize,
}

impl Shift {
    fn of(old: Option<Lines>, new: &[Vec<u8>]) -> Shift {
        let Some(old) = old else { return Shift { same: new.len(), old: new.len(), new: new.len() } };
        let same = old.iter().zip(new).take_while(|(old, new)| old == new).count();
        let tail = old[same..].iter().rev().zip(new[same..].iter().rev()).take_while(|(old, new)| old == new).count();
        Shift { same, old: old.len() - tail, new: new.len() - tail }
    }

    fn old(&self, line: usize) -> usize {
        if line < self.same {
            line
        } else if line >= self.new {
            line - self.new + self.old
        } else {
            self.same
        }
    }
}

struct Layout<'a> {
    pages: &'a Pages,
    kept: Option<Kept>,
    folder: &'a Path,
    shifts: HashMap<PathBuf, Shift>,
}

impl Layout<'_> {
    fn shift(&mut self, file: &Path, new: &[Vec<u8>]) {
        let old = self.kept.as_ref().and_then(|kept| kept.read(file)).map(|bytes| lines(&bytes));
        self.shifts.insert(file.to_path_buf(), Shift::of(old, new));
    }

    fn page(&self, file: &Path, line: usize) -> Option<u32> {
        let list = self.pages.get(file)?;
        let old = self.shifts.get(file).map_or(line, |shift| shift.old(line)) + 1;
        list.get(old).copied().filter(|page| *page > 0)
    }

    fn first(&self, file: &Path) -> Option<u32> {
        self.pages.get(file)?.iter().copied().filter(|page| *page > 0).min()
    }

    fn near(&self, file: &Path, line: usize, len: usize) -> Option<u32> {
        (line..len.max(line + 1)).find_map(|at| self.page(file, at)).or_else(|| (0..line).rev().find_map(|at| self.page(file, at)))
    }

    fn next(&self, file: &Path, lines: &[Vec<u8>], from: usize) -> Option<u32> {
        (from..lines.len()).find_map(|at| {
            self.page(file, at).or_else(|| input_name(&lines[at]).and_then(|name| resolve(self.folder, &name)).and_then(|path| self.first(&path)))
        })
    }
}

struct Now {
    root: Lines,
    child: Option<Lines>,
}

fn cut(plan: &Plan, now: &Now, from: Spot, layout: &Layout, last: u32, root: &Path) -> Option<Spot> {
    let begin = body(&now.root)?;
    let depth = depths(&text(&now.root), 0);
    let end = now.root.iter().position(|line| uncomment(&String::from_utf8_lossy(line)).contains("\\end{document}"))?;
    let child = plan.child.as_ref().zip(now.child.as_ref());
    if let (Some((inner, lines)), Spot::Child(start)) = (child, from) {
        let inner_depth = depths(&text(lines), depth.get(inner.at).copied().unwrap_or(1));
        for at in start + 1..lines.len() {
            if quiet(&inner_depth, lines, at) && layout.next(&inner.path, lines, at + 1).is_none_or(|page| page > last) {
                return Some(Spot::Child(at));
            }
        }
    }
    let start = match (from, child) {
        (Spot::Root(at), _) => at + 1,
        (Spot::Child(_), Some((inner, _))) => inner.at + 1,
        (Spot::Child(_), None) => return None,
    };
    for at in start.max(begin)..end {
        if quiet(&depth, &now.root, at) && layout.next(root, &now.root, at + 1).is_none_or(|page| page > last) {
            return Some(Spot::Root(at));
        }
    }
    None
}

fn wait(process: &mut Process, cancel: &Cancel, until: Instant) -> Option<bool> {
    while !process.ended() {
        if cancel.cancelled() || Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    Some(process.finish())
}

fn relink(synctex: &Path, fifos: &[(PathBuf, PathBuf)]) -> Option<()> {
    let content = std::fs::read(synctex).ok()?;
    let mut out = Vec::with_capacity(content.len() + 256);
    for line in content.split_inclusive(|byte| *byte == b'\n') {
        let replaced = line.strip_prefix(b"Input:").and_then(|rest| {
            let text = String::from_utf8_lossy(rest);
            let (tag, path) = text.split_once(':')?;
            let path = clean(Path::new(path.trim_end()));
            let (_, real) = fifos.iter().find(|(fifo, _)| clean(fifo) == path)?;
            Some(format!("Input:{tag}:{}\n", real.display()))
        });
        match replaced {
            Some(line) => out.extend_from_slice(line.as_bytes()),
            None => out.extend_from_slice(line),
        }
    }
    let part = synctex.with_extension("part");
    std::fs::write(&part, out).ok()?;
    std::fs::rename(&part, synctex).ok()
}

fn shipped(log: &str) -> Option<usize> {
    let at = log.rfind(MARK)? + MARK.len();
    log[at..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()
}

fn written(log: &str) -> Option<usize> {
    let line = log.lines().rev().find(|line| line.starts_with("Output written on "))?;
    let rest = &line[line.rfind(" (")? + 2..];
    rest.split(' ').next()?.parse().ok()
}

fn part(lines: &[Vec<u8>], from: usize, to: usize) -> &[Vec<u8>] {
    let from = from.min(lines.len());
    &lines[from..to.clamp(from, lines.len())]
}

struct Run<'a> {
    setup: &'a Setup,
    plan: &'a Plan,
    now: &'a Now,
    extras: &'a [Extra],
    cut: Option<Spot>,
    begun: Instant,
}

struct Extra {
    at: usize,
    path: PathBuf,
    lines: Lines,
}

fn feed_root(root: &mut File, lines: &[Vec<u8>], from: usize, to: usize, extras: &[Extra], running: &mut Running, cancel: &Cancel) -> Option<()> {
    let mut at = from;
    for extra in extras.iter().filter(|extra| extra.at >= from && extra.at < to) {
        write(root, part(lines, at, extra.at))?;
        let fifo = running.folder.join("feed").join(format!("extra-{}-{}", extra.at, extra.path.file_name()?.to_string_lossy()));
        mkfifo(&fifo)?;
        running.fifos.push((fifo.clone(), extra.path.clone()));
        root.write_all(&rewritten(&lines[extra.at], &fifo)).ok()?;
        let process = &running.process;
        let mut file = open(&fifo, || !cancel.cancelled() && !process.ended())?;
        write(&mut file, &extra.lines)?;
        at = extra.at + 1;
    }
    write(root, part(lines, at, to))
}

fn finish(job: Run, running: &mut Running, mut pipes: Pipes, cancel: &Cancel) -> Option<Glimpse> {
    let Run { setup, plan, now, extras, cut, begun } = job;
    let ending: Vec<u8> = if cut.is_some() { END.as_bytes().to_vec() } else { Vec::new() };
    let root_end = match cut {
        Some(Spot::Root(at)) => at,
        _ => now.root.len(),
    };
    let fed = match (&plan.child, &now.child, pipes.child.take()) {
        (Some(inner), Some(lines), Some(mut child)) => {
            if let Some(Spot::Child(at)) = cut {
                write(&mut child, part(lines, plan.point, at))?;
                child.write_all(&ending).ok()?;
                drop(child);
                drop(pipes.root);
                Some(())
            } else {
                write(&mut child, part(lines, plan.point, lines.len()))?;
                drop(child);
                feed_root(&mut pipes.root, &now.root, inner.at + 1, root_end, extras, running, cancel)?;
                pipes.root.write_all(&ending).ok()?;
                drop(pipes.root);
                Some(())
            }
        }
        (None, _, _) => {
            feed_root(&mut pipes.root, &now.root, plan.point, root_end, extras, running, cancel)?;
            pipes.root.write_all(&ending).ok()?;
            drop(pipes.root);
            Some(())
        }
        _ => None,
    };
    fed?;
    #[cfg(test)]
    PHASES.with(|phases| phases.borrow_mut().push(("fed", begun.elapsed().as_secs_f32())));
    if !wait(&mut running.process, cancel, begun + LIMIT)? {
        return None;
    }
    let pdf = running.folder.join(format!("{}.pdf", setup.stem));
    let log = read(&running.folder.join(format!("{}.log", setup.stem)))?;
    let pages = match cut {
        Some(_) => shipped(&log)?,
        None => written(&log)?,
    };
    if pages == 0 || !pdf.is_file() {
        return None;
    }
    let synctex = running.folder.join(format!("{}.synctex", setup.stem));
    #[cfg(test)]
    PHASES.with(|phases| {
        let mut phases = phases.borrow_mut();
        for name in ["cut", "hooks"] {
            let mark = format!("underleaf-{name}=");
            let Some(at) = log.rfind(&mark).map(|at| at + mark.len()) else { continue };
            let Ok(tex) = log[at..].chars().take_while(char::is_ascii_digit).collect::<String>().parse::<f32>() else { continue };
            let since = running.launched + Duration::from_secs_f32(tex / 65536.0);
            phases.push((name, since.saturating_duration_since(begun).as_secs_f32()));
        }
        phases.push(("ended", begun.elapsed().as_secs_f32()));
    });
    let synctex = relink(&synctex, &running.fifos).map(|()| synctex);
    let mut texts = vec![(real(&setup.root), now.root.concat())];
    if let (Some(inner), Some(lines)) = (&plan.child, &now.child) {
        texts.push((inner.path.clone(), lines.concat()));
    }
    texts.extend(extras.iter().filter(|extra| !matches!(cut, Some(Spot::Child(_))) && extra.at < root_end).map(|extra| (extra.path.clone(), extra.lines.concat())));
    if let Some(synctex) = &synctex {
        super::kept::keep_texts(synctex, &texts);
    }
    for (fifo, _) in &running.fifos {
        let _ = std::fs::remove_file(fifo);
    }
    let texts = texts.into_iter().map(|(path, text)| (path, String::from_utf8_lossy(&text).into_owned())).collect();
    Some(Glimpse { pdf, synctex, pages, seconds: begun.elapsed().as_secs_f32(), texts })
}

impl Standby {
    pub fn glimpse(self, saved: &[PathBuf], cancel: &Cancel) -> Option<Glimpse> {
        self.glimpse_from(saved, &[], cancel)
    }

    pub fn glimpse_of(self, texts: &[(PathBuf, String)], cancel: &Cancel) -> Option<Glimpse> {
        let given: Vec<(PathBuf, &str)> = texts.iter().map(|(path, text)| (real(path), text.as_str())).collect();
        self.glimpse_from(&[], &given, cancel)
    }

    fn glimpse_from(mut self, saved: &[PathBuf], given: &[(PathBuf, &str)], cancel: &Cancel) -> Option<Glimpse> {
        let begun = Instant::now();
        let Fed { pipes, pages } = take(&mut self.running, cancel)?;
        let now = Now {
            root: read_lines(&real(&self.setup.root), given)?,
            child: match &self.plan.child {
                Some(inner) => Some(read_lines(&inner.path, given)?),
                None => None,
            },
        };
        if self.others_changed(saved) {
            return None;
        }
        let root = real(&self.setup.root);
        let start = self.plan.child.as_ref().map_or(self.plan.point, |inner| inner.at + 1);
        let mut extras = Vec::new();
        for (path, text) in given {
            let fed = *path == root || self.plan.child.as_ref().is_some_and(|inner| *path == inner.path);
            if fed || std::fs::read(path).ok().as_deref() == Some(text.as_bytes()) {
                continue;
            }
            let at = input_of(&now.root, &self.setup.folder, path, start)?;
            extras.push(Extra { at, path: path.clone(), lines: lines(text.as_bytes()) });
        }
        extras.sort_by_key(|extra| extra.at);
        let begin = body(&now.root)?;
        let changed_root = first_change(&self.plan.root, &now.root);
        let changed_child = match (&self.plan.child, &now.child) {
            (Some(inner), Some(lines)) => first_change(&inner.lines, lines),
            _ => None,
        };
        let at = self.plan.child.as_ref().map(|inner| inner.at);
        let point = match at {
            Some(_) => Spot::Child(self.plan.point),
            None => Spot::Root(self.plan.point),
        };
        let order = |spot: Spot| match (spot, at) {
            (Spot::Root(line), Some(at)) if line > at => (line, 1, 0),
            (Spot::Root(line), _) => (line, 0, 0),
            (Spot::Child(line), at) => (at.unwrap_or(0), 1, line + 1),
        };
        let mut first: Option<Spot> = None;
        for spot in [changed_root.map(Spot::Root), changed_child.map(Spot::Child)].into_iter().flatten() {
            if first.is_none_or(|first| order(spot) < order(first)) {
                first = Some(spot);
            }
        }
        let warm = first.is_none_or(|first| match (first, at) {
            (Spot::Root(line), Some(at)) => line > at,
            (spot, _) => order(spot) >= order(point),
        });
        let mut layout = Layout { pages: &pages, kept: Kept::of(&self.setup.synctex), folder: &self.setup.folder, shifts: HashMap::new() };
        layout.shift(&self.setup.root, &now.root);
        if let (Some(inner), Some(lines)) = (&self.plan.child, &now.child) {
            layout.shift(&inner.path, lines);
        }
        let other = extras.first().map(|extra| extra.path.clone()).or_else(|| {
            saved.iter().map(|path| real(path)).find(|path| {
                *path != real(&self.setup.root) && self.plan.child.as_ref().is_none_or(|inner| *path != inner.path) && path.extension().is_some_and(|ext| ext == "tex")
            })
        });
        let (edit, page, from) = match first {
            Some(Spot::Root(line)) => {
                (Edit { file: self.setup.root.clone(), line }, layout.near(&self.setup.root, line, now.root.len()), Spot::Root(line))
            }
            Some(Spot::Child(line)) => {
                let inner = self.plan.child.as_ref()?;
                let len = now.child.as_ref().map_or(0, Vec::len);
                (Edit { file: inner.path.clone(), line }, layout.near(&inner.path, line, len), Spot::Child(line))
            }
            None => match other {
                Some(file) => {
                    let new = read_lines(&file, given)?;
                    layout.shift(&file, &new);
                    let old = layout.kept.as_ref().and_then(|kept| kept.read(&file)).map(|bytes| lines(&bytes));
                    let line = old.and_then(|old| first_change(&old, &new)).unwrap_or(0);
                    let page = layout.near(&file, line, new.len()).or_else(|| layout.first(&file));
                    let from = input_of(&now.root, &self.setup.folder, &file, begin).map(Spot::Root).filter(|spot| order(*spot) >= order(point)).unwrap_or(point);
                    (Edit { file, line }, page, from)
                }
                None => (Edit { file: self.setup.root.clone(), line: self.plan.point }, None, point),
            },
        };
        let _ = std::fs::write(self.setup.fast.join("edit.json"), serde_json::to_vec(&edit).unwrap_or_default());
        if warm {
            let cut = cut_after(&self.plan, &now, from, &layout, page, &self.setup.root);
            let job = Run { setup: &self.setup, plan: &self.plan, now: &now, extras: &extras, cut, begun };
            return finish(job, &mut self.running, pipes, cancel);
        }
        if first.is_some_and(|first| matches!(first, Spot::Root(line) if line < begin)) {
            return None;
        }
        drop(pipes);
        self.running.stop.store(true, Ordering::Relaxed);
        self.running.process.finish();
        #[cfg(test)]
        COLD.with(|cold| cold.set(true));
        let plan = Plan { point: 0, ..plan_for(&self.setup, now.root.clone(), Some(&edit), given)? };
        if extras.iter().any(|extra| plan.child.as_ref().is_some_and(|inner| extra.at <= inner.at)) {
            return None;
        }
        let now = Now { root: plan.root.clone(), child: plan.child.as_ref().map(|inner| inner.lines.clone()) };
        let from = match (&plan.child, &edit) {
            (Some(_), edit) => Spot::Child(edit.line),
            (None, edit) if real(&edit.file) == real(&self.setup.root) => Spot::Root(edit.line),
            _ => from,
        };
        let mut seeds = Vec::new();
        let mut running = launch(&self.setup, &plan, &mut seeds)?;
        let fed = take(&mut running, cancel)?;
        let cut = cut_after(&plan, &now, from, &layout, page, &self.setup.root);
        let job = Run { setup: &self.setup, plan: &plan, now: &now, extras: &extras, cut, begun };
        finish(job, &mut running, fed.pipes, cancel)
    }

    pub fn stale(&self) -> bool {
        if self.running.process.ended() {
            return true;
        }
        if self.seeds.iter().any(|(path, stamp)| run::stamp(&self.setup.work.join(path)) != *stamp) {
            return true;
        }
        let mut now = Vec::new();
        count(&self.setup.work, &self.setup.stem, true, &mut now);
        now.len() != self.seeds.len()
    }

    fn others_changed(&self, saved: &[PathBuf]) -> bool {
        let fls = read(&self.running.folder.join(format!("{}.fls", self.setup.stem))).unwrap_or_default();
        let mut pwd = self.setup.folder.clone();
        let mut read_paths = Vec::new();
        for line in fls.lines() {
            if let Some(rest) = line.strip_prefix("PWD ") {
                pwd = PathBuf::from(rest);
            } else if let Some(rest) = line.strip_prefix("INPUT ") {
                read_paths.push(clean(&pwd.join(rest)));
            }
        }
        let fifos: Vec<PathBuf> = self.running.fifos.iter().map(|(fifo, _)| clean(fifo)).collect();
        let fast = clean(&self.running.folder);
        let ours = |path: &PathBuf| fifos.contains(path) || path.starts_with(&fast) || path.to_string_lossy().contains("/texmf");
        let reads: Vec<PathBuf> = read_paths.into_iter().filter(|path| !ours(path)).map(|path| real(&path)).collect();
        let changed = |path: &PathBuf| {
            std::fs::metadata(path).and_then(|data| data.modified()).map_or(true, |time| time > self.begun)
        };
        let root = real(&self.setup.root);
        let child = self.plan.child.as_ref().map(|inner| inner.path.clone());
        let fed = |path: &PathBuf| *path == root || Some(path) == child.as_ref();
        reads.iter().filter(|path| !fed(path)).any(changed) || saved.iter().map(|path| real(path)).any(|path| !fed(&path) && reads.contains(&path))
    }

    #[cfg(test)]
    pub(super) fn group(&self) -> i32 {
        self.running.process.child.id() as i32
    }

    #[cfg(test)]
    pub(super) fn point(&self) -> usize {
        self.plan.point
    }

    #[cfg(test)]
    pub(super) fn child(&self) -> bool {
        self.plan.child.is_some()
    }

    #[cfg(test)]
    pub(super) fn ready(&mut self) -> f32 {
        let begun = Instant::now();
        while self.running.feeder.as_ref().is_some_and(|feeder| !feeder.is_finished()) && begun.elapsed() < LIMIT {
            std::thread::sleep(Duration::from_millis(5));
        }
        let pid = self.running.process.child.id().to_string();
        let time = || std::process::Command::new("ps").args(["-o", "time=", "-p", &pid]).output().map(|out| out.stdout).unwrap_or_default();
        let mut last = time();
        let mut still = 0;
        let mut parked = self.running.launched.elapsed();
        while still < 3 && begun.elapsed() < LIMIT {
            std::thread::sleep(Duration::from_millis(100));
            let now = time();
            if now != last {
                still = 0;
                parked = self.running.launched.elapsed();
            } else {
                still += 1;
            }
            last = now;
        }
        parked.as_secs_f32()
    }
}

fn count(from: &Path, stem: &str, top: bool, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(from) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            count(&entry.path(), stem, false, out);
            continue;
        }
        let own = name.strip_prefix(stem).and_then(|rest| rest.strip_prefix('.')).is_some_and(|rest| OWN.contains(&rest));
        if kind.is_file() && !(top && own) {
            out.push(entry.path());
        }
    }
}

fn cut_after(plan: &Plan, now: &Now, from: Spot, layout: &Layout, page: Option<u32>, root: &Path) -> Option<Spot> {
    let page = page?;
    cut(plan, now, from, layout, page + 1, root)
}

fn take(running: &mut Running, cancel: &Cancel) -> Option<Fed> {
    let feeder = running.feeder.take()?;
    while !feeder.is_finished() {
        if cancel.cancelled() || running.process.ended() {
            running.stop.store(true, Ordering::Relaxed);
            running.process.finish();
            let _ = feeder.join();
            return None;
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    feeder.join().ok()?
}

pub fn standby(target: &Target, options: &Options, texts: &[(PathBuf, String)]) -> Option<Standby> {
    let setup = setup(target, options)?;
    let given: Vec<(PathBuf, &str)> = texts.iter().map(|(path, text)| (real(path), text.as_str())).collect();
    let root = read_lines(&real(&setup.root), &given)?;
    if included(&root) {
        return None;
    }
    let begin = body(&root)?;
    let edit: Option<Edit> = std::fs::read(setup.fast.join("edit.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let mut plan = plan_for(&setup, root, edit.as_ref(), &given)?;
    let mut first = None;
    for (path, text) in &given {
        let fed = *path == real(&setup.root) || plan.child.as_ref().is_some_and(|inner| *path == inner.path);
        if fed || std::fs::read(path).ok().as_deref() == Some(text.as_bytes()) {
            continue;
        }
        let at = input_of(&plan.root, &setup.folder, path, begin)?;
        first = Some(first.map_or(at, |first: usize| first.min(at)));
    }
    if let Some(at) = first {
        let depth = depths(&text(&plan.root), 0);
        let point = paragraph(&plan.root, &depth, at, begin);
        plan = match &plan.child {
            Some(inner) if inner.at < at => plan,
            Some(_) => Plan { child: None, point, ..plan },
            None => Plan { point: plan.point.min(point), ..plan },
        };
    }
    let begun = SystemTime::now();
    let mut seeds = Vec::new();
    let running = launch(&setup, &plan, &mut seeds)?;
    Some(Standby { setup, plan, running, seeds, begun })
}
