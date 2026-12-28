mod changes;
mod diagnostics;
mod motion;
mod paper;
mod pdf_view;
mod pdf_window;
mod persistence;
mod spelling;
mod switches;
#[cfg(test)]
mod tests;
mod text;
mod word_count;

use std::{
    any::Any,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result};
use editor::{
    AnchorRangeExt as _, Editor, EditorEvent, MultiBufferOffsetUtf16, SelectMode,
    SelectionEffects, ToPoint as _, scroll::Autoscroll,
};
use gpui::{
    App, AppContext as _, Context, Entity, EntityId, EntityInputHandler as _, Focusable as _, KeyBinding,
    KeystrokeEvent, Task, TaskExt as _, WeakEntity, Window, actions,
};
use language::{Bias, OffsetUtf16, Point};
use project::Project;
use underleaf::{
    build::{self, Target},
    shield,
    synctex::Position,
    tex::{self, LastFix},
};
use util::ResultExt as _;
use workspace::{
    MultiWorkspace, Pane, SaveIntent, SplitDirection, Toast, Workspace,
    item::{Item as _, SaveOptions},
    notifications::NotificationId,
    register_serializable_item,
};

use crate::{
    motion::Motion,
    paper::{Paper, Trace, follows, is_source},
    pdf_view::PdfView,
    pdf_window::{reveal, shown_view},
    word_count::WordCountStatus,
};

actions!(
    underleaf,
    [
        OpenPdf,
        Jump,
        Recompile,
        FitText,
        FitPage,
        ToggleDarkMode,
        ToggleFollow,
        ToggleStopAtFirstError,
        ToggleWindow,
        OpenLog,
        ShowPaper,
        Find,
        AcceptFind,
        CancelFind,
    ]
);

const SETTLE: Duration = Duration::from_millis(100);
const FOLLOW: Duration = Duration::from_millis(80);
const SOURCE: &str = "Editor && vim_mode == normal && extension == tex && !menu";
const RECENT: Duration = Duration::from_secs(10);
const PAPERS: &str = "git/overleaf";
const PDF: &str = "UnderleafPdf";
const PDF_WINDOW: &str = "UnderleafPdfWindow";
const FIND: &str = "UnderleafFind > Editor";

pub fn init(cx: &mut App) {
    shield::install(|info| log::error!("{info}"));
    register_serializable_item::<PdfView>(cx);
    spelling::init(cx);
    cx.observe_new(watch_workspace).detach();
    cx.observe_new(watch_cursor).detach();
    cx.observe_keystrokes(watch_saves).detach();
    build::resume();
    cx.on_app_quit(paper::halt).detach();
}

fn watch_saves(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
    let Some(action) = event.action.as_ref().map(|action| action.as_any()) else {
        return;
    };
    let workspace = match window.root::<MultiWorkspace>().flatten() {
        Some(root) => Some(root.read(cx).workspace().clone()),
        None => pdf_window::workspace_of(window, cx),
    };
    let Some(workspace) = workspace else {
        return;
    };
    let main = window.root::<MultiWorkspace>().flatten().is_some();
    if main && workspace.update(cx, |workspace, cx| workspace.has_active_modal(window, cx)) {
        return;
    }
    let workspace = workspace.read(cx);
    let Some(view) = shown_view(workspace, cx) else {
        return;
    };
    let paper = view.read(cx).paper().clone();
    if let Some(saving) = saving(action, workspace, &paper, cx) {
        paper.update(cx, |paper, cx| paper.save_key(&saving, cx));
    }
}

fn saving(action: &dyn Any, workspace: &Workspace, paper: &Entity<Paper>, cx: &App) -> Option<Vec<PathBuf>> {
    let plain = |intent: &Option<SaveIntent>| {
        !matches!(intent, Some(SaveIntent::SaveAs | SaveIntent::Close | SaveIntent::Overwrite | SaveIntent::Skip))
    };
    let active = || workspace.active_item_as::<Editor>(cx).into_iter().collect::<Vec<_>>();
    let editors = if let Some(save) = action.downcast_ref::<workspace::Save>() {
        plain(&save.save_intent).then(active)?
    } else if action.is::<workspace::FormatAndSave>() || action.is::<workspace::SaveWithoutFormat>() {
        active()
    } else if let Some(save) = action.downcast_ref::<workspace::SaveAll>() {
        plain(&save.save_intent).then(|| workspace.items_of_type::<Editor>(cx).collect())?
    } else if action.is::<Recompile>() {
        let root = paper.read(cx).root();
        let folder = root.parent().unwrap_or(root);
        let inside = |editor: &Entity<Editor>| file_path(editor.read(cx), cx).is_some_and(|path| path.starts_with(folder));
        workspace.items_of_type::<Editor>(cx).filter(inside).collect()
    } else {
        return None;
    };
    Some(editors.iter().filter_map(|editor| writable(editor.read(cx), cx)).collect())
}

fn writable(editor: &Editor, cx: &App) -> Option<PathBuf> {
    let buffer = editor.buffer().read(cx).as_singleton()?;
    let buffer = buffer.read(cx);
    let file = buffer.file()?;
    let free = !buffer.has_conflict() && !file.disk_state().is_deleted();
    free.then(|| Some(file.as_local()?.abs_path(cx)))?
}

fn seen(view: &Entity<PdfView>, cx: &App) -> bool {
    let Some(workspace) = view.read(cx).workspace().upgrade() else {
        return true;
    };
    let workspace = workspace.read(cx);
    let Some(pane) = workspace.pane_for(view) else {
        return true;
    };
    let shown = |id: EntityId| id == view.entity_id() || id == pane.entity_id();
    let zoomed = workspace.zoomed_item().and_then(|zoomed| zoomed.upgrade());
    let zoomed = zoomed.is_some_and(|zoomed| !shown(zoomed.entity_id()));
    let active = pane.read(cx).active_item().is_none_or(|item| item.item_id() == view.entity_id());
    active && !zoomed
}

pub fn bind_default_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", Jump, Some(SOURCE)),
        KeyBinding::new("enter", Jump, Some(PDF)),
        KeyBinding::new("cmd-r", Recompile, Some(PDF)),
        KeyBinding::new("cmd-s", Recompile, Some(PDF)),
        KeyBinding::new("g l", OpenLog, Some(PDF)),
        KeyBinding::new("/", Find, Some(PDF)),
        KeyBinding::new("cmd-f", Find, Some(PDF)),
        KeyBinding::new("cmd-f", Find, Some(FIND)),
        KeyBinding::new("enter", AcceptFind, Some(FIND)),
        KeyBinding::new("escape", CancelFind, Some(FIND)),
        KeyBinding::new("cmd-w", ToggleWindow, Some(PDF_WINDOW)),
        KeyBinding::new("cmd-shift-w", ToggleWindow, Some(PDF_WINDOW)),
        KeyBinding::new("cmd-alt-p", ShowPaper, Some(PDF)),
        KeyBinding::new("cmd-alt-p", ShowPaper, Some("Editor && extension == tex")),
    ]);
    cx.bind_keys(
        motion::KEYS
            .iter()
            .map(|(keys, motion)| KeyBinding::new(keys, *motion, Some(PDF))),
    );
}

fn watch_workspace(
    workspace: &mut Workspace,
    window: Option<&mut Window>,
    cx: &mut Context<Workspace>,
) {
    let Some(window) = window else {
        return;
    };
    workspace.register_action(open_pdf);
    workspace.register_action(jump);
    workspace.register_action(recompile);
    workspace.register_action(open_log);
    workspace.register_action(whole_paper);
    workspace.register_action(toggle_stop_at_first_error);
    workspace.register_action(toggle_window);
    let weak = cx.weak_entity();
    window.defer(cx, move |window, cx| {
        let Some(workspace) = weak.upgrade() else {
            return;
        };
        let (status_bar, project) = {
            let workspace = workspace.read(cx);
            (workspace.status_bar().clone(), workspace.project().clone())
        };
        let status = cx.new(|cx| WordCountStatus::new(weak, project, cx));
        status_bar.update(cx, |bar, cx| {
            bar.add_left_item(status, window, cx);
        });
    });
    let id = cx.entity_id();
    cx.on_release(move |_, cx| {
        pdf_window::close(id, cx);
    })
    .detach();
    let project = workspace.project().clone();
    cx.subscribe_in(&project, window, |_, project, event, window, cx| {
        if let Some(folder) = added_folder(project.read(cx), event, cx) {
            open_paper_folder(Some(folder), window, cx);
        }
    })
    .detach();
    cx.subscribe_in(&cx.entity(), window, |workspace, _, event, window, cx| {
        if let workspace::Event::ActiveItemChanged = event {
            follow_active_paper(workspace, window, cx);
        }
    })
    .detach();
    open_paper_folder(None, window, cx);
}

fn added_folder(project: &Project, event: &project::Event, cx: &App) -> Option<PathBuf> {
    let project::Event::WorktreeAdded(worktree) = event else {
        return None;
    };
    let worktree = project.worktree_for_id(*worktree, cx)?;
    let worktree = worktree.read(cx);
    worktree
        .is_visible()
        .then(|| worktree.abs_path().to_path_buf())
}

fn watch_cursor(_: &mut Editor, window: Option<&mut Window>, cx: &mut Context<Editor>) {
    let Some(window) = window else {
        return;
    };
    let mut pressed = None;
    let mut _following = None;
    cx.subscribe_in(
        &cx.entity(),
        window,
        move |editor, this, event: &EditorEvent, window, cx| {
            let edited = matches!(event, EditorEvent::Edited { .. });
            let saved = matches!(event, EditorEvent::Saved);
            let moved = matches!(event, EditorEvent::SelectionsChanged { local: true });
            let changed = matches!(event, EditorEvent::BufferEdited { .. });
            if !edited && !saved && !moved && !changed {
                return;
            }
            let Some(path) = tex_path(editor, cx) else {
                return;
            };
            if edited || saved || changed {
                let workspace = editor.workspace();
                let view = workspace
                    .as_ref()
                    .and_then(|workspace| shown_view(workspace.read(cx), cx));
                if let Some(view) = &view {
                    let root = view.read(cx).paper().read(cx).root().to_path_buf();
                    let folder = root.parent().unwrap_or(&root);
                    if changed {
                        let buffer = editor.buffer().read(cx).as_singleton();
                        if let Some(buffer) = buffer.filter(|_| path.starts_with(folder)) {
                            let paper = view.read(cx).paper().clone();
                            let (buffer, shown) = (buffer.downgrade(), view.downgrade());
                            paper.update(cx, |paper, cx| paper.typed(buffer, shown, cx));
                        }
                    } else if edited {
                        view.update(cx, |view, cx| view.edited(cx));
                    } else if path.starts_with(folder) {
                        let paper = view.read(cx).paper().clone();
                        let saved = [path.clone()];
                        paper.update(cx, |paper, cx| paper.build_saved(&saved, cx));
                        count_fixes(path.clone(), view.downgrade(), cx);
                        if let Some(workspace) = &workspace {
                            let status = workspace
                                .read(cx)
                                .status_bar()
                                .read(cx)
                                .item_of_type::<WordCountStatus>();
                            if let Some(status) = status {
                                status.update(cx, |status, cx| status.refresh(root.clone(), cx));
                            }
                        }
                    }
                }
                if changed {
                    return;
                }
                let first = view.is_some_and(|view| {
                    view.update(cx, |view, _| {
                        if saved {
                            view.saved(&path)
                        } else {
                            view.first_edit(&path)
                        }
                    })
                });
                if first {
                    focus_figure(path, window, cx);
                }
                return;
            }
            _following = Some(follow_cursor(path, window, cx));
            let word = match editor.selections.pending_mode() {
                Some(SelectMode::Word(word)) => Some(word),
                _ => None,
            };
            let released = std::mem::replace(&mut pressed, word);
            let (None, Some(word)) = (&pressed, released) else {
                return;
            };
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let selected = editor.selections.newest_anchor().range();
            if selected.to_offset(&snapshot) != word.to_offset(&snapshot) {
                return;
            }
            let Some(workspace) = editor.workspace() else {
                return;
            };
            let point = editor
                .character_index_for_point(window.mouse_position(), window, cx)
                .map(|offset| {
                    let offset = snapshot
                        .offset_utf16_to_offset(MultiBufferOffsetUtf16(OffsetUtf16(offset)));
                    snapshot.offset_to_point(offset)
                })
                .unwrap_or_else(|| word.start.to_point(&snapshot));
            let editor = this.clone();
            window.defer(cx, move |window, cx| {
                workspace.update(cx, |workspace, cx| {
                    if shown_view(workspace, cx).is_some() {
                        editor.update(cx, |editor, cx| {
                            let effects = SelectionEffects::no_scroll();
                            editor.change_selections(effects, window, cx, |selections| {
                                selections.select_ranges([point..point])
                            });
                        });
                        jump_to_pdf(workspace, editor, point, window, cx);
                    }
                });
            });
        },
    )
    .detach();
}

fn count_fixes(path: PathBuf, view: WeakEntity<PdfView>, cx: &mut Context<Editor>) {
    let fix = guarded(cx, move || tex::read_last_fix(&path));
    cx.spawn(async move |_, cx| {
        let fix = fix.await;
        view.update(cx, |view, cx| view.set_fixes(fix, SystemTime::now(), cx))
            .ok();
    })
    .detach();
}

fn recent_fixes(shown: (usize, u64), fix: Option<LastFix>, now: SystemTime) -> (usize, u64) {
    let now = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let fresh = fix.filter(|fix| {
        let age = now.saturating_sub(Duration::from_millis(fix.unix_ms));
        age < RECENT && fix.unix_ms > shown.1
    });
    fresh.map_or(shown, |fix| (fix.count, fix.unix_ms))
}

fn follow_cursor(path: PathBuf, window: &mut Window, cx: &mut Context<Editor>) -> Task<()> {
    cx.spawn_in(window, async move |editor, cx| {
        cx.background_executor().timer(FOLLOW).await;
        let found = editor.update_in(cx, |editor, window, cx| {
            if !editor.focus_handle(cx).is_focused(window) {
                return None;
            }
            let view = shown_view(editor.workspace()?.read(cx), cx)?;
            let snapshot = editor.display_snapshot(cx);
            let point = editor.selections.newest::<Point>(&snapshot).head();
            let position = Position {
                line: point.row,
                column: point.column,
            };
            let paper = view.read(cx).paper().clone();
            let spot = view.update(cx, |view, cx| {
                view.find(path, position, || editor.text(cx), cx)
            })?;
            Some((view, paper, spot))
        });
        let Some((view, paper, spot)) = found.ok().flatten() else {
            return;
        };
        let Some((spot, text, revision)) = spot.await else {
            return;
        };
        editor
            .update_in(cx, |editor, window, cx| {
                if editor.focus_handle(cx).is_focused(window) && *view.read(cx).paper() == paper {
                    view.update(cx, |view, cx| view.follow(spot, text, revision, cx));
                }
            })
            .ok();
    })
}

fn file_path(editor: &Editor, cx: &App) -> Option<PathBuf> {
    let buffer = editor.buffer().read(cx).as_singleton()?;
    Some(buffer.read(cx).file()?.as_local()?.abs_path(cx))
}

fn tex_path(editor: &Editor, cx: &App) -> Option<PathBuf> {
    let buffer = editor.buffer().read(cx).as_singleton()?;
    let file = buffer.read(cx).file()?;
    let latex = file.file_name(cx).ends_with(".tex");
    latex.then(|| Some(file.as_local()?.abs_path(cx)))?
}

fn active_tex(workspace: &Workspace, cx: &App) -> Option<PathBuf> {
    tex_path(workspace.active_item_as::<Editor>(cx)?.read(cx), cx)
}

fn shown_target(workspace: &Workspace, cx: &App) -> Option<Target> {
    Some(shown_paper(workspace, cx)?.read(cx).target().clone())
}

fn find_target(workspace: &Workspace, path: PathBuf, cx: &App) -> Task<Option<Target>> {
    let shown = shown_target(workspace, cx);
    guarded(cx, move || {
        let root = build::find_root(&path, shown.as_ref().map(|shown| shown.root.as_path()))?;
        let figure = shown
            .filter(|shown| shown.figure.is_some())
            .filter(|shown| build::figure(&path, &root).as_ref() == Some(shown));
        Some(figure.unwrap_or_else(|| build::paper(&root)))
    })
}

fn focus_figure(path: PathBuf, window: &mut Window, cx: &mut Context<Editor>) {
    cx.spawn_in(window, async move |editor, cx| {
        let Some(workspace) = editor.read_with(cx, |editor, _| editor.workspace())? else {
            return Ok(());
        };
        let target = workspace.update(cx, |workspace, cx| {
            let shown = shown_target(workspace, cx)?;
            let path = path.clone();
            Some(guarded(cx, move || {
                let root = build::find_root(&path, Some(&shown.root))?;
                build::figure(&path, &root)
            }))
        });
        let Some(target) = target else {
            return Ok(());
        };
        let target = target.await;
        workspace.update_in(cx, |workspace, window, cx| {
            let Some(target) = target else {
                if let Some(view) = shown_view(workspace, cx) {
                    view.update(cx, |view, _| view.has_no_figure(&path));
                }
                return;
            };
            if active_tex(workspace, cx).is_none_or(|active| active == path) {
                show_paper(workspace, target, window, cx);
            }
        })
    })
    .detach_and_log_err(cx);
}

fn whole_paper(
    workspace: &mut Workspace,
    _: &ShowPaper,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    match shown_target(workspace, cx) {
        Some(shown) => {
            show_paper(workspace, build::paper(&shown.root), window, cx);
        }
        None => open_pdf(workspace, &OpenPdf, window, cx),
    }
}

fn guarded<T: Send + 'static>(
    cx: &App,
    work: impl FnOnce() -> Option<T> + Send + 'static,
) -> Task<Option<T>> {
    cx.background_spawn(async move { shield::run(work).flatten() })
}

fn find_paper(
    folders: Vec<PathBuf>,
    source: Option<&Path>,
    home: &Path,
) -> Option<(PathBuf, bool)> {
    let home = home.canonicalize().ok()?;
    let folder = folders
        .into_iter()
        .filter_map(|folder| folder.canonicalize().ok())
        .find(|folder| *folder != home && folder.starts_with(&home))?;
    let source = source.filter(|source| {
        source
            .canonicalize()
            .is_ok_and(|source| source.starts_with(&folder))
    });
    let root = build::find_root(source.unwrap_or(&folder), None)?;
    Some((root, source.is_some()))
}

fn open_paper_folder(added: Option<PathBuf>, window: &mut Window, cx: &mut Context<Workspace>) {
    cx.spawn_in(window, async move |workspace, cx| {
        loop {
            cx.background_executor().timer(SETTLE).await;
            if !workspace.read_with(cx, |workspace, _| workspace.is_restoring())? {
                break;
            }
        }
        let home = util::paths::home_dir().join(PAPERS);
        let mut known: Option<(Option<PathBuf>, (PathBuf, bool))> = None;
        let (root, has_source) = loop {
            let (folders, source, shown) = workspace.read_with(cx, |workspace, cx| {
                let folders: Vec<PathBuf> = match &added {
                    _ if !workspace.project().read(cx).is_local() => Vec::new(),
                    Some(added) => vec![added.clone()],
                    None => workspace
                        .visible_worktrees(cx)
                        .map(|worktree| worktree.read(cx).abs_path().to_path_buf())
                        .collect(),
                };
                let source = workspace
                    .items_of_type::<Editor>(cx)
                    .find_map(|editor| tex_path(editor.read(cx), cx));
                let shown = shown_view(workspace, cx).is_some();
                (folders, source, shown)
            })?;
            if shown {
                return Ok(());
            }
            if let Some((_, found)) = known.take_if(|(at, _)| *at == source) {
                break found;
            }
            let (home, opened) = (home.clone(), source.clone());
            let found = cx.background_spawn(async move {
                shield::run(|| find_paper(folders, opened.as_deref(), &home)).flatten()
            });
            let Some(found) = found.await else {
                return Ok(());
            };
            known = Some((source, found));
        };
        if !has_source {
            let open = workspace.update_in(cx, |workspace, window, cx| {
                workspace.open_abs_path(root.clone(), Default::default(), window, cx)
            })?;
            open.await?;
        }
        workspace.update_in(cx, |workspace, window, cx| {
            if shown_view(workspace, cx).is_none() {
                show_paper(workspace, build::paper(&root), window, cx);
            }
        })
    })
    .detach_and_log_err(cx);
}

fn follow_active_paper(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    sync_unfocused_cursors(workspace, cx);
    let Some(path) = active_tex(workspace, cx) else {
        return;
    };
    let Some(view) = shown_view(workspace, cx) else {
        return;
    };
    view.update(cx, |view, _| view.activated(&path));
    let shown = shown_target(workspace, cx);
    let target = find_target(workspace, path.clone(), cx);
    cx.spawn_in(window, async move |workspace, cx| {
        let Some(target) = target.await else {
            return Ok(());
        };
        workspace.update_in(cx, |workspace, window, cx| {
            let shown_still = shown.is_some() && shown_target(workspace, cx) == shown;
            let other = active_tex(workspace, cx).is_some_and(|active| active != path);
            if shown_still && !other {
                show_paper(workspace, target, window, cx);
            }
        })
    })
    .detach_and_log_err(cx);
}

fn show_paper(
    workspace: &mut Workspace,
    target: Target,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Entity<PdfView> {
    let views: Vec<_> = workspace
        .items_of_type::<PdfView>(cx)
        .chain(shown_view(workspace, cx))
        .collect();
    let same = views
        .iter()
        .find(|view| *view.read(cx).paper().read(cx).target() == target);
    if let Some(view) = same {
        return view.clone();
    }
    let root = target.root.clone();
    let paper = Paper::open(target, cx);
    if let Some(view) = views.first() {
        view.update(cx, |view, cx| view.set_paper(paper, window, cx));
        refresh_word_count(workspace, root, cx);
        sync_unfocused_cursors(workspace, cx);
        return view.clone();
    }
    let weak = cx.weak_entity();
    let project = workspace.project().downgrade();
    let view = cx.new(|cx| PdfView::new(paper, None, project, weak, window, cx));
    dock(workspace, &view, window, cx);
    refresh_word_count(workspace, root, cx);
    sync_unfocused_cursors(workspace, cx);
    view
}

pub(crate) fn refresh_word_count(workspace: &Workspace, root: PathBuf, cx: &mut App) {
    if let Some(status) = workspace.status_bar().read(cx).item_of_type::<WordCountStatus>() {
        status.update(cx, |status, cx| status.refresh(root, cx));
    }
}

pub(crate) fn sync_unfocused_cursors(workspace: &Workspace, cx: &mut App) {
    let show = follows(cx) && shown_view(workspace, cx).is_some();
    let editors: Vec<_> = workspace
        .items_of_type::<Editor>(cx)
        .filter(|editor| file_path(editor.read(cx), cx).is_some_and(|path| is_source(&path)))
        .collect();
    for editor in editors {
        editor.update(cx, |editor, cx| {
            editor.set_show_cursor_when_unfocused(show, cx);
        });
    }
}

fn dock(
    workspace: &mut Workspace,
    view: &Entity<PdfView>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let source = workspace
        .items_of_type::<Editor>(cx)
        .filter(|editor| tex_path(editor.read(cx), cx).is_some())
        .find_map(|editor| workspace.pane_for(&editor))
        .filter(|_| active_tex(workspace, cx).is_none())
        .unwrap_or_else(|| workspace.active_pane().clone());
    let focused = window.focused(cx);
    let pane = workspace.adjacent_pane_of(&source, window, cx);
    workspace.add_item(pane, Box::new(view.clone()), None, false, false, window, cx);
    let focused = focused.unwrap_or_else(|| source.focus_handle(cx));
    window.focus(&focused, cx);
}

fn open_pdf(
    workspace: &mut Workspace,
    _: &OpenPdf,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    if let Some(view) = shown_view(workspace, cx) {
        reveal(workspace, &view, window, cx);
        return;
    }
    let Some(path) = source_or_folder(workspace, cx) else {
        tell(workspace, text::NO_ROOT.into(), cx);
        return;
    };
    let target = find_target(workspace, path, cx);
    cx.spawn_in(window, async move |workspace, cx| {
        let target = target.await;
        workspace.update_in(cx, |workspace, window, cx| {
            let Some(target) = target else {
                tell(workspace, text::NO_ROOT.into(), cx);
                return;
            };
            let view = show_paper(workspace, target, window, cx);
            reveal(workspace, &view, window, cx);
        })
    })
    .detach_and_log_err(cx);
}

fn source_or_folder(workspace: &Workspace, cx: &App) -> Option<PathBuf> {
    active_tex(workspace, cx).or_else(|| {
        if !workspace.project().read(cx).is_local() {
            return None;
        }
        let worktree = workspace.visible_worktrees(cx).next()?;
        Some(worktree.read(cx).abs_path().to_path_buf())
    })
}

fn recompile(
    workspace: &mut Workspace,
    _: &Recompile,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(view) = shown_view(workspace, cx) else {
        open_pdf(workspace, &OpenPdf, window, cx);
        return;
    };
    let paper = view.read(cx).paper().clone();
    save_and_build(workspace, paper, window, cx);
}

fn save_and_build(
    workspace: &mut Workspace,
    paper: Entity<Paper>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let project = workspace.project().clone();
    let root = paper.read(cx).root().to_path_buf();
    let folder = root.parent().unwrap_or(&root);
    let unsaved: Vec<_> = workspace
        .items_of_type::<Editor>(cx)
        .filter(|editor| {
            let editor = editor.read(cx);
            editor.is_dirty(cx)
                && file_path(editor, cx)
                    .is_some_and(|path| path.starts_with(folder) && is_source(&path))
        })
        .collect();
    let saves: Vec<_> = unsaved
        .into_iter()
        .map(|editor| {
            let path = file_path(editor.read(cx), cx);
            let save = editor.update(cx, |editor, cx| {
                editor.save(SaveOptions::default(), project.clone(), window, cx)
            });
            (path, save)
        })
        .collect();
    cx.spawn(async move |_, cx| {
        let mut saved = Vec::new();
        for (path, save) in saves {
            if save.await.log_err().is_some() {
                saved.extend(path);
            }
        }
        paper.update(cx, |paper, cx| paper.build_saved(&saved, cx));
    })
    .detach();
}

fn jump(workspace: &mut Workspace, _: &Jump, window: &mut Window, cx: &mut Context<Workspace>) {
    let editor = workspace.active_item_as::<Editor>(cx);
    let Some(editor) = editor.filter(|editor| tex_path(editor.read(cx), cx).is_some()) else {
        cx.propagate();
        return;
    };
    let cursor = cursor(&editor, cx);
    jump_to_pdf(workspace, editor, cursor, window, cx);
}

fn cursor(editor: &Entity<Editor>, cx: &mut App) -> Point {
    editor.update(cx, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        editor.selections.newest::<Point>(&snapshot).head()
    })
}

fn version(editor: &Entity<Editor>, cx: &App) -> Option<impl PartialEq + use<>> {
    let buffer = editor.read(cx).buffer().read(cx).as_singleton()?;
    Some(buffer.read(cx).version())
}

fn jump_to_pdf(
    workspace: &mut Workspace,
    editor: Entity<Editor>,
    point: Point,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(path) = tex_path(editor.read(cx), cx) else {
        return;
    };
    let text = editor.read(cx).text(cx);
    let start = (cursor(&editor, cx), version(&editor, cx));
    let position = Position {
        line: point.row,
        column: point.column,
    };
    let target = find_target(workspace, path.clone(), cx);
    cx.spawn_in(window, async move |workspace, cx| {
        let Some(target) = target.await else {
            return workspace.update(cx, |workspace, cx| {
                tell(workspace, text::NO_ROOT.into(), cx)
            });
        };
        let view = workspace.update_in(cx, |workspace, window, cx| {
            show_paper(workspace, target, window, cx)
        })?;
        let paper = view.read_with(cx, |view, _| view.paper().clone());
        paper.update(cx, |paper, _| paper.loaded()).await.ok();
        loop {
            let spot = view.read_with(cx, |view, cx| {
                let page = view.current_page();
                let (path, text) = (path.clone(), Some(text.clone()));
                paper.read(cx).forward(path, position, text, page, cx)
            });
            let Some((spot, page, revision)) = spot.await else {
                return Ok(());
            };
            let done = workspace.update_in(cx, |workspace, window, cx| {
                if *view.read(cx).paper() != paper
                    || shown_view(workspace, cx).as_ref() != Some(&view)
                    || !editor.focus_handle(cx).is_focused(window)
                    || (cursor(&editor, cx), version(&editor, cx)) != start
                {
                    return true;
                }
                let shown = view.update(cx, |view, cx| view.show(spot, page, revision, cx));
                if shown {
                    reveal(workspace, &view, window, cx);
                }
                shown
            })?;
            if done {
                return Ok(());
            }
        }
    })
    .detach_and_log_err(cx);
}

fn shown_paper(workspace: &Workspace, cx: &App) -> Option<Entity<Paper>> {
    let view = shown_view(workspace, cx)?;
    Some(view.read(cx).paper().clone())
}

fn toggle_window(
    workspace: &mut Workspace,
    _: &ToggleWindow,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    pdf_window::toggle(workspace, window, cx);
}

fn toggle_stop_at_first_error(
    workspace: &mut Workspace,
    _: &ToggleStopAtFirstError,
    _: &mut Window,
    cx: &mut Context<Workspace>,
) {
    change_options(
        workspace,
        |options| options.stop_at_first_error = !options.stop_at_first_error,
        cx,
    );
}

fn change_options(
    workspace: &mut Workspace,
    change: impl FnOnce(&mut build::Options),
    cx: &mut Context<Workspace>,
) {
    if let Some(paper) = shown_paper(workspace, cx) {
        paper.update(cx, |paper, cx| paper.change_options(change, cx));
    }
}

fn tell(workspace: &mut Workspace, message: String, cx: &mut Context<Workspace>) {
    struct Told;
    workspace.show_toast(
        Toast::new(NotificationId::unique::<Told>(), message).autohide(),
        cx,
    );
}

fn to_front(workspace: &Workspace, window: &mut Window, cx: &App) {
    let apart = shown_view(workspace, cx).is_some_and(|view| workspace.pane_for(&view).is_none());
    if apart {
        window.activate_window();
    }
}

fn open_log(
    workspace: &mut Workspace,
    _: &OpenLog,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(view) = shown_view(workspace, cx) else {
        tell(workspace, text::NO_LOG.into(), cx);
        return;
    };
    let paper = view.read(cx).paper().read(cx);
    if let Some(fault) = paper.fault().map(str::to_string) {
        tell(workspace, fault, cx);
        return;
    }
    let log = paper.outcome().map(|outcome| outcome.log.clone());
    let Some(log) = log.filter(|log| log.is_file()) else {
        tell(workspace, text::NO_LOG.into(), cx);
        return;
    };
    to_front(workspace, window, cx);
    let editor = match workspace.pane_for(&view) {
        Some(pane) => open_in(workspace, Some(pane), log, window, cx),
        None => open_beside(workspace, &view, log, window, cx),
    };
    cx.spawn_in(window, async move |_, cx| {
        let editor = editor.await?;
        editor.update_in(cx, |editor, window, cx| {
            if let Some(row) = first_error(&editor.text(cx)) {
                editor.go_to_singleton_buffer_point(Point::new(row, 0), window, cx);
            }
        })
    })
    .detach_and_log_err(cx);
}

fn first_error(log: &str) -> Option<u32> {
    let row = log.lines().position(|line| {
        let mut parts = line.splitn(3, ':');
        let file = parts.next().is_some_and(|file| !file.is_empty());
        let number = parts
            .next()
            .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()));
        line.starts_with('!') || file && number && parts.next().is_some()
    })?;
    u32::try_from(row).ok()
}

fn open_beside(
    workspace: &mut Workspace,
    view: &Entity<PdfView>,
    path: PathBuf,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Task<Result<Entity<Editor>>> {
    let pane = pane_with(workspace, &path, cx)
        .or_else(|| {
            workspace
                .find_pane_in_direction(SplitDirection::Left, cx)
                .filter(|_| workspace.pane_for(view).as_ref() == Some(workspace.active_pane()))
        })
        .or_else(|| {
            let active = workspace.active_pane().clone();
            (Some(&active) != workspace.pane_for(view).as_ref()).then_some(active)
        })
        .or_else(|| {
            let own = workspace.pane_for(view)?;
            Some(workspace.split_pane(own, SplitDirection::Left, window, cx))
        });
    open_in(workspace, pane, path, window, cx)
}

fn open_in(
    workspace: &mut Workspace,
    pane: Option<Entity<Pane>>,
    path: PathBuf,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Task<Result<Entity<Editor>>> {
    let project_path =
        Workspace::project_path_for_path(workspace.project().clone(), &path, false, cx);
    cx.spawn_in(window, async move |workspace, cx| {
        let (_worktree, project_path) = project_path.await?;
        workspace
            .update_in(cx, |workspace, window, cx| {
                let pane = pane.map(|pane| pane.downgrade());
                workspace.open_path(project_path, pane, true, window, cx)
            })?
            .await?
            .downcast::<Editor>()
            .context("the file is not open in an editor")
    })
}

fn follow_origin(
    workspace: &mut Workspace,
    view: &Entity<PdfView>,
    jump: Trace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Task<Result<()>> {
    let path = jump.origin.path.clone();
    let pane = pane_with(workspace, &path, cx)
        .or_else(|| {
            workspace
                .find_pane_in_direction(SplitDirection::Left, cx)
                .filter(|_| workspace.pane_for(view).as_ref() == Some(workspace.active_pane()))
        })
        .or_else(|| {
            let active = workspace.active_pane().clone();
            (Some(&active) != workspace.pane_for(view).as_ref()).then_some(active)
        });
    let Some(pane) = pane else {
        return Task::ready(Ok(()));
    };
    let same_window = workspace.pane_for(view).is_some();
    let pdf_focus = view.focus_handle(cx);
    let active_editor = pane
        .read(cx)
        .active_item()
        .and_then(|item| item.downcast::<Editor>())
        .filter(|editor| file_path(editor.read(cx), cx).as_deref() == Some(path.as_path()));
    let project_path = active_editor.is_none().then(|| {
        Workspace::project_path_for_path(workspace.project().clone(), &path, false, cx)
    });
    let view = view.downgrade();
    cx.spawn_in(window, async move |workspace, cx| {
        let editor = match active_editor {
            Some(editor) => editor,
            None => {
                let (_worktree, project_path) = project_path.unwrap().await?;
                let editor = workspace.update_in(cx, |workspace, window, cx| {
                    if !follows(cx) {
                        return None;
                    }
                    if same_window && !pdf_focus.is_focused(window) {
                        return None;
                    }
                    Some(workspace.open_path_preview(
                        project_path,
                        Some(pane.downgrade()),
                        false,
                        true,
                        true,
                        window,
                        cx,
                    ))
                })?;
                let Some(editor) = editor else {
                    return Ok(());
                };
                editor
                    .await?
                    .downcast::<Editor>()
                    .context("the file is not open in an editor")?
            }
        };
        let text = editor.read_with(cx, |editor, cx| editor.text(cx));
        let known = jump.origin.position;
        let position = cx
            .update(|_, cx| guarded(cx, move || Some(jump.follow(&text))))?
            .await
            .unwrap_or(known);
        editor.update_in(cx, |editor, window, cx| {
            if !follows(cx) {
                return;
            }
            if same_window && !pdf_focus.is_focused(window) {
                return;
            }
            let point = editor
                .buffer()
                .read(cx)
                .snapshot(cx)
                .clip_point(Point::new(position.line, position.column), Bias::Left);
            let position = Position {
                line: point.row,
                column: point.column,
            };
            view.update(cx, |view, _| view.sent(path, position)).ok();
            editor.set_show_cursor_when_unfocused(true, cx);
            editor.change_selections(
                SelectionEffects::scroll(Autoscroll::fit())
                    .nav_history(false)
                    .unfold(),
                window,
                cx,
                |selections| selections.select_ranges([point..point]),
            );
            if same_window && !pdf_focus.is_focused(window) {
                window.focus(&pdf_focus, cx);
            }
        })
    })
}

fn open_origin(
    workspace: &mut Workspace,
    view: &Entity<PdfView>,
    jump: Trace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Task<Result<()>> {
    let path = jump.origin.path.clone();
    let editor = open_beside(workspace, view, path.clone(), window, cx);
    let view = view.downgrade();
    cx.spawn_in(window, async move |_, cx| {
        let editor = editor.await?;
        let text = editor.read_with(cx, |editor, cx| editor.text(cx));
        let known = jump.origin.position;
        let position = cx
            .update(|_, cx| guarded(cx, move || Some(jump.follow(&text))))?
            .await
            .unwrap_or(known);
        editor.update_in(cx, |editor, window, cx| {
            let point = editor
                .buffer()
                .read(cx)
                .snapshot(cx)
                .clip_point(Point::new(position.line, position.column), Bias::Left);
            let position = Position {
                line: point.row,
                column: point.column,
            };
            view.update(cx, |view, _| view.sent(path, position)).ok();
            editor.go_to_singleton_buffer_point(point, window, cx);
        })
    })
}

fn pane_with(workspace: &Workspace, path: &Path, cx: &App) -> Option<Entity<Pane>> {
    workspace
        .items_of_type::<Editor>(cx)
        .filter(|editor| file_path(editor.read(cx), cx).as_deref() == Some(path))
        .find_map(|editor| workspace.pane_for(&editor))
}
