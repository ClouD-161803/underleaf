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
use std::time::Duration;

const TICK: Duration = Duration::from_millis(20);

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
            Self::Cancelled => f.write_str("The render was canceled."),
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
pub struct Document(Arc<engine::Handle>, Option<(usize, Arc<Document>)>);

impl Document {
    #[cfg(test)]
    pub(crate) fn heavy(&self) -> usize {
        self.0.heavy()
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::from_bytes(std::fs::read(path)?)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, Error> {
        Ok(Self(Arc::new(engine::Handle::new(bytes)?), None))
    }

    pub fn join(&self, after: &Document, pages: usize) -> Document {
        let pages = pages.min(self.0.sizes().len());
        Self(self.0.clone(), Some((pages, Arc::new(after.clone()))))
    }

    fn part(&self, page: usize) -> &engine::Handle {
        match &self.1 {
            Some((pages, after)) if page >= *pages => after.part(page),
            _ => &self.0,
        }
    }

    pub fn page_count(&self) -> usize {
        match &self.1 {
            Some((pages, after)) => after.page_count().max(*pages),
            None => self.0.sizes().len(),
        }
    }

    pub fn page_size(&self, page: usize) -> Size {
        let sizes = self.part(page).sizes();
        sizes.get(page).copied().unwrap_or_default()
    }

    pub fn render(&self, request: RenderRequest) -> Pending<Bitmap> {
        self.part(request.page).render(request)
    }

    pub fn text(&self, page: usize) -> Pending<Arc<PageText>> {
        self.part(page).text(page)
    }

    pub fn links(&self, page: usize) -> Pending<Arc<Vec<Link>>> {
        self.part(page).links(page)
    }

    pub fn figures(&self, page: usize) -> Pending<Arc<Vec<Figure>>> {
        self.part(page).figures(page)
    }

    pub fn search(&self, query: &str) -> Pending<Vec<Match>> {
        let Some((pages, after)) = &self.1 else {
            return self.0.search(query);
        };
        let (first, rest, pages) = (self.0.search(query), after.search(query), *pages);
        let (reply, found) = pending::pending();
        std::thread::spawn(move || {
            while !(first.ready(TICK) && rest.ready(TICK)) {
                if reply.cancelled() {
                    return;
                }
            }
            let joined = || -> Result<Vec<Match>, Error> {
                let first = first.wait()?.into_iter().filter(|found| found.page < pages);
                let rest = rest.wait()?.into_iter().filter(|found| found.page >= pages);
                Ok(first.chain(rest).collect())
            };
            reply.send(joined())
        });
        found
    }
}

#[cfg(test)]
pub(crate) mod tests;
