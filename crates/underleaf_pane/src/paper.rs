use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use futures::channel::oneshot;
use gpui::{
    App, AppContext as _, Context, Entity, EntityId, EventEmitter, Global, Subscription, Task,
    WeakEntity,
};
use project::Project;
use underleaf::{
    build::{self, Cancel, Options, Outcome, Target},
    pdf::Document,
    synctex::{At, Origin, Position, Source, Spot, SyncTex},
};
use util::ResultExt as _;
use worktree::PathChange;

const TEXT_PAGES: usize = 8;
use crate::diagnostics::Panel;

const POLL: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Papers(HashMap<PathBuf, WeakEntity<Paper>>);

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
}

struct Attached {
    project: WeakEntity<Project>,
    panel: Panel,
    _changes: Subscription,
}

pub struct Paper {
    target: Target,
    projects: HashMap<EntityId, Attached>,
    pdf: Option<Pdf>,
    outcome: Option<Outcome>,
    state: BuildState,
    revision: usize,
    cancel: Cancel,
    work: Option<Task<()>>,
    check: Option<Task<()>>,
    waiting: Vec<oneshot::Sender<()>>,
    _poll: Task<()>,
}

impl EventEmitter<PaperEvent> for Paper {}

impl Paper {
    pub fn open(root: PathBuf, project: &Entity<Project>, cx: &mut App) -> Entity<Self> {
        let known = cx
            .default_global::<Papers>()
            .0
            .get(&root)
            .and_then(WeakEntity::upgrade);
        let paper = known.unwrap_or_else(|| {
            let paper = cx.new(|cx| Self::new(root.clone(), cx));
            let papers = &mut cx.default_global::<Papers>().0;
            papers.retain(|_, paper| paper.upgrade().is_some());
            papers.insert(root, paper.downgrade());
            paper
        });
        paper.update(cx, |paper, cx| paper.attach(project, cx));
        paper
    }

    fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let target = build::paper(&root);
        let first = cx.background_spawn({
            let target = target.clone();
            async move {
                let outcome = target.last()?;
                let pdf = load(&outcome, None);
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
                if this.update(cx, |this, cx| this.check(cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            target,
            projects: HashMap::new(),
            pdf: None,
            outcome: None,
            state: BuildState::Building,
            revision: 0,
            cancel: Cancel::default(),
            work: Some(work),
            check: None,
            waiting: Vec::new(),
            _poll: poll,
        }
    }

    fn attach(&mut self, project: &Entity<Project>, cx: &mut Context<Self>) {
        self.projects
            .retain(|_, attached| attached.project.upgrade().is_some());
        if self.projects.contains_key(&project.entity_id()) {
            return;
        }
        let attached = Attached {
            project: project.downgrade(),
            panel: Panel::new(project, cx),
            _changes: cx.subscribe(project, Self::project_changed),
        };
        self.projects.insert(project.entity_id(), attached);
        self.publish_findings(cx);
    }

    fn publish_findings(&mut self, cx: &mut Context<Self>) {
        let Some(outcome) = &self.outcome else {
            return;
        };
        let findings = if outcome.in_place {
            &[]
        } else {
            outcome.findings.as_slice()
        };
        for attached in self.projects.values_mut() {
            if let Some(project) = attached.project.upgrade() {
                attached.panel.publish(&project, findings, cx);
            }
        }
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

    pub fn build(&mut self, cx: &mut Context<Self>) {
        self.cancel.cancel();
        self.cancel = Cancel::default();
        self.check = None;
        self.set_state(BuildState::Building, cx);
        let target = self.target.clone();
        let cancel = self.cancel.clone();
        let seen = self.pdf.as_ref().and_then(|pdf| pdf.written);
        let build = cx.background_spawn(async move {
            let outcome = target.build(&Options::default(), &cancel)?;
            let pdf = load(&outcome, seen);
            anyhow::Ok((outcome, pdf))
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = build.await.log_err();
            this.update(cx, |this, cx| match result {
                Some((outcome, pdf)) => this.finish(outcome, pdf, cx),
                None => this.set_state(BuildState::Failed, cx),
            })
            .ok();
        }));
    }

    fn finish(&mut self, outcome: Outcome, pdf: Option<Pdf>, cx: &mut Context<Self>) {
        let state = if outcome.ok {
            BuildState::Ready
        } else {
            BuildState::Failed
        };
        self.outcome = Some(outcome);
        self.publish_findings(cx);
        if let Some(pdf) = pdf {
            self.revision += 1;
            self.pdf = Some(Pdf {
                revision: self.revision,
                ..pdf
            });
            cx.emit(PaperEvent::Loaded);
        }
        self.set_state(state, cx);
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
        if self.check.is_some() {
            return;
        }
        let target = self.target.clone();
        let stale = cx.background_spawn(async move { target.stale() });
        self.check = Some(cx.spawn(async move |this, cx| {
            let stale = stale.await;
            this.update(cx, |this, cx| {
                this.check = None;
                if stale {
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
        let changed = changes.iter().any(|(path, _, change)| {
            *change != PathChange::Loaded && worktree.absolutize(path).starts_with(folder)
        });
        if changed {
            self.check(cx);
        }
    }

    pub fn forward(
        &self,
        path: PathBuf,
        position: Position,
        text: Option<String>,
        near: Option<usize>,
        cx: &App,
    ) -> Task<Option<Spot>> {
        let Some(pdf) = self.pdf.clone() else {
            return Task::ready(None);
        };
        cx.background_spawn(async move {
            let source = Source {
                path: &path,
                position,
                text: text.as_deref(),
            };
            pdf.sync?
                .forward(source, near, |page| pdf.document.text(page).wait().ok())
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
        cx.background_spawn(async move {
            match sync {
                Some(sync) => sync.track(&origin.path, origin.position, &text),
                None => origin.position,
            }
        })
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
        cx.background_spawn(async move {
            let text = pdf.document.text(page).await.ok()?;
            pdf.sync?.inverse(page, &text, at, &roots)
        })
    }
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
    let text_box = text_box(&document);
    Some(Pdf {
        document,
        sync,
        text_box,
        revision: 0,
        written,
    })
}

fn text_box(document: &Document) -> Option<(f32, f32)> {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let pages: Vec<_> = (0..document.page_count().min(TEXT_PAGES))
        .map(|page| document.text(page))
        .collect();
    for page in pages {
        let Ok(page) = page.wait() else {
            continue;
        };
        let lines = page
            .lines
            .iter()
            .filter(|line| line.len() > 30)
            .filter_map(|line| page.glyphs.get(line.clone()));
        for line in lines {
            left.push(
                line.iter()
                    .map(|glyph| glyph.rect.x0)
                    .fold(f32::MAX, f32::min),
            );
            right.push(
                line.iter()
                    .map(|glyph| glyph.rect.x1)
                    .fold(f32::MIN, f32::max),
            );
        }
    }
    let at = |edges: &mut Vec<f32>, share: f32| {
        edges.sort_by(f32::total_cmp);
        let index = (edges.len() as f32 * share) as usize;
        edges.get(index.min(edges.len().saturating_sub(1))).copied()
    };
    Some((at(&mut left, 0.05)?, at(&mut right, 0.95)?))
}
