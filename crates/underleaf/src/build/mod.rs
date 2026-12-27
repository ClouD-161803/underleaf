mod fast;
mod kept;
mod log;
mod root;
mod run;
mod source;

pub use fast::{Glimpse, Standby, halt, resume};
pub(crate) use kept::Kept;
pub use root::{figure, find_root};
pub(crate) use source::{end_of_false, end_of_line, utf16};

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Options {
    pub draft: bool,
    pub stop_at_first_error: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug)]
pub enum Error {
    Cancelled,
    NoLatexmk,
    Io(std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Cancelled => write!(f, "The build was canceled."),
            Error::NoLatexmk => write!(f, "latexmk was not found. Install a TeX distribution (such as MacTeX or TinyTeX) and try again."),
            Error::Io(error) => write!(f, "The build could not run: {error}."),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Error::Io(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Error,
    Unbalanced,
    Reference,
    Citation,
    Label,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub file: PathBuf,
    pub line: u32,
    pub start: u32,
    pub end: u32,
    pub kind: Kind,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub ok: bool,
    pub root: PathBuf,
    pub pdf: Option<PathBuf>,
    pub synctex: Option<PathBuf>,
    pub log: PathBuf,
    pub findings: Vec<Finding>,
    pub in_place: bool,
    pub seconds: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub root: PathBuf,
    pub figure: Option<PathBuf>,
    cache: PathBuf,
}

pub fn cache() -> PathBuf {
    let given = std::env::var_os("UNDERLEAF_CACHE").map(PathBuf::from).filter(|cache| cache.is_absolute());
    given
        .or_else(|| source::home().map(|home| home.join("Library/Caches/underleaf")))
        .unwrap_or_else(|| std::env::temp_dir().join("underleaf"))
}

pub fn paper(root: &Path) -> Target {
    Target { root: source::clean(root), figure: None, cache: cache() }
}

impl Target {
    pub fn within(self, cache: &Path) -> Target {
        Target { cache: cache.to_path_buf(), ..self }
    }

    pub fn folder(&self) -> PathBuf {
        let folder = self.cache.join(root::name(&self.root));
        let Some(figure) = &self.figure else { return folder };
        let base = self.root.parent().unwrap_or(Path::new("/"));
        let path = figure.strip_prefix(base).unwrap_or(figure).with_extension("");
        folder.join("figures").join(root::plain(&path.to_string_lossy()))
    }

    pub fn last(&self) -> Option<Outcome> {
        run::load(self).map(|state| state.outcome)
    }

    pub fn stale(&self) -> bool {
        run::stale(self)
    }

    pub fn building(&self) -> bool {
        run::building(self)
    }

    pub fn build(&self, options: &Options, cancel: &Cancel) -> Result<Outcome, Error> {
        run::build(self, options, cancel)
    }

    pub fn standby(&self, options: &Options) -> Option<Standby> {
        fast::standby(self, options, &[])
    }

    pub fn standby_of(&self, options: &Options, texts: &[(PathBuf, String)]) -> Option<Standby> {
        fast::standby(self, options, texts)
    }
}

pub fn save_copy(pdf: &Path, root: &Path) -> std::io::Result<PathBuf> {
    let home = source::home().ok_or(std::io::ErrorKind::NotFound)?;
    save_copy_to(pdf, root, &home.join("Downloads"))
}

fn save_copy_to(pdf: &Path, root: &Path, folder: &Path) -> std::io::Result<PathBuf> {
    let root = source::clean(root);
    let paper = root.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
    let stem = pdf.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let content = std::fs::read(pdf)?;
    std::fs::create_dir_all(folder)?;
    for count in 1.. {
        let suffix = if count == 1 { String::new() } else { format!(" {count}") };
        let path = folder.join(format!("{paper}-{stem}{suffix}.pdf"));
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                std::io::Write::write_all(&mut file, &content)?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if std::fs::read(&path).is_ok_and(|old| old == content) {
                    return Ok(path);
                }
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests;
