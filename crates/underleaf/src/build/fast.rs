use super::kept::Kept;
use super::run::{self, CPU_SECONDS, OFFLINE, SANDBOX, Stamp, WIDE};
use super::source::{BRACED, clean, live, live_kept, read, real, uncomment};
use super::{Cancel, Options, Target};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

const KEEP: u64 = 4;
const LIMIT: Duration = Duration::from_secs(120);
const IDLE: Duration = Duration::from_millis(300);
const REFERENCES: &[&str] = &["\\input", "\\InputIfFileExists", "\\include"];
const MARK: &str = "underleaf-shipped=";
const DROPPED: &[&str] = &[
    "output-directory", "aux-directory", "jobname", "synctex", "recorder", "interaction", "halt-on-error",
    "file-line-error", "output-format", "draftmode",
];
const ENGINES: &[&str] = &["pdflatex"];
const OUTER: &[&str] = &["document", "appendix", "appendices", "subappendices"];
const SETTINGS: &str = r"\pdfcompresslevel=0\pdfobjcompresslevel=0\AddToHook{begindocument/before}{\nofiles}";
const FROZEN: &str = r"\PassOptionsToPackage{frozencache}{minted}";
#[cfg(not(test))]
const END: &str = "\\immediate\\write-1{underleaf-shipped=\\the\\ReadonlyShipoutCounter}\\end{document}\n";
#[cfg(test)]
const END: &str = "\\immediate\\write-1{underleaf-cut=\\the\\pdfelapsedtime}\\AddToHook{enddocument/end}{\\immediate\\write-1{underleaf-hooks=\\the\\pdfelapsedtime}}\\immediate\\write-1{underleaf-shipped=\\the\\ReadonlyShipoutCounter}\\end{document}\n";
#[cfg(not(test))]
const RAW_END: &str = "\\immediate\\write-1{underleaf-shipped=\\the\\ReadonlyShipoutCounter}\\par\\clearpage\\csname @@end\\endcsname\n";
#[cfg(test)]
const RAW_END: &str = "\\immediate\\write-1{underleaf-cut=\\the\\pdfelapsedtime}\\immediate\\write-1{underleaf-shipped=\\the\\ReadonlyShipoutCounter}\\par\\clearpage\\csname @@end\\endcsname\n";
const SKIPPED: &[&str] = &["newif", "let", "def", "gdef", "edef", "xdef", "global", "csname", "newcommand", "renewcommand", "providecommand"];
const NAMED: &[&str] = &["currfile.sty", "import.sty", "standalone.sty", "standalone.cls", "subfiles.sty", "subfiles.cls"];
const UNSAFE: &[char] = &['%', '"', '{', '}', '\\', '#'];
const NOISE: &[&str] = &["synctex", "fls", "fdb_latexmk", "blg", "log"];
const AUX: &[&str] = &[
    "aux", "bbl", "bcf", "brf", "idx", "ilg", "ind", "lof", "lot", "nav", "out", "run.xml", "snm", "thm", "toc",
    "vrb", "glo", "gls", "acn", "acr", "alg", "ist", "los", "pyg", "mtc", "ptc", "cb", "cb2",
];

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
    seed_root: PathBuf,
    seed_dir: PathBuf,
    fast: PathBuf,
    stem: String,
    program: PathBuf,
    args: Vec<String>,
    path: OsString,
    synctex: PathBuf,
    frozen: bool,
    named: bool,
    patience: Duration,
    reads: Vec<PathBuf>,
}

#[derive(Clone)]
struct Inner {
    path: PathBuf,
    at: usize,
    lines: Lines,
    depths: Vec<i32>,
}

#[derive(Clone)]
struct Plan {
    root: Lines,
    root_depths: Vec<i32>,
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
    #[serde(default)]
    seconds: f32,
}

struct Process {
    child: Child,
    reaped: bool,
}

static LIVE: Mutex<Vec<(i32, PathBuf)>> = Mutex::new(Vec::new());
static HALTED: AtomicBool = AtomicBool::new(false);
static PAGES_CACHE: Mutex<Option<(PathBuf, Stamp, Arc<Pages>)>> = Mutex::new(None);

fn engines() -> MutexGuard<'static, Vec<(i32, PathBuf)>> {
    LIVE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn halt() {
    let engines = engines();
    HALTED.store(true, Ordering::SeqCst);
    for (group, _) in engines.iter() {
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
}

pub fn resume() {
    HALTED.store(false, Ordering::SeqCst);
}

fn exited(pid: u32) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
    let result = unsafe { libc::waitid(libc::P_PID, pid, &mut info, flags) };
    result != 0 || [libc::CLD_EXITED, libc::CLD_KILLED, libc::CLD_DUMPED].contains(&info.si_code)
}

fn cpu(pid: u32) -> Option<(u64, bool)> {
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
    let read = unsafe { libc::proc_pidinfo(pid as i32, libc::PROC_PIDTASKINFO, 0, (&mut info as *mut libc::proc_taskinfo).cast(), size) };
    (read == size).then_some((info.pti_total_user + info.pti_total_system, info.pti_numrunning > 0))
}

fn space(file: &File) -> Option<i64> {
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return None;
    }
    let change = libc::kevent { ident: file.as_raw_fd() as usize, filter: libc::EVFILT_WRITE, flags: libc::EV_ADD, fflags: 0, data: 0, udata: std::ptr::null_mut() };
    let mut event: libc::kevent = unsafe { std::mem::zeroed() };
    let zero = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    let count = unsafe { libc::kevent(queue, &change, 1, &mut event, 1, &zero) };
    unsafe { libc::close(queue) };
    match count {
        0 => Some(0),
        1 if event.flags & libc::EV_ERROR == 0 => Some(event.data as i64),
        _ => None,
    }
}

fn end(group: i32) {
    let engines = engines();
    if engines.iter().any(|(engine, _)| *engine == group) {
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
}

#[derive(Clone)]
struct Watch {
    stop: Arc<AtomicBool>,
    cancel: Option<Cancel>,
    until: Instant,
    pid: u32,
}

impl Watch {
    fn go(&self) -> bool {
        !self.stop.load(Ordering::Relaxed) && self.cancel.as_ref().is_none_or(|cancel| !cancel.cancelled()) && Instant::now() < self.until && !exited(self.pid)
    }
}

impl Process {
    fn ended(&self) -> bool {
        self.reaped || exited(self.child.id())
    }

    fn finish(&mut self) -> bool {
        if self.reaped {
            return false;
        }
        let group = self.child.id() as i32;
        let mut engines = engines();
        unsafe { libc::kill(-group, libc::SIGKILL) };
        engines.retain(|(engine, _)| *engine != group);
        drop(engines);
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
    room: i64,
    child: Option<File>,
}

struct Fed {
    pipes: Pipes,
    pages: Arc<Pages>,
}

enum Feed {
    Root(Vec<u8>),
    Child(Vec<u8>),
    FinishChildThenRoot(Vec<u8>, Vec<u8>),
}

struct Running {
    folder: PathBuf,
    process: Process,
    feed: Option<std::sync::mpsc::Sender<Feed>>,
    pending: Arc<AtomicUsize>,
    feeder: Option<JoinHandle<Option<Fed>>>,
    stop: Arc<AtomicBool>,
    fifos: Vec<(PathBuf, PathBuf)>,
    #[cfg(test)]
    launched: Instant,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.feed.take();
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
    pub(super) static OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static PHASES: std::cell::RefCell<Vec<(&'static str, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub struct Standby {
    setup: Setup,
    plan: Plan,
    running: Running,
    seeds: Vec<Seed>,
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

fn engine_of(transcript: &str, source: &str, work: &Path, folder: &Path, path: &OsString) -> Option<Engine> {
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
        let mut inside = real(work) == real(folder);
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
        found = Some(Engine { program, args, seconds: 0.0 });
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
    Some(Engine { program, args, seconds: 0.0 })
}

fn reads_of(fls: &str, folder: &Path) -> Vec<PathBuf> {
    let mut pwd = folder.to_path_buf();
    let mut out = Vec::new();
    for line in fls.lines() {
        if let Some(rest) = line.strip_prefix("PWD ") {
            pwd = PathBuf::from(rest);
        } else if let Some(rest) = line.strip_prefix("INPUT ") {
            out.push(clean(&pwd.join(rest)));
        }
    }
    out
}

fn seed_root(home: &Path, stem: &str) -> PathBuf {
    home.join("seed").join(stem)
}

fn current_seed(seed_root: &Path) -> Option<PathBuf> {
    let name = std::fs::read_to_string(seed_root.join("current")).ok()?;
    let number: u64 = name.trim().parse().ok()?;
    let dir = seed_root.join(number.to_string());
    dir.is_dir().then_some(dir)
}

fn read_manifest(dir: &Path) -> Option<Vec<Seed>> {
    serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).ok()?).ok()
}

fn setup(target: &Target, _options: &Options) -> Option<Setup> {
    if target.figure.is_some() {
        return None;
    }
    let state = run::load(target)?;
    if !state.outcome.ok {
        return None;
    }
    let stem = run::stem(target);
    let home = clean(&target.folder());
    if [&home, &real(&home), &target.root, &real(&target.root)].iter().any(|path| path.to_string_lossy().contains(UNSAFE)) {
        return None;
    }
    let synctex = home.join(format!("{stem}.synctex.gz"));
    let folder = target.root.parent()?.to_path_buf();
    let seed_root = seed_root(&home, &stem);
    let seed_gen = current_seed(&seed_root)?;
    let seed_dir = seed_gen.join("files");
    let fast = home.join("fast").join(&stem);
    if !synctex.is_file() || !seed_dir.is_dir() {
        return None;
    }
    for name in ["latexmkrc", ".latexmkrc"] {
        if read(&folder.join(name)).is_some_and(|rc| rc.contains("ENV") || rc.contains("ensure_path")) {
            return None;
        }
    }
    let reads: Vec<PathBuf> = reads_of(&read(&seed_gen.join("fls"))?, &folder).iter().map(|path| real(path)).collect();
    let named = reads.iter().any(|path| path.file_name().is_some_and(|name| NAMED.iter().any(|named| name == *named)));
    let latexmk = run::find_latexmk()?;
    let path = run::search_path(&latexmk);
    std::fs::create_dir_all(&fast).ok()?;
    let engine: Engine = serde_json::from_slice(&std::fs::read(seed_gen.join("engine.json")).ok()?).ok()?;
    let seconds = engine.seconds.max(state.outcome.seconds);
    let mut args = engine.args;
    if !confined() {
        if args.iter().any(|arg| arg == "-shell-escape" || arg == "--shell-escape") {
            return None;
        }
        args.retain(|arg| !arg.contains("shell"));
        args.push("-no-shell-escape".into());
    }
    let frozen = std::fs::read_dir(&seed_dir).ok()?.flatten().any(|entry| entry.file_name().to_string_lossy().starts_with("_minted"));
    Some(Setup {
        folder,
        root: target.root.clone(),
        seed_root,
        seed_dir,
        fast,
        stem,
        program: engine.program,
        args,
        path,
        synctex,
        frozen,
        named,
        patience: Duration::from_secs_f32((2.0 * seconds).max(3.0)).min(LIMIT),
        reads,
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
    let live = live(&text(root));
    let depth = root_depths(root);
    let lines: Vec<&str> = live.split_inclusive('\n').collect();
    (from..root.len()).find(|at| {
        depth.get(*at) == Some(&0) && lines.get(*at).and_then(|line| input_name(line.as_bytes())).and_then(|name| resolve(folder, &name)).is_some_and(|path| path == file)
    })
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

pub(super) fn depths(text: &str, start: i32) -> Vec<i32> {
    let live = live_kept(text);
    depths_from_live(&live, start)
}

fn depths_from_live(live: &str, start: i32) -> Vec<i32> {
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
                        if !name.is_some_and(|name| OUTER.contains(&name)) {
                            depth += if word == "begin" { 1 } else { -1 };
                        }
                        if let Some(name) = name {
                            at = after + name.len() + 2;
                            continue;
                        }
                    }
                    "begingroup" | "bgroup" if !was => depth += 1,
                    "endgroup" | "egroup" if !was => depth -= 1,
                    "fi" if !was => depth -= 1,
                    word if word.starts_with("if") && !was && !BRACED.contains(&word) && bytes.get(after) != Some(&b'{') => depth += 1,
                    _ => {}
                }
                at = after;
            }
            _ => at += 1,
        }
    }
    out
}

pub(super) fn root_depths(root: &[Vec<u8>]) -> Vec<i32> {
    let begin = body(root).unwrap_or(0);
    let mut out = vec![0; begin];
    out.extend(depths(&text(&root[begin..]), 0));
    out
}

fn references(lines: &[Vec<u8>], folder: &Path) -> Vec<(usize, PathBuf)> {
    let live = live(&text(lines));
    let mut out = Vec::new();
    for (at, line) in live.split_inclusive('\n').enumerate() {
        for word in REFERENCES {
            let mut rest = line;
            while let Some(found) = rest.find(word) {
                rest = rest[found + word.len()..].trim_start();
                let name = match rest.strip_prefix('{') {
                    Some(inner) => inner.split('}').next(),
                    None => rest.split(|c: char| c.is_whitespace() || c == '\\').next(),
                };
                if let Some(path) = name.and_then(|name| resolve(folder, name.trim())) {
                    out.push((at, path));
                }
            }
        }
    }
    out
}

fn sites(lines: &[Vec<u8>], folder: &Path, file: &Path) -> Vec<usize> {
    references(lines, folder).into_iter().filter(|(_, path)| path == file).map(|(at, _)| at).collect()
}

fn nested(lines: &[Vec<u8>], folder: &Path, file: &Path, given: &[(PathBuf, &str)], seen: &mut Vec<PathBuf>) -> bool {
    for (_, path) in references(lines, folder) {
        if path == file || seen.contains(&path) || seen.len() > 64 {
            continue;
        }
        seen.push(path.clone());
        let Some(inner) = read_lines(&path, given) else { continue };
        if !sites(&inner, folder, file).is_empty() || nested(&inner, folder, file, given, seen) {
            return true;
        }
    }
    false
}

fn unsaved<'a>(given: &'a [(PathBuf, &'a str)], root: &'a Path) -> impl Iterator<Item = &'a (PathBuf, &'a str)> {
    given.iter().filter(move |(path, text)| path != root && std::fs::read(path).ok().as_deref() != Some(text.as_bytes()))
}

fn extras_for(setup: &Setup, plan: &Plan, root: &[Vec<u8>], given: &[(PathBuf, &str)]) -> Option<Result<Vec<Extra>, PathBuf>> {
    let begin = body(root)?;
    let start = plan.child.as_ref().map_or(plan.point, |inner| inner.at + 1);
    let mut extras = Vec::new();
    let mut earlier: Option<(usize, PathBuf)> = None;
    for (path, text) in unsaved(given, &real(&setup.root)) {
        if nested(root, &setup.folder, path, given, &mut Vec::new()) {
            return None;
        }
        let found = sites(root, &setup.folder, path);
        if let Some(inner) = plan.child.as_ref().filter(|inner| inner.path == *path) {
            if found != [inner.at] {
                return None;
            }
            continue;
        }
        if setup.named {
            return None;
        }
        let at = input_of(root, &setup.folder, path, begin)?;
        if found != [at] {
            return None;
        }
        if at < start {
            if earlier.as_ref().is_none_or(|(first, _)| at < *first) {
                earlier = Some((at, path.clone()));
            }
            continue;
        }
        extras.push(Extra { at, path: path.clone(), lines: lines(text.as_bytes()) });
    }
    if let Some((_, path)) = earlier {
        return Some(Err(path));
    }
    extras.sort_by_key(|extra| extra.at);
    Some(Ok(extras))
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
    let root_depths = root_depths(&root);
    let point = Plan { root: root.clone(), root_depths: root_depths.clone(), child: None, point: begin };
    let Some(edit) = edit else { return Some(point) };
    if real(&edit.file) == real(&setup.root) {
        let at = paragraph(&root, &root_depths, edit.line, begin);
        return Some(Plan { point: at, ..point });
    }
    let Some(at) = input_of(&root, &setup.folder, &edit.file, begin).filter(|_| !setup.named) else { return Some(point) };
    let path = real(&edit.file);
    let child = read_lines(&path, given)?;
    let inner = depths(&text(&child), 0);
    let at_child = paragraph(&child, &inner, edit.line, 0);
    Some(Plan { root, root_depths, child: Some(Inner { path, at, lines: child, depths: inner }), point: at_child })
}

fn rewritten(line: &[u8], fifo: &Path) -> Vec<u8> {
    let ending = if line.ends_with(b"\n") { "\n" } else { "" };
    format!("\\input{{{}}}{ending}", fifo.display()).into_bytes()
}

fn open(path: &Path, watch: &Watch, root: Option<(&File, i64)>) -> Option<File> {
    let mut last = (None, Instant::now());
    loop {
        match File::options().write(true).custom_flags(libc::O_NONBLOCK).open(path) {
            Ok(file) => return Some(file),
            Err(error) if error.raw_os_error() == Some(libc::ENXIO) && watch.go() => {
                let now = cpu(watch.pid);
                let waits = now.is_some_and(|(_, running)| !running) && root.is_some_and(|(root, room)| space(root) == Some(room));
                let time = now.map(|(time, _)| time);
                if !waits || time != last.0 {
                    last = (time, Instant::now());
                } else if last.1.elapsed() > IDLE {
                    return None;
                }
                std::thread::sleep(Duration::from_micros(500));
            }
            Err(_) => return None,
        }
    }
}

fn send(file: &mut File, bytes: &[u8], watch: &Watch) -> Option<()> {
    let mut at = 0;
    while at < bytes.len() {
        match file.write(&bytes[at..]) {
            Ok(0) => return None,
            Ok(count) => at += count,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if !watch.go() {
                    return None;
                }
                let mut poll = libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
                unsafe { libc::poll(&mut poll, 1, 5) };
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => return Some(()),
            Err(_) => return None,
        }
    }
    Some(())
}

fn write(file: &mut File, lines: &[Vec<u8>], watch: &Watch) -> Option<()> {
    send(file, &lines.concat(), watch)
}

fn pages_of_cached(synctex: &Path) -> Arc<Pages> {
    let key = (real(synctex), run::stamp(synctex));
    let mut guard = PAGES_CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((path, stamp, pages)) = guard.as_ref()
        && *path == key.0
        && *stamp == key.1
    {
        return pages.clone();
    }
    let pages = Arc::new(pages_of(synctex));
    *guard = Some((key.0, key.1, pages.clone()));
    pages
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

type Seed = (PathBuf, u64);

fn digest(bytes: &[u8]) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(bytes, &mut hasher);
    std::hash::Hasher::finish(&hasher)
}

fn skipped(name: &str, folder: &Path) -> bool {
    if name.ends_with(".synctex.gz") {
        return true;
    }
    let Some((stem, kind)) = name.rsplit_once('.') else { return false };
    NOISE.contains(&kind) || kind == "pdf" && folder.join(format!("{stem}.tex")).is_file()
}

fn walk_dir(from: &Path, base: &Path, out: &mut BTreeSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(from) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            walk_dir(&path, base, out);
        } else if kind.is_file()
            && let Ok(rel) = path.strip_prefix(base)
        {
            out.insert(rel.to_path_buf());
        }
    }
}

fn aux_files(work: &Path, folder: &Path, stem: &str) -> Vec<PathBuf> {
    let work = real(work);
    let real_folder = real(folder);
    let in_place = work == real_folder;
    let mut out = BTreeSet::new();
    if !in_place {
        let mut all = BTreeSet::new();
        walk_dir(&work, &work, &mut all);
        for rel in all {
            let top = rel.components().count() == 1;
            let name = rel.file_name().unwrap_or_default().to_string_lossy();
            if !(top && skipped(&name, folder)) {
                out.insert(rel);
            }
        }
        return out.into_iter().collect();
    }
    if let Some(fls) = read(&work.join(format!("{stem}.fls"))) {
        let mut pwd = work.clone();
        for line in fls.lines() {
            if let Some(rest) = line.strip_prefix("PWD ") {
                pwd = real(Path::new(rest));
            } else if let Some(rest) = line.strip_prefix("OUTPUT ") {
                let full = clean(&pwd.join(rest));
                let Ok(rel) = full.strip_prefix(&work) else { continue };
                let name = rel.file_name().unwrap_or_default().to_string_lossy();
                let ext = rel.extension().and_then(|e| e.to_str()).unwrap_or("");
                let top = rel.components().count() == 1;
                if rel.starts_with(".git")
                    || (top && skipped(&name, folder))
                    || matches!(ext, "tex" | "ltx" | "sty" | "cls" | "bst" | "bib")
                {
                    continue;
                }
                if full.is_file() {
                    out.insert(rel.to_path_buf());
                }
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(&work) {
        let prefix = format!("{stem}.");
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() && name.starts_with("_minted") {
                walk_dir(&entry.path(), &work, &mut out);
            } else if kind.is_file()
                && let Some(ext) = name.strip_prefix(&prefix)
                && AUX.contains(&ext)
            {
                out.insert(PathBuf::from(name));
            }
        }
    }
    out.into_iter().collect()
}

pub(super) fn snapshot(
    target: &Target,
    work: &Path,
    folder: &Path,
    home: &Path,
    stem: &str,
    seconds: f32,
    old_seconds: f32,
    latexmk: &Path,
) {
    let seed_root = seed_root(home, stem);
    if std::fs::create_dir_all(&seed_root).is_err() {
        return;
    }
    let prev = current_seed(&seed_root);
    let numbers: Vec<u64> = std::fs::read_dir(&seed_root).ok().into_iter().flatten().flatten().filter_map(|entry| number(&entry)).collect();
    let mut next = numbers.iter().max().map_or(1, |max| max + 1);
    let dir = loop {
        let candidate = seed_root.join(next.to_string());
        match std::fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => next += 1,
            Err(_) => return,
        }
    };
    let files_dir = dir.join("files");
    if std::fs::create_dir(&files_dir).is_err() {
        return;
    }
    let work_real = real(work);
    let mut manifest = Vec::new();
    for rel in aux_files(&work_real, folder, stem) {
        let src = work_real.join(&rel);
        let dst = files_dir.join(&rel);
        if let Some(parent) = dst.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(bytes) = std::fs::read(&src) else { continue };
        if std::fs::write(&dst, &bytes).is_ok() {
            manifest.push((rel, digest(&bytes)));
        }
    }
    if let Ok(bytes) = serde_json::to_vec(&manifest) {
        let _ = std::fs::write(dir.join("manifest.json"), bytes);
    }
    let _ = std::fs::copy(work_real.join(format!("{stem}.fls")), dir.join("fls"));
    let path = run::search_path(latexmk);
    let source = target.root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let transcript = read(&home.join(format!("{stem}.txt"))).unwrap_or_default();
    let engine = match engine_of(&transcript, &source, work, folder, &path) {
        Some(engine) => Some(Engine { seconds, ..engine }),
        None if transcript.contains("All targets") && transcript.contains("up-to-date") => {
            let kept = prev.as_ref().and_then(|dir| std::fs::read(dir.join("engine.json")).ok()).and_then(|bytes| serde_json::from_slice::<Engine>(&bytes).ok());
            kept.map(|engine| Engine { seconds: engine.seconds.max(old_seconds).max(seconds), ..engine })
                .or_else(|| engine_of_log(&read(&work_real.join(format!("{stem}.log")))?, &path).map(|engine| Engine { seconds: old_seconds.max(seconds), ..engine }))
        }
        None => None,
    };
    if let Some(engine) = engine
        && let Ok(bytes) = serde_json::to_vec(&engine)
    {
        let _ = std::fs::write(dir.join("engine.json"), bytes);
    }
    let part = seed_root.join("current.part");
    if std::fs::write(&part, next.to_string()).is_ok() {
        let _ = std::fs::rename(&part, seed_root.join("current"));
    }
    for old in numbers.iter().filter(|old| **old + KEEP < next) {
        let _ = std::fs::remove_dir_all(seed_root.join(old.to_string()));
    }
}

pub(super) fn restore_seeds(home: &Path, stem: &str, work: &Path) {
    let Some(seed_gen) = current_seed(&seed_root(home, stem)) else { return };
    let files_dir = seed_gen.join("files");
    let mut files = BTreeSet::new();
    walk_dir(&files_dir, &files_dir, &mut files);
    for rel in files {
        let dst = work.join(&rel);
        if let Some(parent) = dst.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::copy(files_dir.join(&rel), &dst);
    }
}

fn copy_seeds(setup: &Setup, to: &Path, seeds: &mut Vec<Seed>) {
    let mut files = BTreeSet::new();
    walk_dir(&setup.seed_dir, &setup.seed_dir, &mut files);
    for rel in files {
        let src = setup.seed_dir.join(&rel);
        let dst = to.join(&rel);
        if let Some(parent) = dst.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(bytes) = std::fs::read(&src) else { continue };
        if std::fs::write(&dst, &bytes).is_ok() {
            seeds.push((rel, digest(&bytes)));
        }
    }
}

fn number(entry: &std::fs::DirEntry) -> Option<u64> {
    entry.file_name().to_str()?.parse().ok()
}

fn fresh_folder(fast: &Path) -> Option<PathBuf> {
    let numbers: Vec<u64> = std::fs::read_dir(fast).ok()?.flatten().filter_map(|entry| number(&entry)).collect();
    let mut next = numbers.iter().max().map_or(1, |max| max + 1);
    let live: Vec<PathBuf> = engines().iter().map(|(_, folder)| folder.clone()).collect();
    for old in numbers.iter().filter(|old| **old + KEEP < next) {
        let folder = fast.join(old.to_string());
        if !live.contains(&folder) {
            let _ = std::fs::remove_dir_all(folder);
        }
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

fn only(folder: &Path) -> String {
    format!(r#"{OFFLINE}(deny file-write* (require-all (require-not (subpath "{}")) (require-not (subpath "/dev"))))"#, folder.display())
}

pub(super) fn confined() -> bool {
    #[cfg(test)]
    if OPEN.with(|open| open.get()) {
        return false;
    }
    static WORKS: OnceLock<bool> = OnceLock::new();
    *WORKS.get_or_init(|| {
        let mut probe = Command::new(SANDBOX);
        probe.args(["-p", &only(Path::new("/private/tmp"))]).arg("/usr/bin/true").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        run::offline() && probe.status().is_ok_and(|status| status.success())
    })
}

fn launch(setup: &Setup, plan: &Plan, seeds: &mut Vec<Seed>, layout: bool) -> Option<Running> {
    let folder = fresh_folder(&setup.fast)?;
    copy_seeds(setup, &folder, seeds);
    let feed = folder.join("feed");
    std::fs::create_dir(&feed).ok()?;
    let temp = folder.join("temp");
    std::fs::create_dir(&temp).ok()?;
    let root_fifo = feed.join("root.tex");
    mkfifo(&root_fifo)?;
    let mut fifos = vec![(root_fifo.clone(), setup.root.clone())];
    if let Some(inner) = &plan.child {
        let child_fifo = feed.join("child.tex");
        mkfifo(&child_fifo)?;
        fifos.push((child_fifo, inner.path.clone()));
    }
    let mut command = if run::offline() {
        let mut command = Command::new(SANDBOX);
        let profile = if confined() { only(&real(&folder)) } else { OFFLINE.to_string() };
        command.args(["-p", &profile]).arg(&setup.program);
        command
    } else {
        Command::new(&setup.program)
    };
    let first = format!("{SETTINGS}{}\\input{{{}}}", if setup.frozen { FROZEN } else { "" }, root_fifo.display());
    command
        .current_dir(&setup.folder)
        .env("PATH", &setup.path)
        .env("TMPDIR", &temp)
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
    let mut engines = engines();
    if HALTED.load(Ordering::SeqCst) {
        return None;
    }
    let child = command.spawn().ok()?;
    engines.push((child.id() as i32, folder.clone()));
    drop(engines);
    let process = Process { child, reaped: false };
    let stop = Arc::new(AtomicBool::new(false));
    let pending = Arc::new(AtomicUsize::new(1));
    let (feed, rx) = if layout {
        let (tx, rx) = std::sync::mpsc::channel::<Feed>();
        (Some(tx), Some(rx))
    } else {
        (None, None)
    };
    let feeder = {
        let watch = Watch { stop: stop.clone(), cancel: None, until: Instant::now() + LIMIT, pid: process.child.id() };
        let plan = plan.clone();
        let fifos = fifos.clone();
        let synctex = setup.synctex.clone();
        let pending = pending.clone();
        std::thread::Builder::new()
            .name("underleaf-standby".into())
            .spawn(move || {
                let Some(mut pipes) = prefix(&plan, &fifos, &watch) else {
                    end(watch.pid as i32);
                    pending.store(0, Ordering::Release);
                    return None;
                };
                let pages = if layout { pages_of_cached(&synctex) } else { Arc::new(Pages::new()) };
                pending.fetch_sub(1, Ordering::AcqRel);
                if let Some(rx) = rx {
                    while let Ok(item) = rx.recv() {
                        let wrote = match item {
                            Feed::Root(bytes) => send(&mut pipes.root, &bytes, &watch),
                            Feed::Child(bytes) => match pipes.child.as_mut() {
                                Some(child) => send(child, &bytes, &watch),
                                None => None,
                            },
                            Feed::FinishChildThenRoot(child_tail, root_part) => match pipes.child.take() {
                                Some(mut child) => {
                                    let ok = send(&mut child, &child_tail, &watch);
                                    drop(child);
                                    ok.and_then(|()| send(&mut pipes.root, &root_part, &watch))
                                }
                                None => None,
                            },
                        };
                        pending.fetch_sub(1, Ordering::AcqRel);
                        if wrote.is_none() {
                            end(watch.pid as i32);
                            return None;
                        }
                    }
                }
                Some(Fed { pipes, pages })
            })
            .ok()?
    };
    Some(Running {
        folder,
        process,
        feed,
        pending,
        feeder: Some(feeder),
        stop,
        fifos,
        #[cfg(test)]
        launched,
    })
}

fn prefix(plan: &Plan, fifos: &[(PathBuf, PathBuf)], watch: &Watch) -> Option<Pipes> {
    let mut root = open(&fifos[0].0, watch, None)?;
    let room = space(&root)?;
    let Some(inner) = &plan.child else {
        write(&mut root, part(&plan.root, 0, plan.point), watch)?;
        return Some(Pipes { root, room, child: None });
    };
    write(&mut root, part(&plan.root, 0, inner.at), watch)?;
    send(&mut root, &rewritten(&plan.root[inner.at], &fifos[1].0), watch)?;
    let mut child = open(&fifos[1].0, watch, Some((&root, room)))?;
    write(&mut child, part(&inner.lines, 0, plan.point), watch)?;
    Some(Pipes { root, room, child: Some(child) })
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

    fn next_page(&self, file: &Path, lines: &[Vec<u8>], from: usize) -> Option<u32> {
        (from..lines.len()).find_map(|at| {
            self.page(file, at).or_else(|| {
                input_name(&lines[at]).and_then(|name| resolve(self.folder, &name)).and_then(|path| self.first(&path))
            })
        })
    }
}

struct Now {
    root: Lines,
    child: Option<Lines>,
}

fn cut(plan: &Plan, now: &Now, from: Spot, layout: &Layout, last: u32, root: &Path) -> Option<Spot> {
    let begin = body(&now.root)?;
    let child = plan.child.as_ref().zip(now.child.as_ref());
    if let (Some((inner, lines)), Spot::Child(start)) = (child, from) {
        let depth = root_depths(&now.root);
        let inner_depth = depths(&text(lines), depth.get(inner.at).copied().unwrap_or(1));
        for at in start + 1..lines.len() {
            if quiet(&inner_depth, lines, at) && layout.next_page(&inner.path, lines, at + 1).is_some_and(|page| page > last) {
                return Some(Spot::Child(at));
            }
        }
    }
    let start = match (from, child) {
        (Spot::Root(at), _) => (at + 1).max(begin),
        (Spot::Child(_), Some((inner, _))) => (inner.at + 1).max(begin),
        (Spot::Child(_), None) => return None,
    };
    let warm_root = plan.child.is_none() && start >= plan.point && now.root.get(..plan.point) == plan.root.get(..plan.point);
    let base = if warm_root { plan.point } else { begin };
    let mut window_end = (start + 400).min(now.root.len());
    loop {
        let slice = &now.root[base..window_end];
        let live = live_kept(&text(slice));
        let depth = depths_from_live(&live, 0);
        let end = live.split_inclusive('\n').position(|line| line.contains("\\end{document}")).unwrap_or(slice.len());
        for rel in start.saturating_sub(base)..end {
            let at = base + rel;
            if quiet(&depth, slice, rel) && layout.next_page(root, &now.root, at + 1).is_some_and(|page| page > last) {
                return Some(Spot::Root(at));
            }
        }
        if end < slice.len() || window_end >= now.root.len() {
            return None;
        }
        window_end = now.root.len();
    }
}

fn in_outer(root: &[Vec<u8>], at: usize) -> bool {
    let mut depth = 0i32;
    for line in part(root, 0, at) {
        if !line.windows(6).any(|window| window == b"append") {
            continue;
        }
        let line = String::from_utf8_lossy(line);
        let line = uncomment(&line);
        for name in &OUTER[1..] {
            depth += line.matches(&format!("\\begin{{{name}}}")).count() as i32;
            depth -= line.matches(&format!("\\end{{{name}}}")).count() as i32;
        }
    }
    depth > 0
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
    let mut at = 0;
    let mut copied = 0;
    while at < content.len() {
        let end = content[at..].iter().position(|&byte| byte == b'\n').map_or(content.len(), |n| at + n + 1);
        if content[at..end].starts_with(b"Input:") {
            let text = String::from_utf8_lossy(&content[at + 6..end]);
            if let Some((tag, path)) = text.split_once(':') {
                let path = clean(Path::new(path.trim_end()));
                if let Some((_, real)) = fifos.iter().find(|(fifo, _)| clean(fifo) == path) {
                    out.extend_from_slice(&content[copied..at]);
                    out.extend_from_slice(format!("Input:{tag}:{}\n", real.display()).as_bytes());
                    copied = end;
                }
            }
        }
        at = end;
    }
    out.extend_from_slice(&content[copied..]);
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
    least: Option<u32>,
    begun: Instant,
}

struct Extra {
    at: usize,
    path: PathBuf,
    lines: Lines,
}

fn feed_root(pipes: &mut Pipes, lines: &[Vec<u8>], from: usize, to: usize, extras: &[Extra], running: &mut Running, watch: &Watch) -> Option<()> {
    let mut at = from;
    for extra in extras.iter().filter(|extra| extra.at >= from && extra.at < to) {
        write(&mut pipes.root, part(lines, at, extra.at), watch)?;
        let fifo = running.folder.join("feed").join(format!("extra-{}.tex", extra.at));
        mkfifo(&fifo)?;
        running.fifos.push((fifo.clone(), extra.path.clone()));
        send(&mut pipes.root, &rewritten(&lines[extra.at], &fifo), watch)?;
        let mut file = open(&fifo, watch, Some((&pipes.root, pipes.room)))?;
        write(&mut file, &extra.lines, watch)?;
        at = extra.at + 1;
    }
    write(&mut pipes.root, part(lines, at, to), watch)
}

fn finish(job: Run, running: &mut Running, mut pipes: Pipes, cancel: &Cancel) -> Option<Glimpse> {
    let Run { setup, plan, now, extras, cut, least, begun } = job;
    let watch = Watch { stop: running.stop.clone(), cancel: Some(cancel.clone()), until: begun + setup.patience, pid: running.process.child.id() };
    let cut_root = match (cut, &plan.child) {
        (Some(Spot::Root(at)), _) => Some(at),
        (Some(Spot::Child(_)), Some(inner)) => Some(inner.at),
        _ => None,
    };
    let ending: Vec<u8> = match cut_root {
        Some(at) if in_outer(&now.root, at) => RAW_END.as_bytes().to_vec(),
        Some(_) => END.as_bytes().to_vec(),
        None => Vec::new(),
    };
    let root_end = match cut {
        Some(Spot::Root(at)) => at,
        _ => now.root.len(),
    };
    let fed = match (&plan.child, &now.child, pipes.child.take()) {
        (Some(inner), Some(lines), Some(mut child)) => {
            if let Some(Spot::Child(at)) = cut {
                write(&mut child, part(lines, plan.point, at), &watch)?;
                send(&mut child, &ending, &watch)?;
                drop(child);
                drop(pipes.root);
                Some(())
            } else {
                write(&mut child, part(lines, plan.point, lines.len()), &watch)?;
                drop(child);
                feed_root(&mut pipes, &now.root, inner.at + 1, root_end, extras, running, &watch)?;
                send(&mut pipes.root, &ending, &watch)?;
                drop(pipes.root);
                Some(())
            }
        }
        (None, _, _) => {
            feed_root(&mut pipes, &now.root, plan.point, root_end, extras, running, &watch)?;
            send(&mut pipes.root, &ending, &watch)?;
            drop(pipes.root);
            Some(())
        }
        _ => None,
    };
    fed?;
    #[cfg(test)]
    PHASES.with(|phases| phases.borrow_mut().push(("fed", begun.elapsed().as_secs_f32())));
    if !wait(&mut running.process, cancel, begun + setup.patience)? {
        return None;
    }
    let pdf = running.folder.join(format!("{}.pdf", setup.stem));
    let log = read(&running.folder.join(format!("{}.log", setup.stem)))?;
    let piped = !setup.args.iter().any(|arg| arg.contains("no-shell-escape")) && log.contains("(|");
    if log.contains("runsystem(") || piped {
        return None;
    }
    let pages = match cut {
        Some(_) => shipped(&log)?,
        None => written(&log)?,
    };
    if pages == 0 || !pdf.is_file() || cut.is_some() && least.is_some_and(|least| pages < least as usize) {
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

fn write_edit(fast: &Path, edit: &Edit) {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let Ok(bytes) = serde_json::to_vec(edit) else { return };
    let part = fast.join(format!("edit.{}.{}.part", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    if std::fs::write(&part, bytes).is_ok() {
        let _ = std::fs::rename(&part, fast.join("edit.json"));
    }
}

fn record_edit_target(setup: &Setup, plan: &Plan, now: &Now, begin: usize, edit: &Edit, changed: bool) {
    if !changed || (real(&edit.file) == real(&setup.root) && edit.line < begin) {
        return;
    }
    let target = if real(&edit.file) == real(&setup.root)
        || plan.child.as_ref().is_some_and(|inner| inner.path == real(&edit.file))
    {
        Edit { file: edit.file.clone(), line: edit.line }
    } else {
        let Some(at) = input_of(&now.root, &setup.folder, &edit.file, begin) else { return };
        Edit { file: setup.root.clone(), line: at }
    };
    write_edit(&setup.fast, &target);
}

impl Standby {
    pub fn record_edit(&self, saved: &[PathBuf]) {
        self.record_edit_from(saved, &[]);
    }

    pub fn record_edit_of(&self, texts: &[(PathBuf, String)]) {
        let given: Vec<(PathBuf, &str)> = texts.iter().map(|(path, text)| (real(path), text.as_str())).collect();
        self.record_edit_from(&[], &given);
    }

    fn read_now(&self, given: &[(PathBuf, &str)]) -> Option<Now> {
        Some(Now {
            root: read_lines(&real(&self.setup.root), given)?,
            child: match &self.plan.child {
                Some(inner) => Some(read_lines(&inner.path, given)?),
                None => None,
            },
        })
    }

    fn first_spot(&self, now: &Now) -> (Option<Spot>, Spot, impl Fn(Spot) -> (usize, u8, usize) + use<>) {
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
        let order = move |spot: Spot| match (spot, at) {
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
        (first, point, order)
    }

    fn other_file(&self, saved: &[PathBuf], forced: Option<&PathBuf>, extras: &[Extra]) -> Option<PathBuf> {
        let root = real(&self.setup.root);
        forced.cloned().or_else(|| extras.first().map(|extra| extra.path.clone())).or_else(|| {
            saved.iter().map(|path| real(path)).find(|path| {
                *path != root && self.plan.child.as_ref().is_none_or(|inner| *path != inner.path) && path.extension().is_some_and(|ext| ext == "tex")
            })
        })
    }

    fn edit_target(&self, given: &[(PathBuf, &str)], kept: Option<&Kept>, first: Option<Spot>, forced: Option<&PathBuf>, other: Option<PathBuf>) -> Option<(Edit, bool)> {
        let changed = first.is_some() || other.is_some();
        let edit = match first.filter(|_| forced.is_none()) {
            Some(Spot::Root(line)) => Edit { file: self.setup.root.clone(), line },
            Some(Spot::Child(line)) => Edit { file: self.plan.child.as_ref()?.path.clone(), line },
            None => match other {
                Some(file) => {
                    let new = read_lines(&file, given)?;
                    let old = kept.and_then(|kept| kept.read(&file)).map(|bytes| lines(&bytes));
                    let line = old.and_then(|old| first_change(&old, &new)).unwrap_or(0);
                    Edit { file, line }
                }
                None => {
                    let file = self.plan.child.as_ref().map_or(self.setup.root.clone(), |inner| inner.path.clone());
                    Edit { file, line: self.plan.point }
                }
            },
        };
        Some((edit, changed))
    }

    fn record_edit_from(&self, saved: &[PathBuf], given: &[(PathBuf, &str)]) {
        let Some(now) = self.read_now(given) else { return };
        let root = real(&self.setup.root);
        let fed = |path: &PathBuf| *path == root || self.plan.child.as_ref().is_some_and(|inner| *path == inner.path);
        if saved.iter().map(|path| real(path)).any(|path| !fed(&path) && !self.setup.reads.contains(&path)) {
            return;
        }
        let Some(begin) = body(&now.root) else { return };
        let Some(extras) = extras_for(&self.setup, &self.plan, &now.root, given) else { return };
        let (extras, earlier) = match extras {
            Ok(extras) => (extras, None),
            Err(path) => (Vec::new(), Some(path)),
        };
        let (first, _, _) = self.first_spot(&now);
        let other = self.other_file(saved, earlier.as_ref(), &extras);
        let kept = Kept::of(&self.setup.synctex);
        let Some((edit, changed)) = self.edit_target(given, kept.as_ref(), first, earlier.as_ref(), other) else { return };
        record_edit_target(&self.setup, &self.plan, &now, begin, &edit, changed);
    }

    pub fn is_ready(&self) -> bool {
        !self.running.process.ended() && self.running.pending.load(Ordering::Acquire) == 0
    }

    pub fn is_catching_up(&self) -> bool {
        !self.running.process.ended()
            && self.running.pending.load(Ordering::Acquire) > 0
            && self.plan.child.as_ref().map_or(self.plan.point, |child| child.at + self.plan.point) > 200
    }

    fn send_feed(&mut self, item: Feed) -> bool {
        let Some(tx) = self.running.feed.as_ref() else { return false };
        self.running.pending.fetch_add(1, Ordering::AcqRel);
        if tx.send(item).is_err() {
            self.running.pending.fetch_sub(1, Ordering::AcqRel);
            return false;
        }
        true
    }

    pub fn advance(&mut self, texts: &[(PathBuf, String)]) -> bool {
        if self.running.process.ended() || self.running.feed.is_none() {
            return false;
        }
        let given: Vec<(PathBuf, &str)> = texts.iter().map(|(path, text)| (real(path), text.as_str())).collect();
        let Some(now) = self.read_now(&given) else { return true };
        let Some(begin) = body(&now.root) else { return true };
        let (first, point, order) = self.first_spot(&now);
        let extras = match extras_for(&self.setup, &self.plan, &now.root, &given) {
            Some(Ok(extras)) => extras,
            Some(Err(path)) => {
                record_edit_target(&self.setup, &self.plan, &now, begin, &Edit { file: path, line: 0 }, true);
                return false;
            }
            None => return true,
        };
        let mut earliest = first;
        if let Some(extra) = extras.first().map(|extra| Spot::Root(extra.at))
            && earliest.is_none_or(|first| order(extra) < order(first))
        {
            earliest = Some(extra);
        }
        let Some(earliest) = earliest else { return true };
        if matches!(earliest, Spot::Root(line) if line < begin) {
            return true;
        }
        let at = self.plan.child.as_ref().map(|inner| inner.at);
        let ahead = match (earliest, at) {
            (Spot::Root(line), Some(at)) => line > at,
            (spot, _) => order(spot) >= order(point),
        };
        if !ahead {
            let edit = match earliest {
                Spot::Root(line) => Edit { file: self.setup.root.clone(), line },
                Spot::Child(line) => {
                    let Some(inner) = self.plan.child.as_ref() else { return false };
                    Edit { file: inner.path.clone(), line }
                }
            };
            record_edit_target(&self.setup, &self.plan, &now, begin, &edit, true);
            return false;
        }
        let edit = match (&self.plan.child, earliest) {
            (None, Spot::Root(line)) => {
                let target = paragraph(&self.plan.root, &self.plan.root_depths, line, self.plan.point);
                if target > self.plan.point {
                    let bytes = part(&self.plan.root, self.plan.point, target).concat();
                    if !self.send_feed(Feed::Root(bytes)) {
                        return false;
                    }
                    self.plan.point = target;
                }
                Edit { file: self.setup.root.clone(), line }
            }
            (Some(inner), Spot::Child(line)) => {
                let target = paragraph(&inner.lines, &inner.depths, line, self.plan.point);
                let path = inner.path.clone();
                if target > self.plan.point {
                    let bytes = part(&inner.lines, self.plan.point, target).concat();
                    if !self.send_feed(Feed::Child(bytes)) {
                        return false;
                    }
                    self.plan.point = target;
                }
                Edit { file: path, line }
            }
            (Some(inner), Spot::Root(line)) => {
                let target = paragraph(&self.plan.root, &self.plan.root_depths, line, inner.at + 1);
                let child_tail = part(&inner.lines, self.plan.point, inner.lines.len()).concat();
                let root_part = part(&self.plan.root, inner.at + 1, target).concat();
                if !self.send_feed(Feed::FinishChildThenRoot(child_tail, root_part)) {
                    return false;
                }
                self.plan.child = None;
                self.plan.point = target;
                Edit { file: self.setup.root.clone(), line }
            }
            (None, Spot::Child(_)) => return true,
        };
        record_edit_target(&self.setup, &self.plan, &now, begin, &edit, true);
        true
    }

    pub fn glimpse(self, saved: &[PathBuf], cancel: &Cancel) -> Option<Glimpse> {
        self.glimpse_from(saved, &[], cancel)
    }

    pub fn glimpse_of(self, texts: &[(PathBuf, String)], cancel: &Cancel) -> Option<Glimpse> {
        let given: Vec<(PathBuf, &str)> = texts.iter().map(|(path, text)| (real(path), text.as_str())).collect();
        self.glimpse_from(&[], &given, cancel)
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_edit(
        &self,
        saved: &[PathBuf],
        given: &[(PathBuf, &str)],
        now: &Now,
        begin: usize,
        first: Option<Spot>,
        forced: Option<&PathBuf>,
        extras: &[Extra],
        point: Spot,
        order: &impl Fn(Spot) -> (usize, u8, usize),
        layout: &mut Layout<'_>,
    ) -> Option<(Edit, Option<u32>, Spot, bool)> {
        let root = real(&self.setup.root);
        let other = self.other_file(saved, forced, extras);
        let (edit, page, from) = match first.filter(|_| forced.is_none()) {
            Some(Spot::Root(line)) => {
                (Edit { file: self.setup.root.clone(), line }, layout.near(&root, line, now.root.len()), Spot::Root(line))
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
                None => {
                    let file = self.plan.child.as_ref().map_or(self.setup.root.clone(), |inner| inner.path.clone());
                    (Edit { file, line: self.plan.point }, None, point)
                }
            },
        };
        let changed_edit = first.is_some() || forced.is_some() || !extras.is_empty() || saved.iter().map(|path| real(path)).any(|path| {
            path != root && self.plan.child.as_ref().is_none_or(|inner| path != inner.path) && path.extension().is_some_and(|ext| ext == "tex")
        });
        Some((edit, page, from, changed_edit))
    }

    #[allow(clippy::too_many_arguments)]
    fn run_cold(
        &self,
        now_root: &Lines,
        given: &[(PathBuf, &str)],
        edit: &Edit,
        page: Option<u32>,
        from: Spot,
        layout: &Layout<'_>,
        root: &Path,
        begun: Instant,
        cancel: &Cancel,
    ) -> Option<Glimpse> {
        #[cfg(test)]
        COLD.with(|cold| cold.set(true));
        let plan = Plan { point: 0, ..plan_for(&self.setup, now_root.clone(), Some(edit), given)? };
        let Ok(extras) = extras_for(&self.setup, &plan, &plan.root, given)? else { return None };
        let now = Now { root: plan.root.clone(), child: plan.child.as_ref().map(|inner| inner.lines.clone()) };
        let from = match (&plan.child, edit) {
            (Some(_), edit) => Spot::Child(edit.line),
            (None, edit) if real(&edit.file) == real(&self.setup.root) => Spot::Root(edit.line),
            _ => from,
        };
        let mut seeds = Vec::new();
        let mut running = launch(&self.setup, &plan, &mut seeds, false)?;
        let fed = take(&mut running, cancel, begun + self.setup.patience)?;
        let cut = cut_after(&plan, &now, from, layout, page, root);
        let job = Run { setup: &self.setup, plan: &plan, now: &now, extras: &extras, cut, least: page, begun };
        finish(job, &mut running, fed.pipes, cancel)
    }

    fn glimpse_from(mut self, saved: &[PathBuf], given: &[(PathBuf, &str)], cancel: &Cancel) -> Option<Glimpse> {
        let begun = Instant::now();
        if self.running.process.ended() {
            return None;
        }
        let now = self.read_now(given)?;
        let root = real(&self.setup.root);
        let fed = |path: &PathBuf| *path == root || self.plan.child.as_ref().is_some_and(|inner| *path == inner.path);
        if saved.iter().map(|path| real(path)).any(|path| !fed(&path) && !self.setup.reads.contains(&path)) {
            return None;
        }
        let begin = body(&now.root)?;
        let (extras, earlier) = match extras_for(&self.setup, &self.plan, &now.root, given)? {
            Ok(extras) => (extras, None),
            Err(path) => (Vec::new(), Some(path)),
        };
        let (first, point, order) = self.first_spot(&now);
        let pre_other = self.other_file(saved, earlier.as_ref(), &extras);
        let kept_files = Kept::of(&self.setup.synctex);
        let at = self.plan.child.as_ref().map(|inner| inner.at);
        let pre_warm = earlier.is_none()
            && first.is_none_or(|first| match (first, at) {
                (Spot::Root(line), Some(at)) => line > at,
                (spot, _) => order(spot) >= order(point),
            });
        if !pre_warm {
            if first.is_some_and(|first| matches!(first, Spot::Root(line) if line < begin)) {
                return None;
            }
            if let Some((pre_edit, pre_changed)) = self.edit_target(given, kept_files.as_ref(), first, earlier.as_ref(), pre_other) {
                record_edit_target(&self.setup, &self.plan, &now, begin, &pre_edit, pre_changed);
            }
            if cancel.cancelled() {
                return None;
            }
            self.running.stop.store(true, Ordering::Relaxed);
            self.running.feed.take();
            self.running.process.finish();
            let pages = pages_of_cached(&self.setup.synctex);
            let mut layout = Layout { pages: &pages, kept: kept_files, folder: &self.setup.folder, shifts: HashMap::new() };
            layout.shift(&root, &now.root);
            if let (Some(inner), Some(lines)) = (&self.plan.child, &now.child) {
                layout.shift(&inner.path, lines);
            }
            let (edit, page, from, changed_edit) = self.resolve_edit(saved, given, &now, begin, first, earlier.as_ref(), &extras, point, &order, &mut layout)?;
            record_edit_target(&self.setup, &self.plan, &now, begin, &edit, changed_edit);
            let kept = |glimpse| {
                if changed_edit && real(&edit.file) != root {
                    write_edit(&self.setup.fast, &edit);
                }
                glimpse
            };
            return self.run_cold(&now.root, given, &edit, page, from, &layout, &root, begun, cancel).map(kept);
        }
        if let Some((pre_edit, pre_changed)) = self.edit_target(given, kept_files.as_ref(), first, earlier.as_ref(), pre_other) {
            record_edit_target(&self.setup, &self.plan, &now, begin, &pre_edit, pre_changed);
        }
        let Fed { pipes, pages } = take(&mut self.running, cancel, begun + self.setup.patience)?;
        let changed = self.others_changed(saved);
        let body_child = |path: &PathBuf| input_of(&now.root, &self.setup.folder, path, begin);
        if !changed.iter().all(|path| body_child(path).is_some()) {
            return None;
        }
        let forced = changed.iter().chain(earlier.iter()).min_by_key(|path| body_child(path)).cloned();
        let mut layout = Layout { pages: &pages, kept: kept_files, folder: &self.setup.folder, shifts: HashMap::new() };
        layout.shift(&root, &now.root);
        if let (Some(inner), Some(lines)) = (&self.plan.child, &now.child) {
            layout.shift(&inner.path, lines);
        }
        let (edit, page, from, changed_edit) = self.resolve_edit(saved, given, &now, begin, first, forced.as_ref(), &extras, point, &order, &mut layout)?;
        record_edit_target(&self.setup, &self.plan, &now, begin, &edit, changed_edit);
        let kept = |glimpse| {
            if changed_edit && real(&edit.file) != root {
                write_edit(&self.setup.fast, &edit);
            }
            glimpse
        };
        if forced.is_none() {
            let cut = cut_after(&self.plan, &now, from, &layout, page, &root);
            let job = Run { setup: &self.setup, plan: &self.plan, now: &now, extras: &extras, cut, least: page, begun };
            return finish(job, &mut self.running, pipes, cancel).map(kept);
        }
        drop(pipes);
        self.running.stop.store(true, Ordering::Relaxed);
        self.running.process.finish();
        self.run_cold(&now.root, given, &edit, page, from, &layout, &root, begun, cancel).map(kept)
    }

    pub fn stale(&self) -> bool {
        if self.running.process.ended() {
            return true;
        }
        let Some(current) = current_seed(&self.setup.seed_root).and_then(|dir| read_manifest(&dir)) else {
            return true;
        };
        current != self.seeds
    }

    fn others_changed(&self, saved: &[PathBuf]) -> Vec<PathBuf> {
        let fls = read(&self.running.folder.join(format!("{}.fls", self.setup.stem))).unwrap_or_default();
        let mut read_paths = reads_of(&fls, &self.setup.folder);
        read_paths.sort();
        read_paths.dedup();
        let fifos: Vec<PathBuf> = self.running.fifos.iter().map(|(fifo, _)| clean(fifo)).collect();
        let fast = clean(&self.running.folder);
        let ours = |path: &PathBuf| fifos.contains(path) || path.starts_with(&fast) || path.to_string_lossy().contains("/texmf");
        let mut reads: Vec<PathBuf> = read_paths.into_iter().filter(|path| !ours(path)).map(|path| real(&path)).collect();
        reads.sort();
        reads.dedup();
        let changed = |path: &PathBuf| {
            std::fs::metadata(path).and_then(|data| data.modified()).map_or(true, |time| time > self.begun)
        };
        let root = real(&self.setup.root);
        let child = self.plan.child.as_ref().map(|inner| inner.path.clone());
        let fed = |path: &PathBuf| *path == root || Some(path) == child.as_ref();
        let saved: Vec<PathBuf> = saved.iter().map(|path| real(path)).collect();
        reads.into_iter().filter(|path| !fed(path) && (changed(path) || saved.contains(path))).collect()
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
    pub(super) fn patience(&self) -> Duration {
        self.setup.patience
    }

    #[cfg(test)]
    pub(super) fn child(&self) -> bool {
        self.plan.child.is_some()
    }

    #[cfg(test)]
    pub(super) fn ready(&mut self) -> f32 {
        let begun = Instant::now();
        while !self.is_ready() && !self.running.process.ended() && begun.elapsed() < LIMIT {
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

fn cut_after(plan: &Plan, now: &Now, from: Spot, layout: &Layout, page: Option<u32>, root: &Path) -> Option<Spot> {
    let page = page?;
    cut(plan, now, from, layout, page + 1, root)
}

fn take(running: &mut Running, cancel: &Cancel, until: Instant) -> Option<Fed> {
    running.feed.take();
    let feeder = running.feeder.take()?;
    while !feeder.is_finished() {
        if cancel.cancelled() || running.process.ended() || Instant::now() >= until {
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
    if HALTED.load(Ordering::SeqCst) {
        return None;
    }
    let setup = setup(target, options)?;
    let given: Vec<(PathBuf, &str)> = texts.iter().map(|(path, text)| (real(path), text.as_str())).collect();
    let root = read_lines(&real(&setup.root), &given)?;
    if included(&root) {
        return None;
    }
    let begin = body(&root)?;
    let edit: Option<Edit> = std::fs::read(setup.fast.join("edit.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let mut plan = plan_for(&setup, root, edit.as_ref(), &given)?;
    let whole = Plan { root: plan.root.clone(), root_depths: plan.root_depths.clone(), child: None, point: begin };
    let first = match extras_for(&setup, &whole, &plan.root, &given)? {
        Ok(extras) => extras.iter().map(|extra| extra.at).filter(|at| plan.child.as_ref().is_none_or(|inner| *at != inner.at)).min(),
        Err(_) => return None,
    };
    if plan.child.as_ref().is_some_and(|inner| unsaved(&given, &real(&setup.root)).any(|(path, _)| *path == inner.path) && sites(&plan.root, &setup.folder, &inner.path) != [inner.at]) {
        return None;
    }
    if let Some(at) = first {
        let point = paragraph(&plan.root, &plan.root_depths, at, begin);
        plan = match &plan.child {
            Some(inner) if inner.at < at => plan,
            Some(_) => Plan { child: None, point, ..plan },
            None => Plan { point: plan.point.min(point), ..plan },
        };
    }
    let begun = SystemTime::now();
    let mut seeds = Vec::new();
    let running = launch(&setup, &plan, &mut seeds, true)?;
    Some(Standby { setup, plan, running, seeds, begun })
}
