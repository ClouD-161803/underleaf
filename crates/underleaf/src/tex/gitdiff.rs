use std::collections::{BTreeSet, HashSet};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::fix::{FixResult, fix_lines};
use super::lexer::split_lines_with_endings;

const INHERITED: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_NAMESPACE",
];

const UNFINISHED: [&str; 7] = [
    "MERGE_HEAD",
    "MERGE_MSG",
    "SQUASH_MSG",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge",
    "rebase-apply",
];

const LIMIT: Duration = Duration::from_secs(2);

fn ended(child: &mut Child, until: Instant) -> Option<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait().ok()? {
            return Some(status);
        }
        if Instant::now() >= until {
            return None;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn read(child: &mut Child) -> Option<(bool, Vec<u8>)> {
    let until = Instant::now() + LIMIT;
    let mut pipe = child.stdout.take()?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = sender.send(pipe.read_to_end(&mut bytes).ok().map(|_| bytes));
    });
    let bytes = receiver.recv_timeout(LIMIT).ok()??;
    Some((ended(child, until)?.success(), bytes))
}

fn git(folder: &Path, args: &[&str]) -> Option<(bool, String)> {
    let mut command = Command::new("git");
    for name in INHERITED {
        command.env_remove(name);
    }
    let mut child = command
        .args(["--literal-pathspecs", "-c", "core.fsmonitor=false", "-C"])
        .arg(folder)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "none")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let Some((done, bytes)) = read(&mut child) else {
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
        ended(&mut child, Instant::now() + LIMIT);
        return None;
    };
    let text = String::from_utf8(bytes).ok()?;
    (!text.contains('\0')).then_some((done, text))
}

fn answer(folder: &Path, args: &[&str]) -> Option<String> {
    git(folder, args).filter(|(done, _)| *done).map(|(_, text)| text)
}

fn bare(line: &str) -> &str {
    line.trim_start_matches('\u{feff}').trim_end_matches([' ', '\t'])
}

fn changed(file: &Path, buffer: &str) -> Option<BTreeSet<usize>> {
    let file = file.canonicalize().ok()?;
    let folder = file.parent()?;
    let name = file.file_name()?.to_str()?;
    let entry = answer(folder, &["ls-files", "--stage", "--", name])?;
    if entry.lines().count() != 1 || !entry.contains(" 0\t") {
        return None;
    }
    let state = answer(folder, &["rev-parse", "--absolute-git-dir"])?;
    let state = Path::new(state.trim_end_matches('\n'));
    if UNFINISHED.iter().any(|name| state.join(name).exists()) {
        return None;
    }
    let blob = |commit: &str| git(folder, &["cat-file", "blob", &format!("{commit}:./{name}")]);
    let mut texts = Vec::new();
    for (commit, needed) in [("HEAD", true), ("ORIG_HEAD", false), ("@{upstream}", false)] {
        match blob(commit)? {
            (true, text) => texts.push(text),
            (false, _) if needed => return None,
            _ => {}
        }
    }
    let known: HashSet<&str> = texts.iter().flat_map(|text| text.split(['\n', '\r'])).map(bare).collect();
    let lines = split_lines_with_endings(buffer);
    let new = lines.iter().map(|(line, _)| line.split('\r').all(|part| !known.contains(bare(part))));
    Some(new.enumerate().filter(|(_, new)| *new).map(|(index, _)| index + 1).collect())
}

pub fn changed_lines_since_head(file: &Path, buffer: &str) -> BTreeSet<usize> {
    changed(file, buffer).unwrap_or_default()
}

pub fn fix_buffer_for_file(file: &Path, buffer: &str) -> FixResult {
    let tex = file.extension().is_some_and(|end| end.eq_ignore_ascii_case("tex") || end.eq_ignore_ascii_case("ltx"));
    fix_lines(buffer, &if tex { changed_lines_since_head(file, buffer) } else { BTreeSet::new() })
}
