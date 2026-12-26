use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::process::Command;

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

fn git(folder: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    INHERITED.iter().for_each(|name| {
        command.env_remove(name);
    });
    let output = command
        .args(["--literal-pathspecs", "-c", "core.fsmonitor=false", "-C"])
        .arg(folder)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "none")
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    (output.status.success() && !text.contains('\0')).then_some(text)
}

fn changed(file: &Path, buffer: &str) -> Option<BTreeSet<usize>> {
    let file = file.canonicalize().ok()?;
    let folder = file.parent()?;
    let name = file.file_name()?.to_str()?;
    let entry = git(folder, &["ls-files", "--stage", "--", name])?;
    if entry.lines().count() != 1 || !entry.contains(" 0\t") {
        return None;
    }
    let state = git(folder, &["rev-parse", "--absolute-git-dir"])?;
    let state = Path::new(state.trim_end_matches('\n'));
    if UNFINISHED.iter().any(|name| state.join(name).exists()) {
        return None;
    }
    let read = |commit: &str| git(folder, &["cat-file", "blob", &format!("{commit}:./{name}")]);
    let mut texts = vec![read("HEAD")?];
    texts.extend(["ORIG_HEAD", "@{upstream}"].into_iter().filter_map(read));
    let bare = |line| str::trim_start_matches(line, '\u{feff}');
    let known: HashSet<&str> = texts.iter().flat_map(|text| text.split(['\n', '\r'])).map(bare).collect();
    let lines = split_lines_with_endings(buffer);
    let new = lines.iter().map(|(line, _)| line.split('\r').all(|part| !known.contains(bare(part))));
    Some(new.enumerate().filter(|(_, new)| *new).map(|(index, _)| index + 1).collect())
}

pub fn changed_lines_since_head(file: &Path, buffer: &str) -> BTreeSet<usize> {
    changed(file, buffer).unwrap_or_default()
}

pub fn fix_buffer_for_file(file: &Path, buffer: &str) -> FixResult {
    fix_lines(buffer, &changed_lines_since_head(file, buffer))
}
