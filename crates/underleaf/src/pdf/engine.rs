use super::layout::{Raw, layout};
use super::links::{Destinations, links};
use super::pending::{Pending, Reply, pending};
use super::search::Query;
use super::{Bitmap, Error, Link, MAX_SIDE, Match, RenderRequest, Size};
use crate::page::{PageText, Rect};
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, TransformExt, interpret_page,
};
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::kurbo::{self, Affine, BezPath, Point, Shape};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{RenderCache, RenderSettings, render_into};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};

const STACK: usize = 8 << 20;

const SETTINGS: RenderSettings = RenderSettings {
    force_image_interpolation: false,
    aliasing_threshold: None,
    hinting: false,
    glyph_caching: false,
};

enum Read {
    Text(usize, Reply<Arc<PageText>>),
    Links(usize, Reply<Arc<Vec<Link>>>),
    Search(Query, Reply<Vec<Match>>),
}

pub(super) struct Handle {
    sizes: Vec<Size>,
    texts: Arc<Vec<OnceLock<Arc<PageText>>>>,
    renders: Sender<(RenderRequest, Reply<Bitmap>)>,
    reads: Sender<Read>,
}

impl Handle {
    pub fn new(bytes: Vec<u8>) -> Result<Self, Error> {
        let (opened, open) = pending();
        let (renders, render_queue) = channel();
        let (reads, read_queue) = channel();
        spawn("pdf-render", move || {
            let pdf = catch_unwind(|| Pdf::new(bytes)).unwrap_or(Err(LoadPdfError::Invalid));
            let pdf = match pdf {
                Ok(pdf) if !pdf.pages().is_empty() => Arc::new(pdf),
                Err(LoadPdfError::Decryption(_)) => return opened.send(Err(Error::Encrypted)),
                _ => return opened.send(Err(Error::Invalid)),
            };
            let sizes: Vec<Size> = pdf
                .pages()
                .iter()
                .map(|page| {
                    let (width, height) = page.render_dimensions();
                    Size { width, height }
                })
                .collect();
            let texts: Arc<Vec<_>> = Arc::new(sizes.iter().map(|_| OnceLock::new()).collect());
            opened.send(Ok((pdf.clone(), sizes, texts)));
            drop(opened);
            render_loop(&pdf, render_queue);
        })?;
        let (pdf, sizes, texts) = open.wait()?;
        let cache = texts.clone();
        spawn("pdf-read", move || read_loop(&pdf, &cache, read_queue))?;
        Ok(Self {
            sizes,
            texts,
            renders,
            reads,
        })
    }

    pub fn sizes(&self) -> &[Size] {
        &self.sizes
    }

    pub fn render(&self, request: RenderRequest) -> Pending<Bitmap> {
        let (reply, pending) = pending();
        let _ = self.renders.send((request, reply));
        pending
    }

    pub fn text(&self, page: usize) -> Pending<Arc<PageText>> {
        match self.texts.get(page) {
            None => Pending::done(Err(Error::Page)),
            Some(slot) => match slot.get() {
                Some(text) => Pending::done(Ok(text.clone())),
                None => {
                    let (reply, pending) = pending();
                    let _ = self.reads.send(Read::Text(page, reply));
                    pending
                }
            },
        }
    }

    pub fn links(&self, page: usize) -> Pending<Arc<Vec<Link>>> {
        let (reply, pending) = pending();
        let _ = self.reads.send(Read::Links(page, reply));
        pending
    }

    pub fn search(&self, query: &str) -> Pending<Vec<Match>> {
        let Some(query) = Query::new(query) else {
            return Pending::done(Ok(Vec::new()));
        };
        let (reply, pending) = pending();
        let _ = self.reads.send(Read::Search(query, reply));
        pending
    }
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) -> Result<(), Error> {
    std::thread::Builder::new()
        .name(name.into())
        .stack_size(STACK)
        .spawn(body)?;
    Ok(())
}

fn render_loop(pdf: &Pdf, queue: Receiver<(RenderRequest, Reply<Bitmap>)>) {
    let mut cache = RenderCache::new();
    while let Ok((request, reply)) = queue.recv() {
        if reply.cancelled() {
            continue;
        }
        match catch_unwind(AssertUnwindSafe(|| render(pdf, &cache, &request))) {
            Ok(result) => reply.send(result),
            Err(_) => {
                cache = RenderCache::new();
                reply.send(Err(Error::Invalid));
            }
        }
    }
}

fn read_loop(pdf: &Pdf, texts: &[OnceLock<Arc<PageText>>], queue: Receiver<Read>) {
    let mut reader = Reader::default();
    while let Ok(read) = queue.recv() {
        match read {
            Read::Text(page, reply) if !reply.cancelled() => {
                reply.send(attempt(&mut reader, |reader| {
                    page_text(pdf, reader, texts, page)
                }));
            }
            Read::Links(page, reply) if !reply.cancelled() => {
                reply.send(attempt(&mut reader, |reader| page_links(pdf, reader, page)));
            }
            Read::Search(query, reply) => {
                let mut found = Vec::new();
                for page in 0..texts.len() {
                    if reply.cancelled() {
                        break;
                    }
                    if let Ok(text) = attempt(&mut reader, |reader| {
                        page_text(pdf, reader, texts, page)
                    }) {
                        found.extend(query.find(page, &text));
                    }
                }
                reply.send(Ok(found));
            }
            _ => {}
        }
    }
}

fn attempt<'a, T>(
    reader: &mut Reader<'a>,
    work: impl FnOnce(&mut Reader<'a>) -> Result<T, Error>,
) -> Result<T, Error> {
    catch_unwind(AssertUnwindSafe(|| work(reader))).unwrap_or_else(|_| {
        *reader = Reader::default();
        Err(Error::Invalid)
    })
}

fn page_text<'a>(
    pdf: &'a Pdf,
    reader: &mut Reader<'a>,
    texts: &[OnceLock<Arc<PageText>>],
    page: usize,
) -> Result<Arc<PageText>, Error> {
    let slot = texts.get(page).ok_or(Error::Page)?;
    if let Some(text) = slot.get() {
        return Ok(text.clone());
    }
    let text = Arc::new(text(pdf, reader, page)?);
    Ok(slot.get_or_init(|| text).clone())
}

fn page_links<'a>(
    pdf: &'a Pdf,
    reader: &mut Reader<'a>,
    index: usize,
) -> Result<Arc<Vec<Link>>, Error> {
    let page = pdf.pages().get(index).ok_or(Error::Page)?;
    if let Some(found) = reader.links.get(&index) {
        return Ok(found.clone());
    }
    let destinations = reader
        .destinations
        .get_or_insert_with(|| Destinations::new(pdf));
    let found = Arc::new(links(pdf, destinations, page));
    reader.links.insert(index, found.clone());
    Ok(found)
}

fn region(size: (f32, f32), request: &RenderRequest) -> Result<(u32, u32, u32, u32), Error> {
    let scale = request.scale;
    if !scale.is_finite() || scale <= 0.0 {
        return Err(Error::Size);
    }
    let whole = |points: f32| ((points * scale - 0.01).ceil() as u32).max(1);
    let (width, height) = (whole(size.0), whole(size.1));
    let (x0, y0, x1, y1) = match request.clip {
        None => (0, 0, width, height),
        Some(clip) => {
            let low = |points: f32| (points * scale + 0.01).floor().max(0.0) as u32;
            let high = |points: f32| (points * scale - 0.01).ceil().max(0.0) as u32;
            let x0 = low(clip.x0).min(width - 1);
            let y0 = low(clip.y0).min(height - 1);
            (
                x0,
                y0,
                high(clip.x1).clamp(x0 + 1, width),
                high(clip.y1).clamp(y0 + 1, height),
            )
        }
    };
    if x1 - x0 > MAX_SIDE || y1 - y0 > MAX_SIDE {
        return Err(Error::Size);
    }
    Ok((x0, y0, x1 - x0, y1 - y0))
}

fn render<'a>(
    pdf: &'a Pdf,
    cache: &RenderCache<'a>,
    request: &RenderRequest,
) -> Result<Bitmap, Error> {
    let page = pdf.pages().get(request.page).ok_or(Error::Page)?;
    let (x, y, width, height) = region(page.render_dimensions(), request)?;
    let scale = request.scale as f64;
    let mut context = RenderContext::new(width as u16, height as u16);
    let transform = Affine::translate((-(x as f64), -(y as f64)))
        * Affine::scale(scale)
        * page.initial_transform(true).to_kurbo();
    render_into(
        page,
        cache,
        &InterpreterSettings::default(),
        &SETTINGS,
        &mut context,
        transform,
    );
    context.flush();
    let mut pixmap = Pixmap::new(width as u16, height as u16);
    context.render_with(
        &mut pixmap,
        &mut Resources::default(),
        RasterizerSettings {
            target_init: TargetInit::Clear(WHITE),
            ..Default::default()
        },
    );
    let mut bgra = pixmap.data_as_u8_slice().to_vec();
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    let point = |pixels: u32| pixels as f32 / request.scale;
    Ok(Bitmap {
        width,
        height,
        bgra,
        rect: Rect {
            x0: point(x),
            y0: point(y),
            x1: point(x + width),
            y1: point(y + height),
        },
    })
}

#[derive(Default)]
struct Reader<'a> {
    cache: InterpreterCache<'a>,
    inks: HashMap<u128, Option<(f32, f32)>>,
    destinations: Option<Destinations>,
    links: HashMap<usize, Arc<Vec<Link>>>,
}

fn text<'a>(pdf: &'a Pdf, reader: &mut Reader<'a>, page: usize) -> Result<PageText, Error> {
    let page = pdf.pages().get(page).ok_or(Error::Page)?;
    let (width, height) = page.render_dimensions();
    let mut context = Context::new(
        page.initial_transform(true).to_kurbo(),
        kurbo::Rect::new(0.0, 0.0, width as f64, height as f64),
        &reader.cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut collector = Collector {
        width,
        height,
        inks: &mut reader.inks,
        raws: Vec::new(),
        order: 0,
    };
    interpret_page(page, &mut context, &mut collector);
    Ok(layout(width, height, &collector.raws))
}

struct Collector<'r> {
    width: f32,
    height: f32,
    inks: &'r mut HashMap<u128, Option<(f32, f32)>>,
    raws: Vec<Raw>,
    order: u32,
}

impl Collector<'_> {
    fn ink(&mut self, glyph: &Glyph<'_>) -> Option<(f32, f32)> {
        let Glyph::Outline(outline) = glyph else {
            return None;
        };
        *self
            .inks
            .entry(outline.identifier().cache_key())
            .or_insert_with(|| {
                let path = outline.outline();
                if path.elements().is_empty() {
                    return None;
                }
                let bounds = path.bounding_box();
                let (bottom, top) = (bounds.y0 as f32 / 1000.0, bounds.y1 as f32 / 1000.0);
                (top > 1.05 || bottom < -0.45).then_some((top, bottom))
            })
    }
}

fn unicode(glyph: &Glyph<'_>) -> String {
    let mut text = match glyph.as_unicode() {
        Some(BfString::Char(c)) => c.to_string(),
        Some(BfString::String(text)) => text,
        None => String::new(),
    };
    text.retain(|c| !matches!(c, '\u{fe00}'..='\u{fe0f}'));
    text
}

impl<'a> Device<'a> for Collector<'_> {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for glyph in run.glyphs() {
            let order = self.order;
            self.order += 1;
            let transform = props.transform * glyph.transform();
            let advance = match &**glyph {
                Glyph::Outline(outline) => outline.advance_width(),
                Glyph::Type3(glyph) => glyph.advance_width(),
            };
            let origin = transform * Point::ZERO;
            let along = transform * Point::new(1000.0, 0.0) - origin;
            let up = transform * Point::new(0.0, 1000.0) - origin;
            let (em, size) = (along.hypot(), up.hypot());
            if !(em > 0.0 && size > 0.0 && origin.is_finite()) {
                continue;
            }
            let (x, y) = (origin.x as f32, origin.y as f32);
            if x < -1.0 || y < -1.0 || x > self.width + 1.0 || y > self.height + 1.0 {
                continue;
            }
            let size = size as f32;
            let width = advance.unwrap_or(0.0).abs() * em as f32 / 1000.0;
            let ink = self.ink(glyph).map(|(top, bottom)| (top * size, bottom * size));
            self.raws.push(Raw {
                text: unicode(glyph),
                x,
                y,
                advance: if width > 0.0 { width } else { 0.1 * size },
                size,
                cos: (along.x / em) as f32,
                sin: (along.y / em) as f32,
                ink,
                order,
            });
        }
    }
}
