use super::{Cancel, Options, Target};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Glimpse {
    pub pdf: PathBuf,
    pub synctex: Option<PathBuf>,
    pub pages: usize,
    pub seconds: f32,
}

pub struct Standby {
    _engine: (),
}

impl Standby {
    pub fn glimpse(self, saved: &[PathBuf], cancel: &Cancel) -> Option<Glimpse> {
        let _ = (saved, cancel);
        None
    }

    pub fn stale(&self) -> bool {
        true
    }
}

pub fn standby(target: &Target, options: &Options) -> Option<Standby> {
    let _ = (target, options);
    None
}
