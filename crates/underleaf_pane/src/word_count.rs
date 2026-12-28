use std::path::{Path, PathBuf};

use gpui::{
    App, Context, IntoElement, ParentElement as _, Render, Subscription, Task, WeakEntity, Window,
    div,
};
use project::Project;
use ui::{Color, Label, LabelSize, Styled as _, prelude::*};
use underleaf::{build, tex};
use workspace::{HideStatusItem, StatusItemView, Workspace, item::ItemHandle};
use worktree::PathChange;

use crate::{active_tex, guarded, shown_target, text};

pub struct WordCountStatus {
    workspace: WeakEntity<Workspace>,
    root: Option<PathBuf>,
    text: Option<String>,
    task: Option<Task<()>>,
    _project: Subscription,
}

impl WordCountStatus {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        project: gpui::Entity<Project>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&project, Self::project_changed);
        Self {
            workspace,
            root: None,
            text: None,
            task: None,
            _project: subscription,
        }
    }

    #[cfg(test)]
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    pub fn refresh(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.root = Some(root.clone());
        self.count(root, cx);
    }

    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let workspace = workspace.read(cx);
        if let Some(target) = shown_target(workspace, cx) {
            if self.root.as_ref() != Some(&target.root) || self.text.is_none() {
                self.refresh(target.root, cx);
            }
            return;
        }
        let Some(path) = active_tex(workspace, cx) else {
            if self.root.is_some() || self.text.is_some() {
                self.root = None;
                self.text = None;
                self.task = None;
                cx.notify();
            }
            return;
        };
        let current = self.root.clone();
        let find = guarded(cx, move || {
            let root = build::find_root(&path, current.as_deref())?;
            let count = tex::count_words(&root).ok()?;
            Some((root, text::words(&count)))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let found = find.await;
            this.update(cx, |this, cx| {
                match found {
                    Some((root, words)) => {
                        this.root = Some(root);
                        this.text = Some(words);
                    }
                    None => {
                        this.root = None;
                        this.text = None;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn count(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let counted = root.clone();
        let count = guarded(cx, move || tex::count_words(&counted).ok());
        self.task = Some(cx.spawn(async move |this, cx| {
            let count = count.await;
            this.update(cx, |this, cx| {
                if this.root.as_deref() == Some(root.as_path()) {
                    this.text = count.map(|count| text::words(&count));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn project_changed(
        &mut self,
        project: gpui::Entity<Project>,
        event: &project::Event,
        cx: &mut Context<Self>,
    ) {
        let project::Event::WorktreeUpdatedEntries(worktree, changes) = event else {
            return;
        };
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some(worktree) = project.read(cx).worktree_for_id(*worktree, cx) else {
            return;
        };
        let worktree = worktree.read(cx);
        let folder = root.parent().unwrap_or(Path::new("/"));
        let tex_changed = changes.iter().any(|(path, _, change)| {
            *change != PathChange::Loaded && {
                let full = worktree.absolutize(path);
                full.starts_with(folder)
                    && full
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| matches!(ext, "tex" | "ltx"))
            }
        });
        if tex_changed {
            self.count(root, cx);
        }
    }
}

impl Render for WordCountStatus {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let Some(text) = &self.text else {
            return div().into_any_element();
        };
        div()
            .px_1()
            .child(Label::new(text.clone()).size(LabelSize::Small).color(Color::Muted))
            .into_any_element()
    }
}

impl StatusItemView for WordCountStatus {
    fn set_active_pane_item(
        &mut self,
        _: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        window.defer(cx, move |_, cx| {
            this.update(cx, |this, cx| this.sync(cx)).ok();
        });
    }

    fn hide_setting(&self, _: &App) -> Option<HideStatusItem> {
        None
    }
}
