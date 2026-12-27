use super::figures::Sketch;
use super::layout::{Raw, layout};
use super::links::{Destinations, links};
use super::pending::{Pending, Reply, pending};
use super::search::Query;
use super::{Bitmap, Error, Figure, Link, MAX_PIXELS, MAX_SIDE, Match, RenderRequest, Size, Theme};
use crate::page::{PageText, Rect};
use crate::recolor::{Images, darken};
use crate::shield;
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, TransformExt, interpret_page,
};
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::kurbo::{self, Affine, BezPath, Point, Shape, Vec2};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::peniko::ImageAlphaType;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{RenderCache, RenderSettings, render_into};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

const STACK: usize = 8 << 20;
const RENDERERS: usize = 2;
const TAIL: usize = 1024;
const ROUND: f64 = 1e-3;
const RECENT: usize = 6;

const SETTINGS: RenderSettings = RenderSettings {
    force_image_interpolation: false,
    aliasing_threshold: None,
    hinting: false,
    glyph_caching: false,
};

enum Read {
    Text(usize, Reply<Arc<PageText>>),
    Links(usize, Reply<Arc<Vec<Link>>>),
    Figures(usize, Reply<Arc<Vec<Figure>>>),
    Search(Query, Reply<Vec<Match>>),
}

type Slots<T> = Vec<OnceLock<Arc<T>>>;

struct Pages {
    texts: Slots<PageText>,
    links: Slots<Vec<Link>>,
    figures: Slots<Vec<Figure>>,
    recent: Recent,
}

struct Drawing {
    figures: Arc<Vec<Figure>>,
    images: Images,
}

type Slot = Arc<OnceLock<Arc<Drawing>>>;

#[derive(Default)]
struct Recent(Mutex<VecDeque<(usize, Slot)>>);

impl Recent {
    fn slot(&self, page: usize) -> Slot {
        let mut pages = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let found = pages.iter().position(|(at, _)| *at == page);
        let slot = found.and_then(|at| pages.remove(at));
        let (_, slot) = slot.unwrap_or_default();
        pages.push_front((page, slot.clone()));
        pages.truncate(RECENT);
        slot
    }
}

fn slots<T>(count: usize) -> Slots<T> {
    (0..count).map(|_| OnceLock::new()).collect()
}

pub(super) struct Handle {
    sizes: Vec<Size>,
    pages: Arc<Pages>,
    renders: Sender<(RenderRequest, Reply<Bitmap>)>,
    reads: Sender<Read>,
    #[cfg(test)]
    alive: std::sync::Weak<Pdf>,
}

impl Handle {
    pub fn new(bytes: Vec<u8>) -> Result<Self, Error> {
        let tail = &bytes[bytes.len().saturating_sub(TAIL)..];
        if !tail.windows(5).any(|w| w == b"%%EOF") {
            return Err(Error::Invalid);
        }
        let (opened, open) = pending();
        let (renders, render_queue) = channel();
        let (reads, read_queue) = channel();
        spawn("pdf-read", move || {
            let pdf = shield::run(|| Pdf::new(bytes)).unwrap_or(Err(LoadPdfError::Invalid));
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
            let pages = Arc::new(Pages {
                texts: slots(sizes.len()),
                links: slots(sizes.len()),
                figures: slots(sizes.len()),
                recent: Recent::default(),
            });
            opened.send(Ok((pdf.clone(), sizes, pages.clone())));
            drop(opened);
            read_loop(&pdf, &pages, read_queue);
        })?;
        let (pdf, sizes, pages) = open.wait()?;
        let queue = Arc::new(Mutex::new(render_queue));
        for _ in 0..RENDERERS {
            let (pdf, pages, queue) = (pdf.clone(), pages.clone(), queue.clone());
            spawn("pdf-render", move || render_loop(&pdf, &pages, &queue))?;
        }
        Ok(Self {
            sizes,
            pages,
            renders,
            reads,
            #[cfg(test)]
            alive: Arc::downgrade(&pdf),
        })
    }

    #[cfg(test)]
    pub fn heavy(&self) -> usize {
        self.pages.recent.0.lock().unwrap().len()
    }

    #[cfg(test)]
    pub fn alive(&self) -> std::sync::Weak<Pdf> {
        self.alive.clone()
    }

    pub fn sizes(&self) -> &[Size] {
        &self.sizes
    }

    pub fn render(&self, request: RenderRequest) -> Pending<Bitmap> {
        let (reply, pending) = pending();
        let _ = self.renders.send((request, reply));
        pending
    }

    fn read<T>(
        &self,
        slots: &Slots<T>,
        page: usize,
        ask: fn(usize, Reply<Arc<T>>) -> Read,
    ) -> Pending<Arc<T>> {
        let Some(slot) = slots.get(page) else {
            return Pending::done(Err(Error::Page));
        };
        if let Some(found) = slot.get() {
            return Pending::done(Ok(found.clone()));
        }
        let (reply, pending) = pending();
        let _ = self.reads.send(ask(page, reply));
        pending
    }

    pub fn text(&self, page: usize) -> Pending<Arc<PageText>> {
        self.read(&self.pages.texts, page, Read::Text)
    }

    pub fn links(&self, page: usize) -> Pending<Arc<Vec<Link>>> {
        self.read(&self.pages.links, page, Read::Links)
    }

    pub fn figures(&self, page: usize) -> Pending<Arc<Vec<Figure>>> {
        self.read(&self.pages.figures, page, Read::Figures)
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
        .spawn(move || shield::run(body))?;
    Ok(())
}

fn render_loop(pdf: &Pdf, pages: &Pages, queue: &Mutex<Receiver<(RenderRequest, Reply<Bitmap>)>>) {
    let mut cache = RenderCache::new();
    let mut walks = InterpreterCache::new();
    let next = || queue.lock().ok()?.recv().ok();
    while let Some((request, reply)) = next() {
        if reply.cancelled() {
            continue;
        }
        match shield::run(|| render(pdf, &cache, pages, &mut walks, &request)) {
            Some(result) => reply.send(result),
            None => {
                cache = RenderCache::new();
                walks = InterpreterCache::new();
                reply.send(Err(Error::Invalid));
            }
        }
    }
}

fn read_loop(pdf: &Pdf, pages: &Pages, queue: Receiver<Read>) {
    let mut reader = Reader::default();
    while let Ok(read) = queue.recv() {
        match read {
            Read::Text(page, reply) if !reply.cancelled() => {
                reply.send(cached(pdf, &mut reader, &pages.texts, page, text));
            }
            Read::Links(page, reply) if !reply.cancelled() => {
                reply.send(cached(pdf, &mut reader, &pages.links, page, page_links));
            }
            Read::Figures(page, reply) if !reply.cancelled() => {
                let found = match pages.figures.get(page).and_then(OnceLock::get) {
                    Some(found) => Ok(found.clone()),
                    None => drawing(pdf, &mut reader.cache, pages, page)
                        .map(|found| found.figures.clone()),
                };
                reply.send(found);
            }
            Read::Search(query, reply) => {
                let mut found = Vec::new();
                for page in 0..pages.texts.len() {
                    if reply.cancelled() {
                        break;
                    }
                    if let Ok(text) = cached(pdf, &mut reader, &pages.texts, page, text) {
                        found.extend(query.find(page, &text));
                    }
                }
                reply.send(Ok(found));
            }
            _ => {}
        }
    }
}

fn cached<'a, T>(
    pdf: &'a Pdf,
    reader: &mut Reader<'a>,
    slots: &Slots<T>,
    index: usize,
    work: fn(&'a Pdf, &mut Reader<'a>, &'a Page<'a>) -> T,
) -> Result<Arc<T>, Error> {
    let slot = slots.get(index).ok_or(Error::Page)?;
    if let Some(found) = slot.get() {
        return Ok(found.clone());
    }
    let page = pdf.pages().get(index).ok_or(Error::Page)?;
    match shield::run(|| slot.get_or_init(|| Arc::new(work(pdf, reader, page)))) {
        Some(found) => Ok(found.clone()),
        None => {
            *reader = Reader::default();
            Err(Error::Invalid)
        }
    }
}

fn page_links<'a>(pdf: &'a Pdf, reader: &mut Reader<'a>, page: &'a Page<'a>) -> Vec<Link> {
    let destinations = reader
        .destinations
        .get_or_insert_with(|| Destinations::new(pdf));
    links(pdf, destinations, page)
}

fn drawing<'a>(
    pdf: &'a Pdf,
    cache: &mut InterpreterCache<'a>,
    pages: &Pages,
    index: usize,
) -> Result<Arc<Drawing>, Error> {
    let page = pdf.pages().get(index).ok_or(Error::Page)?;
    let slot = pages.recent.slot(index);
    let work = || Arc::new(sketch(page, cache, pdf.pages().len() == 1));
    let Some(found) = shield::run(|| slot.get_or_init(work).clone()) else {
        *cache = InterpreterCache::new();
        return Err(Error::Invalid);
    };
    if let Some(figures) = pages.figures.get(index) {
        figures.get_or_init(|| found.figures.clone());
    }
    Ok(found)
}

#[cfg(test)]
thread_local! {
    static BROKEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn sketch<'a>(page: &'a Page<'a>, cache: &InterpreterCache<'a>, alone: bool) -> Drawing {
    #[cfg(test)]
    assert!(!BROKEN.get());
    let (width, height) = page.render_dimensions();
    let mut sketch = Sketch::new(width, height, alone);
    walk(page, cache, &mut sketch);
    let images = std::mem::take(&mut sketch.images).finish();
    Drawing {
        figures: Arc::new(sketch.finish()),
        images,
    }
}

fn walk<'a>(page: &'a Page<'a>, cache: &InterpreterCache<'a>, device: &mut impl Device<'a>) {
    let (width, height) = page.render_dimensions();
    let mut context = Context::new(
        page.initial_transform(true).to_kurbo(),
        kurbo::Rect::new(0.0, 0.0, width as f64, height as f64),
        cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    interpret_page(page, &mut context, device);
}

fn region(size: (f32, f32), request: &RenderRequest) -> Result<(u32, u32, u32, u32), Error> {
    let scale = request.scale as f64;
    if !scale.is_finite() || scale <= 0.0 {
        return Err(Error::Size);
    }
    let low = |points: f32| (points as f64 * scale + ROUND).floor();
    let high = |points: f32| (points as f64 * scale - ROUND).ceil();
    let (width, height) = (high(size.0).max(1.0), high(size.1).max(1.0));
    let (x0, y0, x1, y1) = match request.clip {
        None => (0.0, 0.0, width, height),
        Some(clip) => {
            if ![clip.x0, clip.y0, clip.x1, clip.y1]
                .iter()
                .all(|v| v.is_finite())
            {
                return Err(Error::Size);
            }
            let x0 = low(clip.x0).clamp(0.0, width - 1.0);
            let y0 = low(clip.y0).clamp(0.0, height - 1.0);
            let x1 = high(clip.x1).clamp(x0 + 1.0, width);
            let y1 = high(clip.y1).clamp(y0 + 1.0, height);
            (x0, y0, x1, y1)
        }
    };
    let (wide, tall) = (x1 - x0, y1 - y0);
    let side = MAX_SIDE as f64;
    if !(wide <= side && tall <= side && wide * tall <= MAX_PIXELS as f64)
        || x1.max(y1) > u32::MAX as f64
    {
        return Err(Error::Size);
    }
    Ok((x0 as u32, y0 as u32, wide as u32, tall as u32))
}

fn render<'a>(
    pdf: &'a Pdf,
    cache: &RenderCache<'a>,
    pages: &Pages,
    walks: &mut InterpreterCache<'a>,
    request: &RenderRequest,
) -> Result<Bitmap, Error> {
    let page = pdf.pages().get(request.page).ok_or(Error::Page)?;
    let (x, y, width, height) = region(page.render_dimensions(), request)?;
    let scale = request.scale as f64;
    let mut context = RenderContext::new(width as u16, height as u16);
    let place = Affine::translate((-(x as f64), -(y as f64))) * Affine::scale(scale);
    let transform = place * page.initial_transform(true).to_kurbo();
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
    drop(context);
    let mut bgra = pixmap.take_rgba8(ImageAlphaType::AlphaPremultiplied);
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    let point = |pixels: u32| pixels as f32 / request.scale;
    let mut bitmap = Bitmap {
        width,
        height,
        bgra,
        rect: Rect {
            x0: point(x),
            y0: point(y),
            x1: point(x + width),
            y1: point(y + height),
        },
    };
    if let Theme::Dark(palette) = &request.theme {
        let drawing = drawing(pdf, walks, pages, request.page)?;
        let (wide, tall) = page.render_dimensions();
        darken(
            &mut bitmap,
            place,
            kurbo::Rect::new(0.0, 0.0, wide as f64, tall as f64),
            &drawing.images,
            &drawing.figures,
            palette,
        );
    }
    Ok(bitmap)
}

#[derive(Default)]
struct Reader<'a> {
    cache: InterpreterCache<'a>,
    inks: HashMap<u128, Option<(f32, f32)>>,
    destinations: Option<Destinations>,
}

fn text<'a>(_: &'a Pdf, reader: &mut Reader<'a>, page: &'a Page<'a>) -> PageText {
    let (width, height) = page.render_dimensions();
    let mut collector = Collector {
        width,
        height,
        inks: &mut reader.inks,
        raws: Vec::new(),
        order: 0,
        filled: None,
        clips: Vec::new(),
    };
    walk(page, &reader.cache, &mut collector);
    layout(width, height, &collector.raws)
}

struct Collector<'r> {
    width: f32,
    height: f32,
    inks: &'r mut HashMap<u128, Option<(f32, f32)>>,
    raws: Vec<Raw>,
    order: u32,
    filled: Option<(usize, [f64; 6])>,
    clips: Vec<kurbo::Rect>,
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
                (top > bottom && (top > 1.05 || bottom < -0.45)).then_some((top, bottom))
            })
    }

    fn hidden(
        &self,
        origin: Point,
        along: Vec2,
        up: Vec2,
        reach: f64,
        ink: Option<(f32, f32)>,
    ) -> bool {
        let Some(clip) = self.clips.last() else {
            return false;
        };
        let (top, bottom) =
            ink.map_or((1.5, -0.5), |(top, bottom)| (top.max(1.5), bottom.min(-0.5)));
        let seen = [(0.0, bottom), (0.0, top), (reach, bottom), (reach, top)]
            .iter()
            .fold(kurbo::Rect::from_points(origin, origin), |seen, &(a, b)| {
                seen.union_pt(origin + along * a + up * f64::from(b))
            });
        !seen.overlaps(clip.inflate(1.0, 1.0))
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
    fn push_clip_path(&mut self, clip: &ClipPath) {
        let rect = clip.path.bounding_box();
        let rect = self.clips.last().map_or(rect, |outer| rect.intersect(*outer));
        self.clips.push(rect);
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
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {
        self.clips.pop();
    }
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        let first = run.glyphs().first();
        let place = first.map(|g| {
            (
                run.glyphs().len(),
                (props.transform * g.transform()).as_coeffs(),
            )
        });
        match mode {
            DrawMode::Fill(_) => self.filled = place,
            DrawMode::Stroke(_) if self.filled.take() == place => return,
            _ => {}
        }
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
            if !(em > 0.0 && size > 0.0 && em.is_finite() && size.is_finite() && origin.is_finite())
            {
                continue;
            }
            let (x, y) = (origin.x as f32, origin.y as f32);
            if x < -1.0 || y < -1.0 || x > self.width + 1.0 || y > self.height + 1.0 {
                continue;
            }
            let size = size as f32;
            let advance = advance.filter(|a| a.is_finite()).unwrap_or(0.0).abs();
            let width = advance * em as f32 / 1000.0;
            let ink = self.ink(glyph);
            if self.hidden(origin, along, up, f64::from(advance) / 1000.0, ink) {
                continue;
            }
            let ink = ink.map(|(top, bottom)| (top * size, bottom * size));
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

#[cfg(test)]
mod tests {
    use super::super::tests::{PAGES, assemble, stream};
    use super::*;
    use std::process::{Command, exit};

    #[test]
    fn the_bytes_of_the_masks_of_a_page_are_bounded() {
        let image = |extra: &str| {
            format!(
                "<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /Filter /ASCIIHexDecode {extra} /Length 9 >>\n\
                 stream\n10203040>\nendstream"
            )
        };
        let bytes = assemble(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            PAGES,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Resources << /XObject << /X 5 0 R >> >> >>",
            &stream("q 90 0 0 90 9 9 cm /X Do Q"),
            &image("/SMask 6 0 R"),
            &image(""),
        ]);
        let pdf = Pdf::new(bytes).unwrap();
        for (spare, full) in [(4, false), (3, true)] {
            let mut sketch = Sketch::new(200.0, 200.0, false);
            sketch.images.spend(spare);
            walk(&pdf.pages()[0], &InterpreterCache::new(), &mut sketch);
            assert_eq!(std::mem::take(&mut sketch.images).finish().is_full(), full);
        }
    }

    #[test]
    fn a_dark_page_whose_sketch_fails_is_an_error() {
        let bytes = assemble(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            PAGES,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>",
            &stream("0 0 1 rg 20 20 100 100 re f"),
        ]);
        let pdf = Pdf::new(bytes).unwrap();
        let pages = Pages {
            texts: slots(1),
            links: slots(1),
            figures: slots(1),
            recent: Recent::default(),
        };
        let (cache, mut walks) = (RenderCache::new(), InterpreterCache::new());
        let ask = |theme: Theme| RenderRequest {
            theme,
            ..Default::default()
        };
        let dark = || Theme::Dark(Default::default());
        BROKEN.set(true);
        let light = render(&pdf, &cache, &pages, &mut walks, &ask(Theme::Light));
        let failed = render(&pdf, &cache, &pages, &mut walks, &ask(dark()));
        BROKEN.set(false);
        assert!(light.is_ok());
        assert!(matches!(failed, Err(Error::Invalid)), "{failed:?}");
        assert!(render(&pdf, &cache, &pages, &mut walks, &ask(dark())).is_ok());
    }

    #[test]
    fn a_panic_in_the_module_does_not_close_the_editor() {
        if std::env::var_os("UNDERLEAF_PDF_CHILD").is_none() {
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "pdf::engine::tests::a_panic_in_the_module_does_not_close_the_editor",
                    "--exact",
                    "--test-threads=1",
                ])
                .env("UNDERLEAF_PDF_CHILD", "1")
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(8));
            return;
        }
        std::panic::set_hook(Box::new(|_| exit(7)));
        shield::install(|_| {});
        let bytes = assemble(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            PAGES,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>",
        ]);
        let pdf = Pdf::new(bytes).unwrap();
        let slots = slots(1);
        let mut reader = Reader::default();
        let failed = cached(&pdf, &mut reader, &slots, 0, |_, _, _| -> u32 { panic!() });
        assert!(matches!(failed, Err(Error::Invalid)));
        assert_eq!(
            *cached(&pdf, &mut reader, &slots, 0, |_, _, _| 3).unwrap(),
            3
        );
        let (kept, end) = channel::<()>();
        spawn("pdf-test", move || {
            let _kept = kept;
            panic!()
        })
        .unwrap();
        assert!(end.recv().is_err());
        exit(8);
    }
}
