use serde::{Deserialize, Serialize};
use underleaf::page::Rect;

const GAP: f32 = 12.0;
const MARGIN: f32 = 12.0;
const MIN_SCALE: f32 = 0.25;
const MAX_SCALE: f32 = 8.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    FitText,
    FitPage,
    Free,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub page: usize,
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub mode: Mode,
}

#[derive(Clone, Debug)]
pub struct Viewport {
    pages: Vec<(f32, f32)>,
    window: (f32, f32),
    text: Option<(f32, f32)>,
    mode: Mode,
    scale: f32,
    scroll: (f32, f32),
}

impl Viewport {
    pub fn new() -> Self {
        Self {
            pages: Vec::new(),
            window: (0.0, 0.0),
            text: None,
            mode: Mode::FitText,
            scale: 1.0,
            scroll: (0.0, 0.0),
        }
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn window(&self) -> (f32, f32) {
        self.window
    }

    pub fn set_window(&mut self, width: f32, height: f32) {
        if self.window == (width, height) {
            return;
        }
        let place = self.place();
        self.window = (width, height);
        self.restore(place);
    }

    pub fn set_pages(&mut self, pages: Vec<(f32, f32)>) {
        let place = self.place();
        self.pages = pages;
        self.restore(place);
    }

    pub fn set_text_box(&mut self, text: Option<(f32, f32)>) {
        if self.text == text {
            return;
        }
        let place = self.place();
        self.text = text;
        self.restore(place);
    }

    pub fn set_mode(&mut self, mode: Mode) {
        let place = self.place();
        self.restore(Place { mode, ..place });
    }

    pub fn place(&self) -> Place {
        let (page, x, y) = self.hit_unclamped(0.0, 0.0).unwrap_or_default();
        let (width, height) = self.pages.get(page).copied().unwrap_or((1.0, 1.0));
        Place {
            page,
            x: x / width,
            y: y / height,
            scale: self.scale,
            mode: self.mode,
        }
    }

    pub fn restore(&mut self, place: Place) {
        self.mode = place.mode;
        if place.scale > 0.0 {
            self.scale = place.scale.clamp(MIN_SCALE, MAX_SCALE);
        }
        self.fit();
        if let Some(&(width, height)) = self.pages.get(place.page) {
            let origin = self.page_origin(place.page);
            self.scroll.0 = origin.0 + place.x * width * self.scale;
            self.scroll.1 = origin.1 + place.y * height * self.scale;
        }
        self.fit_left();
        self.clamp();
    }

    pub fn zoom_at(&mut self, factor: f32, x: f32, y: f32) {
        let Some((page, page_x, page_y)) = self.hit_unclamped(x, y) else {
            return;
        };
        self.mode = Mode::Free;
        self.scale = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        let origin = self.page_origin(page);
        self.scroll = (
            origin.0 + page_x * self.scale - x,
            origin.1 + page_y * self.scale - y,
        );
        self.clamp();
    }

    pub fn scroll_by(&mut self, x: f32, y: f32) {
        self.scroll.0 += x;
        self.scroll.1 += y;
        self.clamp();
    }

    pub fn page_rect(&self, page: usize) -> Rect {
        let origin = self.page_origin(page);
        let (width, height) = self.pages.get(page).copied().unwrap_or_default();
        let x0 = origin.0 - self.scroll.0;
        let y0 = origin.1 - self.scroll.1;
        Rect {
            x0,
            y0,
            x1: x0 + width * self.scale,
            y1: y0 + height * self.scale,
        }
    }

    pub fn visible(&self) -> Vec<(usize, Rect)> {
        (0..self.pages.len())
            .map(|page| (page, self.page_rect(page)))
            .filter(|(_, rect)| rect.y1 > 0.0 && rect.y0 < self.window.1)
            .collect()
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<(usize, f32, f32)> {
        let (page, page_x, page_y) = self.hit_unclamped(x, y)?;
        let (width, height) = self.pages[page];
        Some((page, page_x.clamp(0.0, width), page_y.clamp(0.0, height)))
    }

    pub fn to_window(&self, page: usize, x: f32, y: f32) -> (f32, f32) {
        let rect = self.page_rect(page);
        (rect.x0 + x * self.scale, rect.y0 + y * self.scale)
    }

    pub fn reveal(&mut self, page: usize, rect: Rect) {
        if page >= self.pages.len() {
            return;
        }
        let (x0, y0) = self.to_window(page, rect.x0, rect.y0);
        let (x1, y1) = self.to_window(page, rect.x1, rect.y1);
        let margin = (self.window.1 * 0.08).min(48.0);
        if y1 < 0.0 || y0 > self.window.1 {
            self.scroll.1 += y0 - self.window.1 / 3.0;
        } else if y0 < margin {
            self.scroll.1 += y0 - margin;
        } else if y1 > self.window.1 - margin {
            self.scroll.1 += y1 - self.window.1 + margin;
        }
        if x0 < MARGIN {
            self.scroll.0 += x0 - MARGIN;
        } else if x1 > self.window.0 - MARGIN {
            self.scroll.0 += x1 - self.window.0 + MARGIN;
        }
        self.clamp();
    }

    fn hit_unclamped(&self, x: f32, y: f32) -> Option<(usize, f32, f32)> {
        let distance = |rect: &Rect| (rect.y0 - y).max(y - rect.y1).max(0.0);
        let (page, rect) = (0..self.pages.len())
            .map(|page| (page, self.page_rect(page)))
            .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))?;
        Some((page, (x - rect.x0) / self.scale, (y - rect.y0) / self.scale))
    }

    fn page_origin(&self, page: usize) -> (f32, f32) {
        let above: f32 = self.pages.iter().take(page).map(|size| size.1).sum();
        let width = self.pages.get(page).map_or(0.0, |size| size.0);
        (
            (self.content_width() - width * self.scale) / 2.0,
            GAP * (page as f32 + 1.0) + above * self.scale,
        )
    }

    fn content_width(&self) -> f32 {
        (self.widest() * self.scale).max(self.window.0)
    }

    fn content_height(&self) -> f32 {
        self.pages.iter().map(|size| size.1).sum::<f32>() * self.scale
            + GAP * (self.pages.len() as f32 + 1.0)
    }

    fn widest(&self) -> f32 {
        self.pages.iter().map(|size| size.0).fold(0.0, f32::max)
    }

    fn fit(&mut self) {
        let Some(&(width, height)) = self.pages.first() else {
            return;
        };
        if self.window.0 <= 0.0 || self.window.1 <= 0.0 {
            return;
        }
        let scale = match self.mode {
            Mode::Free => return,
            Mode::FitText => {
                let (x0, x1) = self.text.unwrap_or((0.0, width));
                (self.window.0 - 2.0 * MARGIN) / (x1 - x0).max(1.0)
            }
            Mode::FitPage => {
                ((self.window.0 - 2.0 * GAP) / width).min((self.window.1 - 2.0 * GAP) / height)
            }
        };
        self.scale = scale.clamp(MIN_SCALE, MAX_SCALE);
    }

    fn fit_left(&mut self) {
        if self.mode == Mode::FitText
            && let Some((x0, _)) = self.text
        {
            self.scroll.0 = self.page_origin(0).0 + x0 * self.scale - MARGIN;
        }
    }

    fn clamp(&mut self) {
        let right = (self.content_width() - self.window.0).max(0.0);
        let bottom = (self.content_height() - self.window.1).max(0.0);
        self.scroll.0 = self.scroll.0.clamp(0.0, right);
        self.scroll.1 = self.scroll.1.clamp(0.0, bottom);
    }
}
