use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use db::kvp::KeyValueStore;
use futures::channel::oneshot;
use gpui::{
    App, AppContext as _, Context, Entity, EntityId, EventEmitter, Global, Subscription, Task,
    TaskExt as _, WeakEntity,
};
use project::Project;
use theme::ActiveTheme as _;
use underleaf::{
    build::{Cancel, Finding, Kind, Options, Outcome, Target},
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
    switches::{self, Switch},
    text,
};

const TEXT_PAGES: usize = 8;
const FOLLOW: &str = "underleaf-follow";
const GENERATED: &[&str] = &["-blx.bib", "Notes.bib"];
const STOP: Duration = Duration::from_millis(100);
const SOURCES: &[&str] = &["bib", "bst", "cls", "sty", "tex"];
const POLL: Duration = Duration::from_secs(2);

pub type Key = (PathBuf, Option<PathBuf>);

#[derive(Default)]
struct Papers(HashMap<Key, WeakEntity<Paper>>);

impl Global for Papers {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildState {
    Ready,
    Building,
    Failed,
}

#[derive(Clone)]
pub struct Pdf {
    pub document: Document,
    pub sync: Option<Arc<SyncTex>>,
    pub text_box: Option<(f32, f32)>,
    pub revision: usize,
    written: Option<SystemTime>,
}

pub enum PaperEvent {
    Loaded,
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
    told_in_place: bool,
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
                let outcome = checked(target.last()?);
                let pdf = shield::run(|| load(&outcome, None)).flatten();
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
            this.publish(&[], cx);
        })
        .detach();
        cx.on_app_quit(|this, cx| {
            this.cancel.cancel();
            cx.background_executor().timer(STOP)
        })
        .detach();
        Self {
            target,
            projects: HashMap::new(),
            pdf: None,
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
            told_in_place: false,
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
        let findings = if outcome.in_place {
            Vec::new()
        } else {
            outcome.findings.clone()
        };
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
        self.pdf.as_ref()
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
        let options = self.options;
        if let Some(text) = serde_json::to_string(&options).log_err() {
            let key = options_key(self.root());
            let store = KeyValueStore::global(cx);
            cx.background_spawn(async move { store.write_kvp(key, text).await })
                .detach_and_log_err(cx);
        }
        for other in self.others(cx) {
            other.update(cx, |other, _| other.options = options);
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
        let Some(pdf) = self.pdf.clone() else {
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
        self.started = Some(SystemTime::now());
        self.fault = None;
        self.cancel.cancel();
        self.cancel = Cancel::default();
        self.check = None;
        self.set_state(BuildState::Building, cx);
        let target = self.target.clone();
        let cancel = self.cancel.clone();
        let options = self.options.clone();
        let seen = self.pdf.as_ref().and_then(|pdf| pdf.written);
        let build = guarded(cx, move || {
            Some(target.build(&options, &cancel).map(|outcome| {
                let outcome = checked(outcome);
                let pdf = shield::run(|| load(&outcome, seen)).flatten();
                (outcome, pdf)
            }))
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = build.await;
            this.update(cx, |this, cx| match result {
                Some(Ok((outcome, pdf))) => this.finish(outcome, pdf, cx),
                failed => {
                    let fault = failed
                        .and_then(Result::err)
                        .map_or(text::FAULT.into(), |error| error.to_string());
                    log::error!("{fault}");
                    this.fault = Some(fault.clone());
                    this.set_state(BuildState::Failed, cx);
                    cx.emit(PaperEvent::Message(fault));
                }
            })
            .ok();
        }));
    }

    pub fn build_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        let runs = self.state == BuildState::Building || !saved.is_empty();
        if self.started.is_none() || !runs || self.misses(saved) {
            self.build(cx);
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
        if outcome.in_place && !self.told_in_place {
            self.told_in_place = true;
            cx.emit(PaperEvent::Message(text::IN_PLACE.into()));
        }
        self.outcome = Some(outcome);
        self.publish_findings(cx);
        if let Some(pdf) = pdf {
            self.revision += 1;
            self.pdf = Some(Pdf {
                revision: self.revision,
                ..pdf
            });
            self.bars.clear();
            cx.emit(PaperEvent::Loaded);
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
                if stale && this.state != BuildState::Building {
                    this.build(cx);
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
        let edited = paths.iter().any(|path| is_source(path));
        let sources = paths.iter().filter(|path| is_source(path));
        if self.state != BuildState::Building && !paths.is_empty() {
            if edited || self.fault.is_none() {
                self.check(cx);
            }
        } else if self.state == BuildState::Building && self.misses(sources) {
            self.build(cx);
        }
    }

    pub fn revision(&self) -> Option<usize> {
        self.pdf.as_ref().map(|pdf| pdf.revision)
    }

    pub fn forward(
        &self,
        path: PathBuf,
        position: Position,
        text: Option<String>,
        near: Option<usize>,
        cx: &App,
    ) -> Task<Option<(Spot, Arc<PageText>, usize)>> {
        let Some(pdf) = self.pdf.clone() else {
            return Task::ready(None);
        };
        guarded(cx, move || {
            let source = Source {
                path: &path,
                position,
                text: text.as_deref(),
            };
            let spot = pdf
                .sync?
                .forward(source, near, |page| pdf.document.text(page).wait().ok())?;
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

    pub fn track(&self, origin: Origin, text: String, cx: &App) -> Task<Position> {
        let sync = self.pdf.as_ref().and_then(|pdf| pdf.sync.clone());
        let known = origin.position;
        let tracked = guarded(cx, move || {
            Some(sync?.track(&origin.path, origin.position, &text))
        });
        cx.background_spawn(async move { tracked.await.unwrap_or(known) })
    }

    pub fn inverse(&self, page: usize, at: At, cx: &App) -> Task<Option<Origin>> {
        let Some(pdf) = self.pdf.clone() else {
            return Task::ready(None);
        };
        let mut roots = Vec::new();
        for attached in self.projects.values() {
            if let Some(project) = attached.project.upgrade() {
                let worktrees = project.read(cx).worktrees(cx);
                roots.extend(worktrees.map(|worktree| worktree.read(cx).abs_path().to_path_buf()));
            }
        }
        guarded(cx, move || {
            let text = pdf.document.text(page).wait().ok()?;
            pdf.sync?.inverse(page, &text, at, &roots)
        })
    }
}

fn checked(mut outcome: Outcome) -> Outcome {
    let checks = shield::run(|| checks(&outcome.root, &outcome.findings));
    outcome.findings.extend(checks.unwrap_or_default());
    outcome
}

pub fn checks(root: &Path, known: &[Finding]) -> Vec<Finding> {
    let found = tex::check_document(root).log_err().unwrap_or_default();
    found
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

fn load(outcome: &Outcome, seen: Option<SystemTime>) -> Option<Pdf> {
    let path = outcome.pdf.as_ref()?;
    let written = path.metadata().and_then(|data| data.modified()).ok();
    if written.is_some() && written == seen {
        return None;
    }
    let document = Document::open(path).log_err()?;
    let sync = outcome
        .synctex
        .as_ref()
        .and_then(|path| SyncTex::open(path).log_err())
        .map(Arc::new);
    let texts: Vec<_> = (0..document.page_count().min(TEXT_PAGES))
        .map(|page| document.text(page))
        .collect();
    let texts: Vec<_> = texts
        .into_iter()
        .filter_map(|text| text.wait().ok())
        .collect();
    let text_box = compute_text_box(texts.iter().map(|text| text.as_ref()));
    Some(Pdf {
        document,
        sync,
        text_box,
        revision: 0,
        written,
    })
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
