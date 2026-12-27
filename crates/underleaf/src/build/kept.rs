use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const FILE: u64 = 16 << 20;
const TOTAL: u64 = 64 << 20;

pub struct Kept(PathBuf);

impl Kept {
    pub fn of(synctex: &Path) -> Option<Kept> {
        let folder = folder(synctex)?.join(stamp(synctex)?);
        folder.is_dir().then_some(Kept(folder))
    }

    pub fn read(&self, path: &Path) -> Option<Vec<u8>> {
        std::fs::read(self.0.join(path.strip_prefix("/").ok()?)).ok()
    }
}

pub fn keep(synctex: &Path, sources: &[PathBuf], fls: &Path) {
    let _ = write(synctex, sources, fls);
}

pub fn keep_texts(synctex: &Path, texts: &[(PathBuf, Vec<u8>)]) {
    let _ = write_texts(synctex, texts);
}

fn write_texts(synctex: &Path, texts: &[(PathBuf, Vec<u8>)]) -> Option<()> {
    let folder = folder(synctex)?.join(stamp(synctex)?);
    for (path, text) in texts {
        let to = folder.join(std::fs::canonicalize(path).ok()?.strip_prefix("/").ok()?);
        std::fs::create_dir_all(to.parent()?).ok()?;
        std::fs::write(to, text).ok()?;
    }
    Some(())
}

fn folder(synctex: &Path) -> Option<PathBuf> {
    let name = synctex.file_name()?.to_str()?;
    let stem = name.strip_suffix(".synctex.gz").or_else(|| name.strip_suffix(".synctex"))?;
    Some(synctex.with_file_name(format!("{stem}.sources")))
}

fn stamp(path: &Path) -> Option<String> {
    let data = std::fs::metadata(path).ok()?;
    let time = data.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{}-{}", time.as_nanos(), data.len()))
}

fn inputs(fls: &Path) -> (Option<PathBuf>, Vec<PathBuf>) {
    let text = std::fs::read_to_string(fls).unwrap_or_default();
    let mut pwd = None;
    let mut paths = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("PWD ") {
            pwd = Some(PathBuf::from(rest));
        } else if let Some(rest) = line.strip_prefix("INPUT ") {
            paths.push(pwd.as_deref().unwrap_or(Path::new("/")).join(rest));
        }
    }
    (pwd, paths)
}

fn write(synctex: &Path, sources: &[PathBuf], fls: &Path) -> Option<()> {
    let folder = folder(synctex)?;
    let stamp = stamp(synctex)?;
    let (pwd, read) = inputs(fls);
    let roots: Vec<PathBuf> = pwd.iter().map(PathBuf::as_path).chain(fls.parent()).filter_map(|root| std::fs::canonicalize(root).ok()).collect();
    let mut files: Vec<(u64, PathBuf)> = Vec::new();
    for path in sources.iter().chain(&read) {
        let Ok(path) = std::fs::canonicalize(path) else { continue };
        let Ok(data) = std::fs::metadata(&path) else { continue };
        let inside = roots.iter().any(|root| path.starts_with(root));
        if data.is_file() && data.len() < FILE && inside && files.iter().all(|(_, other)| *other != path) {
            files.push((data.len(), path));
        }
    }
    files.sort();
    let part = folder.join(format!("{stamp}.part"));
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part).ok()?;
    let mut total = 0;
    for (size, path) in files {
        total += size;
        if total > TOTAL {
            break;
        }
        let Ok(rest) = path.strip_prefix("/") else { continue };
        let to = part.join(rest);
        if let Some(parent) = to.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::copy(&path, &to);
    }
    let done = folder.join(&stamp);
    let _ = std::fs::remove_dir_all(&done);
    std::fs::rename(&part, &done).ok()?;
    for entry in std::fs::read_dir(&folder).ok()?.flatten() {
        if entry.file_name() != stamp.as_str() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    Some(())
}
