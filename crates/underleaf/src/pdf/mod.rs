mod engine;
mod figures;
mod layout;
mod links;
mod pending;
mod search;

use crate::page::{PageText, Rect};
use std::fmt;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

pub use pending::Pending;

pub const MAX_SIDE: u32 = 16384;
pub const MAX_PIXELS: u32 = 1 << 26;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Invalid,
    Encrypted,
    Page,
    Size,
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Invalid => f.write_str("The file is not a valid PDF."),
            Self::Encrypted => f.write_str("This PDF is encrypted and cannot be opened."),
            Self::Page => f.write_str("The requested page does not exist in this PDF."),
            Self::Size => f.write_str("The rendered page exceeds the maximum image size."),
            Self::Cancelled => f.write_str("The render was cancelled."),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Theme {
    #[default]
    Light,
    Dark(Palette),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Palette {
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub switched: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RenderRequest {
    pub page: usize,
    pub scale: f32,
    pub clip: Option<Rect>,
    pub theme: Theme,
}

impl Default for RenderRequest {
    fn default() -> Self {
        Self {
            page: 0,
            scale: 1.0,
            clip: None,
            theme: Theme::Light,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub rect: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub rect: Rect,
    pub target: Target,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Page {
        page: usize,
        x: Option<f32>,
        y: Option<f32>,
    },
    Uri(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub page: usize,
    pub glyphs: Range<usize>,
    pub rects: Vec<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Figure {
    pub rect: Rect,
    pub kind: FigureKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FigureKind {
    Vector,
    Raster,
}

#[derive(Clone)]
pub struct Document(Arc<engine::Handle>);

impl Document {
    #[cfg(test)]
    pub(crate) fn heavy(&self) -> usize {
        self.0.heavy()
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::from_bytes(std::fs::read(path)?)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, Error> {
        Ok(Self(Arc::new(engine::Handle::new(bytes)?)))
    }

    pub fn page_count(&self) -> usize {
        self.0.sizes().len()
    }

    pub fn page_size(&self, page: usize) -> Size {
        self.0.sizes().get(page).copied().unwrap_or_default()
    }

    pub fn render(&self, request: RenderRequest) -> Pending<Bitmap> {
        self.0.render(request)
    }

    pub fn text(&self, page: usize) -> Pending<Arc<PageText>> {
        self.0.text(page)
    }

    pub fn links(&self, page: usize) -> Pending<Arc<Vec<Link>>> {
        self.0.links(page)
    }

    pub fn figures(&self, page: usize) -> Pending<Arc<Vec<Figure>>> {
        self.0.figures(page)
    }

    pub fn search(&self, query: &str) -> Pending<Vec<Match>> {
        self.0.search(query)
    }
}

#[cfg(test)]
pub(crate) mod tests;
