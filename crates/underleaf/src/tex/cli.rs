use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::gitdiff::fix_buffer_for_file;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastFix {
    pub count: usize,
    pub unix_ms: u64,
}

fn cache_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("UNDERLEAF_CACHE") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Caches/underleaf"))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn normalized_key_path(file: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(file) {
        return canon;
    }
    if let (Some(parent), Some(name)) = (file.parent(), file.file_name()) {
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            return canon_parent.join(name);
        }
    }
    file.to_path_buf()
}

pub fn fix_state_path(file: &Path) -> Option<PathBuf> {
    let root = cache_root()?;
    let key_path = normalized_key_path(file);
    let key_str = key_path.to_string_lossy();
    let hash = fnv1a_64(key_str.as_bytes());
    Some(root.join("fixes").join(format!("{hash:016x}.txt")))
}

fn write_last_fix(file: &Path, count: usize) {
    let Some(path) = fix_state_path(file) else {
        return;
    };
    let Some(dir) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let payload = format!("{count} {unix_ms}\n");
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("fix"),
        std::process::id()
    ));
    if std::fs::write(&tmp, payload.as_bytes()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn read_last_fix(file: &Path) -> Option<LastFix> {
    let path = fix_state_path(file)?;
    let content = std::fs::read_to_string(path).ok()?;
    let mut parts = content.split_whitespace();
    let count = parts.next()?.parse().ok()?;
    let unix_ms = parts.next()?.parse().ok()?;
    Some(LastFix { count, unix_ms })
}

pub fn run_fix_io<R: Read, W: Write>(
    file: &Path,
    mut input: R,
    mut output: W,
) -> std::io::Result<usize> {
    let mut raw = Vec::new();
    input.read_to_end(&mut raw)?;

    match std::str::from_utf8(&raw) {
        Ok(text) => {
            let result = fix_buffer_for_file(file, text);
            output.write_all(result.text.as_bytes())?;
            output.flush()?;
            write_last_fix(file, result.fixes);
            Ok(result.fixes)
        }
        Err(_) => {
            output.write_all(&raw)?;
            output.flush()?;
            write_last_fix(file, 0);
            Ok(0)
        }
    }
}

pub fn run_fix_cli(file: &Path) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let _ = run_fix_io(file, stdin.lock(), stdout.lock())?;
    Ok(())
}
