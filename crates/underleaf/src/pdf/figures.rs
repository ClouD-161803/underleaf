use super::{Figure, FigureKind};
use crate::page::Rect as Area;
use crate::recolor::Recorder;
use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Device, DrawMode, DrawProps, Image, ImageDrawProps, SoftMask,
};
use hayro::kurbo::{BezPath, PathEl, Point, Rect, Shape};

const NEAR: f64 = 8.0;
const LABEL: f64 = 6.0;
const THIN: f64 = 1.5;
const LONG: usize = 40;
const BODY: usize = 8;
const SHEETS: [(f64, f64); 4] = [
    (612.0, 792.0),
    (595.3, 841.9),
    (272.1, 362.8),
    (255.1, 453.5),
];

#[derive(Clone, Copy)]
struct Cluster {
    rect: Rect,
    marks: usize,
    boxes: usize,
    raster: f64,
}

struct Clip {
    rect: Rect,
    frame: bool,
}

pub(super) struct Sketch {
    pub images: Recorder,
    page: Rect,
    clips: Vec<Clip>,
    frames: Vec<Rect>,
    clusters: Vec<Cluster>,
    rules: Vec<Rect>,
    glyphs: Vec<Rect>,
    alone: bool,
    line: usize,
    lines: usize,
}

fn near(a: Rect, b: Rect, distance: f64) -> bool {
    a.x0 <= b.x1 + distance
        && b.x0 <= a.x1 + distance
        && a.y0 <= b.y1 + distance
        && b.y0 <= a.y1 + distance
}

fn area(rect: Rect) -> Area {
    Area {
        x0: rect.x0 as f32,
        y0: rect.y0 as f32,
        x1: rect.x1 as f32,
        y1: rect.y1 as f32,
    }
}

fn straight(path: &BezPath) -> bool {
    let mut last = Point::ZERO;
    path.elements().iter().all(|element| match *element {
        PathEl::MoveTo(to) => {
            last = to;
            true
        }
        PathEl::LineTo(to) => {
            let flat = (to.x - last.x).abs() < 0.01 || (to.y - last.y).abs() < 0.01;
            last = to;
            flat
        }
        PathEl::ClosePath => true,
        _ => false,
    })
}

impl Sketch {
    pub fn new(width: f32, height: f32, alone: bool) -> Self {
        Self {
            images: Recorder::default(),
            page: Rect::new(0.0, 0.0, width as f64, height as f64),
            clips: Vec::new(),
            frames: Vec::new(),
            clusters: Vec::new(),
            rules: Vec::new(),
            glyphs: Vec::new(),
            alone,
            line: 0,
            lines: 0,
        }
    }

    fn visible(&self, rect: Rect) -> Option<Rect> {
        let within = self.clips.last().map_or(self.page, |clip| clip.rect);
        let shared = rect.intersect(within);
        (shared.width() > 0.0 || shared.height() > 0.0)
            .then_some(shared)
            .filter(|r| near(rect, within, 0.0) && r.x1 >= r.x0 && r.y1 >= r.y0)
    }

    fn clip(&mut self, bounds: Rect, plain: bool) {
        let within = self.clips.last();
        let rect = bounds.intersect(within.map_or(self.page, |c| c.rect));
        let frame = within.is_some_and(|c| c.frame);
        let whole = rect.area() > 0.7 * self.page.area();
        if !frame && !whole && plain {
            self.frames.push(rect);
        }
        self.clips.push(Clip {
            rect,
            frame: frame || (!whole && plain),
        });
    }

    fn place(&mut self, mut new: Cluster) {
        while let Some(at) = self
            .clusters
            .iter()
            .position(|old| near(old.rect, new.rect, NEAR))
        {
            let old = self.clusters.swap_remove(at);
            new = Cluster {
                rect: old.rect.union(new.rect),
                marks: old.marks + new.marks,
                boxes: old.boxes + new.boxes,
                raster: old.raster + new.raster,
            };
        }
        self.clusters.push(new);
    }

    fn shape(&mut self, rect: Rect, flat: bool) {
        let Some(rect) = self.visible(rect) else {
            return;
        };
        if rect.area() > 0.9 * self.page.area() {
            return;
        }
        if flat && (rect.width() < THIN || rect.height() < THIN) {
            self.rules.push(rect);
            return;
        }
        self.place(Cluster {
            rect,
            marks: usize::from(!flat),
            boxes: usize::from(flat),
            raster: 0.0,
        });
    }

    fn glyph(&mut self, rect: Rect) {
        let follows = self.glyphs.last().is_some_and(|last| {
            (last.y1 - rect.y1).abs() < 0.1 * rect.height()
                && rect.x0 > last.x0
                && rect.x0 - last.x0 < 4.0 * rect.width()
        });
        self.line = if follows { self.line + 1 } else { 1 };
        self.lines += usize::from(self.line == LONG);
        self.glyphs.push(rect);
    }

    fn is_figure(&self) -> bool {
        let (width, height) = (self.page.width(), self.page.height());
        let (short, long) = (width.min(height), width.max(height));
        let sheet = SHEETS
            .iter()
            .any(|(a, b)| (a - short).abs() < 1.0 && (b - long).abs() < 1.0);
        self.alone && !sheet && self.lines < BODY
    }

    pub fn finish(mut self) -> Vec<Figure> {
        let mut found: Vec<Cluster> = std::mem::take(&mut self.clusters)
            .into_iter()
            .filter(|c| c.raster > 0.0 || c.marks > 0 || c.boxes > 3)
            .filter(|c| c.rect.width() > 12.0 && c.rect.height() > 12.0)
            .collect();
        if self.is_figure() && !found.is_empty() {
            found = vec![Cluster {
                rect: self.page,
                marks: 1,
                boxes: 0,
                raster: found.iter().map(|c| c.raster).sum(),
            }];
        }
        for cluster in &mut found {
            let seed = cluster.rect;
            for rule in &self.rules {
                if near(seed, *rule, 2.0) {
                    cluster.rect = cluster.rect.union(*rule);
                }
            }
            for _ in 0..2 {
                let reach = cluster.rect;
                for glyph in &self.glyphs {
                    if near(reach, *glyph, LABEL) {
                        cluster.rect = cluster.rect.union(*glyph);
                    }
                }
            }
            let frame = self
                .frames
                .iter()
                .filter(|frame| {
                    let shared = frame.intersect(cluster.rect);
                    shared.area() > 0.9 * cluster.rect.area() && frame.area() < 3.0 * seed.area()
                })
                .max_by(|a, b| a.area().total_cmp(&b.area()));
            if let Some(frame) = frame {
                cluster.rect = *frame;
            }
        }
        for cluster in found {
            self.place(cluster);
        }
        let mut clusters = self.clusters;
        clusters.sort_by(|a, b| {
            a.rect
                .y0
                .total_cmp(&b.rect.y0)
                .then(a.rect.x0.total_cmp(&b.rect.x0))
        });
        clusters
            .iter()
            .map(|c| Figure {
                rect: area(c.rect.intersect(self.page)),
                kind: if c.raster > 0.5 * c.rect.area() {
                    FigureKind::Raster
                } else {
                    FigureKind::Vector
                },
            })
            .collect()
    }
}

impl<'a> Device<'a> for Sketch {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        if matches!(mode, DrawMode::Invisible) || path.elements().is_empty() {
            return;
        }
        let flat = path.elements().len() <= 6 && straight(&(props.transform * path.clone()));
        self.shape(
            props.transform.transform_rect_bbox(path.control_box()),
            flat,
        );
    }

    fn draw_rect(&mut self, rect: &Rect, props: DrawProps<'a>, _: &DrawMode) {
        self.shape(props.transform.transform_rect_bbox(*rect), true);
    }

    fn push_clip_path(&mut self, clip: &ClipPath) {
        let plain = straight(&clip.path) && clip.path.elements().len() <= 6;
        self.clip(clip.path.bounding_box(), plain);
        self.images.clip_path(&clip.path, clip.fill);
    }

    fn push_clip_rect(&mut self, rect: &Rect) {
        self.clip(*rect, true);
        self.images.clip_rect(rect);
    }

    fn pop_clip(&mut self) {
        self.images.unclip();
        self.clips.pop();
    }

    fn push_transparency_group(
        &mut self,
        opacity: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
        self.images.fade(opacity);
    }

    fn pop_transparency_group(&mut self) {
        self.images.unfade();
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for glyph in run.glyphs() {
            let transform = props.transform * glyph.transform();
            let rect = transform.transform_rect_bbox(Rect::new(0.0, 0.0, 500.0, 700.0));
            if let Some(rect) = self.visible(rect) {
                self.glyph(rect);
            }
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let bounds = Rect::new(0.0, 0.0, image.width() as f64, image.height() as f64);
        let Some(rect) = self.visible(props.transform.transform_rect_bbox(bounds)) else {
            return;
        };
        if let Image::Raster(image) = &image {
            self.images.draw(image, props.transform, rect);
        }
        let raster = matches!(image, Image::Raster(_));
        self.place(Cluster {
            rect,
            marks: usize::from(!raster),
            boxes: 0,
            raster: if raster { rect.area() } else { 0.0 },
        });
    }
}
