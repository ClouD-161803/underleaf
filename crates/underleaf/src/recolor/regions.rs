use super::{Figure, FigureKind};
use crate::page::Rect;
use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, FillRule, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, TransformExt, interpret_page,
};
use hayro::hayro_syntax::page::Page;
use hayro::kurbo::{self, Affine, BezPath, PathEl, Point, Shape};
use hayro::vello_cpu::color::palette::css::{TRANSPARENT, WHITE};
use hayro::vello_cpu::peniko::Fill;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};

const AXIS_EPS: f64 = 1e-6;
const COVERAGE_EPS: f64 = 0.5 / 255.0;

#[derive(Clone, Debug)]
enum ClipEntry {
    Rect(kurbo::Rect),
    Path(BezPath, FillRule),
}

#[derive(Clone, Debug)]
pub(crate) enum RegionShape {
    Rect(kurbo::Rect),
    Masked {
        quad: [Point; 4],
        clip_rect: kurbo::Rect,
        clips: Vec<(BezPath, FillRule)>,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct Region {
    pub(crate) figure: Figure,
    pub(crate) shape: RegionShape,
}

#[derive(Clone, Debug, Default)]
pub struct PageFigures {
    figures: Vec<Figure>,
    regions: Vec<Region>,
}

impl PageFigures {
    pub fn figures(&self) -> &[Figure] {
        &self.figures
    }

    pub(crate) fn preserved_regions<'a>(
        &'a self,
        switched: &'a [usize],
    ) -> impl Iterator<Item = &'a Region> + 'a {
        self.regions.iter().enumerate().filter_map(move |(i, region)| {
            let is_switched = switched.contains(&i);
            let keep = match region.figure.kind {
                FigureKind::Raster => !is_switched,
                FigureKind::Vector => is_switched,
            };
            keep.then_some(region)
        })
    }
}

pub fn page_figures<'a>(page: &Page<'a>, cache: &InterpreterCache<'a>) -> PageFigures {
    let (width, height) = page.render_dimensions();
    let page_rect = kurbo::Rect::new(0.0, 0.0, width as f64, height as f64);
    let mut context = Context::new(
        page.initial_transform(true).to_kurbo(),
        page_rect,
        cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut collector = Collector {
        page_rect,
        clips: Vec::new(),
        regions: Vec::new(),
    };
    interpret_page(page, &mut context, &mut collector);
    let figures = collector.regions.iter().map(|r| r.figure).collect();
    PageFigures {
        figures,
        regions: collector.regions,
    }
}

struct Collector {
    page_rect: kurbo::Rect,
    clips: Vec<ClipEntry>,
    regions: Vec<Region>,
}

impl Collector {
    fn clip_rect(&self) -> kurbo::Rect {
        let mut bounds = self.page_rect;
        for clip in &self.clips {
            match clip {
                ClipEntry::Rect(r) => bounds = bounds.intersect(*r),
                ClipEntry::Path(p, _) => bounds = bounds.intersect(p.bounding_box()),
            }
        }
        bounds
    }

    fn non_rect_clips(&self) -> Vec<(BezPath, FillRule)> {
        self.clips
            .iter()
            .filter_map(|c| match c {
                ClipEntry::Rect(_) => None,
                ClipEntry::Path(p, f) => Some((p.clone(), *f)),
            })
            .collect()
    }
}

fn path_as_axis_rect(path: &BezPath) -> Option<kurbo::Rect> {
    let mut pts = [Point::ZERO; 5];
    let mut n = 0usize;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                if n != 0 {
                    return None;
                }
                pts[0] = p;
                n = 1;
            }
            PathEl::LineTo(p) => {
                if n >= 5 {
                    return None;
                }
                pts[n] = p;
                n += 1;
            }
            PathEl::ClosePath => {}
            _ => return None,
        }
    }
    let count = if n == 5 && (pts[4].x - pts[0].x).abs() < AXIS_EPS && (pts[4].y - pts[0].y).abs() < AXIS_EPS {
        4
    } else if n == 4 {
        4
    } else {
        return None;
    };
    let mut xs = [pts[0].x, pts[1].x, pts[2].x, pts[3].x];
    let mut ys = [pts[0].y, pts[1].y, pts[2].y, pts[3].y];
    xs.sort_by(f64::total_cmp);
    ys.sort_by(f64::total_cmp);
    if (xs[1] - xs[0]).abs() > AXIS_EPS
        || (xs[3] - xs[2]).abs() > AXIS_EPS
        || (ys[1] - ys[0]).abs() > AXIS_EPS
        || (ys[3] - ys[2]).abs() > AXIS_EPS
    {
        return None;
    }
    for i in 0..count {
        let a = pts[i];
        let b = pts[(i + 1) % count];
        let dx = (b.x - a.x).abs();
        let dy = (b.y - a.y).abs();
        if dx > AXIS_EPS && dy > AXIS_EPS {
            return None;
        }
    }
    Some(kurbo::Rect::new(xs[0], ys[0], xs[3], ys[3]))
}

fn is_axis_aligned_affine(t: Affine) -> bool {
    let c = t.as_coeffs();
    (c[1].abs() <= AXIS_EPS && c[2].abs() <= AXIS_EPS)
        || (c[0].abs() <= AXIS_EPS && c[3].abs() <= AXIS_EPS)
}

impl<'a> Device<'a> for Collector {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}

    fn draw_glyph_run(&mut self, _: &GlyphRun<'_, 'a>, _: DrawProps<'a>, _: &DrawMode) {}

    fn push_clip_rect(&mut self, rect: &kurbo::Rect) {
        self.clips.push(ClipEntry::Rect(*rect));
    }

    fn push_clip_path(&mut self, clip_path: &ClipPath) {
        if let Some(rect) = path_as_axis_rect(&clip_path.path) {
            self.clips.push(ClipEntry::Rect(rect));
        } else {
            self.clips
                .push(ClipEntry::Path(clip_path.path.clone(), clip_path.fill));
        }
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }

    fn pop_transparency_group(&mut self) {}

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let Image::Raster(raster) = image else {
            return;
        };
        let w = raster.width() as f64;
        let h = raster.height() as f64;
        if !(w > 0.0 && h > 0.0) {
            return;
        }
        let t = props.transform;
        let quad = [
            t * Point::new(0.0, 0.0),
            t * Point::new(w, 0.0),
            t * Point::new(w, h),
            t * Point::new(0.0, h),
        ];
        if !quad.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
            return;
        }
        let quad_bbox = quad.iter().fold(
            kurbo::Rect::new(
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ),
            |acc, p| {
                kurbo::Rect::new(
                    acc.x0.min(p.x),
                    acc.y0.min(p.y),
                    acc.x1.max(p.x),
                    acc.y1.max(p.y),
                )
            },
        );
        let clip_rect = self.clip_rect();
        let clipped = quad_bbox.intersect(clip_rect);
        if clipped.width() <= 0.0 || clipped.height() <= 0.0 {
            return;
        }
        let non_rect = self.non_rect_clips();
        let shape = if non_rect.is_empty() && is_axis_aligned_affine(t) {
            RegionShape::Rect(clipped)
        } else {
            RegionShape::Masked {
                quad,
                clip_rect,
                clips: non_rect,
            }
        };
        self.regions.push(Region {
            figure: Figure {
                rect: Rect {
                    x0: clipped.x0 as f32,
                    y0: clipped.y0 as f32,
                    x1: clipped.x1 as f32,
                    y1: clipped.y1 as f32,
                },
                kind: FigureKind::Raster,
            },
            shape,
        });
    }
}

pub(crate) struct PreserveMask {
    width: usize,
    height: usize,
    bits: Vec<u8>,
}

impl PreserveMask {
    pub(crate) fn build(
        width: u32,
        height: u32,
        rect: Rect,
        figures: &PageFigures,
        switched: &[usize],
    ) -> Option<Self> {
        let w = width as usize;
        let h = height as usize;
        let rw = (rect.x1 - rect.x0) as f64;
        let rh = (rect.y1 - rect.y0) as f64;
        if w == 0 || h == 0 || !(rw > 0.0 && rh > 0.0) {
            return None;
        }
        let sx = w as f64 / rw;
        let sy = h as f64 / rh;
        let ox = rect.x0 as f64;
        let oy = rect.y0 as f64;
        let bitmap_rect = kurbo::Rect::new(ox, oy, rect.x1 as f64, rect.y1 as f64);

        let mut bits: Option<Vec<u8>> = None;

        for region in figures.preserved_regions(switched) {
            let r_bbox = kurbo::Rect::new(
                region.figure.rect.x0 as f64,
                region.figure.rect.y0 as f64,
                region.figure.rect.x1 as f64,
                region.figure.rect.y1 as f64,
            );
            let vis = r_bbox.intersect(bitmap_rect);
            if vis.width() <= 0.0 || vis.height() <= 0.0 {
                continue;
            }
            let mask = bits.get_or_insert_with(|| vec![0u8; w * h]);
            match &region.shape {
                RegionShape::Rect(r) => {
                    let vis = r.intersect(bitmap_rect);
                    let fx0 = (vis.x0 - ox) * sx;
                    let fy0 = (vis.y0 - oy) * sy;
                    let fx1 = (vis.x1 - ox) * sx;
                    let fy1 = (vis.y1 - oy) * sy;
                    let x0 = (fx0 + COVERAGE_EPS).floor().max(0.0) as usize;
                    let y0 = (fy0 + COVERAGE_EPS).floor().max(0.0) as usize;
                    let x1 = (fx1 - COVERAGE_EPS).ceil().clamp(0.0, w as f64) as usize;
                    let y1 = (fy1 - COVERAGE_EPS).ceil().clamp(0.0, h as f64) as usize;
                    if x0 < x1 && y0 < y1 {
                        let corners = [
                            (x0, y0),
                            (x1 - 1, y0),
                            (x0, y1 - 1),
                            (x1 - 1, y1 - 1),
                        ];
                        let prev = corners.map(|(cx, cy)| mask[cy * w + cx]);
                        for row in y0..y1 {
                            mask[row * w + x0..row * w + x1].fill(1);
                        }
                        for ((cx, cy), old) in corners.into_iter().zip(prev) {
                            let dx = (((cx + 1) as f64).min(fx1) - (cx as f64).max(fx0)).max(0.0);
                            let dy = (((cy + 1) as f64).min(fy1) - (cy as f64).max(fy0)).max(0.0);
                            if (dx * dy * 255.0 + 0.5) < 1.0 {
                                mask[cy * w + cx] = old;
                            }
                        }
                    }
                }
                RegionShape::Masked {
                    quad,
                    clip_rect,
                    clips,
                } => {
                    let vis = vis.intersect(*clip_rect);
                    let x0 = ((vis.x0 - ox) * sx).floor().max(0.0) as usize;
                    let y0 = ((vis.y0 - oy) * sy).floor().max(0.0) as usize;
                    let x1 = ((vis.x1 - ox) * sx).ceil().clamp(0.0, w as f64) as usize;
                    let y1 = ((vis.y1 - oy) * sy).ceil().clamp(0.0, h as f64) as usize;
                    let mw = x1.saturating_sub(x0);
                    let mh = y1.saturating_sub(y0);
                    if mw == 0 || mh == 0 || mw > u16::MAX as usize || mh > u16::MAX as usize {
                        continue;
                    }
                    let page_to_mask = Affine::translate((-(x0 as f64), -(y0 as f64)))
                        * Affine::scale_non_uniform(sx, sy)
                        * Affine::translate((-ox, -oy));
                    let mut ctx = RenderContext::new(mw as u16, mh as u16);
                    ctx.set_aliasing_threshold(Some(1));
                    let mut pushed = 0usize;
                    let clip_in_mask = page_to_mask.transform_rect_bbox(*clip_rect);
                    ctx.set_fill_rule(Fill::NonZero);
                    ctx.set_transform(Affine::IDENTITY);
                    ctx.push_clip_rect(&clip_in_mask);
                    pushed += 1;
                    for (path, fill) in clips {
                        ctx.set_fill_rule(match fill {
                            FillRule::NonZero => Fill::NonZero,
                            FillRule::EvenOdd => Fill::EvenOdd,
                        });
                        ctx.set_transform(page_to_mask);
                        ctx.push_clip_path(path);
                        pushed += 1;
                    }
                    let mut quad_path = BezPath::new();
                    quad_path.move_to(quad[0]);
                    quad_path.line_to(quad[1]);
                    quad_path.line_to(quad[2]);
                    quad_path.line_to(quad[3]);
                    quad_path.close_path();
                    ctx.set_fill_rule(Fill::NonZero);
                    ctx.set_transform(page_to_mask);
                    ctx.set_paint(WHITE);
                    ctx.fill_path(&quad_path);
                    for _ in 0..pushed {
                        ctx.pop_clip();
                    }
                    ctx.flush();
                    let mut pixmap = Pixmap::new(mw as u16, mh as u16);
                    ctx.render_with(
                        &mut pixmap,
                        &mut Resources::default(),
                        RasterizerSettings {
                            target_init: TargetInit::Clear(TRANSPARENT),
                            ..Default::default()
                        },
                    );
                    let rgba = pixmap.data_as_u8_slice();
                    for row in 0..mh {
                        let dst_row = (y0 + row) * w + x0;
                        let src_row = row * mw * 4;
                        for col in 0..mw {
                            if rgba[src_row + col * 4 + 3] > 0 {
                                mask[dst_row + col] = 1;
                            }
                        }
                    }
                }
            }
        }

        bits.map(|bits| Self {
            width: w,
            height: h,
            bits,
        })
    }

    pub(crate) fn row(&self, y: usize) -> &[u8] {
        let start = y * self.width;
        &self.bits[start..start + self.width]
    }

    pub(crate) fn height(&self) -> usize {
        self.height
    }
}
