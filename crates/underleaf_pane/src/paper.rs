use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime},
};

use db::kvp::KeyValueStore;
use language::Buffer;
use futures::channel::oneshot;
use gpui::{
    App, AppContext as _, Context, Entity, EntityId, EventEmitter, Global, Subscription, Task,
    TaskExt as _, WeakEntity,
};
use project::Project;
use theme::ActiveTheme as _;
use underleaf::{
    build::{self, Cancel, Finding, Glimpse, Kind, Options, Outcome, Standby, Target},
    page::{PageText, Rect},
    pdf::Document,
    shield,
    synctex::{At, Origin, Position, Source, Spot, SyncTex},
    tex::{self, FindingKind},
    view::compute_text_box,
};
use util::ResultExt as _;
use worktree::PathChange;

use crate::{
    changes::{self, Bars},
    diagnostics::Panel,
    guarded,
    pdf_view::PdfView,
    seen,
    switches::{self, Switch},
    text,
};

const TEXT_PAGES: usize = 8;
const FOLLOW: &str = "underleaf-follow";
const GENERATED: &[&str] = &["-blx.bib", "Notes.bib"];
const STOP: Duration = Duration::from_millis(100);
const SOURCES: &[&str] = &["bib", "bst", "cls", "sty", "tex"];
const POLL: Duration = Duration::from_secs(2);
const PAUSE: Duration = Duration::from_millis(250);
const EXPIRE: Duration = Duration::from_secs(2);

pub type Key = (PathBuf, Option<PathBuf>);

#[derive(Default)]
struct Papers(HashMap<Key, WeakEntity<Paper>>);

impl Global for Papers {}

struct Engine {
    standby: Standby,
    options: Options,
}

fn engine(target: &Target, options: Options, texts: &Texts) -> Option<Engine> {
    let standby = shield::run(|| target.standby_of(&options, texts)).flatten()?;
    Some(Engine { standby, options })
}

struct Job {
    cancel: Cancel,
    _task: Task<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub fn halt(_: &mut App) -> std::future::Ready<()> {
    build::halt();
    std::future::ready(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildState {
    Ready,
    Building,
    Failed,
}

#[derive(Clone)]
pub struct Lazy(Arc<(Option<PathBuf>, OnceLock<Option<SyncTex>>)>);

impl Lazy {
    fn new(path: Option<PathBuf>) -> Self {
        Self(Arc::new((path, OnceLock::new())))
    }

    pub fn get(&self) -> Option<&SyncTex> {
        let (path, sync) = &*self.0;
        let open = || SyncTex::open(path.as_ref()?).log_err();
        sync.get_or_init(open).as_ref()
    }
}

#[derive(Clone)]
pub struct Pdf {
    pub document: Document,
    pub sync: Lazy,
    early: Option<(usize, Lazy)>,
    pub text_box: Option<(f32, f32)>,
    pub revision: usize,
    written: Option<SystemTime>,
}

impl Pdf {
    pub fn sync_at(&self, page: usize) -> Option<&SyncTex> {
        self.lazy_at(page).get()
    }

    fn lazy_at(&self, page: usize) -> &Lazy {
        match &self.early {
            Some((pages, early)) if page < *pages => early,
            _ => &self.sync,
        }
    }

    pub fn glimpse_pages(&self) -> Option<usize> {
        self.early.as_ref().map(|(pages, _)| *pages)
    }

    pub fn forward(&self, source: Source<'_>, near: Option<usize>) -> Option<Spot> {
        let pages = self.early.as_ref().map_or(0, |(pages, _)| *pages);
        let early = self.sync_at(0).filter(|_| pages > 0);
        let reached = early.is_some_and(|sync| sync.reaches(source, pages));
        let early = || self.on(early?, source, near, |page| page < pages);
        let old = || self.on(self.sync.get()?, source, near, |page| page >= pages);
        if reached { early().or_else(old) } else { old().or_else(early) }
    }

    fn on(
        &self,
        sync: &SyncTex,
        source: Source<'_>,
        near: Option<usize>,
        mine: impl Fn(usize) -> bool,
    ) -> Option<Spot> {
        let text = |page: usize| mine(page).then(|| self.document.text(page).wait().ok())?;
        sync.forward(source, near, text).filter(|spot| mine(spot.page))
    }

    pub fn inverse(&self, page: usize, at: At, roots: &[PathBuf]) -> Option<Trace> {
        let text = self.document.text(page).wait().ok()?;
        let sync = self.lazy_at(page).clone();
        let origin = sync.get()?.inverse(page, &text, at, roots)?;
        Some(Trace { origin, sync })
    }
}

pub struct Trace {
    pub origin: Origin,
    sync: Lazy,
}

impl Trace {
    pub fn follow(&self, text: &str) -> Position {
        match self.sync.get() {
            Some(sync) => sync.track(&self.origin.path, self.origin.position, text),
            None => self.origin.position,
        }
    }
}

type Early = (Document, Lazy, usize);

type Texts = Vec<(PathBuf, String)>;

struct Prepared {
    texts: Texts,
    pdf: Pdf,
}

struct Keyed {
    texts: Texts,
    shown: bool,
    saved: bool,
    _expire: Task<()>,
}

pub enum PaperEvent {
    Loaded,
    Prepared,
    StateChanged,
    BarsChanged,
    LookChanged,
    Message(String),
}

struct Attached {
    project: WeakEntity<Project>,
    panel: Panel,
    views: usize,
    _changes: Subscription,
}

pub struct Paper {
    target: Target,
    projects: HashMap<EntityId, Attached>,
    pdf: Option<Pdf>,
    early: Option<Pdf>,
    standby: Option<Engine>,
    waking: Option<Job>,
    glimpsing: Option<Job>,
    settling: Option<Task<()>>,
    edited: Vec<PathBuf>,
    buffers: Vec<WeakEntity<Buffer>>,
    view: Option<WeakEntity<PdfView>>,
    refused: Option<Texts>,
    prepared: Option<Prepared>,
    pause: Option<Task<()>>,
    preparing: Option<(Texts, Job)>,
    keyed: Option<Keyed>,
    builds: usize,
    #[cfg(test)]
    glimpses: usize,
    #[cfg(test)]
    gate: Option<oneshot::Receiver<()>>,
    #[cfg(test)]
    waits: bool,
    #[cfg(test)]
    expiries: usize,
    bars: Bars,
    find_bars: Option<Task<()>>,
    stop_bars: Cancel,
    outcome: Option<Outcome>,
    fault: Option<String>,
    state: BuildState,
    options: Options,
    dark: Option<bool>,
    switches: Vec<Switch>,
    started: Option<SystemTime>,
    revision: usize,
    cancel: Cancel,
    work: Option<Task<()>>,
    check: Option<Task<()>>,
    waiting: Vec<oneshot::Sender<()>>,
    _poll: Task<()>,
}

impl EventEmitter<PaperEvent> for Paper {}

impl Paper {
    pub fn open(target: Target, cx: &mut App) -> Entity<Self> {
        let key = (target.root.clone(), target.figure.clone());
        let known = cx
            .default_global::<Papers>()
            .0
            .get(&key)
            .and_then(WeakEntity::upgrade);
        known.unwrap_or_else(|| {
            let paper = cx.new(|cx| Self::new(target, cx));
            let papers = &mut cx.default_global::<Papers>().0;
            papers.retain(|_, paper| paper.upgrade().is_some());
            papers.insert(key, paper.downgrade());
            paper
        })
    }

    fn new(target: Target, cx: &mut Context<Self>) -> Self {
        let dark = KeyValueStore::global(cx)
            .read_kvp(&dark_key(&target.root))
            .log_err()
            .flatten()
            .and_then(|dark| dark.parse().ok());
        let switches = KeyValueStore::global(cx)
            .read_kvp(&switches_key(&target.root))
            .log_err()
            .flatten()
            .and_then(|switches| serde_json::from_str(&switches).ok())
            .unwrap_or_default();
        let options = KeyValueStore::global(cx)
            .read_kvp(&options_key(&target.root))
            .log_err()
            .flatten()
            .and_then(|options| serde_json::from_str(&options).ok())
            .unwrap_or_default();
        let first = guarded(cx, {
            let target = target.clone();
            move || {
                let outcome = checked(target.last()?, found(&target.root));
                let pdf = shield::run(|| load(&outcome, None, None)).flatten();
                Some((outcome, pdf, target.stale()))
            }
        });
        let work = cx.spawn(async move |this, cx| {
            let first = first.await;
            this.update(cx, |this, cx| {
                let stale = first.is_none_or(|(outcome, pdf, stale)| {
                    this.finish(outcome, pdf, cx);
                    stale
                });
                if stale {
                    this.build(cx);
                } else {
                    this.wake(cx);
                }
            })
            .ok();
        });
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let checked = this.update(cx, |this, cx| {
                    if this.fault.is_none() {
                        this.check(cx);
                    }
                });
                if checked.is_err() {
                    break;
                }
            }
        });
        cx.on_release(|this, cx| {
            this.cancel.cancel();
            this.stop_bars.cancel();
            discard(this.standby.take(), cx);
            this.publish(&[], cx);
        })
        .detach();
        cx.on_app_quit(|this, cx| {
            this.cancel.cancel();
            this.waking = None;
            this.glimpsing = None;
            this.preparing = None;
            cx.background_executor().timer(STOP)
        })
        .detach();
        Self {
            target,
            projects: HashMap::new(),
            pdf: None,
            early: None,
            standby: None,
            waking: None,
            glimpsing: None,
            settling: None,
            edited: Vec::new(),
            buffers: Vec::new(),
            view: None,
            refused: None,
            prepared: None,
            pause: None,
            preparing: None,
            keyed: None,
            builds: 0,
            #[cfg(test)]
            glimpses: 0,
            #[cfg(test)]
            gate: None,
            #[cfg(test)]
            waits: false,
            #[cfg(test)]
            expiries: 0,
            bars: Bars::new(),
            find_bars: None,
            stop_bars: Cancel::default(),
            outcome: None,
            fault: None,
            state: BuildState::Building,
            options,
            dark,
            switches,
            started: None,
            revision: 0,
            cancel: Cancel::default(),
            work: Some(work),
            check: None,
            waiting: Vec::new(),
            _poll: poll,
        }
    }

    pub fn attach(&mut self, project: &Entity<Project>, cx: &mut Context<Self>) {
        self.projects
            .retain(|_, attached| attached.project.upgrade().is_some());
        if let Some(attached) = self.projects.get_mut(&project.entity_id()) {
            attached.views += 1;
            return;
        }
        let attached = Attached {
            project: project.downgrade(),
            panel: Panel::new(project, cx),
            views: 1,
            _changes: cx.subscribe(project, Self::project_changed),
        };
        self.projects.insert(project.entity_id(), attached);
        self.publish_findings(cx);
    }

    pub fn detach(&mut self, project: &Entity<Project>, cx: &mut Context<Self>) {
        let Some(attached) = self.projects.get_mut(&project.entity_id()) else {
            return;
        };
        attached.views -= 1;
        if attached.views == 0 {
            attached.panel.publish(project, &[], cx);
            self.projects.remove(&project.entity_id());
        }
    }

    fn publish_findings(&mut self, cx: &mut Context<Self>) {
        let Some(outcome) = &self.outcome else {
            return;
        };
        let findings = outcome.findings.clone();
        self.publish(&findings, cx);
    }

    fn publish(&mut self, findings: &[Finding], cx: &mut App) {
        for attached in self.projects.values_mut() {
            if let Some(project) = attached.project.upgrade() {
                attached.panel.publish(&project, findings, cx);
            }
        }
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    pub fn key(&self) -> Key {
        (self.target.root.clone(), self.target.figure.clone())
    }

    pub fn root(&self) -> &Path {
        &self.target.root
    }

    pub fn pdf(&self) -> Option<&Pdf> {
        self.early.as_ref().or(self.pdf.as_ref())
    }

    #[cfg(test)]
    pub fn shows_glimpse(&self) -> bool {
        self.early.is_some()
    }

    #[cfg(test)]
    pub fn has_standby(&self) -> bool {
        self.standby.is_some()
    }

    #[cfg(test)]
    pub fn has_prepared(&self) -> bool {
        self.prepared.is_some()
    }

    #[cfg(test)]
    pub fn builds(&self) -> usize {
        self.builds
    }

    #[cfg(test)]
    pub fn is_preparing(&self) -> bool {
        self.preparing.is_some()
    }

    #[cfg(test)]
    pub fn glimpses(&self) -> usize {
        self.glimpses
    }

    #[cfg(test)]
    pub fn expiries(&self) -> usize {
        self.expiries
    }

    #[cfg(test)]
    pub fn is_keyed(&self) -> bool {
        self.keyed.is_some()
    }

    #[cfg(test)]
    pub fn waits(&self) -> bool {
        self.waits
    }

    #[cfg(test)]
    pub fn hold(&mut self) -> oneshot::Sender<()> {
        let (open, gate) = oneshot::channel();
        self.gate = Some(gate);
        open
    }

    #[cfg(test)]
    pub fn standby_options(&self) -> Option<Options> {
        self.standby.as_ref().map(|engine| engine.options)
    }

    pub fn state(&self) -> BuildState {
        self.state
    }

    pub fn outcome(&self) -> Option<&Outcome> {
        self.outcome.as_ref()
    }

    pub fn fault(&self) -> Option<&str> {
        self.fault.as_deref()
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    pub fn change_options(&mut self, change: impl FnOnce(&mut Options), cx: &mut Context<Self>) {
        change(&mut self.options);
        discard(self.standby.take(), cx);
        let options = self.options;
        if let Some(text) = serde_json::to_string(&options).log_err() {
            let key = options_key(self.root());
            let store = KeyValueStore::global(cx);
            cx.background_spawn(async move { store.write_kvp(key, text).await })
                .detach_and_log_err(cx);
        }
        for other in self.others(cx) {
            other.update(cx, |other, cx| {
                other.options = options;
                other.waking = None;
                other.preparing = None;
                discard(other.standby.take(), cx);
                discard(other.prepared.take(), cx);
            });
        }
        self.build(cx);
    }

    pub fn is_dark(&self, cx: &App) -> bool {
        self.dark
            .unwrap_or_else(|| !cx.theme().appearance().is_light())
    }

    pub fn switch_theme(&mut self, cx: &mut Context<Self>) {
        let dark = !self.is_dark(cx);
        let zed = !cx.theme().appearance().is_light();
        self.dark = (dark != zed).then_some(dark);
        let key = dark_key(self.root());
        let store = KeyValueStore::global(cx);
        let choice = self.dark;
        cx.background_spawn(async move {
            match choice {
                Some(dark) => store.write_kvp(key, dark.to_string()).await,
                None => store.delete_kvp(key).await,
            }
        })
        .detach_and_log_err(cx);
        self.share_look(cx);
    }

    pub fn switches(&self) -> &[Switch] {
        &self.switches
    }

    pub fn switch_figure(&mut self, figure: Switch, cx: &mut Context<Self>) {
        switches::toggle(&mut self.switches, figure);
        let Some(switches) = serde_json::to_string(&self.switches).log_err() else {
            return;
        };
        let key = switches_key(self.root());
        let store = KeyValueStore::global(cx);
        cx.background_spawn(async move { store.write_kvp(key, switches).await })
            .detach_and_log_err(cx);
        self.share_look(cx);
    }

    fn others(&self, cx: &mut Context<Self>) -> Vec<Entity<Self>> {
        let own = cx.entity_id();
        let papers = cx.default_global::<Papers>().0.iter();
        papers
            .filter(|(key, _)| key.0 == self.target.root)
            .filter_map(|(_, paper)| paper.upgrade())
            .filter(|paper| paper.entity_id() != own)
            .collect()
    }

    fn share_look(&mut self, cx: &mut Context<Self>) {
        for other in self.others(cx) {
            let (dark, switches) = (self.dark, self.switches.clone());
            other.update(cx, |other, cx| {
                other.dark = dark;
                other.switches = switches;
                cx.emit(PaperEvent::LookChanged);
            });
        }
        cx.emit(PaperEvent::LookChanged);
        cx.notify();
    }

    pub fn figures(&self, page: usize, cx: &App) -> Task<Option<Vec<Switch>>> {
        let Some(pdf) = self.pdf().cloned() else {
            return Task::ready(None);
        };
        let folder = self.root().parent().unwrap_or(self.root());
        let file = self.target.figure.as_ref().map(|file| {
            file.strip_prefix(folder).unwrap_or(file).to_path_buf()
        });
        let figures = pdf.document.figures(page);
        let text = pdf.document.text(page);
        cx.background_spawn(async move {
            let figures = figures.await.ok()?;
            let text = text.await.ok();
            let text = text.as_deref();
            shield::run(|| switches::on_page(&pdf, file.as_deref(), page, &figures, text))
        })
    }

    pub fn build(&mut self, cx: &mut Context<Self>) {
        self.start(Vec::new(), false, cx);
    }

    fn start(&mut self, saved: Vec<PathBuf>, told: bool, cx: &mut Context<Self>) {
        let keyed = self.keyed.take();
        let flying = keyed.as_ref().is_some_and(|keyed| {
            !keyed.shown && self.preparing.as_ref().is_some_and(|(made, _)| same(made, &keyed.texts))
        });
        let served = keyed.as_ref().filter(|keyed| !saved.is_empty() && (keyed.shown || flying));
        let state = served.map(|keyed| self.on_disk(&keyed.texts, &saved, cx));
        let brings = served.is_some_and(|keyed| keyed.texts.iter().any(|(path, _)| saved.contains(path)));
        let clean = brings && state == Some(Some(true));
        let pending = !clean && state.is_some_and(|state| state.is_some());
        let unkeyed = self
            .preparing
            .as_ref()
            .filter(|(made, _)| served.is_none() && self.matches_disk(made, &saved, told, cx))
            .map(|(made, _)| made.clone());
        let ready = self.prepared.as_ref().filter(|prepared| {
            let covered = prepared.texts.iter().all(|(path, _)| saved.contains(path));
            served.is_none()
                && unkeyed.is_none()
                && covered
                && !saved.is_empty()
                && self.matches_disk(&prepared.texts, &saved, told, cx)
        });
        let ready = ready.map(|prepared| prepared.pdf.clone());
        let matched = clean || pending || unkeyed.is_some() || ready.is_some();
        if let Some(pdf) = ready {
            self.show(pdf, cx);
        }
        let beside = (flying && (clean || pending)) || unkeyed.is_some();
        self.run(saved, matched, beside, cx);
        self.keyed = match keyed {
            Some(keyed) if clean => Some(Keyed { saved: true, _expire: Task::ready(()), ..keyed }),
            Some(keyed) if pending => Some(keyed),
            _ => unkeyed.map(|texts| Keyed { texts, shown: false, saved: true, _expire: Task::ready(()) }),
        };
    }

    fn run(&mut self, saved: Vec<PathBuf>, matched: bool, beside: bool, cx: &mut Context<Self>) {
        if !matched {
            self.forget_early(false, cx);
        }
        self.started = Some(SystemTime::now());
        if !beside {
            self.preparing = None;
        }
        self.pause = None;
        self.keyed = None;
        self.builds += 1;
        let builds = self.builds;
        discard(self.prepared.take(), cx);
        self.fault = None;
        self.cancel.cancel();
        self.cancel = Cancel::default();
        self.check = None;
        self.edited.clear();
        self.set_state(BuildState::Building, cx);
        let target = self.target.clone();
        let cancel = self.cancel.clone();
        let options = self.options;
        let seen = self.pdf.as_ref().and_then(|pdf| pdf.written);
        let text_box = self.pdf.as_ref().map(|pdf| pdf.text_box);
        self.waking = None;
        self.glimpsing = None;
        let fast = self.standby.take();
        let (fast, idle) = if matched {
            self.standby = fast;
            (None, None)
        } else if !saved.is_empty() && self.pdf.is_some() {
            (fast, None)
        } else {
            (None, fast)
        };
        discard(idle, cx);
        #[cfg(test)]
        {
            self.glimpses += fast.is_some() as usize;
        }
        if let Some(Engine { standby, .. }) = fast {
            let (target, stop) = (target.clone(), Cancel::default());
            let glimpse_cancel = stop.clone();
            let (next_tx, next_rx) = oneshot::channel();
            let task = guarded(cx, move || {
                shield::run(|| standby.record_edit(&saved));
                let next = (!stop.cancelled()).then(|| engine(&target, options, &Vec::new())).flatten();
                let _ = next_tx.send(next);
                if stop.cancelled() {
                    return None;
                }
                let glimpse = shield::run(|| standby.glimpse(&saved, &stop)).flatten();
                let early = glimpse.filter(|_| !stop.cancelled());
                early.and_then(|glimpse| shield::run(|| open(glimpse)).flatten())
            });
            let glimpsing_task = cx.spawn(async move |this, cx| {
                if let Ok(next) = next_rx.await {
                    this.update(cx, |this, cx| this.adopt(next, builds, cx)).ok();
                }
                let early = task.await;
                this.update(cx, |this, cx| this.glimpsed(builds, early, cx)).ok();
            });
            self.glimpsing = Some(Job { cancel: glimpse_cancel, _task: glimpsing_task });
        }
        let build = move || {
            let root = target.root.clone();
            let found = std::thread::spawn(move || found(&root));
            let outcome = target.build(&options, &cancel);
            let found = found.join().unwrap_or_default();
            Some(outcome.map(|outcome| {
                let outcome = checked(outcome, found);
                let pdf = shield::run(|| load(&outcome, seen, text_box)).flatten();
                (outcome, pdf)
            }))
        };
        self.work = Some(cx.spawn(async move |this, cx| {
            let build = cx.background_spawn(async move { shield::run(build).flatten() });
            let result = build.await;
            this.update(cx, |this, cx| match result {
                Some(Ok((outcome, pdf))) => {
                    this.finish(outcome, pdf, cx);
                    this.wake(cx);
                }
                failed => {
                    let fault = failed
                        .and_then(Result::err)
                        .map_or(text::FAULT.into(), |error| error.to_string());
                    log::error!("{fault}");
                    this.fault = Some(fault.clone());
                    this.glimpsing = None;
                    this.keyed = None;
                    this.forget_early(false, cx);
                    this.set_state(BuildState::Failed, cx);
                    cx.emit(PaperEvent::Message(fault));
                }
            })
            .ok();
        }));
    }

    fn glimpsed(&mut self, builds: usize, early: Option<Early>, cx: &mut Context<Self>) {
        self.glimpsing = None;
        if self.cancel.cancelled() || self.builds != builds || self.state != BuildState::Building {
            return;
        }
        if let Some(pdf) = early.and_then(|early| self.join(early, cx)) {
            self.show(pdf, cx);
        }
    }

    fn join(&mut self, early: Early, cx: &App) -> Option<Pdf> {
        warm(&early, cx);
        let (document, sync, pages) = early;
        let pdf = self.pdf.as_ref()?;
        self.revision += 1;
        Some(Pdf {
            document: document.join(&pdf.document, pages),
            early: Some((pages, sync)),
            revision: self.revision,
            ..pdf.clone()
        })
    }

    fn show(&mut self, pdf: Pdf, cx: &mut Context<Self>) {
        self.early = Some(pdf);
        cx.emit(PaperEvent::Loaded);
        cx.notify();
    }

    pub fn exact_revision(&self) -> Option<usize> {
        self.pdf.as_ref().map(|pdf| pdf.revision)
    }

    pub fn prepared(&self) -> Option<&Pdf> {
        self.prepared.as_ref().map(|prepared| &prepared.pdf)
    }

    fn forget_early(&mut self, loaded: bool, cx: &mut Context<Self>) {
        let shown = self.early.take().is_some();
        if let Some(pdf) = self.pdf.as_mut().filter(|_| loaded || shown) {
            self.revision += 1;
            pdf.revision = self.revision;
            cx.emit(PaperEvent::Loaded);
        }
    }

    fn wake(&mut self, cx: &mut Context<Self>) {
        self.wake_with(Vec::new(), cx);
    }

    fn wake_with(&mut self, texts: Texts, cx: &mut Context<Self>) {
        let held = self.standby.take();
        let (target, options, cancel) = (self.target.clone(), self.options, Cancel::default());
        let stop = cancel.clone();
        let standby = guarded(cx, move || {
            let held = held.filter(|held| held.options == options && !held.standby.stale());
            held.or_else(|| (!stop.cancelled()).then(|| engine(&target, options, &texts)).flatten())
        });
        let task = cx.spawn(async move |this, cx| {
            let standby = standby.await;
            this.update(cx, |this, cx| {
                this.keep(standby, cx);
                this.resume(cx);
            })
            .ok();
        });
        self.waking = Some(Job { cancel, _task: task });
    }

    fn position_standby(&mut self, cx: &mut Context<Self>) {
        if self.standby.is_none() {
            return;
        }
        let texts = self.texts(cx);
        if texts.is_empty() {
            return;
        }
        let advanced = self.standby.as_mut().is_some_and(|engine| engine.standby.advance(&texts));
        if !advanced {
            discard(self.standby.take(), cx);
            self.wake_with(texts, cx);
        }
    }

    fn adopt(&mut self, next: Option<Engine>, builds: usize, cx: &mut Context<Self>) {
        let usable = (builds == self.builds || self.state == BuildState::Building)
            && self.standby.is_none()
            && next.as_ref().is_some_and(|next| next.options == self.options);
        if usable {
            self.keep(next, cx);
            self.waking = None;
        } else {
            discard(next, cx);
        }
    }

    fn keep(&mut self, next: Option<Engine>, cx: &mut Context<Self>) {
        let (next, old) = match next {
            Some(next) if next.options == self.options => (Some(next), None),
            other => (None, other),
        };
        discard(old, cx);
        discard(std::mem::replace(&mut self.standby, next), cx);
    }

    pub fn typed(&mut self, buffer: WeakEntity<Buffer>, view: WeakEntity<PdfView>, cx: &mut Context<Self>) {
        self.buffers.retain(|known| known.upgrade().is_some());
        if !self.buffers.iter().any(|known| known.entity_id() == buffer.entity_id()) {
            self.buffers.push(buffer);
        }
        self.view = Some(view);
        self.refused = None;
        let moved = self.keyed.as_ref().is_some_and(|keyed| !keyed.saved && self.on_disk(&keyed.texts, &[], cx).is_none());
        if moved && self.keyed.take().is_some_and(|keyed| keyed.shown) {
            self.forget_early(false, cx);
        }
        let stale = self.prepared.as_ref().is_some_and(|prepared| self.on_disk(&prepared.texts, &[], cx).is_none());
        if stale {
            discard(self.prepared.take(), cx);
            cx.emit(PaperEvent::Prepared);
        }
        let first = self.pause.is_none();
        if first {
            self.position_standby(cx);
        }
        self.pause = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |this, cx| this.prepare(cx)).ok();
        }));
    }

    fn texts(&self, cx: &App) -> Texts {
        let folder = self.root().parent().unwrap_or(self.root());
        let mut texts: Texts = self
            .buffers
            .iter()
            .filter_map(|buffer| {
                let buffer = buffer.upgrade()?;
                let buffer = buffer.read(cx);
                let path = tex_of(buffer, cx).filter(|path| path.starts_with(folder))?;
                buffer.is_dirty().then(|| (path, buffer.text()))
            })
            .collect();
        texts.sort();
        texts.dedup_by(|one, other| one.0 == other.0);
        texts
    }

    fn on_disk(&self, texts: &Texts, saved: &[PathBuf], cx: &App) -> Option<bool> {
        let buffers: Vec<_> = self.buffers.iter().filter_map(WeakEntity::upgrade).collect();
        let mut clean = true;
        for (path, text) in texts {
            let buffer = buffers.iter().find(|buffer| tex_of(buffer.read(cx), cx).as_ref() == Some(path))?;
            let buffer = buffer.read(cx);
            if !alike(&buffer.text(), text) {
                return None;
            }
            clean &= saved.contains(path) || !buffer.is_dirty();
        }
        Some(clean)
    }

    fn matches_disk(&self, texts: &Texts, saved: &[PathBuf], told: bool, cx: &App) -> bool {
        let buffers: Vec<_> = self.buffers.iter().filter_map(WeakEntity::upgrade).collect();
        texts.iter().all(|(path, text)| {
            let Some(buffer) = buffers.iter().find(|buffer| tex_of(buffer.read(cx), cx).as_ref() == Some(path)) else {
                return false;
            };
            let buffer = buffer.read(cx);
            alike(&buffer.text(), text)
                && ((told && saved.contains(path))
                    || !buffer.is_dirty()
                    || std::fs::read_to_string(path).ok().is_some_and(|disk| alike(&disk, text)))
        })
    }

    fn resume(&mut self, cx: &mut Context<Self>) {
        if self.pause.is_none() {
            self.prepare(cx);
        }
    }

    fn prepare(&mut self, cx: &mut Context<Self>) {
        self.pause = None;
        let good = self.outcome.as_ref().is_some_and(|outcome| outcome.ok);
        if self.preparing.is_some() || self.state == BuildState::Building || !good {
            return;
        }
        let texts = self.texts(cx);
        let made = self.prepared.as_ref().is_some_and(|prepared| prepared.texts == texts);
        let hidden = !self.view.as_ref().and_then(WeakEntity::upgrade).is_some_and(|view| seen(&view, cx));
        if texts.is_empty() || made || hidden || self.refused.as_ref() == Some(&texts) || self.pdf.is_none() {
            return;
        }
        self.position_standby(cx);
        if self.keyed.is_none() && self.standby.as_ref().is_some_and(|engine| engine.standby.is_catching_up()) {
            self.pause = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                this.update(cx, |this, cx| this.prepare(cx)).ok();
            }));
            return;
        }
        let Some(Engine { standby, .. }) = self.standby.take() else {
            return;
        };
        #[cfg(test)]
        {
            self.glimpses += 1;
        }
        let (target, options, cancel) = (self.target.clone(), self.options, Cancel::default());
        let (given, stop, builds) = (texts.clone(), cancel.clone(), self.builds);
        let (next_tx, next_rx) = oneshot::channel();
        let task = guarded(cx, move || {
            let cancel = stop;
            shield::run(|| standby.record_edit_of(&given));
            let next = (!cancel.cancelled()).then(|| engine(&target, options, &given)).flatten();
            let _ = next_tx.send(next);
            if cancel.cancelled() {
                return None;
            }
            let glimpse = shield::run(|| standby.glimpse_of(&given, &cancel)).flatten();
            let early = glimpse.filter(|_| !cancel.cancelled());
            early.and_then(|glimpse| shield::run(|| open(glimpse)).flatten())
        });
        let made = texts.clone();
        #[cfg(test)]
        let gate = self.gate.take();
        let landing = cx.spawn(async move |this, cx| {
            if let Ok(next) = next_rx.await {
                this.update(cx, |this, cx| this.adopt(next, builds, cx)).ok();
            }
            let early = task.await;
            #[cfg(test)]
            if let Some(gate) = gate {
                this.update(cx, |this, _| this.waits = true).ok();
                gate.await.ok();
            }
            this.update(cx, |this, cx| this.landed(made, builds, early, cx)).ok();
        });
        self.preparing = Some((texts, Job { cancel, _task: landing }));
    }

    fn landed(
        &mut self,
        texts: Texts,
        builds: usize,
        early: Option<Early>,
        cx: &mut Context<Self>,
    ) {
        self.preparing = None;
        let fresh = builds == self.builds;
        let current = fresh && same(&texts, &self.texts(cx));
        if current && early.is_none() {
            self.refused = Some(texts.clone());
        }
        let building = self.state == BuildState::Building;
        let keyed = self.keyed.as_mut().filter(|keyed| same(&keyed.texts, &texts) && (current || !fresh && building));
        let wanted = keyed.map(|keyed| keyed.shown = true).is_some();
        let early = early.filter(|_| current || wanted);
        if let Some(pdf) = early.and_then(|early| self.join(early, cx)) {
            if wanted {
                self.show(pdf.clone(), cx);
            }
            if current {
                discard(self.prepared.replace(Prepared { texts, pdf }), cx);
                cx.emit(PaperEvent::Prepared);
            }
        }
        match fresh && self.standby.is_none() {
            true => self.wake(cx),
            false => self.resume(cx),
        }
    }

    pub fn save_key(&mut self, saving: &[PathBuf], cx: &mut Context<Self>) {
        let texts = self.texts(cx);
        let covered = texts.iter().all(|(path, _)| saving.contains(path));
        let repeated = self.keyed.as_ref().is_some_and(|keyed| same(&keyed.texts, &texts));
        if texts.is_empty() || !covered || repeated || self.pdf.is_none() {
            return;
        }
        #[cfg(test)]
        {
            self.expiries += 1;
        }
        self.pause = None;
        let expire = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(EXPIRE).await;
            this.update(cx, |this, cx| {
                if this.keyed.take().is_some() {
                    this.forget_early(false, cx);
                }
            })
            .ok();
        });
        let prepared = self.prepared.as_ref().filter(|prepared| same(&prepared.texts, &texts));
        let early = prepared.map(|prepared| prepared.pdf.clone());
        self.keyed = Some(Keyed {
            texts,
            shown: early.is_some(),
            saved: false,
            _expire: expire,
        });
        match early {
            Some(pdf) => self.show(pdf, cx),
            None => self.prepare(cx),
        }
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        let Some(pdf) = self.pdf.clone() else {
            return;
        };
        let revision = pdf.revision;
        let found = guarded(cx, move || {
            pdf.sync.get();
            Some(measure(&pdf.document))
        });
        self.settling = Some(cx.spawn(async move |this, cx| {
            let Some(found) = found.await else {
                return;
            };
            this.update(cx, |this, cx| {
                let pdf = this.pdf.as_mut().filter(|pdf| pdf.revision == revision);
                if let Some(pdf) = pdf.filter(|pdf| pdf.text_box != found) {
                    pdf.text_box = found;
                    if this.early.is_none() {
                        cx.emit(PaperEvent::Loaded);
                    }
                }
            })
            .ok();
        }));
    }

    pub fn build_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        let runs = self.state == BuildState::Building || !saved.is_empty();
        if self.started.is_none() || !runs || self.misses(saved) {
            self.start(saved.to_vec(), true, cx);
        }
    }

    fn misses<'a>(&self, sources: impl IntoIterator<Item = &'a PathBuf>) -> bool {
        self.started.is_some_and(|started| {
            sources.into_iter().any(|path| {
                let written = path.metadata().and_then(|data| data.modified());
                written.map_or(true, |written| written > started)
            })
        })
    }

    fn finish(&mut self, outcome: Outcome, pdf: Option<Pdf>, cx: &mut Context<Self>) {
        let state = if outcome.ok {
            BuildState::Ready
        } else {
            BuildState::Failed
        };
        self.outcome = Some(outcome);
        self.glimpsing = None;
        self.keyed = None;
        self.publish_findings(cx);
        let loaded = pdf.is_some();
        if let Some(pdf) = pdf {
            self.pdf = Some(pdf);
            self.bars.clear();
        }
        self.forget_early(loaded, cx);
        if loaded {
            self.settle(cx);
            self.find_bars(cx);
        }
        self.set_state(state, cx);
    }

    fn find_bars(&mut self, cx: &mut Context<Self>) {
        let (Some(pdf), Some(folder)) = (self.pdf.clone(), self.root().parent()) else {
            return;
        };
        let folder = folder.to_path_buf();
        self.stop_bars.cancel();
        self.stop_bars = Cancel::default();
        let stop = self.stop_bars.clone();
        let bars = guarded(cx, move || changes::bars(&folder, &pdf, &stop));
        self.find_bars = Some(cx.spawn(async move |this, cx| {
            let bars = bars.await.unwrap_or_default();
            this.update(cx, |this, cx| {
                this.bars = bars;
                cx.emit(PaperEvent::BarsChanged);
            })
            .ok();
        }));
    }

    pub fn bars(&self, page: usize) -> &[Rect] {
        self.bars.get(&page).map_or(&[], Vec::as_slice)
    }

    fn set_state(&mut self, state: BuildState, cx: &mut Context<Self>) {
        self.state = state;
        if self.pdf.is_some() || state != BuildState::Building {
            self.waiting.clear();
        }
        cx.emit(PaperEvent::StateChanged);
        cx.notify();
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        if self.check.is_some() || self.state == BuildState::Building {
            return;
        }
        let target = self.target.clone();
        let stale = guarded(cx, move || Some(target.stale()));
        self.check = Some(cx.spawn(async move |this, cx| {
            let stale = stale.await.unwrap_or(false);
            this.update(cx, |this, cx| {
                this.check = None;
                let edited = std::mem::take(&mut this.edited);
                if stale && this.state != BuildState::Building {
                    this.start(edited, false, cx);
                }
            })
            .ok();
        }));
    }

    fn project_changed(
        &mut self,
        project: Entity<Project>,
        event: &project::Event,
        cx: &mut Context<Self>,
    ) {
        let project::Event::WorktreeUpdatedEntries(worktree, changes) = event else {
            return;
        };
        let Some(worktree) = project.read(cx).worktree_for_id(*worktree, cx) else {
            return;
        };
        let worktree = worktree.read(cx);
        let folder = self.root().parent().unwrap_or(self.root());
        let paths: Vec<PathBuf> = changes
            .iter()
            .filter(|(_, _, change)| *change != PathChange::Loaded)
            .map(|(path, _, _)| worktree.absolutize(path))
            .filter(|path| path.starts_with(folder))
            .collect();
        let sources: Vec<PathBuf> = paths.iter().filter(|path| is_source(path)).cloned().collect();
        if self.state != BuildState::Building && !paths.is_empty() {
            if !sources.is_empty() || self.fault.is_none() {
                self.edited.extend(sources);
                self.check(cx);
            }
        } else if self.state == BuildState::Building && self.misses(&sources) {
            self.start(sources, false, cx);
        }
    }

    pub fn revision(&self) -> Option<usize> {
        self.pdf().map(|pdf| pdf.revision)
    }

    pub fn forward(
        &self,
        path: PathBuf,
        position: Position,
        text: Option<String>,
        near: Option<usize>,
        cx: &App,
    ) -> Task<Option<(Spot, Arc<PageText>, usize)>> {
        let Some(pdf) = self.pdf().cloned() else {
            return Task::ready(None);
        };
        guarded(cx, move || {
            let source = Source {
                path: &path,
                position,
                text: text.as_deref(),
            };
            let spot = pdf.forward(source, near)?;
            let text = pdf.document.text(spot.page).wait().ok()?;
            Some((spot, text, pdf.revision))
        })
    }

    pub fn loaded(&mut self) -> oneshot::Receiver<()> {
        let (sender, receiver) = oneshot::channel();
        if self.pdf.is_none() && self.state == BuildState::Building {
            self.waiting.push(sender);
        }
        receiver
    }

    pub fn inverse(&self, page: usize, at: At, cx: &App) -> Task<Option<Trace>> {
        let Some(pdf) = self.pdf().cloned() else {
            return Task::ready(None);
        };
        let mut roots = Vec::new();
        for attached in self.projects.values() {
            if let Some(project) = attached.project.upgrade() {
                let worktrees = project.read(cx).worktrees(cx);
                roots.extend(worktrees.map(|worktree| worktree.read(cx).abs_path().to_path_buf()));
            }
        }
        guarded(cx, move || pdf.inverse(page, at, &roots))
    }
}

fn discard<T: Send + 'static>(held: Option<T>, cx: &App) {
    if let Some(held) = held {
        cx.background_spawn(async move { drop(held) }).detach();
    }
}

fn warm((_, sync, _): &Early, cx: &App) {
    let sync = sync.clone();
    cx.background_spawn(async move { shield::run(|| sync.get().is_some()) })
        .detach();
}

fn tex_of(buffer: &Buffer, cx: &App) -> Option<PathBuf> {
    let file = buffer.file()?;
    let latex = file.file_name(cx).ends_with(".tex");
    latex.then(|| Some(file.as_local()?.abs_path(cx)))?
}

fn same(one: &Texts, other: &Texts) -> bool {
    one.len() == other.len() && one.iter().zip(other).all(|((one, this), (other, that))| one == other && alike(this, that))
}

fn alike(one: &str, other: &str) -> bool {
    fn lines(text: &str) -> impl Iterator<Item = &str> {
        let text = text.trim_end_matches(['\n', '\r', ' ', '\t']);
        text.split('\n').map(|line| line.trim_end_matches([' ', '\t', '\r']))
    }
    lines(one).eq(lines(other))
}

fn checked(mut outcome: Outcome, found: Vec<Finding>) -> Outcome {
    let checks = unknown(found, &outcome.findings);
    outcome.findings.extend(checks);
    outcome
}

fn found(root: &Path) -> Vec<Finding> {
    let found = shield::run(|| tex::check_document(root).log_err()).flatten();
    found
        .unwrap_or_default()
        .into_iter()
        .map(|found| Finding {
            file: found.file,
            line: found.line,
            start: found.start,
            end: found.end,
            kind: match found.kind {
                FindingKind::Unbalanced => Kind::Unbalanced,
                FindingKind::DuplicateLabel => Kind::Label,
            },
            message: found.message,
        })
        .collect()
}

pub fn checks(root: &Path, known: &[Finding]) -> Vec<Finding> {
    unknown(found(root), known)
}

fn unknown(found: Vec<Finding>, known: &[Finding]) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|found| {
            !known.iter().any(|known| {
                let same = match found.kind {
                    Kind::Unbalanced => matches!(known.kind, Kind::Error | Kind::Unbalanced),
                    kind => known.kind == kind,
                };
                same && known.file == found.file && known.line == found.line
            })
        })
        .collect()
}

fn open(glimpse: Glimpse) -> Option<Early> {
    let document = Document::open(&glimpse.pdf).log_err()?;
    Some((document, Lazy::new(glimpse.synctex), glimpse.pages))
}

fn load(
    outcome: &Outcome,
    seen: Option<SystemTime>,
    text_box: Option<Option<(f32, f32)>>,
) -> Option<Pdf> {
    let path = outcome.pdf.as_ref()?;
    let written = path.metadata().and_then(|data| data.modified()).ok();
    if written.is_some() && written == seen {
        return None;
    }
    let document = Document::open(path).log_err()?;
    let text_box = text_box.unwrap_or_else(|| measure(&document));
    Some(Pdf {
        document,
        sync: Lazy::new(outcome.synctex.clone()),
        early: None,
        text_box,
        revision: 0,
        written,
    })
}

fn measure(document: &Document) -> Option<(f32, f32)> {
    let texts: Vec<_> = (0..document.page_count().min(TEXT_PAGES))
        .map(|page| document.text(page))
        .collect();
    let texts: Vec<_> = texts
        .into_iter()
        .filter_map(|text| text.wait().ok())
        .collect();
    compute_text_box(texts.iter().map(|text| text.as_ref()))
}

pub fn is_source(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| SOURCES.contains(&extension))
        && !GENERATED.iter().any(|ending| name.ends_with(ending))
}

struct Follows(bool);

impl Global for Follows {}

pub fn follows(cx: &App) -> bool {
    cx.try_global::<Follows>().map_or_else(
        || {
            KeyValueStore::global(cx)
                .read_kvp(FOLLOW)
                .log_err()
                .flatten()
                .is_none()
        },
        |follows| follows.0,
    )
}

pub fn load_follows(cx: &mut App) {
    if !cx.has_global::<Follows>() {
        let follows = follows(cx);
        cx.set_global(Follows(follows));
    }
}

pub fn set_follows(follows: bool, cx: &mut App) {
    cx.set_global(Follows(follows));
    let store = KeyValueStore::global(cx);
    cx.background_spawn(async move {
        if follows {
            store.delete_kvp(FOLLOW.into()).await
        } else {
            store.write_kvp(FOLLOW.into(), "off".into()).await
        }
    })
    .detach_and_log_err(cx);
}

fn switches_key(root: &Path) -> String {
    format!("underleaf-figures:{}", root.display())
}

fn options_key(root: &Path) -> String {
    format!("underleaf-options:{}", root.display())
}

fn dark_key(root: &Path) -> String {
    format!("underleaf-dark:{}", root.display())
}
