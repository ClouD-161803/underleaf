use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::fix::FixResult;
use super::gitdiff::fix_buffer_for_file;
use crate::{build, shield};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastFix {
    pub count: usize,
    pub unix_ms: u64,
}

fn record(cache: &Path, file: &Path) -> PathBuf {
    let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let mut hash = 0xcbf29ce484222325u64;
    for byte in file.as_os_str().as_encoded_bytes() {
        hash = (hash ^ *byte as u64).wrapping_mul(0x100000001b3);
    }
    cache.join("fixes").join(format!("{hash:016x}.txt"))
}

pub(super) fn write_last_fix(cache: &Path, file: &Path, count: usize) -> std::io::Result<()> {
    let path = record(cache, file);
    std::fs::create_dir_all(cache.join("fixes"))?;
    let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let new = path.with_extension(std::process::id().to_string());
    std::fs::write(&new, format!("{count} {time}\n"))?;
    std::fs::rename(&new, &path)
}

pub(super) fn read_last_fix_in(cache: &Path, file: &Path) -> Option<LastFix> {
    let text = std::fs::read_to_string(record(cache, file)).ok()?;
    let (count, time) = text.trim_end().split_once(' ')?;
    Some(LastFix { count: count.parse().ok()?, unix_ms: time.parse().ok()? })
}

pub fn read_last_fix(file: &Path) -> Option<LastFix> {
    read_last_fix_in(&build::cache(), file)
}

pub(super) fn pass(
    mut input: impl Read,
    mut output: impl Write,
    fix: impl FnOnce(&str) -> FixResult,
) -> std::io::Result<usize> {
    let mut raw = Vec::new();
    input.read_to_end(&mut raw)?;
    let fixed = std::str::from_utf8(&raw).ok().and_then(|text| shield::run(|| fix(text)));
    output.write_all(fixed.as_ref().map_or(&raw[..], |fixed| fixed.text.as_bytes()))?;
    output.flush()?;
    Ok(fixed.map_or(0, |fixed| fixed.fixes))
}

pub fn run_fix_cli(file: &Path) -> std::io::Result<()> {
    let count = pass(std::io::stdin().lock(), std::io::stdout().lock(), |text| fix_buffer_for_file(file, text))?;
    let _ = shield::run(|| write_last_fix(&build::cache(), file, count));
    Ok(())
}
