use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use editor::{Editor, EditorEvent, actions::SelectAll};
use gpui::{
    Action, Anchor, AnyWindowHandle, App, BorderStyle, Bounds, ClickEvent, ClipboardItem,
    ContentMask, Context, Corners, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    LineCap, LineJoin, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    PathBuilder, PathStyle, PinchEvent, Pixels, Point, Render, RenderImage, ScrollDelta,
    ScrollEvent, StrokeOptions, Subscription, Task, TaskExt as _, TouchPhase, WeakEntity, Window,
    anchored, canvas, deferred, ease_in_out, fill, outline, point, px, size,
};
use image::{Frame, RgbaImage};
use settings::Settings as _;
use theme::{Appearance, ThemeRegistry};
use theme_settings::{ThemeSelection, ThemeSettings, default_theme};
use ui::{
    ButtonLike, ButtonStyle, CommonAnimationExt as _, ContextMenu, ContextMenuEntry, IconPosition,
    PopoverMenu, Tooltip, prelude::*,
};
use underleaf::{
    build::Kind,
    page::{PageText, Rect},
    pdf::{self, Bitmap, Palette, RenderRequest, Theme},
    shield,
    synctex::{At, Position, Spot},
    tex::LastFix,
    view::{
        Caret, Command, CommandOutcome, Link, LinkTarget, Mode, PageSource, Place, SearchMatch,
        View, VisiblePage, selection_rects,
    },
};
use project::Project;
use util::ResultExt as _;
use workspace::{
    Workspace,
    item::{Item, ItemEvent},
};

use crate::{
    AcceptFind, CancelFind, Find, FitPage, FitText, Jump, Motion, Recompile, ShowPaper,
    ToggleDarkMode, ToggleFollow, ToggleStopAtFirstError, ToggleWindow,
    follow_origin,
    motion::follow,
    open_origin,
    paper::{BuildState, Key, Paper, PaperEvent, follows, load_follows, set_follows},
    persistence::{keep_place, last_place},
    recent_fixes, save_and_build,
    switches::{self, Switch},
    sync_unfocused_cursors, tell, text,
};

const SETTLE: Duration = Duration::from_millis(150);
const SAVE_PLACE: Duration = Duration::from_millis(500);
const LINE: Pixels = px(20.0);
const BAR: (f32, f32) = (6.0, 2.0);
const MAX_SIDE: f32 = 3600.0;
const WHEEL_ZOOM: f32 = 0.004;
const FLIP: Duration = Duration::from_millis(400);
const FOLLOW: Duration = Duration::from_millis(80);
const GESTURE: Duration = Duration::from_millis(150);
const LOOKED: Duration = Duration::from_secs(2);
const DRAG: Pixels = px(4.0);
const SCHEMES: &[&str] = &["http://", "https://", "mailto:"];

#[derive(Clone, PartialEq)]
struct Want {
    revision: usize,
    scale: f32,
    clip: Option<Rect>,
    theme: Theme,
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

struct Ahead {
    revision: usize,
    images: HashMap<Slot, Shown>,
    tasks: HashMap<Slot, Task<()>>,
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
struct Texts {
    pages: Vec<Option<Text>>,
    revision: usize,
}

impl PageSource for Texts {
    fn page_count(&self) -> usize {
        self.pages.len()
    }

    fn page_text(&self, page: usize) -> Option<&PageText> {
        let text = self.pages.get(page)?.as_ref()?;
        (text.revision == self.revision).then_some(&*text.text)
    }
}

enum Waiting {
    Command(Command),
    Arrive(Spot),
    Match,
}

struct Search {
    input: Entity<Editor>,
    open: bool,
    active: bool,
    accepted: bool,
    task: Option<Task<()>>,
    _changes: Subscription,
}

struct Flip {
    old: HashMap<Slot, Shown>,
    theme: Theme,
    around: Hsla,
    from: Point<Pixels>,
    start: Option<Instant>,
}

#[derive(Default)]
struct Layer {
    window: Bounds<Pixels>,
    around: Hsla,
    pages: Vec<Bounds<Pixels>>,
    paper: Hsla,
    images: Vec<(Arc<RenderImage>, Bounds<Pixels>)>,
}

struct Circle {
    center: Point<Pixels>,
    radius: Pixels,
}

#[derive(Default)]
struct Frames {
    below: Layer,
    above: Option<(Layer, Circle)>,
    marks: Vec<PaintQuad>,
}

pub enum PdfViewEvent {
    TitleChanged,
    PlaceChanged,
}

pub struct PdfView {
    paper: Entity<Paper>,
    whole: Option<Entity<Paper>>,
    project: WeakEntity<Project>,
    workspace: WeakEntity<Workspace>,
    main: AnyWindowHandle,
    current_window: AnyWindowHandle,
    focus_handle: FocusHandle,
    view: View,
    bounds: Bounds<Pixels>,
    shown: HashMap<Slot, Shown>,
    rendering: HashMap<Slot, Rendering>,
    ahead: Option<Ahead>,
    #[cfg(test)]
    rendered: Vec<usize>,
    failed: HashMap<Slot, Want>,
    texts: Texts,
    text_tasks: HashMap<usize, Task<()>>,
    no_text: HashSet<(usize, usize)>,
    links: Option<Task<()>>,
    search: Option<Search>,
    waiting: Option<(usize, Waiting)>,
    queued: VecDeque<Command>,
    wants_caret: bool,
    unseen: Option<Spot>,
    places: HashMap<Key, Place>,
    edited: Option<PathBuf>,
    no_figure: bool,
    fixes: (usize, u64),
    gesture: Option<(Gesture, Instant)>,
    scrolled: bool,
    followed: Option<(PathBuf, u32)>,
    followed_caret: Option<(usize, Caret)>,
    follow_source: Option<Task<()>>,
    pressed: Option<Point<Pixels>>,
    sent: Option<(PathBuf, Position)>,
    flip: Option<Flip>,
    figures: HashMap<usize, (usize, Vec<Switch>)>,
    figure_tasks: HashMap<usize, Task<()>>,
    figure_menu: Option<(Entity<ContextMenu>, Point<Pixels>, Subscription)>,
    settle: Option<Task<()>>,
    save_place: Option<Task<()>>,
    _paper: Subscription,
}

impl PdfView {
    pub fn new(
        paper: Entity<Paper>,
        place: Option<Place>,
        project: WeakEntity<Project>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&paper, Self::paper_changed);
        load_follows(cx);
        let mut this = Self {
            paper,
            whole: None,
            project,
            workspace,
            main: window.window_handle(),
            current_window: window.window_handle(),
            focus_handle: cx.focus_handle(),
            view: View::new(Vec::new()),
            bounds: Bounds::default(),
            shown: HashMap::new(),
            rendering: HashMap::new(),
            ahead: None,
            #[cfg(test)]
            rendered: Vec::new(),
            failed: HashMap::new(),
            texts: Texts::default(),
            text_tasks: HashMap::new(),
            no_text: HashSet::new(),
            links: None,
            search: None,
            waiting: None,
            queued: VecDeque::new(),
            wants_caret: false,
            unseen: None,
            places: HashMap::new(),
            edited: None,
            no_figure: false,
            fixes: (0, 0),
            gesture: None,
            scrolled: false,
            followed: None,
            followed_caret: None,
            follow_source: None,
            pressed: None,
            sent: None,
            flip: None,
            figures: HashMap::new(),
            figure_tasks: HashMap::new(),
            figure_menu: None,
            settle: None,
            save_place: None,
            _paper: subscription,
        };
        this.attach(cx);
        cx.on_release(|this, cx| {
            this.keep(cx).detach();
            this.drop_ahead(cx);
            this.detach(cx);
            if let Some(workspace) = this.workspace.upgrade() {
                cx.defer(move |cx| {
                    workspace.update(cx, |workspace, cx| sync_unfocused_cursors(workspace, cx));
                });
            }
        })
        .detach();
        cx.on_app_quit(|this, cx| this.keep(cx)).detach();
        cx.on_focus(&this.focus_handle, window, |this, window, cx| {
            this.current_window = window.window_handle();
            this.place_caret(cx);
        })
        .detach();
        this.load(cx);
        let place = last_place(&this.paper.read(cx).key(), cx).or(place);
        if let Some(place) = place {
            this.guard(cx, |this, _| this.view.viewport_mut().restore(place));
        }
        this
    }

    fn place_caret(&mut self, cx: &mut Context<Self>) {
        self.wants_caret = self.view.caret().is_none();
        if !self.wants_caret {
            return;
        }
        let settled = self.guard(cx, |this, _| this.view.settle_caret(&this.texts));
        self.wants_caret = self.view.caret().is_none();
        if let Some(Err(page)) = settled {
            self.request_text(page, cx);
        } else {
            self.followed_caret = self.paper.read(cx).revision().zip(self.view.caret());
        }
        cx.notify();
    }

    fn attach(&self, cx: &mut App) {
        if let Some(project) = self.project.upgrade() {
            self.paper.update(cx, |paper, cx| paper.attach(&project, cx));
        }
    }

    fn detach(&self, cx: &mut App) {
        if let Some(project) = self.project.upgrade() {
            self.paper.update(cx, |paper, cx| paper.detach(&project, cx));
        }
    }

    fn guard<T>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&mut Self, &mut Context<Self>) -> T,
    ) -> Option<T> {
        let result = shield::run(|| work(self, cx));
        if result.is_none() {
            self.view = View::new(Vec::new());
            self.waiting = None;
            self.queued.clear();
            self.unseen = None;
            if shield::run(|| self.fill(cx)).is_none() {
                self.view = View::new(Vec::new());
            }
        }
        result
    }

    #[cfg(test)]
    pub fn is_drawn_ahead(&self) -> bool {
        self.ahead
            .as_ref()
            .is_some_and(|ahead| ahead.tasks.is_empty() && !ahead.images.is_empty())
    }

    #[cfg(test)]
    pub fn rendered(&self) -> &[usize] {
        &self.rendered
    }

    pub fn paper(&self) -> &Entity<Paper> {
        &self.paper
    }

    pub fn place(&self) -> Place {
        shield::run(|| self.view.viewport().place()).unwrap_or_default()
    }

    pub fn workspace(&self) -> &WeakEntity<Workspace> {
        &self.workspace
    }

    pub fn set_paper(&mut self, paper: Entity<Paper>, window: &mut Window, cx: &mut Context<Self>) {
        if self.paper == paper {
            return;
        }
        self.drop_ahead(cx);
        if self.view.viewport().page_count() > 0 {
            let key = self.paper.read(cx).key();
            keep_place(&key, self.place(), cx).detach();
            self.places.insert(key, self.place());
        }
        let leaving = self.paper.read(cx).target().figure.is_none();
        let leaving = leaving.then(|| self.paper.clone());
        self.whole = match paper.read(cx).target().figure {
            Some(_) => leaving.or_else(|| self.whole.take()),
            None => None,
        };
        self._paper = cx.subscribe(&paper, Self::paper_changed);
        self.detach(cx);
        self.paper = paper;
        self.attach(cx);
        self.view = View::new(Vec::new());
        self.texts = Texts::default();
        self.search = None;
        self.waiting = None;
        self.queued.clear();
        self.pressed = None;
        self.settle = None;
        self.fixes = (0, 0);
        self.unseen = None;
        self.followed_caret = None;
        self.follow_source = None;
        self.rendering.clear();
        self.failed.clear();
        self.figures.clear();
        self.figure_tasks.clear();
        self.figure_menu = None;
        let old = self.flip.take().map(|flip| flip.old).unwrap_or_default();
        for shown in self.shown.drain().chain(old).map(|(_, shown)| shown) {
            cx.drop_image(shown.image, Some(&mut *window));
        }
        self.load(cx);
        let key = self.paper.read(cx).key();
        let place = self.places.get(&key).copied();
        if let Some(place) = place.or_else(|| last_place(&key, cx)) {
            self.guard(cx, |this, _| this.view.viewport_mut().restore(place));
        }
        cx.emit(PdfViewEvent::TitleChanged);
        cx.notify();
    }

    pub fn show(
        &mut self,
        spot: Spot,
        text: Arc<PageText>,
        revision: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.paper.read(cx).revision() != Some(revision) {
            return false;
        }
        if let Some(slot) = self.texts.pages.get_mut(spot.page) {
            *slot = Some(Text { revision, text });
        }
        self.queued.clear();
        self.arrive(spot, cx);
        true
    }

    pub fn first_edit(&mut self, path: &Path) -> bool {
        let first = self.edited.as_deref() != Some(path);
        if first {
            self.edited = Some(path.to_path_buf());
            self.no_figure = false;
        }
        first
    }

    pub fn has_no_figure(&mut self, path: &Path) {
        self.no_figure = self.edited.as_deref() == Some(path);
    }

    pub fn saved(&mut self, path: &Path) -> bool {
        self.no_figure && self.edited.as_deref() == Some(path) && {
            self.edited = None;
            self.first_edit(path)
        }
    }

    pub fn set_fixes(&mut self, fix: Option<LastFix>, now: SystemTime, cx: &mut Context<Self>) {
        self.fixes = recent_fixes(self.fixes, fix, now);
        cx.notify();
    }

    pub fn edited(&mut self, cx: &mut Context<Self>) {
        if self.fixes.0 > 0 {
            self.fixes.0 = 0;
            cx.notify();
        }
    }

    pub fn activated(&mut self, path: &Path) {
        self.edited.take_if(|edited| edited != path);
    }

    pub fn sent(&mut self, path: PathBuf, position: Position) {
        self.sent = Some((path, position));
    }

    pub fn find(
        &mut self,
        path: PathBuf,
        position: Position,
        text: impl FnOnce() -> String,
        cx: &App,
    ) -> Option<Task<Option<(Spot, Arc<PageText>, usize)>>> {
        let sent = self.sent.take();
        let line = (path.clone(), position.line);
        let looked = self
            .gesture
            .is_some_and(|(_, last)| last.elapsed() < LOOKED);
        if !follows(cx)
            || self.view.is_selecting()
            || self.view.viewport().window_size().width <= 0.0
            || sent.is_some_and(|sent| sent == (path.clone(), position))
            || looked
            || (self.scrolled && self.followed.as_ref() == Some(&line))
        {
            return None;
        }
        self.followed = Some(line);
        self.scrolled = false;
        let paper = self.paper.read(cx);
        Some(paper.forward(path, position, Some(text()), self.current_page(), cx))
    }

    pub fn follow(
        &mut self,
        spot: Spot,
        text: Arc<PageText>,
        revision: usize,
        cx: &mut Context<Self>,
    ) {
        if self.paper.read(cx).revision() != Some(revision) || self.view.is_selecting() {
            return;
        }
        if let Some(slot) = self.texts.pages.get_mut(spot.page) {
            *slot = Some(Text { revision, text });
        }
        self.guard(cx, |this, _| {
            this.view
                .arrive_from_source(spot.page, spot.glyph, spot.rect, false, &this.texts)
        });
        self.waiting = None;
        self.queued.clear();
        self.followed_caret = self.view.caret().map(|caret| (revision, caret));
        self.place_changed(cx);
        cx.notify();
    }

    pub fn toggle_follow(&mut self, _: &ToggleFollow, window: &mut Window, cx: &mut Context<Self>) {
        self.current_window = window.window_handle();
        let enabled = !follows(cx);
        set_follows(enabled, cx);
        if let Some(workspace) = self.workspace.upgrade() {
            workspace.update(cx, |workspace, cx| sync_unfocused_cursors(workspace, cx));
        }
        if enabled {
            self.followed_caret = self.paper.read(cx).revision().zip(self.view.caret());
        } else {
            self.follow_source = None;
        }
        cx.notify();
    }

    fn caret_at_position(&self, caret: Caret, cx: &App) -> Option<At> {
        let known = self.texts.pages.get(caret.page).and_then(Option::as_ref);
        Some(match known {
            Some(known) if self.paper.read(cx).revision() != Some(known.revision) => {
                let glyph = known.text.glyphs.get(caret.glyph)?;
                At::Point {
                    x: (glyph.rect.x0 + glyph.rect.x1) / 2.0,
                    y: (glyph.rect.y0 + glyph.rect.y1) / 2.0,
                }
            }
            _ => At::Glyph(caret.glyph),
        })
    }

    fn schedule_follow_source(&mut self, cx: &mut Context<Self>) {
        if !follows(cx) || self.view.is_selecting() {
            self.follow_source = None;
            return;
        }
        let Some(caret) = self.view.caret() else {
            return;
        };
        let Some(revision) = self.paper.read(cx).revision() else {
            return;
        };
        if self.followed_caret == Some((revision, caret)) {
            return;
        }
        let pdf_window = self.current_window;
        let main = self.main;
        let focus = self.focus_handle.clone();
        let paper = self.paper.clone();
        let workspace = self.workspace.clone();
        let Some(at) = self.caret_at_position(caret, cx) else {
            return;
        };
        self.followed_caret = Some((revision, caret));
        self.follow_source = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FOLLOW).await;
            let focused = pdf_window
                .update(cx, |_, window, _| focus.is_focused(window))
                .unwrap_or(false);
            if !focused {
                return;
            }
            let origin = this
                .update(cx, |this, cx| {
                    if !follows(cx)
                        || this.view.is_selecting()
                        || this.view.caret() != Some(caret)
                        || this.paper != paper
                        || this.paper.read(cx).revision() != Some(revision)
                    {
                        return None;
                    }
                    Some(this.paper.read(cx).inverse(caret.page, at, cx))
                })
                .ok()
                .flatten();
            let Some(origin) = origin else {
                return;
            };
            let Some(origin) = origin.await else {
                return;
            };
            let focused = pdf_window
                .update(cx, |_, window, _| focus.is_focused(window))
                .unwrap_or(false);
            let ready = focused
                && this
                    .update(cx, |this, cx| {
                        follows(cx)
                            && !this.view.is_selecting()
                            && this.view.caret() == Some(caret)
                            && this.paper == paper
                    })
                    .unwrap_or(false);
            if !ready {
                return;
            }
            let (Some(view), Some(workspace)) = (this.upgrade(), workspace.upgrade()) else {
                return;
            };
            let task = main.update(cx, |_, window, cx| {
                workspace.update(cx, |workspace, cx| {
                    follow_origin(workspace, &view, origin, window, cx)
                })
            });
            if let Ok(task) = task {
                task.await.log_err();
            }
        }));
    }

    fn arrive(&mut self, spot: Spot, cx: &mut Context<Self>) {
        let outcome = self.guard(cx, |this, _| {
            if this.view.viewport().window_size().width <= 0.0 {
                this.unseen = Some(spot);
            }
            this.view
                .arrive_from_source(spot.page, spot.glyph, spot.rect, true, &this.texts)
        });
        if let Some(outcome) = outcome {
            self.finish(outcome, Waiting::Arrive(spot), cx);
        }
    }

    fn motion(&mut self, motion: &Motion, _: &mut Window, cx: &mut Context<Self>) {
        if *motion == Motion::Escape {
            self.end_search();
            self.stop_waiting();
        }
        if self.waiting.is_some() || self.is_accepting() {
            self.queued.push_back(motion.command());
        } else {
            self.run(motion.command(), cx);
        }
    }

    fn stop_waiting(&mut self) {
        self.waiting = None;
        self.queued.clear();
        self.view.clear_count();
    }

    fn give_up(&mut self, page: usize) {
        if self.waiting.as_ref().is_some_and(|(waiting, _)| *waiting == page) {
            self.stop_waiting();
        }
    }

    fn is_accepting(&self) -> bool {
        self.search
            .as_ref()
            .is_some_and(|search| search.accepted && search.task.is_some())
    }

    fn run(&mut self, command: Command, cx: &mut Context<Self>) {
        let outcome = self.guard(cx, |this, _| this.view.run(command, &this.texts));
        if let Some(outcome) = outcome {
            self.finish(outcome, Waiting::Command(command), cx);
        }
    }

    fn finish(&mut self, outcome: CommandOutcome, waiting: Waiting, cx: &mut Context<Self>) {
        let from_source = matches!(waiting, Waiting::Arrive(_));
        self.waiting = None;
        match outcome {
            CommandOutcome::Done => {}
            CommandOutcome::Yank(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            CommandOutcome::NeedPage(page) => {
                self.waiting = Some((page, waiting));
                self.request_text(page, cx);
            }
            CommandOutcome::OpenUri(uri) => {
                if SCHEMES.iter().any(|scheme| uri.starts_with(scheme)) {
                    cx.open_url(&uri);
                }
            }
            CommandOutcome::NeedLinks(page) => {
                self.waiting = Some((page, waiting));
                self.request_links(page, cx);
            }
        }
        self.place_changed(cx);
        if from_source {
            self.followed_caret = self
                .paper
                .read(cx)
                .revision()
                .zip(self.view.caret());
            self.follow_source = None;
        } else {
            self.schedule_follow_source(cx);
        }
        cx.notify();
    }

    fn resume(&mut self, page: usize, cx: &mut Context<Self>) {
        match self.waiting.take_if(|(waiting, _)| *waiting == page) {
            Some((_, Waiting::Command(command))) => self.run(command, cx),
            Some((_, Waiting::Arrive(spot))) => self.arrive(spot, cx),
            Some((_, Waiting::Match)) => self.first_match(cx),
            None => {}
        }
        self.run_queued(cx);
        cx.notify();
    }

    fn run_queued(&mut self, cx: &mut Context<Self>) {
        while self.waiting.is_none()
            && let Some(command) = self.queued.pop_front()
        {
            self.run(command, cx);
        }
    }

    fn request_links(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(pdf) = self.paper.read(cx).pdf() else {
            return;
        };
        let pending = pdf.document.links(page);
        self.links = Some(cx.spawn(async move |this, cx| {
            let links = pending.await.log_err();
            let links = links.iter().flat_map(|links| links.iter()).map(to_link);
            let links = links.collect();
            this.update(cx, |this, cx| {
                this.view.set_page_links(page, links);
                this.resume(page, cx);
            })
            .ok();
        }));
    }

    fn open_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.search.get_or_insert_with(|| {
            let input = cx.new(|cx| {
                let mut input = Editor::single_line(window, cx);
                input.set_placeholder_text(text::FIND, window, cx);
                input
            });
            let changes = cx.subscribe(&input, |this, _, event: &EditorEvent, cx| {
                if let EditorEvent::BufferEdited = event {
                    this.run_search(cx);
                }
            });
            Search {
                input,
                open: true,
                active: true,
                accepted: false,
                task: None,
                _changes: changes,
            }
        });
        search.open = true;
        search.active = true;
        if std::mem::take(&mut search.accepted) {
            self.queued.clear();
        }
        let input = search.input.clone();
        input.update(cx, |input, cx| input.select_all(&SelectAll, window, cx));
        window.focus(&input.focus_handle(cx), cx);
        self.run_search(cx);
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let Some(search) = self.search.as_mut().filter(|search| search.active) else {
            return;
        };
        search.task = None;
        let query = search.input.read(cx).text(cx);
        let document = self.paper.read(cx).pdf().map(|pdf| &pdf.document);
        let Some(document) = document.filter(|_| !query.is_empty()) else {
            if std::mem::take(&mut search.accepted) {
                self.queued.clear();
            }
            self.view.clear_search();
            cx.notify();
            return;
        };
        let pending = document.search(&query);
        search.task = Some(cx.spawn(async move |this, cx| {
            let matches = pending.await.log_err().unwrap_or_default();
            let matches = matches.into_iter().map(|found| SearchMatch {
                page: found.page,
                glyphs: found.glyphs,
                rects: found.rects,
            });
            let matches = matches.collect();
            this.update(cx, |this, cx| {
                this.guard(cx, |this, _| this.view.set_search_matches(matches));
                let accepted = this.search.as_mut().is_some_and(|search| {
                    search.task = None;
                    std::mem::take(&mut search.accepted)
                });
                if accepted {
                    this.first_match(cx);
                    this.run_queued(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn first_match(&mut self, cx: &mut Context<Self>) {
        let outcome = self.guard(cx, |this, _| this.view.jump_to_current_match(&this.texts));
        if let Some(outcome) = outcome {
            self.finish(outcome, Waiting::Match, cx);
        }
    }

    fn accept_find(&mut self, _: &AcceptFind, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.stop_waiting();
        let Some(search) = &mut self.search else {
            return;
        };
        search.open = false;
        search.accepted = search.task.is_some();
        if !search.accepted {
            self.first_match(cx);
        }
        cx.notify();
    }

    fn cancel_find(&mut self, _: &CancelFind, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.end_search();
        cx.notify();
    }

    fn end_search(&mut self) {
        if let Some(search) = &mut self.search {
            search.open = false;
            search.active = false;
            search.accepted = false;
            search.task = None;
        }
        self.view.clear_search();
    }

    fn search_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let search = self.search.as_ref().filter(|search| search.open)?;
        let count = self.view.search_matches().len();
        let current = self.view.current_match().map_or(0, |current| current + 1);
        Some(
            h_flex()
                .key_context("UnderleafFind")
                .on_action(cx.listener(Self::accept_find))
                .on_action(cx.listener(Self::cancel_find))
                .w_full()
                .px_2()
                .py_1()
                .gap_2()
                .border_t_1()
                .border_color(cx.theme().colors().border)
                .bg(cx.theme().colors().toolbar_background)
                .child(div().flex_1().child(search.input.clone()))
                .child(Label::new(format!("{current}/{count}")).color(Color::Muted)),
        )
    }

    #[cfg(test)]
    pub fn is_sharp(&self) -> bool {
        self.rendering.is_empty() && !self.shown.is_empty() && self.flip.is_none()
    }

    #[cfg(test)]
    pub fn query(&self, cx: &App) -> Option<String> {
        let search = self.search.as_ref().filter(|search| search.open)?;
        Some(search.input.read(cx).text(cx))
    }

    #[cfg(test)]
    pub fn is_searching(&self) -> bool {
        self.search.as_ref().is_some_and(|search| search.task.is_some())
    }

    #[cfg(test)]
    pub fn has_queued(&self) -> bool {
        !self.queued.is_empty()
    }

    #[cfg(test)]
    pub fn caret_page(&self) -> Option<usize> {
        Some(self.view.caret()?.page)
    }

    #[cfg(test)]
    pub fn is_selecting(&self) -> bool {
        self.view.is_selecting()
    }

    #[cfg(test)]
    pub fn drawn_pages(&self) -> usize {
        self.shown.len()
    }

    #[cfg(test)]
    pub fn drawn_scale(&self, page: usize) -> Option<f32> {
        [true, false]
            .into_iter()
            .find_map(|detail| Some(self.shown.get(&Slot { page, detail })?.want.scale))
    }

    #[cfg(test)]
    pub fn viewport(&self) -> &underleaf::view::Viewport {
        self.view.viewport()
    }

    #[cfg(test)]
    pub fn caret_text(&self) -> Option<(&PageText, usize)> {
        let caret = self.view.caret()?;
        Some((self.texts.page_text(caret.page)?, caret.glyph))
    }

    #[cfg(test)]
    pub fn find_word(&self, word: &str) -> Option<(Point<Pixels>, Point<Pixels>)> {
        let glyphs = &self.texts.page_text(0)?.glyphs;
        let first = (0..glyphs.len()).find(|first| {
            let text: String = glyphs[*first..]
                .iter()
                .take(word.len())
                .map(|glyph| glyph.text.as_str())
                .collect();
            text == word
        })?;
        let middle = |glyph: usize| {
            let rect = glyphs[glyph].rect;
            let (x, y) = ((rect.x0 + rect.x1) / 2.0, (rect.y0 + rect.y1) / 2.0);
            let (x, y) = self.view.viewport().to_window(0, x, y)?;
            Some(self.bounds.origin + point(px(x), px(y)))
        };
        Some((middle(first)?, middle(first + word.len() - 1)?))
    }

    pub fn current_page(&self) -> Option<usize> {
        if let Some(caret) = self.view.caret() {
            return Some(caret.page);
        }
        let viewport = self.view.viewport();
        shield::run(|| viewport.hit(0.0, viewport.window_size().height / 2.0))
            .flatten()
            .map(|hit| hit.page)
    }

    fn paper_changed(
        &mut self,
        _: Entity<Paper>,
        event: &PaperEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            PaperEvent::Loaded => {
                self.load(cx);
                if let Some(workspace) = self.workspace.upgrade() {
                    let root = self.paper.read(cx).root().to_path_buf();
                    let status = workspace
                        .read(cx)
                        .status_bar()
                        .read(cx)
                        .item_of_type::<crate::word_count::WordCountStatus>();
                    if let Some(status) = status {
                        status.update(cx, |status, cx| status.refresh(root, cx));
                    }
                }
            }
            PaperEvent::Message(message) => {
                self.workspace
                    .update(cx, |workspace, cx| tell(workspace, message.clone(), cx))
                    .ok();
            }
            PaperEvent::Prepared => self.draw_ahead(cx),
            PaperEvent::LookChanged => self.drop_ahead(cx),
            PaperEvent::StateChanged | PaperEvent::BarsChanged => {}
        }
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.guard(cx, Self::fill);
        if let Some((page, _)) = self.waiting {
            self.request_text(page, cx);
        }
        self.run_search(cx);
    }

    fn draw_ahead(&mut self, cx: &mut Context<Self>) {
        self.drop_ahead(cx);
        let paper = self.paper.read(cx);
        let (shown, exact) = (paper.pdf().map(|pdf| pdf.revision), paper.exact_revision());
        let Some(pdf) = paper.prepared().filter(|pdf| Some(pdf.revision) != shown).cloned() else {
            return;
        };
        let (revision, cut) = (pdf.revision, pdf.glimpse_pages().unwrap_or(0));
        let mut ahead = Ahead {
            revision,
            images: HashMap::new(),
            tasks: HashMap::new(),
        };
        for (slot, shown) in &self.shown {
            let want = Want {
                revision,
                ..shown.want.clone()
            };
            if slot.page >= cut && Some(shown.want.revision) == exact {
                let (image, rect) = (shown.image.clone(), shown.rect);
                ahead.images.insert(*slot, Shown { image, rect, want });
                continue;
            }
            let pending = pdf.document.render(RenderRequest {
                page: slot.page,
                scale: want.scale,
                clip: want.clip,
                theme: want.theme.clone(),
            });
            let slot = *slot;
            let task = cx.spawn(async move |this, cx| {
                let bitmap = pending.await;
                this.update(cx, |this, cx| {
                    let Some(ahead) = this.ahead.as_mut().filter(|ahead| ahead.revision == revision)
                    else {
                        return;
                    };
                    ahead.tasks.remove(&slot);
                    if let Some((image, rect)) = bitmap.log_err().and_then(to_image) {
                        ahead.images.insert(slot, Shown { image, rect, want });
                    }
                    cx.notify();
                })
                .ok();
            });
            ahead.tasks.insert(slot, task);
        }
        self.ahead = Some(ahead);
    }

    fn drop_ahead(&mut self, cx: &mut App) {
        let Some(ahead) = self.ahead.take() else {
            return;
        };
        let kept: Vec<_> = self.shown.values().map(|shown| shown.image.clone()).collect();
        for (_, shown) in ahead.images {
            if !kept.iter().any(|image| Arc::ptr_eq(image, &shown.image)) {
                cx.defer(move |cx| cx.drop_image(shown.image, None));
            }
        }
    }

    fn take_ahead(&mut self, revision: usize, cx: &mut Context<Self>) {
        if self.ahead.as_ref().is_some_and(|ahead| ahead.revision != revision) {
            self.drop_ahead(cx);
        }
        let Some(mut ahead) = self.ahead.take() else {
            return;
        };
        let theme = self.theme(cx);
        let stale: Vec<_> = ahead
            .images
            .iter()
            .filter(|(slot, shown)| {
                let now = self.shown.get(slot).map(|now| &now.want);
                let want = &shown.want;
                !now.is_some_and(|now| now.scale == want.scale && now.clip == want.clip && now.theme == want.theme)
                    || want.theme != theme
            })
            .map(|(slot, _)| *slot)
            .collect();
        let mut dropped = Ahead { revision: ahead.revision, images: HashMap::new(), tasks: HashMap::new() };
        for slot in stale {
            dropped.images.extend(ahead.images.remove_entry(&slot));
        }
        self.ahead = Some(dropped);
        self.drop_ahead(cx);
        for (slot, shown) in ahead.images {
            self.rendering.remove(&slot);
            self.failed.remove(&slot);
            let image = shown.image.clone();
            let old = self.shown.insert(slot, shown);
            if let Some(old) = old.filter(|old| !Arc::ptr_eq(&old.image, &image)) {
                cx.defer(move |cx| cx.drop_image(old.image, None));
            }
        }
    }

    fn fill(&mut self, cx: &mut Context<Self>) {
        self.text_tasks.clear();
        self.no_text.clear();
        self.links = None;
        self.figure_tasks.clear();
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
        let whole = self.paper.read(cx).target().figure.is_none();
        if let Some((left, right)) = pdf.text_box.filter(|_| whole) {
            self.view.viewport_mut().set_text_box(left, right);
        }
        self.texts.pages.resize_with(pages, || None);
        self.texts.revision = pdf.revision;
        let revision = pdf.revision;
        self.followed_caret = self.view.caret().map(|caret| (revision, caret));
        self.take_ahead(revision, cx);
    }

    fn theme(&self, cx: &App) -> Theme {
        if !self.paper.read(cx).is_dark(cx) {
            return Theme::Light;
        }
        let look = look(true, cx);
        let colors = look.colors();
        Theme::Dark(Palette {
            background: rgb(colors.editor_background),
            foreground: rgb(colors.editor_foreground),
            ..Palette::default()
        })
    }

    fn page_theme(&mut self, page: usize, theme: &Theme, cx: &mut Context<Self>) -> Option<Theme> {
        let Theme::Dark(palette) = theme else {
            return Some(Theme::Light);
        };
        let paper = self.paper.read(cx);
        if paper.switches().is_empty() {
            return Some(theme.clone());
        }
        let revision = paper.revision()?;
        if let Some((known, figures)) = self.figures.get(&page)
            && *known == revision
        {
            return Some(Theme::Dark(Palette {
                switched: switches::indices(figures, paper.switches()),
                ..palette.clone()
            }));
        }
        if !self.figure_tasks.contains_key(&page) {
            let figures = paper.figures(page, cx);
            let task = cx.spawn(async move |this, cx| {
                let figures = figures.await.unwrap_or_default();
                this.update(cx, |this, cx| {
                    this.figure_tasks.remove(&page);
                    this.figures.insert(page, (revision, figures));
                    cx.notify();
                })
                .ok();
            });
            self.figure_tasks.insert(page, task);
        }
        None
    }

    fn figure_pressed(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        if self.theme(cx) == Theme::Light {
            return;
        }
        let (x, y) = self.local(event.position);
        let hit = self.guard(cx, |this, _| this.view.viewport().hit(x, y));
        let Some(hit) = hit.flatten() else {
            return;
        };
        let position = event.position;
        let paper = self.paper.clone();
        let figures = paper.read(cx).figures(hit.page, cx);
        cx.spawn_in(window, async move |this, cx| {
            let figures = figures.await.unwrap_or_default();
            let under = figures.into_iter().filter(|it| it.contains(hit.x, hit.y));
            let Some(figure) = under.min_by(|a, b| a.area().total_cmp(&b.area())) else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                if this.paper == paper && this.theme(cx) != Theme::Light {
                    this.open_figure_menu(figure, position, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn open_figure_menu(
        &mut self,
        figure: Switch,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = self.focus_handle.clone();
        let paper = self.paper.clone();
        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.context(focus).entry(text::SWITCH, None, move |_, cx| {
                paper.update(cx, |paper, cx| paper.switch_figure(figure.clone(), cx));
            })
        });
        window.focus(&menu.focus_handle(cx), cx);
        let closed = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.figure_menu = None;
            window.focus(&this.focus_handle, cx);
            cx.notify();
        });
        self.figure_menu = Some((menu, position, closed));
        cx.notify();
    }

    fn switch_theme(&mut self, from: Point<Pixels>, _: &mut Window, cx: &mut Context<Self>) {
        self.drop_ahead(cx);
        let old = match self.flip.take() {
            Some(flip) => std::mem::replace(&mut self.shown, flip.old),
            None => std::mem::take(&mut self.shown),
        };
        self.failed.clear();
        self.flip = Some(Flip {
            old,
            theme: self.theme(cx),
            around: surround(self.paper.read(cx).is_dark(cx), cx),
            from,
            start: None,
        });
        self.rendering.clear();
        self.paper.update(cx, |paper, cx| paper.switch_theme(cx));
        cx.notify();
    }

    fn end_flip(&mut self, window: &mut Window) {
        if let Some(flip) = self.flip.take() {
            for (_, shown) in flip.old {
                window.drop_image(shown.image).log_err();
            }
        }
    }

    fn circle(&mut self, visible: &[VisiblePage], window: &mut Window) -> Option<Pixels> {
        let ready = visible.iter().all(|page| {
            let slot = Slot {
                page: page.page,
                detail: false,
            };
            self.shown.contains_key(&slot) || self.failed.contains_key(&slot)
        });
        let bounds = self.bounds;
        let flip = self.flip.as_mut()?;
        if flip.start.is_none() && ready {
            flip.start = Some(Instant::now());
        }
        let share = flip.start.map_or(0.0, |start| {
            start.elapsed().as_secs_f32() / FLIP.as_secs_f32()
        });
        if share >= 1.0 {
            self.end_flip(window);
            return None;
        }
        window.request_animation_frame();
        let far = |at: Pixels, from: Pixels, to: Pixels| f32::from((at - from).max(to - at));
        let full = far(flip.from.x, bounds.left(), bounds.right()).hypot(far(
            flip.from.y,
            bounds.top(),
            bounds.bottom(),
        ));
        let eased = ease_in_out(share);
        Some(px(match flip.theme {
            Theme::Light => full * (1.0 - eased),
            Theme::Dark(_) => full * eased,
        }))
    }

    fn want(
        &self,
        page: &VisiblePage,
        scale_factor: f32,
        revision: usize,
        theme: &Theme,
    ) -> (Want, Option<Want>) {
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
            theme: theme.clone(),
        };
        let detail = (full > most).then_some(Want {
            revision,
            scale: full,
            clip: Some(page.visible),
            theme: theme.clone(),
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
        self.current_window = window.window_handle();
        let (width, height) = (bounds.size.width.into(), bounds.size.height.into());
        let known = self.view.viewport().window_size();
        if (known.width, known.height) != (width, height) {
            self.view.viewport_mut().set_window(width, height);
        }
        if width > 0.0
            && let Some(spot) = self.unseen.take()
        {
            self.view.viewport_mut().reveal(spot.page, spot.rect);
        }
        let scale_factor = window.scale_factor();
        let visible = self.view.viewport().visible();
        let theme = self.theme(cx);
        let mut frames = Frames {
            below: Layer::default(),
            above: None,
            marks: Vec::new(),
        };
        let Some(revision) = self.paper.read(cx).pdf().map(|pdf| pdf.revision) else {
            return frames;
        };
        let mut wanted = HashSet::new();
        for page in &visible {
            let Some(theme) = self.page_theme(page.page, &theme, cx) else {
                wanted.extend([false, true].map(|detail| Slot {
                    page: page.page,
                    detail,
                }));
                self.rendering.retain(|slot, _| slot.page != page.page);
                continue;
            };
            let (base, detail) = self.want(page, scale_factor, revision, &theme);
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
        let drawing = self.rendering.keys().any(|slot| wanted.contains(slot));
        for page in around.into_iter().flatten() {
            if page < self.texts.pages.len() {
                let slot = Slot {
                    page,
                    detail: false,
                };
                let page = VisiblePage {
                    page,
                    ..VisiblePage::default()
                };
                wanted.insert(slot);
                if drawing {
                    continue;
                }
                match self.page_theme(page.page, &theme, cx) {
                    Some(theme) => {
                        let want = self.want(&page, scale_factor, revision, &theme).0;
                        self.request(slot, want, cx);
                    }
                    None => {
                        self.rendering.remove(&slot);
                    }
                }
            }
        }
        if let Some(caret) = self.view.caret() {
            self.request_text(caret.page, cx);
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
        let radius = self.circle(&visible, window);
        let dark = self.paper.read(cx).is_dark(cx);
        let layer = |shown: &HashMap<Slot, Shown>, theme: &Theme, around: Hsla| {
            let mut layer = Layer {
                window: bounds,
                around,
                paper: paper_color(theme),
                ..Layer::default()
            };
            for page in &visible {
                let origin = (page.rect.x0, page.rect.y0);
                let whole = Rect {
                    x0: 0.0,
                    y0: 0.0,
                    x1: (page.rect.x1 - page.rect.x0) / scale,
                    y1: (page.rect.y1 - page.rect.y0) / scale,
                };
                layer.pages.push(place(origin, whole));
                for detail in [false, true] {
                    let slot = Slot {
                        page: page.page,
                        detail,
                    };
                    if let Some(shown) = shown.get(&slot) {
                        layer
                            .images
                            .push((shown.image.clone(), place(origin, shown.rect)));
                    }
                }
            }
            layer
        };
        frames.below = layer(&self.shown, &theme, surround(dark, cx));
        if let (Some(flip), Some(radius)) = (&self.flip, radius) {
            let circle = Circle {
                center: flip.from,
                radius,
            };
            let old = layer(&flip.old, &flip.theme, flip.around);
            if flip.theme == Theme::Light {
                frames.above = Some((old, circle));
            } else {
                let new = std::mem::replace(&mut frames.below, old);
                frames.above = Some((new, circle));
            }
        }
        let caret = self.view.caret_rects(&self.texts);
        let focused = self.focus_handle.is_focused(window);
        let look = look(dark, cx);
        let player = look.players().local();
        let selection = self.view.selection();
        let changed = look.colors().version_control_modified;
        let matches = self.view.search_matches();
        let current = self.view.current_match();
        let found = look.colors().search_match_background;
        let active = look.colors().search_active_match_background;
        for page in &visible {
            let origin = (page.rect.x0, page.rect.y0);
            for bar in self.paper.read(cx).bars(page.page) {
                let bar = beside(*bar, scale);
                frames.marks.push(fill(place(origin, bar), changed));
            }
            let first = matches.partition_point(|found| found.page < page.page);
            let here = matches.iter().enumerate().skip(first);
            for (index, matched) in here.take_while(|(_, found)| found.page == page.page) {
                let color = if current == Some(index) { active } else { found };
                for rect in &matched.rects {
                    frames.marks.push(fill(place(origin, *rect), color));
                }
            }
            if let Some((from, to)) = selection
                && (from.page..=to.page).contains(&page.page)
            {
                let from = from.max(Caret {
                    page: page.page,
                    glyph: 0,
                });
                let to = to.min(Caret {
                    page: page.page,
                    glyph: usize::MAX,
                });
                for (_, rect) in selection_rects(from, to, &self.texts).unwrap_or_default() {
                    frames
                        .marks
                        .push(fill(place(origin, rect), player.selection));
                }
            }
            if let Some(caret) = caret.filter(|caret| caret.page == page.page)
                && (focused || follows(cx))
            {
                frames
                    .marks
                    .push(fill(place(origin, caret.line), player.cursor.opacity(0.08)));
                let bounds = place(origin, caret.caret);
                let accent = look.colors().text_accent;
                frames.marks.push(if focused {
                    fill(bounds, accent.opacity(0.6))
                } else {
                    outline(bounds, accent, BorderStyle::Solid)
                });
            }
        }
        frames
    }

    fn request(&mut self, slot: Slot, want: Want, cx: &mut Context<Self>) {
        let satisfied = |have: &Want| {
            have.revision == want.revision
                && have.theme == want.theme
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
            || self.failed.get(&slot).is_some_and(satisfied)
        {
            return;
        }
        if self
            .rendering
            .get(&slot)
            .is_some_and(|rendering| rendering.want.theme != want.theme)
        {
            self.rendering.remove(&slot);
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
        #[cfg(test)]
        self.rendered.push(want.revision);
        let pending = document.render(RenderRequest {
            page: slot.page,
            scale: want.scale,
            clip: want.clip,
            theme: want.theme.clone(),
        });
        let task = cx.spawn({
            let want = want.clone();
            async move |this, cx| {
                let bitmap = pending.await;
                this.update(cx, |this, cx| {
                    if this
                        .rendering
                        .get(&slot)
                        .is_some_and(|rendering| rendering.want == want)
                    {
                        this.rendering.remove(&slot);
                    }
                    if let Some((image, rect)) = bitmap.log_err().and_then(to_image) {
                        this.failed.remove(&slot);
                        let old = this.shown.insert(slot, Shown { image, rect, want });
                        if let Some(old) = old {
                            cx.defer(move |cx| cx.drop_image(old.image, None));
                        }
                    } else {
                        let stale = this.shown.get(&slot).is_some_and(|shown| {
                            shown.want.revision != want.revision || shown.want.theme != want.theme
                        });
                        if stale && let Some(old) = this.shown.remove(&slot) {
                            cx.defer(move |cx| cx.drop_image(old.image, None));
                        }
                        this.failed.insert(slot, want);
                    }
                    cx.notify();
                })
                .ok();
            }
        });
        self.rendering.insert(slot, Rendering { want, _task: task });
    }

    fn request_text(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(pdf) = self.paper.read(cx).pdf().cloned() else {
            return;
        };
        let known = self.texts.pages.get(page).and_then(Option::as_ref);
        if known.is_some_and(|text| text.revision == pdf.revision)
            || self.text_tasks.contains_key(&page)
        {
            return;
        }
        if self.no_text.contains(&(page, pdf.revision)) {
            self.give_up(page);
            return;
        }
        let pending = pdf.document.text(page);
        let task = cx.spawn(async move |this, cx| {
            let text = pending.await.log_err();
            this.update(cx, |this, cx| {
                this.text_tasks.remove(&page);
                let Some(text) = text else {
                    this.no_text.insert((page, pdf.revision));
                    this.give_up(page);
                    return;
                };
                if let Some(slot) = this.texts.pages.get_mut(page) {
                    let old = slot.replace(Text {
                        revision: pdf.revision,
                        text: text.clone(),
                    });
                    if let (Some(old), Some(caret)) = (old, this.view.caret())
                        && caret.page == page
                    {
                        let glyph = follow(&old.text, &text, caret.glyph);
                        let moved = Caret { page, glyph };
                        this.guard(cx, |this, _| {
                            this.view.set_caret(moved, &this.texts)
                        });
                        this.followed_caret = Some((pdf.revision, moved));
                    }
                }
                if this.wants_caret {
                    this.place_caret(cx);
                }
                this.resume(page, cx);
            })
            .ok();
        });
        self.text_tasks.insert(page, task);
    }

    pub fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        let local = position - self.bounds.origin;
        (local.x.into(), local.y.into())
    }

    fn zoom(&mut self, factor: f32, position: Point<Pixels>, cx: &mut Context<Self>) {
        if (factor - 1.0).abs() < 1e-4 {
            return;
        }
        let (x, y) = self.local(position);
        self.guard(cx, |this, _| this.view.viewport_mut().zoom_at(factor, x, y));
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
        self.zoom(event.delta.exp(), event.position, cx);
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
            Some((gesture, last))
                if precise
                    && event.touch_phase != TouchPhase::Started
                    && last.elapsed() < GESTURE =>
            {
                gesture
            }
            _ => wanted,
        };
        self.gesture = Some((gesture, Instant::now()));
        let delta = event.delta.pixel_delta(LINE);
        match gesture {
            Gesture::Zoom => {
                let factor = (f32::from(delta.y) * WHEEL_ZOOM).exp();
                self.zoom(factor, event.position, cx);
            }
            Gesture::Scroll => {
                let (x, y) = (f32::from(delta.x), f32::from(delta.y));
                self.guard(cx, |this, _| {
                    let viewport = this.view.viewport_mut();
                    let sideways = viewport.mode() == Mode::Free && x.abs() > y.abs() * 0.5;
                    viewport.scroll_by(if sideways { -x } else { 0.0 }, -y);
                });
                self.scrolled = true;
                self.place_changed(cx);
                cx.notify();
            }
        }
        cx.stop_propagation();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.stop_waiting();
        if let Some(search) = &mut self.search {
            search.accepted = false;
        }
        let (x, y) = self.local(event.position);
        let clicked = self.guard(cx, |this, _| {
            let clicked = this.view.click(x, y, &this.texts);
            (clicked, this.view.viewport().hit(x, y))
        });
        let Some((clicked, hit)) = clicked else {
            return;
        };
        self.pressed = (matches!(clicked, Ok(Some(_))) && event.click_count == 1)
            .then_some(event.position);
        if let Err(page) = clicked {
            self.request_text(page, cx);
        }
        if event.click_count == 2
            && let Some(hit) = hit
        {
            self.follow_source = None;
            self.jump_from(hit.page, At::Point { x: hit.x, y: hit.y }, cx);
        } else if matches!(clicked, Ok(Some(_))) {
            self.schedule_follow_source(cx);
        }
        cx.notify();
    }

    fn release(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.pressed = None;
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !event.dragging() {
            self.pressed = None;
        }
        let Some(pressed) = self.pressed else {
            return;
        };
        let moved = event.position - pressed;
        if !self.view.is_selecting() && moved.x.abs().max(moved.y.abs()) < DRAG {
            return;
        }
        let (x, y) = self.local(event.position);
        self.guard(cx, |this, _| {
            let Ok(Some(caret)) = this.view.hit_glyph(x, y, &this.texts) else {
                return;
            };
            if this.view.caret() == Some(caret) {
                return;
            }
            if !this.view.is_selecting() {
                this.view.run(Command::ToggleVisual, &this.texts);
            }
            this.view.set_caret(caret, &this.texts);
        });
        cx.notify();
    }

    fn jump(&mut self, _: &Jump, _: &mut Window, cx: &mut Context<Self>) {
        self.follow_source = None;
        let caret = match self.guard(cx, |this, _| this.view.settle_caret(&this.texts)) {
            Some(Ok(Some(caret))) => caret,
            Some(Err(page)) => {
                self.request_text(page, cx);
                return;
            }
            _ => return,
        };
        let Some(at) = self.caret_at_position(caret, cx) else {
            return;
        };
        self.jump_from(caret.page, at, cx);
    }

    fn jump_from(&mut self, page: usize, at: At, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let origin = self.paper.read(cx).inverse(page, at, cx);
        let view = cx.entity();
        let main = self.main;
        cx.spawn(async move |_, cx| {
            if let Some(origin) = origin.await {
                main.update(cx, |_, window, cx| {
                    workspace.update(cx, |workspace, cx| {
                        if workspace.pane_for(&view).is_none() {
                            window.activate_window();
                        }
                        open_origin(workspace, &view, origin, window, cx)
                    })
                })?
                .await?;
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    }

    fn recompile(&mut self, _: &Recompile, _: &mut Window, cx: &mut Context<Self>) {
        let paper = self.paper.clone();
        let (main, workspace) = (self.main, self.workspace.clone());
        cx.defer(move |cx| {
            main.update(cx, |_, window, cx| {
                workspace.update(cx, |workspace, cx| {
                    save_and_build(workspace, paper, window, cx)
                })
            })
            .and_then(|updated| updated)
            .log_err();
        });
    }

    pub(crate) fn fit_text(&mut self, _: &FitText, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(Mode::FitText, cx);
    }

    pub(crate) fn fit_page(&mut self, _: &FitPage, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(Mode::FitPage, cx);
    }

    pub fn toggle_dark(
        &mut self,
        _: &ToggleDarkMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_theme(self.bounds.top_right(), window, cx);
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.settle = None;
        self.guard(cx, |this, _| this.view.viewport_mut().set_mode(mode));
        self.place_changed(cx);
        cx.notify();
    }

    fn keep(&self, cx: &App) -> Task<()> {
        if self.view.viewport().page_count() == 0 {
            return Task::ready(());
        }
        keep_place(&self.paper.read(cx).key(), self.place(), cx)
    }

    fn place_changed(&mut self, cx: &mut Context<Self>) {
        self.save_place = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_PLACE).await;
            this.update(cx, |this, cx| {
                this.keep(cx).detach();
                cx.emit(PdfViewEvent::PlaceChanged);
            })
            .ok();
        }));
    }

    fn menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let options = self.paper.read(cx).options().clone();
        let focus = self.focus_handle.clone();
        let follows = follows(cx);
        let workspace = self.workspace.clone();
        let view = cx.weak_entity();
        PopoverMenu::new("build-menu")
            .trigger_with_tooltip(
                IconButton::new("build-options", IconName::ChevronDown).icon_size(IconSize::Small),
                Tooltip::text(text::OPTIONS),
            )
            .menu(move |window, cx| {
                let options = options.clone();
                let focus = focus.clone();
                let view = view.upgrade()?;
                let apart = workspace
                    .upgrade()
                    .is_some_and(|workspace| workspace.read(cx).pane_for(&view).is_none());
                Some(ContextMenu::build(window, cx, move |menu, _, _| {
                    let entry = |label: &'static str, action: Box<dyn Action>, on| {
                        let focus = focus.clone();
                        ContextMenuEntry::new(label)
                            .toggleable(IconPosition::Start, on)
                            .action(action.boxed_clone())
                            .handler(move |window, cx| {
                                window.focus(&focus, cx);
                                window.dispatch_action(action.boxed_clone(), cx);
                            })
                    };
                    menu.context(focus.clone())
                        .item(entry(
                            text::STOP,
                            Box::new(ToggleStopAtFirstError),
                            options.stop_at_first_error,
                        ))
                        .item(entry(text::FOLLOW, Box::new(ToggleFollow), follows))
                        .item(entry(text::WINDOW, Box::new(ToggleWindow), apart))
                }))
            })
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paper = self.paper.read(cx);
        let state = paper.state();
        let figure = paper.target().figure.is_some();
        let mode = self.view.viewport().mode();
        let failed = state == BuildState::Failed;
        let errors = failed
            .then(|| {
                paper.outcome().map_or(0, |outcome| {
                    outcome
                        .findings
                        .iter()
                        .filter(|finding| matches!(finding.kind, Kind::Error | Kind::Unbalanced))
                        .count()
                })
            })
            .unwrap_or(0);
        let log_name = failed.then(|| {
            paper
                .outcome()
                .and_then(|outcome| outcome.log.file_name())
                .map(|name| name.to_string_lossy().into_owned())
        }).flatten();
        let focus = self.focus_handle.clone();
        let color = if failed {
            Color::Custom(cx.theme().colors().editor_background)
        } else {
            Color::Default
        };
        let arrows = Icon::new(IconName::ArrowCircle)
            .size(IconSize::Small)
            .color(color);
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
                    .child(Label::new(text::RECOMPILE).color(color)),
            )
            .tooltip(move |_, cx| {
                if failed {
                    let (title, meta) = text::failed_tooltip(errors, log_name.as_deref());
                    Tooltip::with_meta_in(title, Some(&Recompile), meta, &focus, cx)
                } else {
                    Tooltip::for_action_in(text::RECOMPILE, &Recompile, &focus, cx)
                }
            })
            .on_click(cx.listener(|this, _, window, cx| this.recompile(&Recompile, window, cx)))
            .when(failed, |button| button.style(ButtonStyle::Transparent));
        let recompile = div()
            .rounded_sm()
            .when(failed, |around| around.bg(cx.theme().status().error))
            .child(recompile);
        h_flex()
            .w_full()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().colors().border)
            .bg(cx.theme().colors().toolbar_background)
            .child(recompile)
            .child(self.menu(cx))
            .when(figure, |bar| {
                bar.child(
                    Button::new("paper", text::PAPER)
                        .tooltip(|_, cx| Tooltip::for_action(text::PAPER, &ShowPaper, cx))
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowPaper), cx)),
                )
            })
            .when(self.fixes.0 > 0, |bar| {
                bar.child(
                    Label::new(text::fixes(self.fixes.0))
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
            })
            .child(div().flex_1())
            .child(
                ButtonLike::new("dark")
                    .child(contrast(cx))
                    .tooltip(|_, cx| Tooltip::for_action(text::DARK, &ToggleDarkMode, cx))
                    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                        this.switch_theme(event.position(), window, cx)
                    })),
            )
            .child(
                ButtonLike::new("fit-text")
                    .child(fit_icon(false, mode == Mode::FitText, cx))
                    .toggle_state(mode == Mode::FitText)
                    .tooltip(|_, cx| Tooltip::for_action(text::FIT_TEXT, &FitText, cx))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.fit_text(&FitText, window, cx)),
                    ),
            )
            .child(
                ButtonLike::new("fit-page")
                    .child(fit_icon(true, mode == Mode::FitPage, cx))
                    .toggle_state(mode == Mode::FitPage)
                    .tooltip(|_, cx| Tooltip::for_action(text::FIT_PAGE, &FitPage, cx))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.fit_page(&FitPage, window, cx)),
                    ),
            )
    }
}

fn look(dark: bool, cx: &App) -> Arc<theme::Theme> {
    let zed = cx.theme();
    if zed.appearance().is_light() != dark {
        return zed.clone();
    }
    let wanted = if dark {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    let name = match &ThemeSettings::get_global(cx).theme {
        ThemeSelection::Static(name) => name,
        ThemeSelection::Dynamic { dark: name, .. } if dark => name,
        ThemeSelection::Dynamic { light, .. } => light,
    };
    let themes = ThemeRegistry::global(cx);
    themes
        .get(&name.0)
        .ok()
        .filter(|theme| theme.appearance() == wanted)
        .or_else(|| themes.get(default_theme(wanted)).ok())
        .unwrap_or_else(|| zed.clone())
}

fn surround(dark: bool, cx: &App) -> Hsla {
    look(dark, cx).colors().panel_background
}

fn contrast(cx: &App) -> impl IntoElement {
    let color = cx.theme().colors().icon;
    div()
        .size(px(12.0))
        .rounded_full()
        .border_1()
        .border_color(color)
        .child(div().w(px(5.0)).h_full().rounded_l_full().bg(color))
}

fn fit_icon(page: bool, selected: bool, cx: &App) -> impl IntoElement {
    let color = if selected {
        Color::Selected.color(cx)
    } else {
        Color::Default.color(cx)
    };
    let size = IconSize::Small.rems();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let s = f32::from(bounds.size.width.min(bounds.size.height)) / 16.0;
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let pt = |x: f32, y: f32| point(px(ox + x * s), px(oy + y * s));
            let stroke = |width: f32| {
                PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                    line_width: width * s,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                }))
            };
            let mut arrow = stroke(1.2);
            arrow.move_to(pt(2.5, 3.2));
            arrow.line_to(pt(13.5, 3.2));
            arrow.move_to(pt(4.3, 1.5));
            arrow.line_to(pt(2.5, 3.2));
            arrow.line_to(pt(4.3, 4.9));
            arrow.move_to(pt(11.7, 1.5));
            arrow.line_to(pt(13.5, 3.2));
            arrow.line_to(pt(11.7, 4.9));
            if let Ok(path) = arrow.build() {
                window.paint_path(path, color);
            }
            if page {
                let mut sheet = stroke(1.2);
                sheet.move_to(pt(2.5, 14.0));
                sheet.line_to(pt(2.5, 8.2));
                sheet.curve_to(pt(3.7, 7.0), pt(2.5, 7.0));
                sheet.line_to(pt(12.3, 7.0));
                sheet.curve_to(pt(13.5, 8.2), pt(13.5, 7.0));
                sheet.line_to(pt(13.5, 14.0));
                if let Ok(path) = sheet.build() {
                    window.paint_path(path, color);
                }
                let mut lines = stroke(1.15);
                lines.move_to(pt(5.2, 9.8));
                lines.line_to(pt(10.8, 9.8));
                lines.move_to(pt(5.2, 12.3));
                lines.line_to(pt(9.2, 12.3));
                if let Ok(path) = lines.build() {
                    window.paint_path(path, color);
                }
            } else {
                let mut lines = stroke(1.2);
                lines.move_to(pt(2.5, 8.2));
                lines.line_to(pt(13.5, 8.2));
                lines.move_to(pt(2.5, 11.0));
                lines.line_to(pt(13.5, 11.0));
                lines.move_to(pt(2.5, 13.8));
                lines.line_to(pt(10.2, 13.8));
                if let Ok(path) = lines.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .size(size)
    .flex_none()
}

pub fn beside(line: Rect, scale: f32) -> Rect {
    let x0 = (line.x0 - BAR.0 / scale).max(0.0);
    Rect {
        x0,
        x1: x0 + BAR.1 / scale,
        ..line
    }
}

fn contains(outer: Rect, inner: Rect) -> bool {
    const SLACK: f32 = 0.01;
    outer.x0 <= inner.x0 + SLACK
        && outer.y0 <= inner.y0 + SLACK
        && outer.x1 >= inner.x1 - SLACK
        && outer.y1 >= inner.y1 - SLACK
}

fn to_link(link: &pdf::Link) -> Link {
    Link {
        rect: link.rect,
        target: match &link.target {
            pdf::Target::Page { page, x, y } => LinkTarget::Page {
                page: *page,
                x: *x,
                y: *y,
            },
            pdf::Target::Uri(uri) => LinkTarget::Uri(uri.clone()),
        },
    }
}

fn to_image(bitmap: Bitmap) -> Option<(Arc<RenderImage>, Rect)> {
    let pixels = RgbaImage::from_raw(bitmap.width, bitmap.height, bitmap.bgra)?;
    let image = RenderImage::new(vec![Frame::new(pixels)]);
    Some((Arc::new(image), bitmap.rect))
}

fn rgb(color: Hsla) -> [u8; 3] {
    let color = color.to_rgb();
    [color.r, color.g, color.b].map(|channel| (channel * 255.0).round() as u8)
}

fn paper_color(theme: &Theme) -> Hsla {
    match theme {
        Theme::Light => gpui::white(),
        Theme::Dark(palette) => {
            let [r, g, b] = palette.background.map(u32::from);
            gpui::rgb(r << 16 | g << 8 | b).into()
        }
    }
}

fn paint_layer(layer: &Layer, window: &mut Window) {
    window.paint_quad(fill(layer.window, layer.around));
    for page in &layer.pages {
        window.paint_quad(fill(*page, layer.paper));
    }
    for (image, bounds) in &layer.images {
        window
            .paint_image(
                *bounds,
                *bounds,
                Corners::default(),
                image.clone(),
                0,
                false,
            )
            .log_err();
    }
}

fn paint(bounds: Bounds<Pixels>, frames: Frames, window: &mut Window, _: &mut App) {
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        paint_layer(&frames.below, window);
        if let Some((layer, circle)) = &frames.above {
            let step = px(1.0);
            let end = bounds.bottom().min(circle.center.y + circle.radius);
            let mut top = bounds.top().max(circle.center.y - circle.radius);
            while top < end {
                let height = f32::from(top + step / 2.0 - circle.center.y);
                let radius = f32::from(circle.radius);
                let half = px((radius * radius - height * height).max(0.0).sqrt());
                let strip = Bounds::new(point(circle.center.x - half, top), size(half * 2.0, step));
                window.with_content_mask(Some(ContentMask { bounds: strip }), |window| {
                    paint_layer(layer, window)
                });
                top += step;
            }
        }
        for mark in frames.marks {
            window.paint_quad(mark);
        }
    });
    frame_log();
}

fn frame_log() {
    static LOG: std::sync::OnceLock<Option<std::sync::Mutex<std::fs::File>>> =
        std::sync::OnceLock::new();
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let Some(file) = LOG.get_or_init(|| {
        std::env::var_os("UNDERLEAF_FRAMES")
            .and_then(|path| std::fs::File::create(path).ok())
            .map(std::sync::Mutex::new)
    }) else {
        return;
    };
    let micros = START.get_or_init(Instant::now).elapsed().as_micros();
    if let Ok(mut file) = file.lock() {
        std::io::Write::write_all(&mut *file, format!("{micros}\n").as_bytes()).ok();
    }
}

impl Render for PdfView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let paper = self.paper.read(cx);
        let message = match (paper.pdf(), paper.state()) {
            (Some(_), _) => None,
            (None, BuildState::Building) => Some(text::BUILDING.to_string()),
            (None, state) => {
                let known = match state {
                    BuildState::Ready => text::UNREADABLE,
                    _ => text::NO_PDF,
                };
                Some(paper.fault().unwrap_or(known).to_string())
            }
        };
        let search_bar = self.search_bar(cx);
        let pages = v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .bg(cx.theme().colors().editor_background)
            .child(self.toolbar(cx))
            .child(
                div()
                    .id("pdf")
                    .key_context("UnderleafPdf")
                    .track_focus(&self.focus_handle)
                    .on_action(cx.listener(Self::jump))
                    .on_action(cx.listener(Self::motion))
                    .on_action(cx.listener(Self::recompile))
                    .on_action(cx.listener(Self::toggle_dark))
                    .on_action(cx.listener(Self::toggle_follow))
                    .on_action(cx.listener(Self::fit_text))
                    .on_action(cx.listener(Self::fit_page))
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .on_scroll(cx.listener(Self::scroll))
                    .on_pinch(cx.listener(Self::pinch))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::figure_pressed))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
                    .on_mouse_move(cx.listener(Self::mouse_move))
                    .map(|this| match message {
                        Some(message) => this.child(
                            h_flex()
                                .size_full()
                                .justify_center()
                                .p_4()
                                .child(
                                    div()
                                        .max_w_full()
                                        .text_center()
                                        .child(Label::new(message).color(Color::Muted)),
                                ),
                        ),
                        None => this.child(
                            canvas(
                                move |bounds, window, cx| {
                                    view.update(cx, |view, cx| {
                                        view.guard(cx, |view, cx| view.layout(bounds, window, cx))
                                            .unwrap_or_default()
                                    })
                                },
                                paint,
                            )
                            .size_full(),
                        ),
                    }),
            );
        let menu = self.figure_menu.as_ref().map(|(menu, position, _)| {
            deferred(
                anchored()
                    .position(*position)
                    .anchor(Anchor::TopLeft)
                    .snap_to_window_with_margin(px(8.0))
                    .child(menu.clone()),
            )
            .with_priority(1)
        });
        v_flex()
            .on_action(cx.listener(Self::open_find))
            .size_full()
            .child(pages)
            .children(search_bar)
            .children(menu)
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
        let target = self.paper.read(cx).target();
        target
            .figure
            .as_ref()
            .unwrap_or(&target.root)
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
