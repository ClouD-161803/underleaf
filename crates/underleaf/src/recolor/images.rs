use crate::pdf::{Figure, FigureKind};
use hayro::hayro_interpret::{CacheKey, FillRule, LumaData, RasterImage};
use hayro::kurbo::{Affine, BezPath, Rect};
use hayro::vello_cpu::color::palette::css::{TRANSPARENT, WHITE};
use hayro::vello_cpu::peniko::{Extend, Fill, ImageQuality, ImageSampler};
use hayro::vello_cpu::{
    Image, ImageSource, PixelMetadata, Pixmap, RasterizerSettings, RenderContext, Resources,
    TargetInit,
};
use std::collections::HashMap;
use std::sync::Arc;

const STEPS: usize = 1 << 18;
const CURVES: usize = 1 << 20;
const SAMPLES: usize = 1 << 26;
const MASKS: usize = 4 * SAMPLES;
const SIDE: u32 = u16::MAX as u32 / 2;
const BESIDE: f64 = 36.0;

pub(super) struct Alpha {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub smooth: bool,
}

pub(super) struct Picture {
    transform: Affine,
    size: (f64, f64),
    seen: Rect,
    alpha: Option<Arc<Alpha>>,
}

enum Step {
    Rect(Rect),
    Path(BezPath, Fill),
    Unclip,
    Fade(f32),
    Unfade,
    Draw(Picture),
}

#[derive(Default)]
pub(crate) struct Images {
    steps: Vec<Step>,
    full: bool,
    raster: bool,
}

#[derive(Default)]
pub(crate) struct Recorder {
    images: Images,
    alphas: HashMap<u128, Option<Option<Arc<Alpha>>>>,
    fades: Vec<bool>,
    curves: usize,
    samples: usize,
}

impl Recorder {
    fn push(&mut self, step: Step) {
        let images = &mut self.images;
        images.full |= images.steps.len() >= STEPS;
        if images.full {
            images.steps = Vec::new();
        } else {
            images.steps.push(step);
        }
    }

    pub fn clip_rect(&mut self, rect: &Rect) {
        self.push(Step::Rect(*rect));
    }

    pub fn clip_path(&mut self, path: &BezPath, fill: FillRule) {
        self.curves += path.elements().len();
        self.images.full |= self.curves > CURVES;
        if self.images.full {
            self.images.steps = Vec::new();
            return;
        }
        let fill = match fill {
            FillRule::NonZero => Fill::NonZero,
            FillRule::EvenOdd => Fill::EvenOdd,
        };
        self.push(Step::Path(path.clone(), fill));
    }

    pub fn unclip(&mut self) {
        match self.images.steps.last() {
            Some(Step::Path(path, _)) => {
                self.curves -= path.elements().len();
                self.images.steps.pop();
            }
            Some(Step::Rect(_)) => {
                self.images.steps.pop();
            }
            _ => self.push(Step::Unclip),
        }
    }

    pub fn fade(&mut self, opacity: f32) {
        let fades = opacity < 1.0;
        self.fades.push(fades);
        if fades {
            self.push(Step::Fade(opacity));
        }
    }

    pub fn unfade(&mut self) {
        if self.fades.pop() != Some(true) {
            return;
        }
        if matches!(self.images.steps.last(), Some(Step::Fade(_))) {
            self.images.steps.pop();
        } else {
            self.push(Step::Unfade);
        }
    }

    pub fn draw(&mut self, image: &RasterImage<'_>, transform: Affine, seen: Rect) {
        self.images.raster = true;
        if self.images.full {
            return;
        }
        let dict = image.stream().dict();
        let masked = ["SMask", "Mask", "SMaskInData"]
            .iter()
            .any(|key| dict.contains_key(key));
        let alpha = if masked {
            let samples = &mut self.samples;
            let found = self
                .alphas
                .entry(image.cache_key())
                .or_insert_with(|| alpha(image, samples));
            match found {
                Some(alpha) => alpha.clone(),
                None => return,
            }
        } else {
            None
        };
        if self.samples > SAMPLES {
            self.images.full = true;
        }
        self.push(Step::Draw(Picture {
            transform,
            size: (image.width() as f64, image.height() as f64),
            seen,
            alpha,
        }));
    }

    #[cfg(test)]
    pub fn spend(&mut self, spare: usize) {
        self.samples = SAMPLES - spare;
    }

    #[cfg(test)]
    pub(super) fn draw_mask(&mut self, alpha: &Arc<Alpha>, transform: Affine) {
        let size = (alpha.width as f64, alpha.height as f64);
        self.images.raster = true;
        self.push(Step::Draw(Picture {
            transform,
            size,
            seen: transform.transform_rect_bbox(Rect::new(0.0, 0.0, size.0, size.1)),
            alpha: Some(alpha.clone()),
        }));
    }

    pub fn finish(self) -> Images {
        self.images
    }
}

fn alpha(image: &RasterImage<'_>, samples: &mut usize) -> Option<Option<Arc<Alpha>>> {
    let mut found = None;
    image.with_rgba(
        |_, luma| {
            let whole = |luma: &LumaData| {
                let size = (luma.width as usize).checked_mul(luma.height as usize);
                size == Some(luma.data.len())
            };
            if luma.as_ref().is_some_and(|luma| !whole(luma)) {
                return;
            }
            let luma = luma.filter(|luma| luma.data.iter().any(|a| *a != 255));
            *samples += luma.as_ref().map_or(0, |luma| luma.data.len());
            found = Some(luma.filter(|_| *samples <= SAMPLES).map(|luma| {
                Arc::new(Alpha {
                    data: luma.data,
                    width: luma.width,
                    height: luma.height,
                    smooth: luma.interpolate,
                })
            }));
        },
        None,
    );
    found
}

fn resize(data: &[u8], width: usize, height: usize, to: usize) -> Vec<u8> {
    let ratio = width as f64 / to as f64;
    let reach = ratio.max(1.0);
    let mut out = vec![0; to * height];
    for (x, column) in out.chunks_exact_mut(height).enumerate() {
        let center = (x as f64 + 0.5) * ratio;
        let low = (center - reach).floor().max(0.0) as usize;
        let high = ((center + reach).ceil() as usize).min(width);
        let weights: Vec<f64> = (low..high)
            .map(|at| {
                let away = ((at as f64 + 0.5 - center) / reach).abs().min(1.0);
                (2.0 * away - 3.0) * away * away + 1.0
            })
            .collect();
        let total: f64 = weights.iter().sum();
        for (value, line) in column.iter_mut().zip(data.chunks_exact(width)) {
            let sum: f64 = line[low..high]
                .iter()
                .zip(&weights)
                .map(|(a, w)| *a as f64 * w)
                .sum();
            *value = (sum / total).round() as u8;
        }
    }
    out
}

pub(super) fn target(width: u32, height: u32, transform: Affine) -> (u32, u32) {
    let [a, b, c, d, _, _] = transform.as_coeffs();
    let side = |side: u32, scale: f64| {
        let share = scale as f32;
        let share = if share < 1.0 { share } else { 1.0 };
        ((side as f32 * share).ceil() as u32).clamp(1, SIDE)
    };
    (side(width, a.hypot(b)), side(height, c.hypot(d)))
}

#[derive(Default)]
pub(super) struct Masks {
    built: HashMap<(usize, u32, u32), Arc<Pixmap>>,
    pub bytes: usize,
}

impl Masks {
    fn get(&mut self, alpha: &Arc<Alpha>, x: u32, y: u32) -> Option<Arc<Pixmap>> {
        let key = (Arc::as_ptr(alpha) as usize, x, y);
        if let Some(found) = self.built.get(&key) {
            return Some(found.clone());
        }
        self.bytes += x as usize * y as usize * 4;
        if self.bytes > MASKS {
            return None;
        }
        let (from, rows) = (alpha.width as usize, alpha.height as usize);
        let resized = ((x, y) != (alpha.width, alpha.height)).then(|| {
            let turned = resize(&alpha.data, from, rows, x as usize);
            resize(&turned, rows, x as usize, y as usize)
        });
        let data = resized.as_ref().unwrap_or(&alpha.data);
        let pixmap = Arc::new(Pixmap::from_parts(
            data.iter().flat_map(|a| [*a; 4]).collect(),
            x as u16,
            y as u16,
            PixelMetadata {
                may_have_transparency: true,
                ..Default::default()
            },
        ));
        self.built.insert(key, pixmap.clone());
        Some(pixmap)
    }
}

fn paint(
    context: &mut RenderContext,
    masks: &mut Masks,
    picture: &Picture,
    place: Affine,
) -> Option<()> {
    let (width, height) = picture.size;
    let mut transform = place * picture.transform;
    let mut size = picture.size;
    match &picture.alpha {
        None => context.set_paint(WHITE),
        Some(alpha) => {
            let (wide, tall) = (alpha.width as f64, alpha.height as f64);
            transform *= Affine::scale_non_uniform(width / wide, height / tall);
            let (x, y) = target(alpha.width, alpha.height, transform);
            let [a, b, c, d, _, _] = transform.as_coeffs();
            let (across, down) = (a.hypot(b), c.hypot(d));
            let mixed = across.min(down) < 1.0 && across.max(down) > 1.0;
            transform *= Affine::scale_non_uniform(wide / x as f64, tall / y as f64);
            size = (x as f64, y as f64);
            context.set_paint(Image {
                image: ImageSource::Pixmap(masks.get(alpha, x, y)?),
                sampler: ImageSampler {
                    x_extend: Extend::Pad,
                    y_extend: Extend::Pad,
                    quality: if alpha.smooth || mixed {
                        ImageQuality::Medium
                    } else {
                        ImageQuality::Low
                    },
                    alpha: 1.0,
                },
            });
        }
    }
    context.set_transform(transform);
    context.set_fill_rule(Fill::NonZero);
    context.set_aliasing_threshold(Some(1));
    context.fill_rect(&Rect::new(0.0, 0.0, size.0, size.1));
    context.set_aliasing_threshold(None);
    Some(())
}

#[derive(Default)]
pub(super) struct Cover {
    x: usize,
    y: usize,
    width: usize,
    data: Vec<u8>,
}

impl Cover {
    pub fn line(&self, y: usize) -> (usize, &[u8]) {
        let line = y
            .checked_sub(self.y)
            .and_then(|row| self.data.chunks_exact(self.width.max(1)).nth(row));
        (self.x, line.unwrap_or_default())
    }
}

fn pixels(place: Affine, rect: Rect, size: (usize, usize)) -> Option<Rect> {
    let tile = Rect::new(0.0, 0.0, size.0 as f64, size.1 as f64);
    let rect = place.transform_rect_bbox(rect).expand().intersect(tile);
    (rect.width() > 0.0 && rect.height() > 0.0).then_some(rect)
}

fn apart(a: Rect, b: Rect) -> f64 {
    let across = (a.x0 - b.x1).max(b.x0 - a.x1).max(0.0);
    let down = (a.y0 - b.y1).max(b.y0 - a.y1).max(0.0);
    across.hypot(down)
}

impl Images {
    #[cfg(test)]
    pub fn is_full(&self) -> bool {
        self.full
    }

    pub(super) fn replay(
        &self,
        context: &mut RenderContext,
        place: Affine,
        shown: impl Fn(&Picture) -> bool,
    ) -> Option<Masks> {
        let mut masks = Masks::default();
        for step in &self.steps {
            context.set_transform(place);
            match step {
                Step::Rect(rect) => {
                    context.set_fill_rule(Fill::NonZero);
                    context.push_clip_rect(rect);
                }
                Step::Path(path, fill) => {
                    context.set_fill_rule(*fill);
                    context.push_clip_path(path);
                }
                Step::Unclip => context.pop_clip(),
                Step::Fade(opacity) => {
                    context.push_layer(None, None, Some(*opacity), None, None);
                }
                Step::Unfade => context.pop_layer(),
                Step::Draw(picture) => {
                    if shown(picture) {
                        paint(context, &mut masks, picture, place)?;
                    }
                }
            }
        }
        Some(masks)
    }

    pub(super) fn cover(
        &self,
        place: Affine,
        page: Rect,
        size: (usize, usize),
        figures: &[Figure],
        switched: &[usize],
    ) -> Option<Cover> {
        let mut areas = Vec::new();
        let mut unsure = figures.is_empty();
        let mut held = Vec::new();
        for (index, figure) in figures.iter().enumerate() {
            let rect = figure.rect;
            let rect = Rect::new(
                rect.x0 as f64,
                rect.y0 as f64,
                rect.x1 as f64,
                rect.y1 as f64,
            );
            let raster = figure.kind == FigureKind::Raster;
            let kept = raster != switched.contains(&index);
            areas.push((rect, kept));
            unsure |= raster && kept;
            if kept && !raster {
                held.extend(pixels(place, rect, size));
            }
        }
        if self.full && self.raster && unsure {
            return None;
        }
        let shown = |picture: &Picture| {
            let center = Rect::from_center_size(picture.seen.center(), (0.0, 0.0));
            let away = |rect: &Rect| (apart(*rect, picture.seen), apart(*rect, center));
            let owner = areas
                .iter()
                .map(|(rect, kept)| (away(rect), *kept))
                .filter(|(away, _)| away.0 <= BESIDE)
                .min_by(|(a, _), (b, _)| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            owner
                .is_none_or(|(_, kept)| kept)
                .then(|| pixels(place, picture.seen, size))
                .flatten()
        };
        let mut bounds: Option<Rect> = None;
        let mut drawn = false;
        for step in &self.steps {
            if let Step::Draw(picture) = step
                && let Some(rect) = shown(picture)
            {
                bounds = Some(bounds.map_or(rect, |old| old.union(rect)));
                drawn = true;
            }
        }
        for rect in &held {
            bounds = Some(bounds.map_or(*rect, |old| old.union(*rect)));
        }
        let Some(bounds) = bounds else {
            return Some(Cover::default());
        };
        let (x, y) = (bounds.x0 as usize, bounds.y0 as usize);
        let (width, height) = (bounds.width() as usize, bounds.height() as usize);
        let mut data = vec![0; width * height];
        if drawn {
            let place = Affine::translate((-bounds.x0, -bounds.y0)) * place;
            let mut context =
                RenderContext::new(u16::try_from(width).ok()?, u16::try_from(height).ok()?);
            context.set_aliasing_threshold(None);
            context.set_transform(place);
            context.push_clip_rect(&page);
            self.replay(&mut context, place, |picture| shown(picture).is_some())?;
            context.pop_clip();
            context.flush();
            let mut pixmap = Pixmap::new(width as u16, height as u16);
            context.render_with(
                &mut pixmap,
                &mut Resources::default(),
                RasterizerSettings {
                    target_init: TargetInit::Clear(TRANSPARENT),
                    ..Default::default()
                },
            );
            let pixels = pixmap.data_as_u8_slice().as_chunks::<4>().0;
            for (value, pixel) in data.iter_mut().zip(pixels) {
                *value = pixel[3];
            }
        }
        for rect in held {
            let (left, right) = (rect.x0 as usize - x, rect.x1 as usize - x);
            for row in rect.y0 as usize - y..rect.y1 as usize - y {
                data[row * width + left..row * width + right].fill(255);
            }
        }
        Some(Cover { x, y, width, data })
    }
}
