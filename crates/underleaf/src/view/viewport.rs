use crate::page::{PageText, Rect};

const PAGE_GAP: f32 = 12.0;
const PAGE_PADDING: f32 = 12.0;
const TEXT_MARGIN: f32 = 12.0;
const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 8.0;
const REVEAL_MARGIN: f32 = 32.0;
const MAX_PAGE_SIDE: f32 = 1e6;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

impl Size {
    pub fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

impl From<(f32, f32)> for Size {
    fn from((width, height): (f32, f32)) -> Self {
        Self { width, height }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PagePoint {
    pub page: usize,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VisiblePage {
    pub page: usize,
    pub rect: Rect,
    pub visible: Rect,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    FitText,
    FitPage,
    Free,
}

impl Mode {
    pub fn to_u8(self) -> u8 {
        match self {
            Mode::FitText => 0,
            Mode::FitPage => 1,
            Mode::Free => 2,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Mode::FitPage,
            2 => Mode::Free,
            _ => Mode::FitText,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub page: usize,
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
    pub mode: Mode,
}

#[derive(Clone, Copy, Debug)]
struct VerticalAnchor {
    page: usize,
    frac_y: f32,
    at_top: bool,
}

#[derive(Clone, Debug)]
pub struct Viewport {
    page_sizes: Vec<Size>,
    page_tops: Vec<f32>,
    content_width: f32,
    content_height: f32,
    window: Size,
    mode: Mode,
    scale: f32,
    scroll_x: f32,
    scroll_y: f32,
    text_box: Option<(f32, f32)>,
    pending_restore: Option<Place>,
}

impl Viewport {
    pub fn new(page_sizes: Vec<Size>) -> Self {
        let mut vp = Self {
            page_sizes: finite_sizes(page_sizes),
            page_tops: Vec::new(),
            content_width: 0.0,
            content_height: 0.0,
            window: Size::default(),
            mode: Mode::FitText,
            scale: 1.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            text_box: None,
            pending_restore: None,
        };
        vp.rebuild_layout();
        vp
    }

    pub fn set_window(&mut self, width: f32, height: f32) {
        if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
            return;
        }
        if self.window.width == width && self.window.height == height {
            return;
        }
        let had_window = self.has_window();
        let anchor = if had_window {
            Some(self.vertical_anchor())
        } else {
            None
        };
        self.window = Size { width, height };
        if !self.page_sizes.is_empty()
            && let Some(place) = self.pending_restore.take()
        {
            self.apply_place(place);
            return;
        }
        match self.mode {
            Mode::FitText | Mode::FitPage => {
                let anchor = anchor.unwrap_or(VerticalAnchor {
                    page: 0,
                    frac_y: 0.0,
                    at_top: true,
                });
                self.refit_with_anchor(anchor);
            }
            Mode::Free => {
                self.rebuild_layout();
                self.clamp_scroll();
            }
        }
    }

    pub fn window_size(&self) -> Size {
        self.window
    }

    pub fn set_pages(&mut self, sizes: Vec<Size>) {
        let saved = self.pending_restore.unwrap_or_else(|| self.place());
        self.page_sizes = finite_sizes(sizes);
        if let Some((_, x1)) = self.text_box {
            let max_w = self
                .page_sizes
                .iter()
                .map(|s| s.width)
                .fold(0.0f32, f32::max);
            if max_w > 0.0 && x1 > max_w + 1.0 {
                self.text_box = None;
            }
        }
        if self.page_sizes.is_empty() {
            self.rebuild_layout();
            self.scroll_x = 0.0;
            self.scroll_y = 0.0;
            return;
        }
        if !self.has_window() {
            self.pending_restore = Some(saved);
            self.rebuild_layout();
            return;
        }
        let saved = self.pending_restore.take().unwrap_or(saved);
        self.apply_place(saved);
    }

    pub fn page_count(&self) -> usize {
        self.page_sizes.len()
    }

    pub fn page_size(&self, page: usize) -> Option<Size> {
        self.page_sizes.get(page).copied()
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        if !self.has_window() || self.page_sizes.is_empty() {
            return;
        }
        match mode {
            Mode::FitPage => {
                let mid_doc_y = self.scroll_y + self.window.height * 0.5;
                let page = self.nearest_page_at_doc_y(mid_doc_y);
                let anchor = VerticalAnchor {
                    page,
                    frac_y: 0.0,
                    at_top: page == 0,
                };
                self.refit_with_anchor(anchor);
                self.scroll_to_page(page);
            }
            Mode::FitText => {
                let anchor = self.vertical_anchor();
                self.refit_with_anchor(anchor);
            }
            Mode::Free => {
                self.rebuild_layout();
                self.clamp_scroll();
            }
        }
    }

    pub fn set_text_box(&mut self, x0: f32, x1: f32) {
        if !(x0.is_finite() && x1.is_finite() && x1 > x0 + 1.0) {
            return;
        }
        self.text_box = Some((x0, x1));
        if self.mode == Mode::FitText && self.has_window() && !self.page_sizes.is_empty() {
            let anchor = self.vertical_anchor();
            self.refit_with_anchor(anchor);
        }
    }

    pub fn text_box(&self) -> Option<(f32, f32)> {
        self.text_box
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn scroll(&self) -> (f32, f32) {
        (self.scroll_x, self.scroll_y)
    }

    pub fn max_scroll(&self) -> (f32, f32) {
        (
            (self.content_width - self.window.width).max(0.0),
            (self.content_height - self.window.height).max(0.0),
        )
    }

    pub fn content_size(&self) -> Size {
        Size {
            width: self.content_width,
            height: self.content_height,
        }
    }

    pub fn scroll_by(&mut self, dx: f32, dy: f32) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        self.scroll_x += dx;
        self.scroll_y += dy;
        self.clamp_scroll();
    }

    pub fn scroll_to(&mut self, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.scroll_x = x;
        self.scroll_y = y;
        self.clamp_scroll();
    }

    pub fn zoom_at(&mut self, factor: f32, x: f32, y: f32) {
        if !(factor.is_finite() && factor > 0.0 && x.is_finite() && y.is_finite()) {
            return;
        }
        self.mode = Mode::Free;
        self.pending_restore = None;
        let new_scale = (self.scale * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        if self.page_sizes.is_empty() {
            self.scale = new_scale;
            return;
        }
        let anchor = self.hit_unclamped(x, y);
        self.scale = new_scale;
        self.rebuild_layout();
        if let Some(pt) = anchor {
            let (doc_x, doc_y) = self.page_doc_origin(pt.page);
            self.scroll_x = doc_x + pt.x * self.scale - x;
            self.scroll_y = doc_y + pt.y * self.scale - y;
        }
        self.clamp_scroll();
    }

    pub fn visible(&self) -> Vec<VisiblePage> {
        if self.page_sizes.is_empty() || !self.has_window() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let top = self.scroll_y;
        let bottom = self.scroll_y + self.window.height;
        let start = self.first_visible_page(top);
        for page in start..self.page_sizes.len() {
            let y0_doc = self.page_tops[page];
            if y0_doc >= bottom {
                break;
            }
            let size = self.page_sizes[page];
            let rect = self.page_rect_unchecked(page);
            if rect.x1 <= 0.0 || rect.x0 >= self.window.width {
                continue;
            }
            let vis_x0 = rect.x0.max(0.0);
            let vis_y0 = rect.y0.max(0.0);
            let vis_x1 = rect.x1.min(self.window.width);
            let vis_y1 = rect.y1.min(self.window.height);
            if vis_x1 <= vis_x0 || vis_y1 <= vis_y0 {
                continue;
            }
            let visible = Rect {
                x0: ((vis_x0 - rect.x0) / self.scale).clamp(0.0, size.width.max(0.0)),
                y0: ((vis_y0 - rect.y0) / self.scale).clamp(0.0, size.height.max(0.0)),
                x1: ((vis_x1 - rect.x0) / self.scale).clamp(0.0, size.width.max(0.0)),
                y1: ((vis_y1 - rect.y0) / self.scale).clamp(0.0, size.height.max(0.0)),
            };
            out.push(VisiblePage {
                page,
                rect,
                visible,
            });
        }
        out
    }

    pub fn page_rect(&self, page: usize) -> Option<Rect> {
        if page >= self.page_sizes.len() {
            return None;
        }
        Some(self.page_rect_unchecked(page))
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<PagePoint> {
        let raw = self.hit_unclamped(x, y)?;
        let size = self.page_sizes[raw.page];
        Some(PagePoint {
            page: raw.page,
            x: raw.x.clamp(0.0, size.width.max(0.0)),
            y: raw.y.clamp(0.0, size.height.max(0.0)),
        })
    }

    pub fn to_window(&self, page: usize, x: f32, y: f32) -> Option<(f32, f32)> {
        let rect = self.page_rect(page)?;
        Some((rect.x0 + x * self.scale, rect.y0 + y * self.scale))
    }

    pub fn rect_to_window(&self, page: usize, rect: Rect) -> Option<Rect> {
        let page_rect = self.page_rect(page)?;
        Some(Rect {
            x0: page_rect.x0 + rect.x0 * self.scale,
            y0: page_rect.y0 + rect.y0 * self.scale,
            x1: page_rect.x0 + rect.x1 * self.scale,
            y1: page_rect.y0 + rect.y1 * self.scale,
        })
    }

    pub fn reveal(&mut self, page: usize, rect: Rect) {
        if !self.has_window() || page >= self.page_sizes.len() {
            return;
        }
        let Some(win) = self.rect_to_window(page, rect) else {
            return;
        };
        if ![win.x0, win.y0, win.x1, win.y1]
            .iter()
            .all(|v| v.is_finite())
        {
            return;
        }
        let margin_y = REVEAL_MARGIN.min(self.window.height * 0.25);
        let margin_x = TEXT_MARGIN.min(self.window.width * 0.25);

        if win.y1 < 0.0 || win.y0 > self.window.height {
            let target_y = self.window.height / 3.0;
            self.scroll_y += win.y0 - target_y;
        } else if win.y0 < margin_y {
            self.scroll_y += win.y0 - margin_y;
        } else if win.y1 > self.window.height - margin_y {
            self.scroll_y += win.y1 - (self.window.height - margin_y);
        }

        if win.x1 < 0.0 || win.x0 > self.window.width {
            let mid = (win.x0 + win.x1) * 0.5;
            self.scroll_x += mid - self.window.width * 0.5;
        } else if win.x0 < 0.0 {
            self.scroll_x += win.x0 - margin_x;
        } else if win.x1 > self.window.width {
            self.scroll_x += win.x1 - (self.window.width - margin_x);
        }

        self.clamp_scroll();
    }

    pub fn reveal_if_outside(&mut self, page: usize, rect: Rect) {
        if !self.has_window() || page >= self.page_sizes.len() {
            return;
        }
        let Some(win) = self.rect_to_window(page, rect) else {
            return;
        };
        if win.x0 >= 0.0
            && win.x1 <= self.window.width
            && win.y0 >= 0.0
            && win.y1 <= self.window.height
        {
            return;
        }
        self.reveal(page, rect);
    }

    pub fn place(&self) -> Place {
        if let Some(pending) = self.pending_restore {
            return pending;
        }
        if self.page_sizes.is_empty() {
            return Place {
                page: 0,
                x: 0.5,
                y: 0.0,
                zoom: self.scale,
                mode: self.mode,
            };
        }
        let page = self.nearest_page_at_doc_y(self.scroll_y);
        let size = self.page_sizes[page];
        let (doc_x, doc_y) = self.page_doc_origin(page);
        let y_frac = if size.height > 0.0 {
            ((self.scroll_y - doc_y) / (size.height * self.scale)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let x_frac = if size.width > 0.0 && self.has_window() {
            ((self.scroll_x + self.window.width * 0.5 - doc_x) / (size.width * self.scale))
                .clamp(0.0, 1.0)
        } else {
            0.5
        };
        Place {
            page,
            x: x_frac,
            y: y_frac,
            zoom: self.scale,
            mode: self.mode,
        }
    }

    pub fn restore(&mut self, place: Place) {
        self.mode = place.mode;
        if place.zoom.is_finite() && place.zoom > 0.0 {
            self.scale = place.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        }
        if !self.has_window() || self.page_sizes.is_empty() {
            self.pending_restore = Some(place);
            self.rebuild_layout();
            return;
        }
        self.pending_restore = None;
        self.apply_place(place);
    }

    pub(crate) fn page_doc_top(&self, page: usize) -> Option<f32> {
        self.page_tops.get(page).copied()
    }

    pub(crate) fn scroll_to_page(&mut self, page: usize) {
        if page >= self.page_sizes.len() {
            return;
        }
        if page == 0 {
            self.scroll_y = 0.0;
        } else {
            self.scroll_y = (self.page_tops[page] - PAGE_PADDING).max(0.0);
        }
        self.clamp_scroll();
    }

    fn has_window(&self) -> bool {
        self.window.width > 0.0 && self.window.height > 0.0
    }

    fn apply_place(&mut self, place: Place) {
        self.mode = place.mode;
        if self.page_sizes.is_empty() {
            self.rebuild_layout();
            return;
        }
        let page = place.page.min(self.page_sizes.len().saturating_sub(1));
        let y_frac = if place.y.is_finite() {
            place.y.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let x_frac = if place.x.is_finite() {
            place.x.clamp(0.0, 1.0)
        } else {
            0.5
        };
        match self.mode {
            Mode::FitText | Mode::FitPage => {
                let anchor = VerticalAnchor {
                    page,
                    frac_y: y_frac,
                    at_top: page == 0 && y_frac <= 0.0,
                };
                self.refit_with_anchor(anchor);
            }
            Mode::Free => {
                if place.zoom.is_finite() && place.zoom > 0.0 {
                    self.scale = place.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
                }
                self.rebuild_layout();
                let size = self.page_sizes[page];
                let (doc_x, doc_y) = self.page_doc_origin(page);
                self.scroll_x = doc_x + x_frac * size.width * self.scale - self.window.width * 0.5;
                self.scroll_y = if page == 0 && y_frac <= 0.0 {
                    0.0
                } else {
                    doc_y + y_frac * size.height * self.scale
                };
                self.clamp_scroll();
            }
        }
    }

    fn refit_with_anchor(&mut self, anchor: VerticalAnchor) {
        if self.page_sizes.is_empty() || !self.has_window() {
            self.rebuild_layout();
            return;
        }
        let page = anchor.page.min(self.page_sizes.len() - 1);
        let ref_size = self.page_sizes[page];
        match self.mode {
            Mode::FitText => {
                if let Some((x0, x1)) = self.text_box {
                    let avail_w = (self.window.width - 2.0 * TEXT_MARGIN).max(1.0);
                    self.scale = (avail_w / (x1 - x0)).clamp(MIN_ZOOM, MAX_ZOOM);
                } else {
                    let avail_w = (self.window.width - 2.0 * PAGE_PADDING).max(1.0);
                    let w = ref_size.width.max(1.0);
                    self.scale = (avail_w / w).clamp(MIN_ZOOM, MAX_ZOOM);
                }
            }
            Mode::FitPage => {
                let avail_w = (self.window.width - 2.0 * PAGE_PADDING).max(1.0);
                let avail_h = (self.window.height - 2.0 * PAGE_PADDING).max(1.0);
                let sx = avail_w / ref_size.width.max(1.0);
                let sy = avail_h / ref_size.height.max(1.0);
                self.scale = sx.min(sy).clamp(MIN_ZOOM, MAX_ZOOM);
            }
            Mode::Free => {}
        }
        self.rebuild_layout();

        let (doc_x, doc_y) = self.page_doc_origin(page);
        let size = self.page_sizes[page];
        self.scroll_y = if anchor.at_top {
            0.0
        } else {
            doc_y + anchor.frac_y * size.height * self.scale
        };

        match self.mode {
            Mode::FitText => {
                if let Some((x0, x1)) = self.text_box {
                    let mid_pt = (x0 + x1) * 0.5;
                    self.scroll_x = doc_x + mid_pt * self.scale - self.window.width * 0.5;
                } else {
                    self.scroll_x = self.max_scroll().0 * 0.5;
                }
            }
            Mode::FitPage => {
                self.scroll_x = self.max_scroll().0 * 0.5;
            }
            Mode::Free => {}
        }
        self.clamp_scroll();
    }

    fn vertical_anchor(&self) -> VerticalAnchor {
        if self.page_sizes.is_empty() || self.scroll_y <= 0.0 {
            return VerticalAnchor {
                page: 0,
                frac_y: 0.0,
                at_top: true,
            };
        }
        let page = self.nearest_page_at_doc_y(self.scroll_y);
        let size = self.page_sizes[page];
        let doc_y = self.page_tops[page];
        let frac_y = if size.height > 0.0 {
            ((self.scroll_y - doc_y) / (size.height * self.scale)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        VerticalAnchor {
            page,
            frac_y,
            at_top: false,
        }
    }

    fn rebuild_layout(&mut self) {
        self.page_tops.clear();
        self.page_tops.reserve(self.page_sizes.len());
        let mut max_w_px: f32 = 0.0;
        let mut y = PAGE_PADDING;
        for (i, size) in self.page_sizes.iter().enumerate() {
            if i > 0 {
                y += PAGE_GAP;
            }
            self.page_tops.push(y);
            let w_px = size.width.max(0.0) * self.scale;
            let h_px = size.height.max(0.0) * self.scale;
            max_w_px = max_w_px.max(w_px);
            y += h_px;
        }
        self.content_width = (max_w_px + 2.0 * PAGE_PADDING).max(self.window.width.max(0.0));
        self.content_height = if self.page_sizes.is_empty() {
            0.0
        } else {
            y + PAGE_PADDING
        };
    }

    fn page_doc_origin(&self, page: usize) -> (f32, f32) {
        let w_px = self.page_sizes[page].width.max(0.0) * self.scale;
        let x0 = (self.content_width - w_px) * 0.5;
        let y0 = self.page_tops[page];
        (x0, y0)
    }

    fn page_rect_unchecked(&self, page: usize) -> Rect {
        let size = self.page_sizes[page];
        let (doc_x, doc_y) = self.page_doc_origin(page);
        let x0 = doc_x - self.scroll_x;
        let y0 = doc_y - self.scroll_y;
        Rect {
            x0,
            y0,
            x1: x0 + size.width.max(0.0) * self.scale,
            y1: y0 + size.height.max(0.0) * self.scale,
        }
    }

    fn first_visible_page(&self, top_doc_y: f32) -> usize {
        let mut lo = 0;
        let mut hi = self.page_sizes.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let bottom = self.page_tops[mid] + self.page_sizes[mid].height.max(0.0) * self.scale;
            if bottom <= top_doc_y {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    fn nearest_page_at_doc_y(&self, doc_y: f32) -> usize {
        let n = self.page_sizes.len();
        if n <= 1 || doc_y <= self.page_tops[0] {
            return 0;
        }
        let idx = self.page_tops.partition_point(|&t| t <= doc_y);
        let prev = idx.saturating_sub(1);
        let prev_bottom = self.page_tops[prev] + self.page_sizes[prev].height.max(0.0) * self.scale;
        if doc_y <= prev_bottom || prev + 1 >= n {
            return prev;
        }
        let d_prev = doc_y - prev_bottom;
        let d_next = self.page_tops[prev + 1] - doc_y;
        if d_next < d_prev { prev + 1 } else { prev }
    }

    fn hit_unclamped(&self, x: f32, y: f32) -> Option<PagePoint> {
        if self.page_sizes.is_empty() {
            return None;
        }
        let doc_y = y + self.scroll_y;
        let page = self.nearest_page_at_doc_y(doc_y);
        let rect = self.page_rect_unchecked(page);
        Some(PagePoint {
            page,
            x: (x - rect.x0) / self.scale,
            y: (y - rect.y0) / self.scale,
        })
    }

    fn clamp_scroll(&mut self) {
        let (max_x, max_y) = self.max_scroll();
        if self.scroll_x.is_nan() {
            self.scroll_x = 0.0;
        }
        if self.scroll_y.is_nan() {
            self.scroll_y = 0.0;
        }
        self.scroll_x = self.scroll_x.clamp(0.0, max_x);
        self.scroll_y = self.scroll_y.clamp(0.0, max_y);
    }
}

fn finite_sizes(mut sizes: Vec<Size>) -> Vec<Size> {
    for side in sizes.iter_mut().flat_map(|s| [&mut s.width, &mut s.height]) {
        *side = if side.is_finite() {
            side.clamp(0.0, MAX_PAGE_SIDE)
        } else {
            0.0
        };
    }
    sizes
}

pub fn compute_text_box<'a>(pages: impl IntoIterator<Item = &'a PageText>) -> Option<(f32, f32)> {
    let mut per_page: Vec<(f32, f32, usize)> = Vec::new();
    for page in pages {
        if page.glyphs.is_empty() || !(page.width.is_finite() && page.width > 0.0) {
            continue;
        }
        let mut all_lines: Vec<(f32, f32, usize)> = Vec::new();
        if page.lines.is_empty() {
            if let Some(span) = line_span(page, 0..page.glyphs.len()) {
                all_lines.push(span);
            }
        } else {
            for range in &page.lines {
                if let Some(span) = line_span(page, range.clone()) {
                    all_lines.push(span);
                }
            }
        }
        if all_lines.is_empty() {
            continue;
        }
        let min_w = page.width * 0.08;
        let body: Vec<(f32, f32, usize)> = all_lines
            .iter()
            .copied()
            .filter(|&(x0, x1, count)| (x1 - x0) >= min_w || count >= 5)
            .collect();
        let chosen = if body.len() >= 2 { &body } else { &all_lines };
        let mut x0s: Vec<f32> = chosen.iter().map(|l| l.0).collect();
        let mut x1s: Vec<f32> = chosen.iter().map(|l| l.1).collect();
        x0s.sort_by(|a, b| a.total_cmp(b));
        x1s.sort_by(|a, b| a.total_cmp(b));
        let px0 = quantile(&x0s, 0.15).clamp(0.0, page.width);
        let px1 = quantile(&x1s, 0.85).clamp(0.0, page.width);
        if px1 > px0 + 1.0 {
            per_page.push((px0, px1, chosen.len()));
        }
    }
    if per_page.is_empty() {
        return None;
    }
    let substantial: Vec<(f32, f32)> = per_page
        .iter()
        .filter(|&&(_, _, n)| n >= 4)
        .map(|&(x0, x1, _)| (x0, x1))
        .collect();
    let pool: Vec<(f32, f32)> = if substantial.is_empty() {
        per_page.iter().map(|&(x0, x1, _)| (x0, x1)).collect()
    } else {
        substantial
    };
    let mut x0s: Vec<f32> = pool.iter().map(|p| p.0).collect();
    let mut x1s: Vec<f32> = pool.iter().map(|p| p.1).collect();
    x0s.sort_by(|a, b| a.total_cmp(b));
    x1s.sort_by(|a, b| a.total_cmp(b));
    let x0 = median(&x0s);
    let x1 = median(&x1s);
    if x1 > x0 + 1.0 { Some((x0, x1)) } else { None }
}

fn line_span(page: &PageText, range: std::ops::Range<usize>) -> Option<(f32, f32, usize)> {
    let start = range.start.min(page.glyphs.len());
    let end = range.end.min(page.glyphs.len());
    if start >= end {
        return None;
    }
    let slice = &page.glyphs[start..end];
    let mut x0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut non_ws = 0usize;
    for g in slice {
        if !(g.rect.x0.is_finite() && g.rect.x1.is_finite()) {
            continue;
        }
        if !g.text.chars().all(char::is_whitespace) || g.text.is_empty() {
            x0 = x0.min(g.rect.x0);
            x1 = x1.max(g.rect.x1);
            non_ws += 1;
        }
    }
    if non_ws == 0 {
        for g in slice {
            if !(g.rect.x0.is_finite() && g.rect.x1.is_finite()) {
                continue;
            }
            x0 = x0.min(g.rect.x0);
            x1 = x1.max(g.rect.x1);
        }
    }
    if x1 > x0 {
        Some((x0, x1, non_ws))
    } else {
        None
    }
}

fn quantile(sorted: &[f32], q: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (((sorted.len() - 1) as f32) * q).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn median(sorted: &[f32]) -> f32 {
    let n = sorted.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) * 0.5
    }
}
