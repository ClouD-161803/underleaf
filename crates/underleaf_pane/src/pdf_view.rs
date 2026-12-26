use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use gpui::{
    App, BorderStyle, Bounds, ClipboardItem, ContentMask, Context, Corners, Entity, EventEmitter, FocusHandle, Focusable,
    MouseButton, MouseDownEvent, PaintQuad, PinchEvent, Pixels, Point, Render, RenderImage, ScrollDelta,
    ScrollEvent, Subscription, Task, TaskExt as _, TouchPhase, WeakEntity, Window, canvas, fill, outline,
    point, px, size,
};
use image::{Frame, RgbaImage};
use ui::{ButtonLike, ButtonStyle, CommonAnimationExt as _, TintColor, Tooltip, prelude::*};
use underleaf::{
    page::{PageText, Rect},
    pdf::{Bitmap, RenderRequest, Target},
    synctex::{At, Spot},
    view::{Command, CommandOutcome, Link, LinkTarget, Mode, PageSource, Place, View, VisiblePage},
};
use util::ResultExt as _;
use workspace::{
    Workspace,
    item::{Item, ItemEvent},
};

use crate::{
    FitPage, FitText, Jump, Motion, Recompile, open_origin,
    paper::{BuildState, Paper, PaperEvent},
    text,
};

const SETTLE: Duration = Duration::from_millis(150);
const SAVE_PLACE: Duration = Duration::from_millis(500);
const LINE: Pixels = px(20.0);
const MAX_SIDE: f32 = 3600.0;
const WHEEL_ZOOM: f32 = 0.004;

#[derive(Clone, Copy, PartialEq)]
struct Want {
    revision: usize,
    scale: f32,
    clip: Option<Rect>,
}

struct Shown {
    image: Arc<RenderImage>,
    rect: Rect,
    want: Want,
}

struct Rendering {
    want: Want,
    _task: Task<()>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Slot {
    page: usize,
    detail: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Gesture {
    Scroll,
    Zoom,
}

struct Text {
    revision: usize,
    text: Arc<PageText>,
}

#[derive(Default)]
struct Texts(Vec<Option<Text>>);

impl PageSource for Texts {
    fn page_count(&self) -> usize {
        self.0.len()
    }

    fn page_text(&self, page: usize) -> Option<&PageText> {
        Some(&self.0.get(page)?.as_ref()?.text)
    }
}

enum Waiting {
    Command(Command),
    Arrive(Spot),
}

struct Frames {
    pages: Vec<Bounds<Pixels>>,
    images: Vec<(Arc<RenderImage>, Bounds<Pixels>)>,
    marks: Vec<PaintQuad>,
}

pub enum PdfViewEvent {
    TitleChanged,
    PlaceChanged,
}

pub struct PdfView {
    paper: Entity<Paper>,
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    view: View,
    bounds: Bounds<Pixels>,
    shown: HashMap<Slot, Shown>,
    rendering: HashMap<Slot, Rendering>,
    texts: Texts,
    text_tasks: HashMap<usize, Task<()>>,
    link_task: Option<Task<()>>,
    waiting: Option<Waiting>,
    gesture: Option<Gesture>,
    settle: Option<Task<()>>,
    save_place: Option<Task<()>>,
    _paper: Subscription,
}

impl PdfView {
    pub fn new(
        paper: Entity<Paper>,
        place: Option<Place>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe_in(&paper, window, Self::paper_changed);
        let mut this = Self {
            paper,
            workspace,
            focus_handle: cx.focus_handle(),
            view: View::new(Vec::new()),
            bounds: Bounds::default(),
            shown: HashMap::new(),
            rendering: HashMap::new(),
            texts: Texts::default(),
            text_tasks: HashMap::new(),
            link_task: None,
            waiting: None,
            gesture: None,
            settle: None,
            save_place: None,
            _paper: subscription,
        };
        this.load(cx);
        if let Some(place) = place {
            this.view.viewport_mut().restore(place);
        }
        this
    }

    pub fn paper(&self) -> &Entity<Paper> {
        &self.paper
    }

    pub fn place(&self) -> Place {
        self.view.viewport().place()
    }

    pub fn set_paper(&mut self, paper: Entity<Paper>, window: &mut Window, cx: &mut Context<Self>) {
        if self.paper == paper {
            return;
        }
        self._paper = cx.subscribe_in(&paper, window, Self::paper_changed);
        self.paper = paper;
        self.view = View::new(Vec::new());
        self.texts = Texts::default();
        self.waiting = None;
        self.rendering.clear();
        for (_, shown) in self.shown.drain() {
            window.drop_image(shown.image).log_err();
        }
        self.load(cx);
        cx.emit(PdfViewEvent::TitleChanged);
        cx.notify();
    }

    pub fn show(&mut self, spot: Spot, text: Arc<PageText>, cx: &mut Context<Self>) {
        let revision = self.revision(cx);
        if let Some(slot) = self.texts.0.get_mut(spot.page) {
            *slot = Some(Text { revision, text });
        }
        self.arrive(spot, cx);
    }

    fn arrive(&mut self, spot: Spot, cx: &mut Context<Self>) {
        let outcome =
            self.view
                .arrive_from_source(spot.page, spot.glyph, spot.rect, true, &self.texts);
        self.finish(outcome, Waiting::Arrive(spot), cx);
    }

    fn motion(&mut self, motion: &Motion, _: &mut Window, cx: &mut Context<Self>) {
        self.run(motion.command(), cx);
    }

    fn run(&mut self, command: Command, cx: &mut Context<Self>) {
        let outcome = self.view.run(command, &self.texts);
        self.finish(outcome, Waiting::Command(command), cx);
    }

    fn finish(&mut self, outcome: CommandOutcome, waiting: Waiting, cx: &mut Context<Self>) {
        self.waiting = None;
        match outcome {
            CommandOutcome::Done => {}
            CommandOutcome::Yank(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            CommandOutcome::OpenUri(uri) => cx.open_url(&uri),
            CommandOutcome::NeedPage(page) => {
                self.waiting = Some(waiting);
                self.request_text(page, cx);
            }
            CommandOutcome::NeedLinks(page) => {
                self.waiting = Some(waiting);
                self.request_links(page, cx);
            }
        }
        self.place_changed(cx);
        cx.notify();
    }

    fn resume(&mut self, cx: &mut Context<Self>) {
        match self.waiting.take() {
            Some(Waiting::Command(command)) => self.run(command, cx),
            Some(Waiting::Arrive(spot)) => self.arrive(spot, cx),
            None => {}
        }
        cx.notify();
    }

    fn revision(&self, cx: &App) -> usize {
        self.paper.read(cx).pdf().map_or(0, |pdf| pdf.revision)
    }

    #[cfg(test)]
    pub fn is_sharp(&self) -> bool {
        self.rendering.is_empty() && !self.shown.is_empty()
    }

    pub fn current_page(&self) -> Option<usize> {
        if let Some(caret) = self.view.caret() {
            return Some(caret.page);
        }
        let viewport = self.view.viewport();
        viewport
            .hit(0.0, viewport.window_size().height / 2.0)
            .map(|hit| hit.page)
    }

    fn paper_changed(
        &mut self,
        _: &Entity<Paper>,
        event: &PaperEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let PaperEvent::Loaded = event {
            self.load(cx);
        }
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.text_tasks.clear();
        let Some(pdf) = self.paper.read(cx).pdf() else {
            return;
        };
        let pages = pdf.document.page_count();
        self.view.set_pages(
            (0..pages)
                .map(|page| pdf.document.page_size(page))
                .map(|size| (size.width, size.height).into())
                .collect(),
        );
        if let Some((left, right)) = pdf.text_box {
            self.view.viewport_mut().set_text_box(left, right);
        }
        self.texts.0.resize_with(pages, || None);
    }

    fn want(&self, page: &VisiblePage, scale_factor: f32, revision: usize) -> (Want, Option<Want>) {
        let viewport = self.view.viewport();
        let full = viewport.scale() * scale_factor;
        let side = viewport
            .page_size(page.page)
            .map_or(1.0, |size| size.width.max(size.height));
        let most = MAX_SIDE / side;
        let base = Want {
            revision,
            scale: full.min(most),
            clip: None,
        };
        let detail = (full > most).then_some(Want {
            revision,
            scale: full,
            clip: Some(page.visible),
        });
        (base, detail)
    }

    fn layout(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Frames {
        self.bounds = bounds;
        self.view
            .viewport_mut()
            .set_window(bounds.size.width.into(), bounds.size.height.into());
        let scale_factor = window.scale_factor();
        let visible = self.view.viewport().visible();
        let mut frames = Frames {
            pages: Vec::new(),
            images: Vec::new(),
            marks: Vec::new(),
        };
        let Some(revision) = self.paper.read(cx).pdf().map(|pdf| pdf.revision) else {
            return frames;
        };
        let mut wanted = HashSet::new();
        for page in &visible {
            let (base, detail) = self.want(page, scale_factor, revision);
            let slot = Slot {
                page: page.page,
                detail: false,
            };
            wanted.insert(slot);
            self.request(slot, base, cx);
            if let Some(detail) = detail {
                let slot = Slot {
                    detail: true,
                    ..slot
                };
                wanted.insert(slot);
                self.request(slot, detail, cx);
            }
            self.request_text(page.page, cx);
        }
        let around = [
            visible.first().and_then(|page| page.page.checked_sub(1)),
            visible.last().map(|page| page.page + 1),
        ];
        for page in around.into_iter().flatten() {
            if page < self.texts.0.len() {
                let slot = Slot {
                    page,
                    detail: false,
                };
                let page = VisiblePage {
                    page,
                    ..VisiblePage::default()
                };
                wanted.insert(slot);
                self.request(slot, self.want(&page, scale_factor, revision).0, cx);
            }
        }
        self.rendering.retain(|slot, _| wanted.contains(slot));
        let stale: Vec<Slot> = self
            .shown
            .keys()
            .filter(|slot| !wanted.contains(slot))
            .copied()
            .collect();
        for slot in stale {
            if let Some(shown) = self.shown.remove(&slot) {
                window.drop_image(shown.image).log_err();
            }
        }

        let snap = |value: f32| px((value * scale_factor).round() / scale_factor);
        let scale = self.view.viewport().scale();
        let place = |origin: (f32, f32), rect: Rect| {
            let start = point(
                snap(f32::from(bounds.origin.x) + origin.0) + px(rect.x0 * scale),
                snap(f32::from(bounds.origin.y) + origin.1) + px(rect.y0 * scale),
            );
            Bounds::new(
                start,
                size(
                    px((rect.x1 - rect.x0) * scale),
                    px((rect.y1 - rect.y0) * scale),
                ),
            )
        };
        let selection = self.view.selection_rects(&self.texts).unwrap_or_default();
        let caret = self.view.caret_rects(&self.texts);
        let focused = self.focus_handle.is_focused(window);
        let player = cx.theme().players().local();
        for page in &visible {
            let rect = page.rect;
            let origin = (rect.x0, rect.y0);
            let whole = Rect {
                x0: 0.0,
                y0: 0.0,
                x1: (rect.x1 - rect.x0) / scale,
                y1: (rect.y1 - rect.y0) / scale,
            };
            frames.pages.push(place(origin, whole));
            for detail in [false, true] {
                let slot = Slot {
                    page: page.page,
                    detail,
                };
                if let Some(shown) = self.shown.get(&slot) {
                    frames
                        .images
                        .push((shown.image.clone(), place(origin, shown.rect)));
                }
            }
            for (_, rect) in selection.iter().filter(|(on, _)| *on == page.page) {
                frames
                    .marks
                    .push(fill(place(origin, *rect), player.selection.opacity(0.35)));
            }
            if let Some(caret) = caret.filter(|caret| caret.page == page.page) {
                frames
                    .marks
                    .push(fill(place(origin, caret.line), player.cursor.opacity(0.08)));
                let bounds = place(origin, caret.caret);
                frames.marks.push(if focused {
                    fill(bounds, player.cursor.opacity(0.45))
                } else {
                    outline(bounds, player.cursor, BorderStyle::Solid)
                });
            }
        }
        frames
    }

    fn request(&mut self, slot: Slot, want: Want, cx: &mut Context<Self>) {
        let satisfied = |have: &Want| {
            have.revision == want.revision
                && have.scale == want.scale
                && match (have.clip, want.clip) {
                    (Some(have), Some(want)) => contains(have, want),
                    (have, want) => have.is_none() && want.is_none(),
                }
        };
        if self
            .shown
            .get(&slot)
            .is_some_and(|shown| satisfied(&shown.want))
            || self
                .rendering
                .get(&slot)
                .is_some_and(|rendering| satisfied(&rendering.want))
        {
            return;
        }
        if self.settle.is_some()
            && (self.shown.contains_key(&slot) || self.rendering.contains_key(&slot) || slot.detail)
        {
            return;
        }
        let Some(document) = self.paper.read(cx).pdf().map(|pdf| pdf.document.clone()) else {
            return;
        };
        let want = Want {
            clip: want.clip.map(|clip| {
                let size = document.page_size(slot.page);
                let (x, y) = ((clip.x1 - clip.x0) / 4.0, (clip.y1 - clip.y0) / 4.0);
                Rect {
                    x0: (clip.x0 - x).max(0.0),
                    y0: (clip.y0 - y).max(0.0),
                    x1: (clip.x1 + x).min(size.width),
                    y1: (clip.y1 + y).min(size.height),
                }
            }),
            ..want
        };
        let pending = document.render(RenderRequest {
            page: slot.page,
            scale: want.scale,
            clip: want.clip,
            ..Default::default()
        });
        let task = cx.spawn(async move |this, cx| {
            let bitmap = pending.await;
            this.update(cx, |this, cx| {
                if this
                    .rendering
                    .get(&slot)
                    .is_some_and(|rendering| rendering.want == want)
                {
                    this.rendering.remove(&slot);
                }
                if let Some(bitmap) = bitmap.log_err()
                    && let Some((image, rect)) = to_image(bitmap)
                {
                    let old = this.shown.insert(slot, Shown { image, rect, want });
                    if let Some(old) = old {
                        cx.defer(move |cx| cx.drop_image(old.image, None));
                    }
                    cx.notify();
                }
            })
            .ok();
        });
        self.rendering.insert(slot, Rendering { want, _task: task });
    }

    fn request_text(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(pdf) = self.paper.read(cx).pdf().cloned() else {
            return;
        };
        let known = self.texts.0.get(page).and_then(Option::as_ref);
        if known.is_some_and(|text| text.revision == pdf.revision)
            || self.text_tasks.contains_key(&page)
        {
            return;
        }
        let pending = pdf.document.text(page);
        let task = cx.spawn(async move |this, cx| {
            let Some(text) = pending.await.log_err() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.text_tasks.remove(&page);
                if let Some(slot) = this.texts.0.get_mut(page) {
                    *slot = Some(Text {
                        revision: pdf.revision,
                        text,
                    });
                }
                this.resume(cx);
            })
            .ok();
        });
        self.text_tasks.insert(page, task);
    }

    fn request_links(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(pdf) = self.paper.read(cx).pdf() else {
            return;
        };
        let pending = pdf.document.links(page);
        self.link_task = Some(cx.spawn(async move |this, cx| {
            let Some(links) = pending.await.log_err() else {
                return;
            };
            let links = links
                .iter()
                .map(|link| Link {
                    rect: link.rect,
                    target: match &link.target {
                        Target::Page { page, x, y } => LinkTarget::Page {
                            page: *page,
                            x: *x,
                            y: *y,
                        },
                        Target::Uri(uri) => LinkTarget::Uri(uri.clone()),
                    },
                })
                .collect();
            this.update(cx, |this, cx| {
                this.view.set_page_links(page, links);
                this.resume(cx);
            })
            .ok();
        }));
    }

    fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        let local = position - self.bounds.origin;
        (local.x.into(), local.y.into())
    }

    fn zoom(&mut self, factor: f32, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y) = self.local(position);
        self.view.viewport_mut().zoom_at(factor, x, y);
        self.settle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |this, cx| {
                this.settle = None;
                cx.notify();
            })
            .ok();
        }));
        self.place_changed(cx);
        cx.notify();
    }

    fn pinch(&mut self, event: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom(1.0 + event.delta, event.position, cx);
        cx.stop_propagation();
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let precise = matches!(event.delta, ScrollDelta::Pixels(_));
        let wanted = if event.modifiers.platform {
            Gesture::Zoom
        } else {
            Gesture::Scroll
        };
        let gesture = match self.gesture {
            Some(gesture) if precise && event.touch_phase != TouchPhase::Started => gesture,
            _ => wanted,
        };
        self.gesture = Some(gesture);
        let delta = event.delta.pixel_delta(LINE);
        match gesture {
            Gesture::Zoom => {
                let factor = (f32::from(delta.y) * WHEEL_ZOOM).exp();
                self.zoom(factor, event.position, cx);
            }
            Gesture::Scroll => {
                let (x, y) = (f32::from(delta.x), f32::from(delta.y));
                let viewport = self.view.viewport_mut();
                let sideways = viewport.mode() == Mode::Free && x.abs() > y.abs() * 0.5;
                viewport.scroll_by(if sideways { -x } else { 0.0 }, -y);
                self.place_changed(cx);
                cx.notify();
            }
        }
        cx.stop_propagation();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let (x, y) = self.local(event.position);
        if let Err(page) = self.view.click(x, y, &self.texts) {
            self.request_text(page, cx);
        }
        if event.click_count == 2
            && let Some(hit) = self.view.viewport().hit(x, y)
        {
            self.jump_from(hit.page, At::Point { x: hit.x, y: hit.y }, window, cx);
        }
        cx.notify();
    }

    fn jump(&mut self, _: &Jump, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(caret) = self.view.caret() {
            self.jump_from(caret.page, At::Glyph(caret.glyph), window, cx);
        }
    }

    fn jump_from(&mut self, page: usize, at: At, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let origin = self.paper.read(cx).inverse(page, at, cx);
        let view = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            if let Some(origin) = origin.await {
                workspace
                    .update_in(cx, |workspace, window, cx| {
                        open_origin(workspace, &view, origin, window, cx)
                    })?
                    .await?;
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }

    fn recompile(&mut self, _: &Recompile, _: &mut Window, cx: &mut Context<Self>) {
        self.paper.update(cx, |paper, cx| paper.build(cx));
    }

    fn fit_text(&mut self, _: &FitText, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(Mode::FitText, cx);
    }

    fn fit_page(&mut self, _: &FitPage, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(Mode::FitPage, cx);
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.view.viewport_mut().set_mode(mode);
        self.place_changed(cx);
        cx.notify();
    }

    fn place_changed(&mut self, cx: &mut Context<Self>) {
        self.save_place = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_PLACE).await;
            this.update(cx, |_, cx| cx.emit(PdfViewEvent::PlaceChanged))
                .ok();
        }));
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paper = self.paper.read(cx);
        let state = paper.state();
        let mode = self.view.viewport().mode();
        let arrows = Icon::new(IconName::ArrowCircle).size(IconSize::Small);
        let arrows = if state == BuildState::Building {
            arrows.with_rotate_animation(1).into_any_element()
        } else {
            arrows.into_any_element()
        };
        let recompile = ButtonLike::new("recompile")
            .child(
                h_flex()
                    .gap_1()
                    .child(arrows)
                    .child(Label::new(text::RECOMPILE)),
            )
            .tooltip(|_, cx| Tooltip::for_action(text::RECOMPILE, &Recompile, cx))
            .on_click(cx.listener(|this, _, window, cx| this.recompile(&Recompile, window, cx)))
            .when(state == BuildState::Failed, |button| {
                button.style(ButtonStyle::Tinted(TintColor::Error))
            });
        h_flex()
            .w_full()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().colors().border)
            .bg(cx.theme().colors().toolbar_background)
            .child(recompile)
            .child(div().flex_1())
            .child(
                IconButton::new("fit-text", IconName::ArrowRightLeft)
                    .icon_size(IconSize::Small)
                    .toggle_state(mode == Mode::FitText)
                    .tooltip(|_, cx| Tooltip::for_action(text::FIT_TEXT, &FitText, cx))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.fit_text(&FitText, window, cx)),
                    ),
            )
            .child(
                IconButton::new("fit-page", IconName::Maximize)
                    .icon_size(IconSize::Small)
                    .toggle_state(mode == Mode::FitPage)
                    .tooltip(|_, cx| Tooltip::for_action(text::FIT_PAGE, &FitPage, cx))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.fit_page(&FitPage, window, cx)),
                    ),
            )
    }
}

fn contains(outer: Rect, inner: Rect) -> bool {
    const SLACK: f32 = 0.01;
    outer.x0 <= inner.x0 + SLACK
        && outer.y0 <= inner.y0 + SLACK
        && outer.x1 >= inner.x1 - SLACK
        && outer.y1 >= inner.y1 - SLACK
}

fn to_image(bitmap: Bitmap) -> Option<(Arc<RenderImage>, Rect)> {
    let pixels = RgbaImage::from_raw(bitmap.width, bitmap.height, bitmap.bgra)?;
    let image = RenderImage::new(vec![Frame::new(pixels)]);
    Some((Arc::new(image), bitmap.rect))
}

fn paint(bounds: Bounds<Pixels>, frames: Frames, window: &mut Window, _: &mut App) {
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for page in frames.pages {
            window.paint_quad(fill(page, gpui::white()));
        }
        for (image, bounds) in frames.images {
            window
                .paint_image(bounds, bounds, Corners::default(), image, 0, false)
                .log_err();
        }
        for mark in frames.marks {
            window.paint_quad(mark);
        }
    });
}

impl Render for PdfView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let paper = self.paper.read(cx);
        let message = match (paper.pdf(), paper.state()) {
            (Some(_), _) => None,
            (None, BuildState::Failed) => Some(text::NO_PDF),
            (None, _) => Some(text::BUILDING),
        };
        v_flex()
            .key_context("UnderleafPdf")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::jump))
            .on_action(cx.listener(Self::motion))
            .on_action(cx.listener(Self::recompile))
            .on_action(cx.listener(Self::fit_text))
            .on_action(cx.listener(Self::fit_page))
            .size_full()
            .bg(cx.theme().colors().editor_background)
            .child(self.toolbar(cx))
            .child(
                div()
                    .id("pdf")
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .on_scroll(cx.listener(Self::scroll))
                    .on_pinch(cx.listener(Self::pinch))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .map(|this| match message {
                        Some(message) => this.child(
                            h_flex()
                                .size_full()
                                .justify_center()
                                .child(Label::new(message).color(Color::Muted)),
                        ),
                        None => this.child(
                            canvas(
                                move |bounds, window, cx| {
                                    view.update(cx, |view, cx| view.layout(bounds, window, cx))
                                },
                                paint,
                            )
                            .size_full(),
                        ),
                    }),
            )
    }
}

impl Focusable for PdfView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<PdfViewEvent> for PdfView {}

impl Item for PdfView {
    type Event = PdfViewEvent;

    fn tab_content_text(&self, _: usize, cx: &App) -> SharedString {
        self.paper
            .read(cx)
            .root()
            .file_stem()
            .map_or(text::TAB.into(), |stem| {
                format!("{}.pdf", stem.to_string_lossy()).into()
            })
    }

    fn tab_icon(&self, _: &Window, _: &App) -> Option<Icon> {
        Some(Icon::new(IconName::FileTextOutlined))
    }

    fn to_item_events(event: &Self::Event, f: &mut dyn FnMut(ItemEvent)) {
        if let PdfViewEvent::TitleChanged = event {
            f(ItemEvent::UpdateTab);
        }
    }
}
