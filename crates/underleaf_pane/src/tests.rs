use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use editor::Editor;
use futures::FutureExt as _;
use gpui::{
    AppContext as _, Entity, Focusable as _, HeadlessAppContext, KeyBinding, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, NoopTextSystem, Pixels, PinchEvent, Render, RenderImage,
    ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, Window, canvas, point, prelude::*,
    px, size,
};
use image::{Frame, Rgba, RgbaImage};
use language::Point;
use project::{FakeFs, Project, RealFs};
use underleaf::{
    build::{self, Finding, Kind, Options},
    page::{Glyph, PageText, Rect},
    synctex::{At, Position, Source},
    tex::LastFix,
};
use workspace::{
    AppState, MultiWorkspace, SaveIntent, Workspace,
    item::{Item as _, SaveOptions},
};

use crate::{
    FitPage, FitText, Jump, Recompile, ShowPaper, ToggleDarkMode, ToggleFollow, ToggleWindow,
    diagnostics::Panel,
    motion::follow,
    paper::{BuildState, Paper, PaperEvent, Pdf, is_source},
    pdf_view::{PdfView, beside},
    pdf_window::shown_view,
    persistence::last_place,
    spelling,
    switches::{self, Switch},
};

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        AppState::test(cx);
        editor::init(cx);
        crate::init(cx);
        crate::bind_default_keys(cx);
    });
}

async fn open_folder<'a>(
    files: serde_json::Value,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Project>,
    Entity<Workspace>,
    &'a mut VisualTestContext,
) {
    init(cx);
    let fs = FakeFs::new(cx.executor());
    fs.insert_tree("/dir", files).await;
    let project = Project::test(fs, [Path::new("/dir")], cx).await;
    let (windows, cx) =
        cx.add_window_view(|window, cx| MultiWorkspace::test_new(project.clone(), window, cx));
    let workspace = windows.read_with(cx, |windows, _| windows.workspace().clone());
    (project, workspace, cx)
}

#[gpui::test]
async fn findings_reach_the_panel_without_a_language_server(cx: &mut TestAppContext) {
    let (project, _, cx) =
        open_folder(serde_json::json!({"a.tex": "one\ntwo\\ref{x}\n"}), cx).await;
    let count = |cx: &mut VisualTestContext| {
        project.read_with(cx, |project, cx| {
            let summary = project.diagnostic_summary(false, cx);
            (summary.error_count, summary.warning_count)
        })
    };
    let finding = |kind| Finding {
        file: PathBuf::from("/dir/a.tex"),
        line: 2,
        start: 3,
        end: 10,
        kind,
        message: "message".into(),
    };
    let mut panel = cx.update(|_, cx| Panel::new(&project, cx));
    let findings = [finding(Kind::Error), finding(Kind::Reference)];
    cx.update(|_, cx| panel.publish(&project, &findings, cx));
    assert_eq!(count(cx), (1, 1));
    cx.update(|_, cx| panel.publish(&project, &[], cx));
    assert_eq!(count(cx), (0, 0));
}

#[gpui::test]
async fn only_a_visible_folder_opens_the_pane(cx: &mut TestAppContext) {
    let (project, _, cx) = open_folder(serde_json::json!({"a.tex": "", "b.tex": ""}), cx).await;
    let seen = Rc::new(RefCell::new(Vec::new()));
    let _events = cx.update(|_, cx| {
        let seen = seen.clone();
        cx.subscribe(&project, move |project, event, cx| {
            if let project::Event::WorktreeAdded(_) = event {
                let opens = crate::added_folder(project.read(cx), event, cx).is_some();
                seen.borrow_mut().push(opens);
            }
        })
    });
    for visible in [false, true] {
        project
            .update(cx, |project, cx| {
                let path = if visible { "/dir/b.tex" } else { "/dir/a.tex" };
                project.create_worktree(path, visible, cx)
            })
            .await
            .unwrap();
    }
    cx.run_until_parked();
    assert_eq!(*seen.borrow(), [false, true]);
}

#[gpui::test]
fn the_spell_check_is_a_server_of_latex_beside_the_editor(cx: &mut TestAppContext) {
    let languages = cx.update(|cx| {
        let state = AppState::test(cx);
        AppState::set_global(state.clone(), cx);
        spelling::init(cx);
        state.languages.clone()
    });
    let servers = languages.lsp_adapters(&"LaTeX".into());
    let names: Vec<_> = servers.iter().map(|server| server.name()).collect();
    assert_eq!(names, [lsp::LanguageServerName(spelling::NAME.into())]);
    let folder = tempfile::tempdir().unwrap();
    let editor = folder.path().join("zed");
    assert!(spelling::server_beside(&editor).is_none());
    std::fs::write(folder.path().join("underleaf"), "").unwrap();
    let server = spelling::server_beside(&editor).unwrap();
    assert_eq!(server.path, folder.path().join("underleaf"));
    assert_eq!(server.arguments, ["spell"]);
}

#[test]
fn a_file_made_by_a_build_is_not_a_source() {
    for name in ["main.tex", "refs.bib", "a.sty", "a.cls", "a.bst"] {
        assert!(is_source(Path::new(name)), "{name}");
    }
    for name in [
        "main-blx.bib",
        "mainNotes.bib",
        "main.aux",
        "main.pdf",
        "tex",
    ] {
        assert!(!is_source(Path::new(name)), "{name}");
    }
}

#[test]
fn the_caret_stays_on_its_word_after_a_rebuild() {
    let page = |text: &str| PageText {
        glyphs: text
            .chars()
            .map(|letter| Glyph {
                text: letter.to_string(),
                ..Glyph::default()
            })
            .collect(),
        ..PageText::default()
    };
    let old = "the tide of the sea and the tide of the lake";
    let at = old.rfind("tide").unwrap();
    for new in [
        "now the tide of the sea and the tide of the lake",
        "the sea and the tide of the lake",
        "the tide of the sea and the tide in a lake",
    ] {
        let found = follow(&page(old), &page(new), at);
        assert_eq!(found, new.rfind("tide").unwrap(), "{new}");
    }
    assert_eq!(follow(&page(old), &page("moon"), at), at);
    assert_eq!(follow(&page(""), &page(old), 0), 0);
}

struct Picture(Arc<RenderImage>);

impl Render for Picture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let image = self.0.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                window
                    .paint_image(bounds, bounds, Default::default(), image, 0, false)
                    .unwrap()
            },
        )
        .size_full()
    }
}

#[test]
fn a_window_is_captured_without_a_screen() {
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(NoopTextSystem::new()),
        Arc::new(assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    let blue = RgbaImage::from_pixel(8, 8, Rgba([255, 0, 0, 255]));
    let image = Arc::new(RenderImage::new(vec![Frame::new(blue)]));
    let window = cx
        .open_window(size(px(40.0), px(30.0)), |_, cx| cx.new(|_| Picture(image)))
        .unwrap();
    cx.run_until_parked();
    let shot = cx.capture_screenshot(window.into()).unwrap();
    assert_eq!(
        shot.get_pixel(shot.width() / 2, shot.height() / 2).0,
        [0, 0, 255, 255]
    );
}

static BUILDS: Mutex<()> = Mutex::new(());

struct Folder {
    cache: tempfile::TempDir,
    paper: tempfile::TempDir,
    _alone: MutexGuard<'static, ()>,
}

impl Folder {
    fn new() -> Self {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdocs/paper");
        let folder = Self {
            cache: tempfile::tempdir().unwrap(),
            paper: tempfile::tempdir().unwrap(),
            _alone: BUILDS.lock().unwrap_or_else(PoisonError::into_inner),
        };
        copy(&source, folder.paper.path());
        unsafe { std::env::set_var("UNDERLEAF_CACHE", folder.cache.path()) };
        folder
    }

    fn root(&self) -> PathBuf {
        self.paper.path().canonicalize().unwrap().join("main.tex")
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

const PATIENCE: Duration = Duration::from_secs(120);
const STOP_AT_QUIT: Duration = Duration::from_millis(500);

#[test]
fn a_page_is_drawn_in_the_pane() {
    let folder = Folder::new();
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(NoopTextSystem::new()),
        Arc::new(assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    cx.allow_parking();
    cx.update(|cx| {
        settings::init(cx);
        theme_settings::init(theme::LoadThemes::JustBase, cx);
    });
    let paper = cx.update(|cx| Paper::open(build::paper(&folder.root()), cx));
    let window = cx
        .open_window(size(px(700.0), px(900.0)), |window, cx| {
            cx.new(|cx| {
                PdfView::new(
                    paper.clone(),
                    None,
                    gpui::WeakEntity::new_invalid(),
                    gpui::WeakEntity::new_invalid(),
                    window,
                    cx,
                )
            })
        })
        .unwrap();
    let settle = |cx: &mut HeadlessAppContext| {
        let start = Instant::now();
        loop {
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, _| window.refresh())
                .unwrap();
            cx.run_until_parked();
            let state = cx.update(|cx| paper.read(cx).state());
            let drawn = cx
                .update(|cx| window.read_with(cx, |view, _| view.is_sharp()))
                .unwrap();
            if state == BuildState::Ready && drawn {
                break;
            }
            assert!(start.elapsed() < PATIENCE, "{state:?} {drawn}");
            std::thread::sleep(Duration::from_millis(20));
        }
        cx.capture_screenshot(window.into()).unwrap()
    };
    let share = |shot: &RgbaImage, test: fn(u8) -> bool| {
        let found = shot
            .pixels()
            .filter(|pixel| pixel.0[..3].iter().all(|channel| test(*channel)));
        found.count() as f32 / shot.pixels().len() as f32
    };
    let save = |shot: &RgbaImage, name: &str| {
        if let Some(folder) = std::env::var_os("UNDERLEAF_SHOTS") {
            shot.save(Path::new(&folder).join(name)).unwrap();
        }
    };
    let shot = settle(&mut cx);
    save(&shot, "dark.png");
    assert!(share(&shot, |channel| channel < 90) > 0.5);
    assert!(share(&shot, |channel| channel > 250) < 0.05);
    cx.update(|cx| {
        window.update(cx, |view, window, cx| {
            view.toggle_dark(&ToggleDarkMode, window, cx)
        })
    })
    .unwrap();
    let shot = settle(&mut cx);
    save(&shot, "light.png");
    assert!(share(&shot, |channel| channel > 250) > 0.5);
    assert!(share(&shot, |channel| channel < 90) > 0.005);
    cx.update(|cx| {
        window.update(cx, |view, window, cx| {
            view.fit_page(&FitPage, window, cx)
        })
    })
    .unwrap();
    let shot = settle(&mut cx);
    save(&shot, "fit-page-light.png");
    let page_rect = cx
        .update(|cx| window.read_with(cx, |view, _| view.viewport().page_rect(0).unwrap()))
        .unwrap();
    assert!((page_rect.x0 - 12.0).abs() < 1.0 && (page_rect.x1 - (700.0 - 12.0)).abs() < 1.0, "{page_rect:?}");
    cx.update(|cx| {
        window.update(cx, |view, window, cx| {
            view.toggle_dark(&ToggleDarkMode, window, cx)
        })
    })
    .unwrap();
    let shot = settle(&mut cx);
    save(&shot, "fit-page-dark.png");
    cx.update(|cx| {
        window.update(cx, |view, window, cx| {
            view.toggle_dark(&ToggleDarkMode, window, cx);
            view.fit_text(&FitText, window, cx);
        })
    })
    .unwrap();
    let _ = settle(&mut cx);
    let drawn = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| window.read_with(cx, |view, _| view.drawn_pages()))
            .unwrap()
    };
    let before = drawn(&mut cx);
    cx.update(|cx| {
        window.update(cx, |view, window, cx| {
            view.toggle_dark(&ToggleDarkMode, window, cx);
            view.toggle_dark(&ToggleDarkMode, window, cx);
        })
    })
    .unwrap();
    assert_eq!(drawn(&mut cx), before);
    let shot = settle(&mut cx);
    assert!(share(&shot, |channel| channel > 250) > 0.5);

    let pages = cx.update(|cx| paper.read(cx).pdf().unwrap().document.page_count());
    let mut names = Vec::new();
    for page in 0..pages {
        let figures = cx.update(|cx| paper.read(cx).figures(page, cx));
        let start = Instant::now();
        while !figures.is_ready() {
            cx.run_until_parked();
            assert!(start.elapsed() < PATIENCE);
            std::thread::sleep(Duration::from_millis(20));
        }
        let figures = figures.now_or_never().flatten().unwrap();
        names.extend(figures.into_iter().filter_map(|figure| figure.name));
    }
    assert!(names.contains(&"figures/photo".to_string()), "{names:?}");
    assert!(names.contains(&"fig:diagram".to_string()), "{names:?}");
}

fn figure(name: Option<&str>, part: usize, page: usize, rect: [f32; 4]) -> Switch {
    Switch {
        name: name.map(str::to_string),
        part,
        page,
        rect,
    }
}

#[test]
fn a_switched_figure_is_found_after_one_is_added_above() {
    let photo = figure(Some("photo"), 0, 2, [10.0, 10.0, 50.0, 50.0]);
    let mut switches = Vec::new();
    switches::toggle(&mut switches, photo);
    let after = [
        figure(Some("new"), 0, 3, [10.0, 10.0, 50.0, 50.0]),
        figure(Some("photo"), 0, 3, [10.0, 80.0, 50.0, 120.0]),
        figure(Some("photo"), 1, 3, [60.0, 80.0, 90.0, 120.0]),
    ];
    assert_eq!(switches::indices(&after, &switches), [1]);
    switches::toggle(&mut switches, after[1].clone());
    assert!(switches.is_empty());
}

#[test]
fn a_figure_without_a_name_is_found_by_its_place() {
    let switches = [figure(None, 0, 1, [10.0, 10.0, 50.0, 50.0])];
    let after = [
        figure(None, 0, 1, [0.0, 0.0, 15.0, 15.0]),
        figure(None, 1, 1, [12.0, 12.0, 52.0, 52.0]),
    ];
    assert_eq!(switches::indices(&after, &switches), [1]);
    let other = [figure(None, 0, 2, [10.0, 10.0, 50.0, 50.0])];
    assert!(switches::indices(&other, &switches).is_empty());
}

#[test]
fn a_change_bar_stays_in_the_margin_of_the_fit() {
    let line = Rect {
        x0: 72.0,
        y0: 100.0,
        x1: 540.0,
        y1: 110.0,
    };
    for scale in [0.5, 1.0, 1.66, 4.0] {
        let bar = beside(line, scale);
        assert!((line.x0 - bar.x0) * scale <= 8.0, "{scale}");
        assert!(bar.x1 < line.x0, "{scale}");
    }
}

#[test]
fn a_figure_is_named_by_its_file_or_its_label() {
    let source = "\\begin{figure}[t]\n\\includegraphics[width=1cm]{plots/wind.pdf}\n\
        \\caption{Wind.}\n\\end{figure}\ntext\n\\begin{figure}\n\\includegraphics{a}\n\
        \\includegraphics{b}\n\\caption{Two.}\n\\label{fig:two}\n\\end{figure}\n\
        \\includegraphics*{c.png}\n";
    let name = |line| switches::name(source, line);
    assert_eq!(name(2).as_deref(), Some("plots/wind"));
    assert_eq!(name(4), None);
    assert_eq!(name(8).as_deref(), Some("fig:two"));
    assert_eq!(name(11).as_deref(), Some("c"));
    assert_eq!(name(40), None);
    let two = "\\includegraphics{results/loss.pdf}\n\\includegraphics{./ablation/loss.pdf}\n";
    assert_eq!(switches::name(two, 0).as_deref(), Some("results/loss"));
    assert_eq!(switches::name(two, 1).as_deref(), Some("ablation/loss"));
    let half = "\\begin{figure}\n\\setlength{\\labelsep}{1em}\n\\includegraphics{a}\n\
        \\includegraphics{b}\n\\caption{Half, 50\\% of it.}\\label{fig:half}\n\\end{figure}\n";
    assert_eq!(switches::name(half, 4).as_deref(), Some("fig:half"));
}

async fn wait(cx: &mut VisualTestContext, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
    let start = Instant::now();
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(start.elapsed() < PATIENCE);
        std::thread::sleep(Duration::from_millis(20));
    }
}

async fn open_source<'a>(
    project: Entity<Project>,
    path: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, Entity<Editor>, &'a mut VisualTestContext) {
    let (windows, cx) =
        cx.add_window_view(|window, cx| MultiWorkspace::test_new(project, window, cx));
    let workspace = windows.read_with(cx, |windows, _| windows.workspace().clone());
    let editor = open(&workspace, path, cx).await;
    (workspace, editor, cx)
}

async fn open(
    workspace: &Entity<Workspace>,
    path: &Path,
    cx: &mut VisualTestContext,
) -> Entity<Editor> {
    workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.open_abs_path(path.to_path_buf(), Default::default(), window, cx)
        })
        .await
        .unwrap()
        .downcast::<Editor>()
        .unwrap()
}

fn go_to(editor: &Entity<Editor>, row: u32, cx: &mut VisualTestContext) {
    editor.update_in(cx, |editor, window, cx| {
        editor.go_to_singleton_buffer_point(Point::new(row, 0), window, cx)
    });
}

fn jump_in_the_first_build(
    workspace: &Entity<Workspace>,
    editor: &Entity<Editor>,
    cx: &mut VisualTestContext,
) -> (Entity<PdfView>, Entity<Paper>) {
    go_to(editor, 22, cx);
    cx.run_until_parked();
    cx.update(|window, cx| window.dispatch_action(Box::new(Jump), cx));
    let view = loop {
        let view = workspace.read_with(cx, |workspace, cx| workspace.item_of_type::<PdfView>(cx));
        if let Some(view) = view {
            break view;
        }
        assert!(cx.executor().tick());
    };
    let paper = view.read_with(cx, |view, _| view.paper().clone());
    assert!(paper.read_with(cx, |paper, _| paper.pdf().is_none()));
    (view, paper)
}

async fn end_of_build(paper: &Entity<Paper>, cx: &mut VisualTestContext) {
    wait(cx, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready)
    })
    .await;
    let mut rounds = 0;
    wait(cx, |_| {
        rounds += 1;
        rounds > 50
    })
    .await;
}

async fn late_jump(
    cx: &mut TestAppContext,
    act: impl FnOnce(&Entity<Editor>, &Entity<PdfView>, &mut VisualTestContext),
) -> (bool, bool) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    act(&editor, &view, cx);
    end_of_build(&paper, cx).await;
    let focused = cx.update(|window, cx| editor.focus_handle(cx).is_focused(window));
    let moved = view.read_with(cx, |view, _| {
        view.caret_text().is_some_and(|(_, glyph)| glyph > 0)
    });
    (focused, moved)
}

#[gpui::test]
async fn a_late_jump_does_not_interrupt_a_move(cx: &mut TestAppContext) {
    let (focused, _) = late_jump(cx, |editor, _, cx| go_to(editor, 5, cx)).await;
    assert!(focused);
}

#[gpui::test]
async fn a_late_jump_does_not_interrupt_an_edit(cx: &mut TestAppContext) {
    let (focused, _) = late_jump(cx, |editor, _, cx| {
        editor.update_in(cx, |editor, window, cx| {
            editor.insert("x", window, cx);
            editor.backspace(&Default::default(), window, cx);
        });
    })
    .await;
    assert!(focused);
}

#[gpui::test]
async fn a_late_jump_does_not_interrupt_reading(cx: &mut TestAppContext) {
    let (_, moved) = late_jump(cx, |_, view, cx| {
        view.update_in(cx, |view, window, cx| {
            view.focus_handle(cx).focus(window, cx)
        });
    })
    .await;
    assert!(!moved);
}

#[gpui::test]
async fn a_double_click_in_the_source_jumps_at_its_end(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (_, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    let at = Point::new(22, 5);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.activate_item(&editor, true, true, window, cx);
    });
    editor.update_in(cx, |editor, window, cx| {
        editor.go_to_singleton_buffer_point(at, window, cx)
    });
    rest(cx);
    let from = editor.read_with(cx, |editor, cx| editor.pixel_position_of_cursor(cx));
    let from = from.unwrap() + point(px(1.0), px(1.0));
    let press = |click_count: usize, to: gpui::Point<Pixels>, cx: &mut VisualTestContext| {
        cx.simulate_event(MouseDownEvent {
            position: from,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        if to != from {
            cx.simulate_mouse_move(to, MouseButton::Left, Default::default());
        }
        rest(cx);
        assert!(cx.update(|window, cx| editor.focus_handle(cx).is_focused(window)));
        cx.simulate_event(MouseUpEvent {
            position: to,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        rest(cx);
    };
    let selected = |cx: &mut VisualTestContext| {
        editor.update(cx, |editor, cx| {
            let snapshot = editor.display_snapshot(cx);
            editor.selections.newest::<Point>(&snapshot).range()
        })
    };
    let reads = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            workspace.active_item_as::<PdfView>(cx).is_some()
        })
    };
    press(1, from, cx);
    press(2, from + point(px(150.0), px(0.0)), cx);
    let words = selected(cx);
    assert!(words.end.column - words.start.column > 8, "{words:?}");
    assert!(!reads(cx));
    press(1, from, cx);
    press(2, from, cx);
    wait(cx, reads).await;
    assert_eq!(selected(cx), at..at);
}

#[gpui::test]
async fn the_log_is_opened_beside_the_pdf(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx)
    });
    cx.simulate_keystrokes("g l");
    wait(cx, |cx| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .active_item_as::<Editor>(cx)
                .is_some_and(|editor| editor.read(cx).text(cx).contains("This is pdfTeX"))
        })
    })
    .await;
}

#[gpui::test]
async fn the_log_opens_at_the_first_error(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    editor.update_in(cx, |editor, window, cx| {
        editor.insert("\\nosuchtide ", window, cx)
    });
    cx.dispatch_action(Recompile);
    wait(cx, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Failed)
    })
    .await;
    let log = paper.read_with(cx, |paper, _| paper.outcome().unwrap().log.clone());
    let row = std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .position(|line| line.contains("Undefined control sequence"))
        .unwrap() as u32;
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx)
    });
    cx.simulate_keystrokes("g l");
    wait(cx, |cx| {
        let log = workspace.read_with(cx, |workspace, cx| workspace.active_item_as::<Editor>(cx));
        log.is_some_and(|log| {
            log.update(cx, |log, cx| {
                let snapshot = log.display_snapshot(cx);
                log.selections.newest::<Point>(&snapshot).head().row == row
            })
        })
    })
    .await;
}

#[gpui::test]
async fn cmd_s_in_the_pdf_builds_the_paper(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    let builds = count_builds(&paper, cx);
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx)
    });
    cx.simulate_keystrokes("cmd-s");
    end_of_build(&paper, cx).await;
    assert_eq!(*builds.borrow(), 1);
}

#[gpui::test]
async fn unsaved_changes_are_built_once(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (_, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    let builds = count_builds(&paper, cx);
    editor.update_in(cx, |editor, window, cx| {
        editor.insert("Tides ", window, cx)
    });
    cx.dispatch_action(Recompile);
    end_of_build(&paper, cx).await;
    assert!(std::fs::read_to_string(folder.root()).unwrap().contains("Tides We present"));
    assert!(paper.read_with(cx, |paper, _| paper.revision()) >= Some(2));
    assert_eq!(*builds.borrow(), 1);
}

async fn rebuilt(paper: &Entity<Paper>, cx: &mut VisualTestContext) {
    wait(cx, |cx| {
        paper.read_with(cx, |paper, _| {
            paper.state() == BuildState::Ready && !paper.shows_glimpse() && paper.revision() > Some(1)
        })
    })
    .await;
}

fn count_builds(paper: &Entity<Paper>, cx: &mut VisualTestContext) -> Rc<RefCell<usize>> {
    let builds = Rc::new(RefCell::new(0));
    cx.update(|_, cx| {
        let builds = builds.clone();
        cx.subscribe(paper, move |paper, event, cx| {
            if let PaperEvent::StateChanged = event
                && paper.read(cx).state() == BuildState::Building
            {
                *builds.borrow_mut() += 1;
            }
        })
        .detach();
    });
    builds
}

fn rest(cx: &mut VisualTestContext) {
    for _ in 0..20 {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_paper_is_found_in_its_own_folder() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let text = "\\documentclass{article}\n\\begin{document}\nTides.\n\\end{document}\n";
    for name in ["moon", "sun"] {
        std::fs::create_dir(home.join(name)).unwrap();
        std::fs::write(home.join(name).join("main.tex"), text).unwrap();
    }
    let (moon, sun) = (home.join("moon"), home.join("sun"));
    let find = |folder: &Path, source: Option<PathBuf>| {
        crate::find_paper(vec![folder.to_path_buf()], source.as_deref(), &home)
    };
    let main = moon.join("main.tex");
    assert_eq!(find(&moon, None), Some((main.clone(), false)));
    assert_eq!(find(&moon, Some(main.clone())), Some((main.clone(), true)));
    assert_eq!(find(&moon, Some(sun.join("main.tex"))), Some((main, false)));
    assert_eq!(find(&home, None), None);
}

#[gpui::test]
async fn a_late_jump_does_not_reach_another_paper(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let other = folder.root().with_file_name("other.tex");
    let text = "\\documentclass{article}\n\\begin{document}\nTides.\n\\end{document}\n";
    std::fs::write(&other, text).unwrap();
    let project = real_project(&folder, cx).await;
    let (workspace, other, cx) = open_source(project, &other, cx).await;
    let editor = open(&workspace, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.activate_item(&other, true, true, window, cx)
    });
    wait(cx, |cx| {
        view.read_with(cx, |view, _| *view.paper() != paper)
    })
    .await;
    end_of_build(&paper, cx).await;
    let shown = view.read_with(cx, |view, _| view.paper().clone());
    end_of_build(&shown, cx).await;
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(workspace.active_item_as::<Editor>(cx), Some(other));
    });
    view.read_with(cx, |view, _| assert!(view.caret_text().is_none()));
}

#[gpui::test]
async fn a_jump_and_its_way_back_end_on_the_same_character(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let folder = Folder::new();
    let section = folder.root().with_file_name("sections/observations.tex");
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &section, cx).await;
    let text = std::fs::read_to_string(&section).unwrap();
    let (row, column) = text
        .lines()
        .enumerate()
        .find_map(|(row, line)| Some((row, line.find("Technicians")? + 3)))
        .unwrap();
    let from = Point::new(row as u32, column as u32);
    editor.update_in(cx, |editor, window, cx| {
        editor.go_to_singleton_buffer_point(from, window, cx)
    });

    cx.dispatch_action(Jump);
    let view = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| workspace.active_item_as::<PdfView>(cx))
    };
    wait(cx, |cx| view(cx).is_some()).await;
    let view = view(cx).unwrap();
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.panes().len(), 2);
        assert_ne!(workspace.pane_for(&view), workspace.pane_for(&editor));
    });
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));
    wait(cx, |cx| {
        view.read_with(cx, |view, _| view.viewport().scroll().1 > 0.0)
    })
    .await;
    view.read_with(cx, |view, _| {
        let (text, glyph) = view.caret_text().unwrap();
        let word: String = text.glyphs[glyph - 3..glyph + 3]
            .iter()
            .map(|glyph| glyph.text.as_str())
            .collect();
        assert_eq!(word, "Techni");
        let page = view.current_page().unwrap();
        let viewport = view.viewport();
        let rect = viewport
            .rect_to_window(page, text.glyphs[glyph].rect)
            .unwrap();
        assert!(page > 0 && rect.y0 >= 0.0 && rect.y1 <= viewport.window_size().height);
    });

    editor.update_in(cx, |editor, window, cx| {
        editor.go_to_singleton_buffer_point(Point::new(0, 0), window, cx)
    });
    cx.dispatch_action(Jump);
    wait(cx, |cx| {
        workspace.read_with(cx, |workspace, cx| {
            workspace.active_item_as::<Editor>(cx).is_some()
        })
    })
    .await;
    let mut cursor = Point::default();
    wait(cx, |cx| {
        cursor = editor.update(cx, |editor, cx| {
            let snapshot = editor.display_snapshot(cx);
            editor.selections.newest::<Point>(&snapshot).head()
        });
        cursor != Point::default()
    })
    .await;
    assert_eq!(cursor, from);
}

#[gpui::test]
async fn the_pdf_follows_the_cursor_until_it_is_switched_off(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    let letter = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            let (text, glyph) = view.caret_text()?;
            Some(text.glyphs[glyph].text.clone())
        })
    };
    let move_to = |column: u32, cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.activate_item(&editor, true, true, window, cx);
        });
        editor.update_in(cx, |editor, window, cx| {
            editor.go_to_singleton_buffer_point(Point::new(22, column), window, cx)
        });
    };
    move_to(0, cx);
    wait(cx, |cx| letter(cx).as_deref() == Some("W")).await;
    move_to(3, cx);
    wait(cx, |cx| letter(cx).as_deref() == Some("p")).await;
    cx.update(|window, cx| assert!(editor.focus_handle(cx).is_focused(window)));
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx);
    });
    cx.dispatch_action(ToggleFollow);
    move_to(0, cx);
    rest(cx);
    assert_eq!(letter(cx).as_deref(), Some("p"));
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx);
    });
    cx.dispatch_action(ToggleFollow);
    rest(cx);
}

#[gpui::test]
async fn an_edited_figure_is_shown_alone(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, source, cx) = open_source(project, &folder.root(), cx).await;
    let (view, _) = jump_in_the_first_build(&workspace, &source, cx);
    let figure = folder.root().with_file_name("figures/diagram.tex");
    let shown = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, cx| {
            let paper = view.paper().read(cx);
            let ready = paper.state() == BuildState::Ready;
            (paper.target().figure.is_some(), ready)
        })
    };
    let editor = open(&workspace, &figure, cx).await;
    rest(cx);
    assert!(!shown(cx).0);
    let edit = |cx: &mut VisualTestContext| {
        editor.update_in(cx, |editor, window, cx| editor.insert(" ", window, cx));
    };
    edit(cx);
    wait(cx, |cx| shown(cx) == (true, true)).await;
    view.read_with(cx, |view, _| {
        assert_eq!(view.viewport().page_count(), 1);
        assert!(view.viewport().text_box().is_none());
    });
    cx.dispatch_action(ShowPaper);
    rest(cx);
    assert!(!shown(cx).0);
    edit(cx);
    rest(cx);
    assert!(!shown(cx).0);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.activate_item(&source, true, true, window, cx)
    });
    rest(cx);
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.activate_item(&editor, true, true, window, cx)
        });
        editor.update(cx, |editor, cx| editor.insert(" ", window, cx));
    });
    wait(cx, |cx| shown(cx) == (true, true)).await;
    rest(cx);
    assert_eq!(shown(cx), (true, true));

    let new = figure.with_file_name("new.tex");
    std::fs::write(&new, "").unwrap();
    let editor = open(&workspace, &new, cx).await;
    rest(cx);
    editor.update_in(cx, |editor, window, cx| {
        let text = "\\begin{tikzpicture}\\draw (0,0) -- (1,1);\\end{tikzpicture}\n";
        editor.insert(text, window, cx)
    });
    rest(cx);
    assert!(!shown(cx).0);
    editor
        .update_in(cx, |editor, window, cx| {
            let project = workspace.read(cx).project().clone();
            editor.save(SaveOptions::default(), project, window, cx)
        })
        .await
        .unwrap();
    wait(cx, |cx| shown(cx) == (true, true)).await;
}

#[gpui::test]
async fn an_opened_pane_leaves_the_focus_in_the_source(cx: &mut TestAppContext) {
    let (_, workspace, cx) = open_folder(serde_json::json!({"a.tex": ""}), cx).await;
    let editor = workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.open_abs_path("/dir/a.tex".into(), Default::default(), window, cx)
        })
        .await
        .unwrap();
    let _folder = Folder::new();
    cx.executor().allow_parking();
    let view = workspace.update_in(cx, |workspace, window, cx| {
        crate::show_paper(workspace, build::paper(Path::new("/dir/a.tex")), window, cx)
    });
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        assert_ne!(
            workspace.pane_for(&view).as_ref(),
            Some(workspace.active_pane())
        );
    });
    cx.update(|window, cx| assert!(editor.item_focus_handle(cx).contains_focused(window, cx)));
}

async fn real_project(folder: &Folder, cx: &mut TestAppContext) -> Entity<Project> {
    cx.executor().allow_parking();
    init(cx);
    let fs = RealFs::new(None, cx.executor());
    Project::test(fs, [folder.root().parent().unwrap()], cx).await
}

fn show(
    folder: &Folder,
    project: &Entity<Project>,
    cx: &mut TestAppContext,
) -> (Entity<Paper>, Entity<PdfView>, VisualTestContext) {
    let paper = cx.update(|cx| Paper::open(build::paper(&folder.root()), cx));
    let window = cx.add_window(|window, cx| {
        PdfView::new(
            paper.clone(),
            None,
            project.downgrade(),
            gpui::WeakEntity::new_invalid(),
            window,
            cx,
        )
    });
    let view = window.root(cx).unwrap();
    (
        paper,
        view,
        VisualTestContext::from_window(window.into(), cx),
    )
}

#[gpui::test]
async fn the_pdf_gets_a_caret_with_the_focus(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (paper, view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    wait(cx, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready)
    })
    .await;
    cx.update(|window, _| window.refresh());
    rest(cx);
    assert!(view.read_with(cx, |view, _| view.caret_text().is_none()));
    view.update_in(cx, |view, window, cx| {
        window.activate_window();
        view.focus_handle(cx).focus(window, cx)
    });
    wait(cx, |cx| {
        view.read_with(cx, |view, _| view.caret_text().is_some())
    })
    .await;
}

#[gpui::test]
async fn a_slow_scroll_passes_the_end_of_a_page(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (paper, view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    wait(cx, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready)
    })
    .await;
    let top = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.viewport().scroll().1);
    let end = view.read_with(cx, |view, _| {
        let page = view.viewport().page_rect(0).unwrap();
        page.y1 - page.y0 + 60.0
    });
    let step = |by: f32, cx: &mut VisualTestContext| {
        cx.simulate_event(ScrollEvent {
            position: point(px(200.0), px(200.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-by))),
            ..Default::default()
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    let mut at = top(cx);
    while at < 30.0 {
        step(2.0, cx);
        assert!((top(cx) - at - 2.0).abs() < 0.01, "{at} {}", top(cx));
        at = top(cx);
    }
    step(end - 90.0 - at, cx);
    at = top(cx);
    while at < end {
        step(2.0, cx);
        assert!((top(cx) - at - 2.0).abs() < 0.01, "{at} {}", top(cx));
        at = top(cx);
    }
}

#[gpui::test]
async fn a_scroll_by_hand_is_not_undone_by_the_cursor(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (_paper, view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    wait(cx, |cx| view.read_with(cx, |view, _| view.is_sharp())).await;
    let root = folder.root();
    let text = std::fs::read_to_string(&root).unwrap();
    let find = |line: u32, cx: &mut VisualTestContext| {
        view.update(cx, |view, cx| {
            let position = Position { line, column: 0 };
            view.find(root.clone(), position, || text.clone(), cx)
                .is_some()
        })
    };
    assert!(find(22, cx));
    cx.simulate_event(ScrollEvent {
        position: point(px(200.0), px(200.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-600.0))),
        ..Default::default()
    });
    assert!(!find(30, cx));
}

#[gpui::test]
async fn a_drag_selects_and_a_yank_copies(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (_paper, view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    let word = "Harmonic";
    wait(cx, |cx| {
        view.read_with(cx, |view, _| view.find_word(word).is_some())
    })
    .await;
    let (from, to) = view.read_with(cx, |view, _| view.find_word(word).unwrap());
    cx.simulate_mouse_down(from, MouseButton::Left, Default::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Default::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Default::default());
    let copied = |cx: &mut VisualTestContext| {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default()
    };
    cx.simulate_keystrokes("y");
    assert_eq!(copied(cx), word);
    cx.simulate_mouse_down(from, MouseButton::Left, Default::default());
    cx.simulate_mouse_up(from, MouseButton::Left, Default::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Default::default());
    cx.simulate_keystrokes("v l l cmd-c");
    assert_eq!(copied(cx), &word[..3]);
}

#[gpui::test]
async fn a_click_that_shakes_does_not_select(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (_paper, view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    let word = "Ha";
    wait(cx, |cx| {
        view.read_with(cx, |view, _| view.find_word(word).is_some())
    })
    .await;
    let (first, second) = view.read_with(cx, |view, _| view.find_word(word).unwrap());
    let edge = point((first.x + second.x) / 2.0, first.y);
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: edge - point(px(1.5), px(0.0)),
            click_count,
            ..Default::default()
        });
        let after = edge + point(px(1.5), px(0.0));
        cx.simulate_mouse_move(after, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(after, MouseButton::Left, Default::default());
        let selecting = view.read_with(cx, |view, _| view.is_selecting());
        assert!(!selecting, "{click_count}");
    }
}

#[gpui::test]
async fn enter_starts_from_the_caret_in_the_window(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (_paper, view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    wait(cx, |cx| view.read_with(cx, |view, _| view.is_sharp())).await;
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx)
    });
    cx.simulate_keystrokes("g g");
    wait(cx, |cx| {
        view.read_with(cx, |view, _| view.caret_text().is_some())
    })
    .await;
    let height = view.read_with(cx, |view, _| {
        let page = view.viewport().page_rect(0).unwrap();
        page.y1 - page.y0
    });
    cx.simulate_event(ScrollEvent {
        position: point(px(200.0), px(200.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-height - 100.0))),
        ..Default::default()
    });
    let page = view.read_with(cx, |view, _| view.place().page);
    assert!(page > 0);
    wait(cx, |cx| {
        cx.dispatch_action(Jump);
        view.read_with(cx, |view, _| view.current_page()) == Some(page)
    })
    .await;
}

#[gpui::test]
async fn a_zoom_stays_at_the_pointer_and_renders_at_its_end(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (_paper, view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    wait(cx, |cx| view.read_with(cx, |view, _| view.is_sharp())).await;
    let at = point(px(300.0), px(400.0));
    let under = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            let (x, y) = view.local(at);
            let viewport = view.viewport();
            (viewport.hit(x, y).unwrap(), viewport.scale())
        })
    };
    let (before, scale) = under(cx);
    for step in 1..=10 {
        cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.0), px(10.0))),
            modifiers: Modifiers::command(),
            ..Default::default()
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let (now, larger) = under(cx);
        assert!(larger > scale, "{step}");
        assert_eq!(now.page, before.page);
        assert!((now.x - before.x).abs() < 0.1 && (now.y - before.y).abs() < 0.1);
        assert!(view.read_with(cx, |view, _| view.is_sharp()), "{step}");
    }
    let (_, larger) = under(cx);
    let drawn = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.drawn_scale(0));
    let old = drawn(cx).unwrap();
    wait(cx, |cx| drawn(cx).unwrap() != old).await;
    assert!((drawn(cx).unwrap() / old - larger / scale).abs() < 0.01);
}

#[gpui::test]
async fn cmd_and_the_wheel_zoom_the_docked_pdf(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    let state = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            (view.viewport().scale(), view.viewport().mode())
        })
    };
    let at = view.read_with(cx, |view, _| {
        let (x, y) = view.local(point(px(0.0), px(0.0)));
        let window = view.viewport().window_size();
        point(px(window.width * 0.5 - x), px(window.height * 0.5 - y))
    });
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx);
    });
    for (delta, times) in [(14.0, 10), (-14.0, 10), (80.0, 2)] {
        cx.dispatch_action(FitText);
        let (fit, mode) = state(cx);
        assert_eq!(mode, underleaf::view::Mode::FitText);
        let hit = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, _| {
                let (x, y) = view.local(at);
                view.viewport().hit(x, y).unwrap()
            })
        };
        let before = hit(cx);
        for _ in 0..times {
            cx.simulate_mouse_move(at, None, Modifiers::default());
            cx.simulate_event(ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.0), px(delta))),
                modifiers: Modifiers::command(),
                ..Default::default()
            });
        }
        cx.executor().advance_clock(Duration::from_secs(2));
        rest(cx);
        let (zoomed, mode) = state(cx);
        assert_eq!(mode, underleaf::view::Mode::Free);
        let factor = (delta * times as f32 * 0.004_f32).exp();
        let reached = zoomed / fit / factor;
        assert!((reached - 1.0).abs() < 0.001, "{delta} {fit} {zoomed}");
        let after = hit(cx);
        if delta > 0.0 {
            let moved = (after.x - before.x, after.y - before.y);
            assert_eq!(after.page, before.page);
            assert!(moved.0.abs() < 0.1 && moved.1.abs() < 0.1, "{delta} {moved:?}");
        }
    }
}

#[gpui::test]
async fn a_fit_follows_the_window_until_a_zoom(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (paper, view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    wait(cx, |cx| view.read_with(cx, |view, _| view.is_sharp())).await;
    let resize = |width: f32, cx: &mut VisualTestContext| {
        cx.simulate_resize(size(px(width), px(700.0)));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    let ends = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            let viewport = view.viewport();
            let (left, right) = viewport.text_box().unwrap();
            let end = |x: f32| viewport.to_window(0, x, 0.0).unwrap().0;
            (end(left), viewport.window_size().width - end(right))
        })
    };
    let scale = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| view.viewport().scale())
    };
    let mut last = 0.0;
    for width in [500.0, 700.0, 900.0] {
        resize(width, cx);
        let (left, right) = ends(cx);
        assert!((left - right).abs() < 1.0, "{left} {right}");
        assert!(left > 0.0 && left < 0.05 * width, "{left} of {width}");
        assert!(scale(cx) > last);
        last = scale(cx);
    }
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx);
    });
    cx.dispatch_action(FitPage);
    let page = view.read_with(cx, |view, _| view.viewport().page_rect(0).unwrap());
    assert!((page.x0 - 12.0).abs() < 1.0 && (page.x1 - (900.0 - 12.0)).abs() < 1.0, "{page:?}");
    cx.dispatch_action(FitText);
    assert!((scale(cx) - last).abs() < 0.001);
    cx.simulate_event(PinchEvent {
        position: point(px(300.0), px(400.0)),
        delta: 0.0,
        ..Default::default()
    });
    let mode = view.read_with(cx, |view, _| view.viewport().mode());
    assert_eq!(mode, underleaf::view::Mode::FitText);
    cx.simulate_event(PinchEvent {
        position: point(px(300.0), px(400.0)),
        delta: 0.2,
        ..Default::default()
    });
    let zoomed = scale(cx);
    assert!((zoomed / last - 0.2_f32.exp()).abs() < 0.001);
    resize(600.0, cx);
    assert!((scale(cx) - zoomed).abs() < 0.001);
    cx.dispatch_action(FitText);
    cx.simulate_event(ScrollEvent {
        position: point(px(200.0), px(200.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-1300.0))),
        ..Default::default()
    });
    let place = view.read_with(cx, |view, _| view.place());
    assert!(place.page > 0);
    let root = folder.root();
    let text = std::fs::read_to_string(&root).unwrap();
    std::fs::write(&root, text.replace("Ocean Tides", "Ocean Waves")).unwrap();
    rebuilt(&paper, cx).await;
    let now = view.read_with(cx, |view, _| view.place());
    assert_eq!(now.page, place.page);
    assert_eq!(now.mode, place.mode);
    assert!((now.y - place.y).abs() < 0.5, "{} {}", now.y, place.y);

    let key = paper.read_with(cx, |paper, _| paper.key());
    wait(cx, |cx| cx.update(|_, cx| last_place(&key, cx)).is_some()).await;
    let again = cx.update(|window, cx| {
        cx.new(|cx| {
            PdfView::new(
                paper.clone(),
                None,
                gpui::WeakEntity::new_invalid(),
                gpui::WeakEntity::new_invalid(),
                window,
                cx,
            )
        })
    });
    assert_eq!(again.read_with(cx, |view, _| view.place()).page, place.page);
}

#[gpui::test]
async fn a_place_is_kept_when_the_pane_is_closed_at_once(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (paper, view, mut apart) = show(&folder, &project, cx);
    wait(&mut apart, |cx| view.read_with(cx, |view, _| view.is_sharp())).await;
    apart.simulate_event(ScrollEvent {
        position: point(px(200.0), px(200.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-5000.0))),
        ..Default::default()
    });
    let page = view.read_with(&apart, |view, _| view.place().page);
    assert!(page > 0);
    let key = paper.read_with(cx, |paper, _| paper.key());
    drop(view);
    apart.update(|window, _| window.remove_window());
    let start = Instant::now();
    while cx.update(|cx| last_place(&key, cx)).is_none() {
        cx.run_until_parked();
        assert!(start.elapsed() < PATIENCE);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(cx.update(|cx| last_place(&key, cx)).unwrap().page, page);
    let old = Some(underleaf::view::Place::default());
    let window = cx.add_window(|window, cx| {
        PdfView::new(
            paper.clone(),
            old,
            project.downgrade(),
            gpui::WeakEntity::new_invalid(),
            window,
            cx,
        )
    });
    let again = window.root(cx).unwrap();
    assert_eq!(again.read_with(cx, |view, _| view.place().page), page);
}

#[gpui::test]
async fn a_save_builds_and_a_failed_build_keeps_the_last_pdf(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (paper, view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    let state = |cx: &mut VisualTestContext| {
        paper.read_with(cx, |paper, _| {
            (paper.state(), paper.pdf().map_or(0, |pdf| pdf.revision))
        })
    };
    let errors = |project: &Entity<Project>, cx: &mut VisualTestContext| {
        project.read_with(cx, |project, cx| {
            project.diagnostic_summary(false, cx).error_count
        })
    };
    wait(cx, |cx| state(cx) == (BuildState::Ready, 1)).await;
    let root = folder.root();
    let text = std::fs::read_to_string(&root).unwrap();
    std::fs::write(&root, text.replace("Ocean Tides", "Ocean Waves")).unwrap();
    rebuilt(&paper, cx).await;
    let built = state(cx).1;
    assert_eq!(errors(&project, cx), 0);
    let position = Position {
        line: text.lines().position(|line| line == "\\maketitle").unwrap() as u32,
        column: 3,
    };
    let spot = paper.read_with(cx, |paper, cx| {
        paper.forward(root.clone(), position, None, None, cx)
    });
    let (spot, page, revision) = spot.await.unwrap();
    view.update(cx, |view, cx| {
        assert!(!view.show(spot, page.clone(), revision - 1, cx));
        assert!(view.caret_text().is_none());
        assert!(view.show(spot, page, revision, cx));
    });
    std::fs::write(&root, text.replace("\\maketitle", "\\maketitl")).unwrap();
    wait(cx, |cx| state(cx).0 == BuildState::Failed).await;
    assert_eq!(state(cx), (BuildState::Failed, built));
    assert!(errors(&project, cx) > 0);
    let fs = RealFs::new(None, cx.executor());
    let other = Project::test(fs, [root.parent().unwrap()], cx).await;
    let (same, second, mut apart) = show(&folder, &other, cx);
    assert_eq!(same, paper);
    drop(same);
    assert!(errors(&other, cx) > 0);
    drop(second);
    apart.update(|window, _| window.remove_window());
    cx.run_until_parked();
    assert_eq!(errors(&other, cx), 0);
    assert!(errors(&project, cx) > 0);
    view.read_with(cx, |view, _| assert!(view.viewport().page_count() > 1));
    drop(view);
    drop(paper);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
    assert_eq!(errors(&project, cx), 0);
}

#[gpui::test]
async fn a_selection_after_a_rebuild_has_the_new_text(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let root = folder.root();
    let text = std::fs::read_to_string(&root).unwrap();
    let write = |word: &str| {
        let end = format!("\\clearpage {word}\n\\end{{document}}");
        std::fs::write(&root, text.replace("\\end{document}", &end)).unwrap();
    };
    write("Sunrise");
    let project = real_project(&folder, cx).await;
    let (paper, view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    wait(cx, |cx| view.read_with(cx, |view, _| view.is_sharp())).await;
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx)
    });
    let copied = |cx: &mut VisualTestContext| {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default()
    };
    cx.simulate_keystrokes("g g v G y");
    wait(cx, |cx| copied(cx).contains("Sunrise")).await;
    cx.simulate_keystrokes("g g");
    write("Moonrise");
    rebuilt(&paper, cx).await;
    wait(cx, |cx| {
        view.read_with(cx, |view, _| view.caret_text().is_some())
    })
    .await;
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
    cx.simulate_keystrokes("v G y");
    wait(cx, |cx| !copied(cx).is_empty()).await;
    let copied = copied(cx);
    assert!(copied.contains("Moonrise") && !copied.contains("Sunrise"));
}

#[gpui::test]
async fn a_search_and_a_link_are_left_with_ctrl_o(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (paper, view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    wait(cx, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready)
    })
    .await;
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx)
    });
    let at = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            let (text, glyph) = view.caret_text()?;
            let rest = text.glyphs[glyph..].iter().take(12);
            let rest: String = rest.map(|glyph| glyph.text.as_str()).collect();
            Some((view.current_page()?, glyph, rest))
        })
    };
    let title = "Rotating Shallow";
    cx.simulate_keystrokes("/");
    cx.simulate_input(title);
    cx.simulate_keystrokes("enter");
    wait(cx, |cx| at(cx).is_some()).await;
    let entry = at(cx).unwrap();
    assert!(title.replace(' ', "").starts_with(&entry.2.replace(' ', "")));
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));
    cx.simulate_keystrokes("n");
    wait(cx, |cx| at(cx).is_some_and(|at| at != entry)).await;
    let heading = at(cx).unwrap();
    assert!(heading.0 > entry.0);
    assert_eq!(heading.2, entry.2);
    cx.simulate_keystrokes("ctrl-o");
    assert_eq!(at(cx).as_ref(), Some(&entry));
    cx.simulate_keystrokes("g d");
    wait(cx, |cx| at(cx).is_some_and(|at| at != entry)).await;
    assert_eq!(at(cx).unwrap().0, heading.0);
    cx.simulate_keystrokes("ctrl-o");
    assert_eq!(at(cx), Some(entry));
    cx.simulate_keystrokes("/");
    cx.simulate_input("x");
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("y");
    assert_eq!(view.read_with(cx, |view, cx| view.query(cx)), Some("y".into()));
    cx.simulate_keystrokes("escape 2 shift-g");
    wait(cx, |cx| at(cx).is_some_and(|at| at.0 == 1)).await;
}

async fn read(cx: &mut TestAppContext) -> (Folder, Entity<PdfView>, VisualTestContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (paper, view, mut window) = show(&folder, &project, cx);
    wait(&mut window, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready)
            && view.read_with(cx, |view, _| view.is_sharp() && view.find_word("Harmonic").is_some())
    })
    .await;
    view.update_in(&mut window, |view, window, cx| {
        window.activate_window();
        view.focus_handle(cx).focus(window, cx)
    });
    wait(&mut window, |cx| caret(&view, cx).is_some()).await;
    (folder, view, window)
}

fn press_at_once(keys: &'static str, window: &mut Window, cx: &mut gpui::App) {
    for key in keys.split(' ') {
        window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
    }
}

fn caret(view: &Entity<PdfView>, cx: &VisualTestContext) -> Option<(usize, usize)> {
    view.read_with(cx, |view, _| Some((view.caret_page()?, view.caret_text()?.1)))
}

#[gpui::test]
async fn keys_after_enter_wait_for_the_end_of_the_search(cx: &mut TestAppContext) {
    let (_folder, view, mut window) = read(cx).await;
    let cx = &mut window;
    let start = caret(&view, cx);
    cx.simulate_keystrokes("/");
    cx.simulate_input("tidal");
    cx.simulate_keystrokes("enter");
    wait(cx, |cx| caret(&view, cx) != start).await;
    let first = caret(&view, cx);
    cx.simulate_keystrokes("n");
    wait(cx, |cx| caret(&view, cx) != first).await;
    let second = caret(&view, cx);
    cx.simulate_keystrokes("j");
    rest(cx);
    let below = caret(&view, cx);
    assert_ne!(below, second);
    cx.simulate_keystrokes("ctrl-o");
    assert_eq!(caret(&view, cx), first);

    cx.update(|window, cx| press_at_once("cmd-f enter j", window, cx));
    assert!(view.read_with(cx, |view, _| view.has_queued()));
    wait(cx, |cx| view.read_with(cx, |view, _| !view.is_searching())).await;
    rest(cx);
    assert_eq!(caret(&view, cx), below);

    cx.update(|window, cx| press_at_once("cmd-f enter /", window, cx));
    wait(cx, |cx| view.read_with(cx, |view, _| !view.is_searching())).await;
    rest(cx);
    assert_eq!(caret(&view, cx), below);
    assert!(view.read_with(cx, |view, cx| view.query(cx)).is_some());
}

#[gpui::test]
async fn a_click_drops_the_keys_that_wait_for_a_page(cx: &mut TestAppContext) {
    let (_folder, view, mut window) = read(cx).await;
    let cx = &mut window;
    let (position, _) = view.read_with(cx, |view, _| view.find_word("Harmonic").unwrap());
    let clicked = cx.update(|window, cx| {
        press_at_once("shift-g j", window, cx);
        assert!(view.read(cx).has_queued());
        let event = MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(gpui::PlatformInput::MouseDown(event), cx);
        let view = view.read(cx);
        (view.caret_page(), view.caret_text().map(|(_, glyph)| glyph))
    });
    assert_eq!(clicked.0, Some(0));
    for _ in 0..5 {
        rest(cx);
    }
    let caret = caret(&view, cx).unwrap();
    assert_eq!((Some(caret.0), Some(caret.1)), clicked);
}

#[gpui::test]
async fn a_closed_pdf_opens_again_from_the_source(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, source, cx) = open_source(project, &folder.root(), cx).await;
    let (_, paper) = jump_in_the_first_build(&workspace, &source, cx);
    end_of_build(&paper, cx).await;
    let shown = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| shown_view(workspace, cx))
    };
    let close = |cx: &mut VisualTestContext| {
        let view = shown(cx).unwrap();
        workspace.update_in(cx, |workspace, window, cx| {
            let pane = workspace.pane_for(&view).unwrap();
            pane.update(cx, |pane, cx| {
                pane.remove_item(view.entity_id(), false, true, window, cx)
            });
            workspace.activate_item(&source, true, true, window, cx);
        });
        rest(cx);
        assert!(shown(cx).is_none());
    };

    close(cx);
    cx.dispatch_action(ShowPaper);
    wait(cx, |cx| shown(cx).is_some()).await;
    let view = shown(cx).unwrap();
    assert!(view.read_with(cx, |view, cx| view.paper().read(cx).target().figure.is_none()));

    close(cx);
    go_to(&source, 22, cx);
    cx.dispatch_action(Jump);
    wait(cx, |cx| {
        shown(cx).is_some_and(|view| view.read_with(cx, |view, _| view.caret_text().is_some()))
    })
    .await;
}

#[gpui::test]
async fn the_log_opens_beside_the_source(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, source, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &source, cx);
    end_of_build(&paper, cx).await;
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx)
    });
    cx.dispatch_action(crate::OpenLog);
    let log = |workspace: &Workspace, cx: &gpui::App| {
        let editor = workspace.active_item_as::<Editor>(cx)?;
        let path = crate::file_path(editor.read(cx), cx)?;
        (path.extension()? == "log").then_some(editor)
    };
    wait(cx, |cx| {
        workspace.read_with(cx, |workspace, cx| log(workspace, cx).is_some())
    })
    .await;
    workspace.read_with(cx, |workspace, cx| {
        let log = log(workspace, cx).unwrap();
        assert_eq!(workspace.pane_for(&log), workspace.pane_for(&view));
        let beside = workspace.pane_for(&source).unwrap();
        assert_ne!(workspace.pane_for(&log), Some(beside.clone()));
        let front = beside.read(cx).active_item().unwrap();
        assert_eq!(front.item_id(), source.entity_id());
        assert_eq!(workspace.panes().len(), 2);
    });
}

#[gpui::test]
async fn a_figure_is_shown_when_the_focus_is_already_in_the_pdf(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, source, cx) = open_source(project, &folder.root(), cx).await;
    let (view, _) = jump_in_the_first_build(&workspace, &source, cx);
    let figure = folder.root().with_file_name("figures/diagram.tex");
    let editor = open(&workspace, &figure, cx).await;
    rest(cx);
    let is_figure = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, cx| view.paper().read(cx).target().figure.is_some())
    };
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.insert(" ", window, cx));
        workspace.update(cx, |workspace, cx| {
            workspace.activate_item(&view, true, true, window, cx)
        });
    });
    assert!(!is_figure(cx));
    wait(cx, |cx| is_figure(cx)).await;
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));
}

#[gpui::test]
async fn a_build_that_cannot_start_is_tried_once(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let file = folder.cache.path().join("file");
    std::fs::write(&file, "").unwrap();
    unsafe { std::env::set_var("UNDERLEAF_CACHE", file.join("cache")) };
    let project = real_project(&folder, cx).await;
    let (paper, _view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    let builds = count_builds(&paper, cx);
    wait(cx, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Failed)
    })
    .await;
    assert!(paper.read_with(cx, |paper, _| paper.fault().is_some()));
    let before = *builds.borrow();
    for _ in 0..100 {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(*builds.borrow(), before);
}

#[gpui::test]
async fn the_pdf_moves_to_a_window_of_its_own_and_back(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    let main = cx.update(|window, _| window.window_handle());
    let toggle = |cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| {
            crate::toggle_window(workspace, &ToggleWindow, window, cx)
        });
        cx.run_until_parked();
    };
    let state = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(shown_view(workspace, cx).as_ref(), Some(&view));
            (workspace.pane_for(&view).is_some(), cx.windows().len())
        })
    };
    let own = |cx: &mut VisualTestContext| {
        let windows = cx.update(|_, cx| cx.windows());
        let own = windows.into_iter().find(|window| *window != main).unwrap();
        VisualTestContext::from_window(own, cx)
    };
    assert_eq!(state(cx), (true, 1));

    toggle(cx);
    assert_eq!(state(cx), (false, 2));
    let mut apart = own(cx);
    assert!(apart.update(|window, cx| view.focus_handle(cx).is_focused(window)));

    let title = std::fs::read_to_string(folder.root())
        .unwrap()
        .lines()
        .position(|line| line == "\\maketitle")
        .unwrap() as u32;
    go_to(&editor, title, cx);
    cx.dispatch_action(Jump);
    wait(cx, |cx| {
        view.read_with(cx, |view, _| view.caret_text().is_some())
    })
    .await;
    assert_eq!(state(cx), (false, 2));

    go_to(&editor, 0, cx);
    apart.dispatch_action(Jump);
    wait(cx, |cx| {
        editor.update(cx, |editor, cx| {
            let snapshot = editor.display_snapshot(cx);
            editor.selections.newest::<Point>(&snapshot).head() != Point::default()
        })
    })
    .await;

    apart.dispatch_action(ToggleWindow);
    cx.run_until_parked();
    assert_eq!(state(cx), (true, 1));

    toggle(cx);
    let mut apart = own(cx);
    assert!(apart.simulate_close());
    apart.update(|window, _| window.remove_window());
    cx.run_until_parked();
    assert_eq!(state(cx), (true, 1));
}

fn git(folder: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "{args:?}");
}

fn commit(folder: &Path, email: &str) {
    let email = format!("user.email={email}");
    git(folder, &["add", "."]);
    git(
        folder,
        &[
            "-c", "user.name=Test", "-c", &email, "commit", "-q", "-m", "Edit",
        ],
    );
}

#[gpui::test]
async fn the_lines_of_a_coauthor_are_marked_after_a_pull(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let own = folder.root().parent().unwrap().to_path_buf();
    let theirs = tempfile::tempdir().unwrap();
    let theirs = theirs.path();
    copy(&own, theirs);
    git(theirs, &["init", "-q", "-b", "main"]);
    commit(theirs, "coauthor@example.org");
    git(&own, &["init", "-q", "-b", "start"]);
    git(&own, &["config", "user.email", "Own@Example.org"]);
    git(&own, &["remote", "add", "origin", theirs.to_str().unwrap()]);
    git(&own, &["fetch", "-q"]);
    git(&own, &["checkout", "-q", "-f", "-b", "main", "origin/main"]);
    let edit = |folder: &Path, from: &str, to: &str| {
        let path = folder.join("sections/observations.tex");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from));
        std::fs::write(path, text.replace(from, to)).unwrap();
    };
    edit(theirs, "Verify station timestamps", "Compare station timestamps");
    let end = "gauges.\\label{item:stations} % Study";
    edit(theirs, "neighboring gauges.", &format!("neighboring {end}"));
    std::fs::write(theirs.join("sections/extra.tex"), "Extra\n").unwrap();
    commit(theirs, "coauthor@example.org");
    edit(theirs, "Inspect the residual", "Study the residual");
    commit(theirs, "own@example.org");
    git(&own, &["pull", "-q", "--ff-only"]);
    std::fs::remove_file(own.join("sections/extra.tex")).unwrap();
    edit(&own, "Long-term", "% Note\n\nLong-term");
    edit(&own, "Solve the least-squares", "Treat the least-squares");

    let project = real_project(&folder, cx).await;
    let (paper, _view, mut cx) = show(&folder, &project, cx);
    let cx = &mut cx;
    let pages = |cx: &mut VisualTestContext| {
        paper.read_with(cx, |paper, _| {
            let count = paper.pdf().map_or(0, |pdf| pdf.document.page_count());
            (0..count)
                .filter(|page| !paper.bars(*page).is_empty())
                .collect::<Vec<_>>()
        })
    };
    wait(cx, |cx| !pages(cx).is_empty()).await;
    let marked: String = paper.read_with(cx, |paper, _| {
        let document = &paper.pdf().unwrap().document;
        let mut marked = String::new();
        for page in 0..document.page_count() {
            let text = document.text(page).wait().unwrap();
            for glyph in &text.glyphs {
                let middle = (glyph.rect.y0 + glyph.rect.y1) / 2.0;
                if paper
                    .bars(page)
                    .iter()
                    .any(|bar| (bar.y0..bar.y1).contains(&middle))
                {
                    marked.push_str(&glyph.text);
                }
            }
        }
        marked.retain(|character| !character.is_whitespace());
        marked
    });
    assert!(marked.contains("Comparestationtimestamps"), "{marked}");
    for other in ["Treat", "Study", "Select"] {
        assert!(!marked.contains(other), "{marked}");
    }
}

#[gpui::test]
async fn an_action_without_a_paper_tells_why(cx: &mut TestAppContext) {
    let (_, workspace, cx) = open_folder(serde_json::json!({"a.txt": "one"}), cx).await;
    let actions: [Box<dyn gpui::Action>; 2] = [
        Box::new(crate::OpenPdf),
        Box::new(crate::OpenLog),
    ];
    workspace.update_in(cx, |workspace, window, cx| {
        window.focus(&workspace.active_pane().focus_handle(cx), cx)
    });
    let told = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, _| workspace.notification_ids().len())
    };
    for action in actions {
        cx.run_until_parked();
        assert_eq!(told(cx), 0);
        cx.update(|window, cx| window.dispatch_action(action, cx));
        cx.run_until_parked();
        assert_eq!(told(cx), 1);
        cx.executor().advance_clock(Duration::from_secs(6));
    }
}

#[gpui::test]
async fn stop_at_first_error_is_kept_for_the_paper(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let _project = real_project(&folder, cx).await;
    let open = |cx: &mut TestAppContext| {
        cx.update(|cx| Paper::open(build::paper(&folder.root()), cx))
    };
    let paper = open(cx);
    paper.update(cx, |paper, cx| {
        paper.change_options(|options| options.stop_at_first_error = true, cx)
    });
    drop(paper);
    let start = Instant::now();
    loop {
        cx.run_until_parked();
        let paper = open(cx);
        if paper.read_with(cx, |paper, _| paper.options().stop_at_first_error) {
            break;
        }
        drop(paper);
        assert!(start.elapsed() < PATIENCE);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
async fn the_editor_follows_the_pdf_cursor_without_losing_focus(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    let head = |cx: &mut VisualTestContext| {
        editor.update(cx, |editor, cx| {
            let snapshot = editor.display_snapshot(cx);
            editor.selections.newest::<Point>(&snapshot).head()
        })
    };
    let start_head = head(cx);
    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx);
    });
    rest(cx);
    assert_eq!(head(cx), start_head);
    cx.simulate_keystrokes("j j");
    wait(cx, |cx| head(cx) != start_head).await;
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));
    let moved_head = head(cx);
    cx.dispatch_action(ToggleFollow);
    cx.simulate_keystrokes("j j");
    rest(cx);
    assert_eq!(head(cx), moved_head);
    cx.dispatch_action(ToggleFollow);
    rest(cx);
}

#[gpui::test]
async fn focusing_the_pdf_after_a_rebuild_keeps_the_editor_cursor(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    let head = |cx: &mut VisualTestContext| {
        editor.update(cx, |editor, cx| {
            let snapshot = editor.display_snapshot(cx);
            editor.selections.newest::<Point>(&snapshot).head()
        })
    };
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.activate_item(&editor, true, true, window, cx);
    });
    go_to(&editor, 0, cx);
    rest(cx);
    assert_eq!(head(cx), Point::new(0, 0));

    let root = folder.root();
    let text = std::fs::read_to_string(&root).unwrap();
    std::fs::write(&root, text.replace("Ocean Tides", "Ocean Waves")).unwrap();
    rebuilt(&paper, cx).await;
    assert_eq!(head(cx), Point::new(0, 0));

    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx);
    });
    rest(cx);
    assert_eq!(head(cx), Point::new(0, 0));

    let left_pane = workspace.read_with(cx, |workspace, _| workspace.pane_for(&editor).unwrap());
    let left_state = |cx: &mut VisualTestContext| {
        let active = left_pane.read_with(cx, |pane, _| {
            pane.active_item().and_then(|item| item.downcast::<Editor>())
        })?;
        let path = active.read_with(cx, |ed, cx| crate::file_path(ed, cx))?;
        let cursor = active.update(cx, |ed, cx| {
            let snapshot = ed.display_snapshot(cx);
            ed.selections.newest::<Point>(&snapshot).head()
        });
        Some((path, cursor))
    };
    let before_move = left_state(cx);
    cx.simulate_keystrokes("j j");
    wait(cx, |cx| left_state(cx) != before_move).await;
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));
}

#[gpui::test]
async fn unfocused_tex_editor_draws_cursor_when_pdf_is_focused(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;

    let left_pane = workspace.read_with(cx, |workspace, _| workspace.pane_for(&editor).unwrap());
    let intro = folder.root().with_file_name("sections/introduction.tex");

    view.update_in(cx, |view, window, cx| {
        view.focus_handle(cx).focus(window, cx);
    });
    rest(cx);
    // Navigate to Introduction on page 1 so PDF->editor follow opens sections/introduction.tex unfocused.
    cx.simulate_keystrokes("/");
    cx.simulate_input("Ocean tides are the most regular");
    cx.simulate_keystrokes("enter");
    wait(cx, |cx| {
        left_pane.read_with(cx, |pane, cx| {
            pane.active_item()
                .and_then(|item| item.downcast::<Editor>())
                .and_then(|ed| crate::file_path(ed.read(cx), cx))
                == Some(intro.clone())
        })
    })
    .await;

    let intro_editor = left_pane.read_with(cx, |pane, _| {
        pane.active_item().unwrap().downcast::<Editor>().unwrap()
    });
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));
    assert!(cx.update(|window, cx| !intro_editor.focus_handle(cx).is_focused(window)));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let cursor_px = intro_editor.read_with(cx, |ed, cx| ed.pixel_position_of_cursor(cx));
    assert!(
        cursor_px.is_some(),
        "unfocused .tex editor should draw its cursor while Always show both cursors is on"
    );

    // Turning Always show both cursors off hides the unfocused cursor in workspace editors too.
    cx.dispatch_action(ToggleFollow);
    rest(cx);
    let obs = folder.root().with_file_name("sections/observations.tex");
    let obs_editor = workspace
        .update_in(cx, |workspace, window, cx| {
            let project_path = workspace
                .project()
                .read(cx)
                .find_project_path(&obs, cx)
                .unwrap();
            workspace.open_path_preview(
                project_path,
                Some(left_pane.downgrade()),
                false,
                true,
                true,
                window,
                cx,
            )
        })
        .await
        .unwrap()
        .downcast::<Editor>()
        .unwrap();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.update(|window, cx| !obs_editor.focus_handle(cx).is_focused(window)));
    assert!(
        obs_editor
            .read_with(cx, |ed, cx| ed.pixel_position_of_cursor(cx))
            .is_none(),
        "unfocused .tex editor should not draw its cursor while Always show both cursors is off"
    );
    cx.dispatch_action(ToggleFollow);
    rest(cx);
}

#[gpui::test]
async fn the_status_bar_shows_word_count_and_appendix_split(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (_, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    let status = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .status_bar()
                .read(cx)
                .item_of_type::<crate::word_count::WordCountStatus>()
                .and_then(|status| status.read(cx).text().map(str::to_string))
        })
    };
    wait(cx, |cx| status(cx).as_deref() == Some("2018 words")).await;

    let root = folder.root();
    let text = std::fs::read_to_string(&root).unwrap();
    let updated = text.replace("\\end{document}", "\\appendix\n\\section{Extra}\nAlpha beta gamma.\n\\end{document}");
    std::fs::write(&root, updated).unwrap();
    rebuilt(&paper, cx).await;
    wait(cx, |cx| status(cx).as_deref() == Some("2018 words (body) + 4 words (appendix)")).await;
}

#[test]
fn failed_recompile_tooltip_teaches_log_shortcut() {
    assert_eq!(
        crate::text::failed_tooltip(0, Some("main.log")),
        ("Build failed".into(), "Press g l in the PDF to open main.log".into()),
    );
    assert_eq!(
        crate::text::failed_tooltip(1, Some("paper.log")),
        ("Build failed (1 error)".into(), "Press g l in the PDF to open paper.log".into()),
    );
    assert_eq!(
        crate::text::failed_tooltip(3, Some("main.blg")),
        ("Build failed (3 errors)".into(), "Press g l in the PDF to open main.blg".into()),
    );
    assert_eq!(
        crate::text::failed_tooltip(2, None),
        ("Build failed (2 errors)".into(), "Press g l in the PDF to open the log".into()),
    );
}

#[gpui::test]
async fn enter_in_a_file_without_a_root_tells_why(cx: &mut TestAppContext) {
    let (_, workspace, cx) = open_folder(serde_json::json!({"a.tex": "one"}), cx).await;
    cx.executor().allow_parking();
    workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.open_abs_path("/dir/a.tex".into(), Default::default(), window, cx)
        })
        .await
        .unwrap();
    cx.run_until_parked();
    cx.dispatch_action(Jump);
    cx.run_until_parked();
    let told = workspace.read_with(cx, |workspace, _| workspace.notification_ids().len());
    assert_eq!(told, 1);
}

#[test]
fn a_zoom_by_hand_is_not_restored_in_a_new_session() {
    use crate::persistence::{read_place, write_place};
    use underleaf::view::{Mode, Place};
    let place = Place {
        page: 3,
        x: 0.4,
        y: 0.25,
        zoom: 2.5,
        mode: Mode::Free,
    };
    let read = read_place(&write_place(place).unwrap()).unwrap();
    assert_eq!((read.page, read.y, read.mode), (3, 0.25, Mode::FitText));
    let page = Place {
        mode: Mode::FitPage,
        ..place
    };
    assert_eq!(read_place(&write_place(page).unwrap()).unwrap().mode, Mode::FitPage);
}

#[test]
fn the_source_is_checked_without_a_line_twice() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap().join("main.tex");
    let text = [
        "\\documentclass{article}",
        "\\begin{document}",
        "\\label{tide}",
        "\\label{tide}",
        "\\begin{center}",
        "\\end{document}",
        "",
    ];
    std::fs::write(&root, text.join("\n")).unwrap();
    let found = crate::paper::checks(&root, &[]);
    assert!(found.iter().any(|found| found.kind == Kind::Label));
    assert!(found.iter().any(|found| found.kind == Kind::Unbalanced));
    assert_eq!(crate::paper::checks(&root, &found), []);
    let references: Vec<Finding> = found
        .iter()
        .map(|found| Finding {
            kind: Kind::Reference,
            ..found.clone()
        })
        .collect();
    assert_eq!(crate::paper::checks(&root, &references), found);
}

#[test]
fn only_the_fixes_of_the_last_save_are_counted() {
    let now = std::time::UNIX_EPOCH + Duration::from_secs(1000);
    let fixes = |shown, unix_ms| {
        crate::recent_fixes(shown, Some(LastFix { count: 3, unix_ms }), now)
    };
    assert_eq!(fixes((0, 0), 999_000), (3, 999_000));
    assert_eq!(fixes((0, 0), 900_000), (0, 0));
    assert_eq!(fixes((0, 999_000), 999_000), (0, 999_000));
    assert_eq!(fixes((2, 999_500), 999_000), (2, 999_500));
    assert_eq!(crate::recent_fixes((2, 999_000), None, now), (2, 999_000));
}

fn words(paper: &Entity<Paper>, page: usize, cx: &VisualTestContext) -> String {
    let document = paper.read_with(cx, |paper, _| paper.pdf().unwrap().document.clone());
    let text = document.text(page).wait().unwrap();
    text.glyphs.iter().map(|glyph| glyph.text.as_str()).collect()
}

fn edit(folder: &Folder, from: &str, to: &str) -> PathBuf {
    let root = folder.root();
    let text = std::fs::read_to_string(&root).unwrap();
    assert!(text.contains(from));
    std::fs::write(&root, text.replacen(from, to, 1)).unwrap();
    root
}

fn glimpsed(paper: &Entity<Paper>, cx: &mut VisualTestContext) {
    let start = Instant::now();
    while paper.read_with(cx, |paper, _| !paper.shows_glimpse() && paper.state() == BuildState::Building) {
        if !cx.executor().tick() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(start.elapsed() < PATIENCE);
    }
    assert!(paper.read_with(cx, |paper, _| paper.shows_glimpse()));
}

async fn standing(cx: &mut TestAppContext) -> (Folder, Entity<Paper>, Entity<PdfView>, VisualTestContext) {
    let (folder, view, mut window) = read(cx).await;
    let paper = view.read_with(&window, |view, _| view.paper().clone());
    wait(&mut window, |cx| paper.read_with(cx, |paper, _| paper.has_standby())).await;
    (folder, paper, view, window)
}

#[gpui::test]
async fn a_save_shows_the_changed_page_before_the_exact_build(cx: &mut TestAppContext) {
    let (folder, paper, view, mut window) = standing(cx).await;
    let cx = &mut window;
    cx.simulate_event(ScrollEvent {
        position: point(px(200.0), px(200.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-120.0))),
        ..Default::default()
    });
    rest(cx);
    let place = view.read_with(cx, |view, _| view.place());
    let before = caret(&view, cx).unwrap();
    let outcome = paper.read_with(cx, |paper, _| paper.outcome().cloned());
    let revision = paper.read_with(cx, |paper, _| paper.revision().unwrap());
    let root = edit(&folder, "We present", "Tides We present");
    paper.update(cx, |paper, cx| paper.build_saved(&[root], cx));
    glimpsed(&paper, cx);
    paper.read_with(cx, |paper, _| {
        assert!(paper.shows_glimpse());
        assert_eq!(paper.state(), BuildState::Building);
        assert_eq!(paper.outcome().cloned(), outcome);
        assert!(paper.revision().unwrap() > revision);
    });
    let glimpse = paper.read_with(cx, |paper, _| paper.revision().unwrap());
    assert!(words(&paper, 0, cx).contains("TidesWepresent"));
    assert_eq!(view.read_with(cx, |view, _| view.place()), place);
    wait(cx, |cx| caret(&view, cx).is_some()).await;
    assert_eq!(caret(&view, cx).unwrap().0, before.0);
    wait(cx, |cx| paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready)).await;
    paper.read_with(cx, |paper, _| {
        assert!(!paper.shows_glimpse());
        assert!(paper.revision().unwrap() > glimpse);
        assert_ne!(paper.outcome().cloned(), outcome);
    });
    assert!(words(&paper, 0, cx).contains("TidesWepresent"));
    assert_eq!(view.read_with(cx, |view, _| view.place()), place);
}

#[gpui::test]
async fn a_save_without_a_glimpse_changes_nothing_until_the_build(cx: &mut TestAppContext) {
    let (folder, paper, view, mut window) = standing(cx).await;
    let cx = &mut window;
    let loads = Rc::new(RefCell::new(0));
    cx.update(|_, cx| {
        let loads = loads.clone();
        cx.subscribe(&paper, move |_, event, _| {
            if let PaperEvent::Loaded = event {
                *loads.borrow_mut() += 1;
            }
        })
        .detach();
    });
    let place = view.read_with(cx, |view, _| view.place());
    let revision = paper.read_with(cx, |paper, _| paper.revision());
    let root = edit(&folder, "We present", "\\nosuchtide We present");
    paper.update(cx, |paper, cx| paper.build_saved(&[root], cx));
    wait(cx, |cx| paper.read_with(cx, |paper, _| paper.state() == BuildState::Failed)).await;
    assert_eq!(*loads.borrow(), 0);
    assert_eq!(paper.read_with(cx, |paper, _| paper.revision()), revision);
    assert!(!paper.read_with(cx, |paper, _| paper.shows_glimpse()));
    assert_eq!(view.read_with(cx, |view, _| view.place()), place);
}

#[gpui::test]
async fn a_preamble_edit_shows_only_the_exact_build(cx: &mut TestAppContext) {
    let (folder, paper, _view, mut window) = standing(cx).await;
    let cx = &mut window;
    let shown = Rc::new(RefCell::new(Vec::new()));
    cx.update(|_, cx| {
        let shown = shown.clone();
        cx.subscribe(&paper, move |paper, event, cx| {
            if let PaperEvent::Loaded = event {
                shown.borrow_mut().push(paper.read(cx).shows_glimpse());
            }
        })
        .detach();
    });
    let revision = paper.read_with(cx, |paper, _| paper.revision().unwrap());
    let root = edit(&folder, "\\date{December 2026}", "\\date{Spring Tide}");
    paper.update(cx, |paper, cx| paper.build_saved(&[root], cx));
    wait(cx, |cx| paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready)).await;
    assert!(words(&paper, 0, cx).contains("SpringTide"));
    assert!(paper.read_with(cx, |paper, _| paper.revision().unwrap()) > revision);
    assert!(!shown.borrow().is_empty());
    assert!(shown.borrow().iter().all(|glimpse| !glimpse));
}

#[gpui::test]
async fn two_quick_saves_never_show_the_first(cx: &mut TestAppContext) {
    let (folder, paper, _view, mut window) = standing(cx).await;
    let cx = &mut window;
    let shown = Rc::new(RefCell::new(Vec::new()));
    cx.update(|_, cx| {
        let shown = shown.clone();
        cx.subscribe(&paper, move |paper, event, cx| {
            if let PaperEvent::Loaded = event {
                let document = paper.read(cx).pdf().unwrap().document.clone();
                shown.borrow_mut().push(document);
            }
        })
        .detach();
    });
    let steps = [
        ("We present", "Tides We present", "Tides We present", "Tides Waves We present", "TidesWepresent", "TidesWavesWe"),
        ("Waves We", "Waves Swell We", "Swell We", "Swell Surge We", "SwellWepresent", "SwellSurgeWe"),
    ];
    for (shown_first, (from, to, again, then, stale, last)) in [true, false].into_iter().zip(steps) {
        let root = edit(&folder, from, to);
        paper.update(cx, |paper, cx| paper.build_saved(&[root], cx));
        if shown_first {
            glimpsed(&paper, cx);
        } else {
            cx.executor().tick();
        }
        let root = edit(&folder, again, then);
        paper.update(cx, |paper, cx| paper.build_saved(&[root], cx));
        shown.borrow_mut().clear();
        wait(cx, |cx| {
            paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready && paper.has_standby())
        })
        .await;
        assert!(words(&paper, 0, cx).contains(last));
        assert!(!shown.borrow().is_empty());
        for document in shown.borrow().iter() {
            let text = document.text(0).wait().unwrap();
            let words: String = text.glyphs.iter().map(|glyph| glyph.text.as_str()).collect();
            assert!(!words.contains(stale), "{words}");
        }
        let start = Instant::now();
        while engines(&folder) != 1 {
            assert!(start.elapsed() < Duration::from_secs(5), "{}", engines(&folder));
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[gpui::test]
async fn a_jump_past_the_cut_lands_on_the_old_page(cx: &mut TestAppContext) {
    let (folder, paper, _view, mut window) = standing(cx).await;
    let cx = &mut window;
    let root = folder.root();
    let at = |text: &str| {
        let line = text.lines().position(|line| line.starts_with("\\bibliography{")).unwrap();
        Position { line: line as u32, column: 1 }
    };
    let text = std::fs::read_to_string(&root).unwrap();
    let pdf = paper.read_with(cx, |paper, _| paper.pdf().cloned().unwrap());
    let source = Source { path: &root, position: at(&text), text: Some(&text) };
    let old = pdf.forward(source, None).unwrap().page;
    let edited = edit(&folder, "We present", "Tides We present");
    paper.update(cx, |paper, cx| paper.build_saved(&[edited], cx));
    glimpsed(&paper, cx);
    let pdf = paper.read_with(cx, |paper, _| paper.pdf().cloned().unwrap());
    assert!(old >= pdf.glimpse_pages().unwrap());
    let text = std::fs::read_to_string(&root).unwrap();
    let source = Source { path: &root, position: at(&text), text: Some(&text) };
    assert_eq!(pdf.forward(source, None).map(|spot| spot.page), Some(old));
}

#[gpui::test]
async fn a_jump_from_an_old_page_follows_the_editor(cx: &mut TestAppContext) {
    let (folder, paper, _view, mut window) = standing(cx).await;
    let cx = &mut window;
    let edited = edit(&folder, "We present", "Tides We present");
    paper.update(cx, |paper, cx| paper.build_saved(&[edited], cx));
    glimpsed(&paper, cx);
    let pdf = paper.read_with(cx, |paper, _| paper.pdf().cloned().unwrap());
    let page = pdf.document.page_count() - 1;
    assert!(page >= pdf.glimpse_pages().unwrap());
    let glyphs = pdf.document.text(page).wait().unwrap().glyphs.len();
    let jump = (glyphs / 2..glyphs)
        .find_map(|glyph| pdf.inverse(page, At::Glyph(glyph), &[]))
        .unwrap();
    assert_ne!(jump.origin.path, folder.root());
    let text = std::fs::read_to_string(&jump.origin.path).unwrap();
    let moved = jump.follow(&format!("%\n{text}"));
    assert_eq!(moved.line, jump.origin.position.line + 1);
}

fn engines(folder: &Folder) -> usize {
    let found = std::process::Command::new("pgrep")
        .arg("-f")
        .arg(folder.cache.path().file_name().unwrap())
        .output()
        .unwrap();
    String::from_utf8_lossy(&found.stdout).lines().count()
}

fn engines_after_quit(folder: &Folder) -> usize {
    let start = Instant::now();
    while engines(folder) > 0 && start.elapsed() < STOP_AT_QUIT {
        std::thread::sleep(Duration::from_millis(10));
    }
    engines(folder)
}

async fn no_engine(folder: &Folder, cx: &mut TestAppContext) {
    let start = Instant::now();
    while engines(folder) > 0 {
        cx.run_until_parked();
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
async fn no_engine_stays_after_the_pane_or_zed_is_closed(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    for (quit, saving) in [(false, false), (false, true), (true, true)] {
        let (paper, view, mut window) = show(&folder, &project, cx);
        wait(&mut window, |cx| {
            paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready && paper.has_standby())
        })
        .await;
        assert!(engines(&folder) > 0);
        if saving {
            let root = edit(&folder, "We present", "Tides We present");
            paper.update(&mut window, |paper, cx| paper.build_saved(&[root], cx));
        }
        if quit {
            cx.update(|cx| cx.shutdown());
        } else {
            drop(view);
            drop(paper);
            window.update(|window, _| window.remove_window());
        }
        no_engine(&folder, cx).await;
    }
}

async fn editing<'a>(
    folder: &Folder,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, Entity<Editor>, Entity<PdfView>, Entity<Paper>, &'a mut VisualTestContext) {
    let project = real_project(folder, cx).await;
    let (workspace, editor, cx) = open_source(project, &folder.root(), cx).await;
    let (view, paper) = jump_in_the_first_build(&workspace, &editor, cx);
    end_of_build(&paper, cx).await;
    wait(cx, |cx| paper.read_with(cx, |paper, _| paper.has_standby())).await;
    cx.update(|_, cx| {
        cx.bind_keys([KeyBinding::new("cmd-s", workspace::Save { save_intent: None }, None)])
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.activate_item(&editor, true, true, window, cx);
    });
    (workspace, editor, view, paper, cx)
}

fn type_in(editor: &Entity<Editor>, text: &str, cx: &mut VisualTestContext) {
    editor.update_in(cx, |editor, window, cx| editor.insert(text, window, cx));
}

async fn prepared(paper: &Entity<Paper>, cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(300));
    wait(cx, |cx| paper.read_with(cx, |paper, _| paper.has_prepared())).await;
}

fn loads(paper: &Entity<Paper>, cx: &mut VisualTestContext) -> Rc<RefCell<Vec<(bool, usize, String)>>> {
    let shown = Rc::new(RefCell::new(Vec::new()));
    cx.update(|_, cx| {
        let shown = shown.clone();
        cx.subscribe(paper, move |paper, event, cx| {
            if let PaperEvent::Loaded = event {
                let paper = paper.read(cx);
                let text = paper.pdf().unwrap().document.text(0).wait().unwrap();
                let words = text.glyphs.iter().map(|glyph| glyph.text.as_str()).collect();
                shown.borrow_mut().push((paper.shows_glimpse(), paper.glimpses(), words));
            }
        })
        .detach();
    });
    shown
}

fn revision(paper: &Entity<Paper>, cx: &mut VisualTestContext) -> Option<usize> {
    paper.read_with(cx, |paper, _| paper.revision())
}

#[gpui::test]
async fn typing_changes_no_page(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, editor, _, paper, cx) = editing(&folder, cx).await;
    let shown = loads(&paper, cx);
    let before = revision(&paper, cx);
    type_in(&editor, "Tides ", cx);
    cx.executor().advance_clock(Duration::from_millis(100));
    type_in(&editor, "Waves ", cx);
    prepared(&paper, cx).await;
    type_in(&editor, "Swell ", cx);
    assert!(!paper.read_with(cx, |paper, _| paper.has_prepared()));
    prepared(&paper, cx).await;
    assert!(shown.borrow().is_empty());
    assert_eq!(revision(&paper, cx), before);
    assert!(!paper.read_with(cx, |paper, _| paper.shows_glimpse()));
}

#[gpui::test]
async fn a_save_after_a_pause_shows_the_prepared_page_at_the_key(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    let glimpses = paper.read_with(cx, |paper, _| paper.glimpses());
    let shown = loads(&paper, cx);
    cx.simulate_keystrokes("cmd-s");
    rebuilt(&paper, cx).await;
    let shown = shown.borrow();
    let (glimpse, count, words) = &shown[0];
    assert!(glimpse);
    assert_eq!(*count, glimpses);
    assert!(words.contains("TidesWepresent"), "{words}");
    assert_eq!(paper.read_with(cx, |paper, _| paper.glimpses()), glimpses);
    assert!(words_now(&paper, cx).contains("TidesWepresent"));
}

fn words_now(paper: &Entity<Paper>, cx: &mut VisualTestContext) -> String {
    let document = paper.read_with(cx, |paper, _| paper.pdf().unwrap().document.clone());
    let text = document.text(0).wait().unwrap();
    text.glyphs.iter().map(|glyph| glyph.text.as_str()).collect()
}

#[gpui::test]
async fn an_edit_after_a_prepare_is_shown_with_its_own_text(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    type_in(&editor, "Waves ", cx);
    assert!(!paper.read_with(cx, |paper, _| paper.has_prepared()));
    let shown = loads(&paper, cx);
    cx.simulate_keystrokes("cmd-s");
    rebuilt(&paper, cx).await;
    let shown = shown.borrow();
    assert!(shown[0].0);
    assert!(shown[0].2.contains("TidesWavesWe"), "{}", shown[0].2);
    for (_, _, words) in shown.iter() {
        assert!(!words.contains("TidesWepresent"), "{words}");
    }
}

#[gpui::test]
async fn a_save_that_differs_from_the_prepared_texts_goes_from_the_files(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    paper.update(cx, |paper, cx| paper.save_key(&[folder.root()], cx));
    assert!(paper.read_with(cx, |paper, _| paper.shows_glimpse()));
    let glimpses = paper.read_with(cx, |paper, _| paper.glimpses());
    type_in(&editor, "Extra ", cx);
    let shown = loads(&paper, cx);
    save(&workspace, &editor, cx).await;
    rebuilt(&paper, cx).await;
    assert!(paper.read_with(cx, |paper, _| paper.glimpses()) > glimpses);
    let shown = shown.borrow();
    assert!(shown.iter().any(|(glimpse, _, words)| *glimpse && words.contains("TidesExtraWe")), "{shown:?}");
    assert!(words_now(&paper, cx).contains("TidesExtraWe"));
}

#[gpui::test]
async fn a_save_key_without_a_save_gives_the_old_pages_back(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    let before = revision(&paper, cx).unwrap();
    paper.update(cx, |paper, cx| paper.save_key(&[folder.root()], cx));
    assert!(paper.read_with(cx, |paper, _| paper.shows_glimpse()));
    assert!(words_now(&paper, cx).contains("TidesWepresent"));
    cx.executor().advance_clock(Duration::from_millis(2100));
    cx.run_until_parked();
    assert!(!paper.read_with(cx, |paper, _| paper.shows_glimpse()));
    assert!(revision(&paper, cx).unwrap() > before);
    assert!(!words_now(&paper, cx).contains("TidesWepresent"));
}

async fn closed_during_a_prepare(quit: bool, cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, view, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    let _held = paper.update(cx, |paper, _| paper.hold());
    cx.executor().advance_clock(Duration::from_millis(300));
    for _ in 0..3 {
        cx.executor().tick();
    }
    assert!(paper.read_with(cx, |paper, _| paper.is_preparing()));
    assert!(engines(&folder) > 0 && engines(&folder) <= 2);
    if quit {
        cx.cx.update(|cx| cx.shutdown());
        assert_eq!(engines_after_quit(&folder), 0);
    } else {
        workspace.update_in(cx, |workspace, window, cx| {
            let pane = workspace.pane_for(&view).unwrap();
            pane.update(cx, |pane, cx| {
                pane.close_item_by_id(view.entity_id(), SaveIntent::Skip, window, cx)
            })
            .detach();
        });
        drop(view);
        drop(paper);
    }
    let start = Instant::now();
    while engines(&folder) > 0 {
        cx.executor().run_until_parked();
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
async fn no_engine_stays_after_a_close_during_a_prepare(cx: &mut TestAppContext) {
    closed_during_a_prepare(false, cx).await;
}

#[gpui::test]
async fn no_engine_stays_after_a_quit_during_a_prepare(cx: &mut TestAppContext) {
    closed_during_a_prepare(true, cx).await;
}

#[gpui::test]
async fn no_engine_stays_after_a_close_and_a_quit_at_once(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (paper, view, mut window) = show(&folder, &project, cx);
    wait(&mut window, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready && paper.has_standby())
    })
    .await;
    let root = edit(&folder, "We present", "Tides We present");
    paper.update(&mut window, |paper, cx| paper.build_saved(&[root], cx));
    drop(view);
    drop(paper);
    window.update(|window, _| window.remove_window());
    cx.update(|cx| cx.shutdown());
    let left = engines_after_quit(&folder);
    no_engine(&folder, cx).await;
    assert_eq!(left, 0);
}

#[gpui::test]
async fn no_engine_stays_after_a_quit_while_a_stale_standby_wakes(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let project = real_project(&folder, cx).await;
    let (paper, _view, mut window) = show(&folder, &project, cx);
    wait(&mut window, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready && paper.has_standby())
    })
    .await;
    let root = edit(&folder, "We present", "Tides We present");
    paper.update(&mut window, |paper, cx| paper.build_saved(&[root], cx));
    glimpsed(&paper, &mut window);
    std::fs::write(folder.paper.path().join("extra.tex"), "").unwrap();
    let start = Instant::now();
    while paper.read_with(&window, |paper, _| paper.state() == BuildState::Building) {
        if !window.executor().tick() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(start.elapsed() < PATIENCE);
    }
    cx.update(|cx| cx.shutdown());
    let left = engines_after_quit(&folder);
    no_engine(&folder, cx).await;
    assert_eq!(left, 0);
}

#[gpui::test]
async fn a_jump_from_after_the_last_record_of_a_file_finds_its_page(cx: &mut TestAppContext) {
    let (folder, paper, _view, mut window) = standing(cx).await;
    let cx = &mut window;
    let root = folder.root();
    let bib = root.with_file_name("refs.bib");
    let spots = |pdf: &Pdf| {
        [&root, &bib].map(|path| {
            let text = std::fs::read_to_string(path).unwrap();
            let line = if *path == root { text.lines().count() - 1 } else { 1 };
            let position = Position { line: line as u32, column: 0 };
            let source = Source { path, position, text: Some(&text) };
            pdf.forward(source, None).map(|spot| spot.page)
        })
    };
    let pdf = paper.read_with(cx, |paper, _| paper.pdf().cloned().unwrap());
    let before = spots(&pdf);
    assert!(before.iter().all(Option::is_some), "{before:?}");
    let section = root.with_file_name("sections").join("observations.tex");
    let text = std::fs::read_to_string(&section).unwrap();
    std::fs::write(&section, text.replacen("A fuller account", "Tides A fuller account", 1)).unwrap();
    paper.update(cx, |paper, cx| paper.build_saved(&[section], cx));
    glimpsed(&paper, cx);
    let pdf = paper.read_with(cx, |paper, _| paper.pdf().cloned().unwrap());
    assert_eq!(spots(&pdf), before, "{:?}", pdf.glimpse_pages());
}

#[gpui::test]
async fn a_glimpse_in_flight_keeps_no_standby_of_old_options(cx: &mut TestAppContext) {
    let (folder, paper, _view, mut window) = standing(cx).await;
    let cx = &mut window;
    let root = folder.root();
    let diagram = root.with_file_name("figures").join("diagram.tex");
    let target = build::figure(&diagram, &root).unwrap();
    let figure = cx.update(|_, cx| Paper::open(target, cx));
    wait(cx, |cx| figure.read_with(cx, |figure, _| figure.state() == BuildState::Ready)).await;
    let edited = edit(&folder, "We present", "Tides We present");
    paper.update(cx, |paper, cx| paper.build_saved(&[edited], cx));
    let change = |options: &mut Options| options.stop_at_first_error = !options.stop_at_first_error;
    figure.update(cx, |figure, cx| figure.change_options(change, cx));
    glimpsed(&paper, cx);
    let options = paper.read_with(cx, |paper, _| (paper.standby_options(), *paper.options()));
    assert!(options.0.is_none_or(|held| held == options.1), "{options:?}");
    wait(cx, |cx| {
        let ready = |paper: &Entity<Paper>| paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready);
        ready(&figure) && ready(&paper) && paper.read_with(cx, |paper, _| paper.has_standby())
    })
    .await;
    let options = paper.read_with(cx, |paper, _| (paper.standby_options(), *paper.options()));
    assert_eq!(options.0, Some(options.1));
}

#[gpui::test]
async fn the_pages_on_screen_are_drawn_before_the_save_key(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, editor, view, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    let revision = paper.read_with(cx, |paper, _| paper.prepared().unwrap().revision);
    wait(cx, |cx| view.read_with(cx, |view, _| view.is_drawn_ahead())).await;
    cx.simulate_keystrokes("cmd-s");
    rebuilt(&paper, cx).await;
    let rendered = view.read_with(cx, |view, _| view.rendered().to_vec());
    assert!(!rendered.is_empty());
    assert!(!rendered.contains(&revision), "{revision} {rendered:?}");
}

#[gpui::test]
async fn a_hidden_pane_prepares_nothing(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, view, paper, cx) = editing(&folder, cx).await;
    workspace.update_in(cx, |workspace, window, cx| {
        let pane = workspace.pane_for(&view).unwrap();
        let other = cx.new(|cx| Editor::single_line(window, cx));
        pane.update(cx, |pane, cx| pane.add_item(Box::new(other), false, false, None, window, cx));
    });
    let glimpses = paper.read_with(cx, |paper, _| paper.glimpses());
    type_in(&editor, "Tides ", cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    wait(cx, |_| true).await;
    assert!(!paper.read_with(cx, |paper, _| paper.has_prepared()));
    assert_eq!(paper.read_with(cx, |paper, _| paper.glimpses()), glimpses);
}

#[gpui::test]
async fn a_save_during_a_prepare_builds_at_once_and_shows_its_page_when_it_lands(cx: &mut TestAppContext) {
    for formatted in [false, true] {
        let folder = Folder::new();
        let (workspace, editor, _, paper, cx) = editing(&folder, cx).await;
        type_in(&editor, "Tides ", cx);
        let shown = loads(&paper, cx);
        let held = paper.update(cx, |paper, _| paper.hold());
        let root = folder.root();
        paper.update(cx, |paper, cx| paper.save_key(&[root.clone()], cx));
        assert!(paper.read_with(cx, |paper, _| paper.is_preparing()));
        wait(cx, |cx| paper.read_with(cx, |paper, _| paper.waits())).await;
        let (builds, glimpses) = paper.read_with(cx, |paper, _| (paper.builds(), paper.glimpses()));
        if formatted {
            type_in(&editor, " ", cx);
        }
        let saving = start_save(&workspace, &editor, cx);
        let start = Instant::now();
        while paper.read_with(cx, |paper, _| paper.builds() == builds) {
            if !cx.executor().tick() {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(start.elapsed() < PATIENCE);
        }
        let started = paper.read_with(cx, |paper, _| (paper.builds(), paper.is_preparing(), paper.glimpses()));
        assert_eq!(started, (builds + 1, !formatted, glimpses + formatted as usize));
        drop(held);
        glimpsed(&paper, cx);
        saving.await.unwrap();
        rebuilt(&paper, cx).await;
        let shown = shown.borrow();
        let (glimpse, _, words) = &shown[0];
        assert!(*glimpse, "{formatted} {shown:?}");
        assert!(words.contains("TidesWepresent"), "{formatted} {words}");
    }
}

fn start_save(workspace: &Entity<Workspace>, editor: &Entity<Editor>, cx: &mut VisualTestContext) -> gpui::Task<anyhow::Result<()>> {
    let buffer = editor.read_with(cx, |editor, cx| editor.buffer().read(cx).as_singleton().unwrap());
    let project = workspace.read_with(cx, |workspace, _| workspace.project().clone());
    project.update(cx, |project, cx| project.save_buffer(buffer, cx))
}

async fn save(workspace: &Entity<Workspace>, editor: &Entity<Editor>, cx: &mut VisualTestContext) {
    let task = start_save(workspace, editor, cx);
    wait(cx, |cx| editor.read_with(cx, |editor, cx| !editor.is_dirty(cx))).await;
    task.await.unwrap();
}

#[gpui::test]
async fn a_save_key_on_another_file_shows_nothing(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    open(&workspace, &folder.root().with_file_name("refs.bib"), cx).await;
    cx.simulate_keystrokes("cmd-s");
    assert!(!paper.read_with(cx, |paper, _| paper.shows_glimpse()));
    assert!(editor.read_with(cx, |editor, cx| editor.is_dirty(cx)));
}

#[gpui::test]
async fn a_save_of_other_texts_takes_the_shown_page_away_at_once(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    paper.update(cx, |paper, cx| paper.save_key(&[folder.root()], cx));
    assert!(paper.read_with(cx, |paper, _| paper.shows_glimpse()));
    type_in(&editor, "Waves ", cx);
    assert!(!paper.read_with(cx, |paper, _| paper.shows_glimpse()));
    save(&workspace, &editor, cx).await;
    rebuilt(&paper, cx).await;
    assert!(words_now(&paper, cx).contains("TidesWavesWe"));
}

#[gpui::test]
async fn an_edit_after_the_key_drops_the_key_of_a_prepare_in_flight(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    let held = paper.update(cx, |paper, _| paper.hold());
    paper.update(cx, |paper, cx| paper.save_key(&[folder.root()], cx));
    assert!(paper.read_with(cx, |paper, _| paper.is_preparing()));
    type_in(&editor, "Waves ", cx);
    let shown = loads(&paper, cx);
    drop(held);
    wait(cx, |cx| paper.read_with(cx, |paper, _| !paper.is_preparing())).await;
    cx.run_until_parked();
    assert!(shown.borrow().is_empty(), "{:?}", shown.borrow());
    assert!(!paper.read_with(cx, |paper, _| paper.shows_glimpse()));
}

#[gpui::test]
async fn a_text_that_fails_is_prepared_once(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, editor, _, paper, cx) = editing(&folder, cx).await;
    let glimpses = paper.read_with(cx, |paper, _| paper.glimpses());
    type_in(&editor, "\\nosuchtide ", cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    wait(cx, |cx| paper.read_with(cx, |paper, _| paper.glimpses() > glimpses && !paper.is_preparing())).await;
    for _ in 0..10 {
        wait(cx, |_| true).await;
    }
    assert_eq!(paper.read_with(cx, |paper, _| paper.glimpses()), glimpses + 1);
    assert!(!paper.read_with(cx, |paper, _| paper.has_prepared()));
    assert_eq!(engines(&folder), 1);
}

#[gpui::test]
async fn a_pane_hidden_after_the_edit_prepares_nothing(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, view, paper, cx) = editing(&folder, cx).await;
    let glimpses = paper.read_with(cx, |paper, _| paper.glimpses());
    type_in(&editor, "Tides ", cx);
    workspace.update_in(cx, |workspace, window, cx| {
        let pane = workspace.pane_for(&view).unwrap();
        let other = cx.new(|cx| Editor::single_line(window, cx));
        pane.update(cx, |pane, cx| pane.add_item(Box::new(other), true, false, None, window, cx));
    });
    cx.executor().advance_clock(Duration::from_millis(300));
    wait(cx, |_| true).await;
    assert!(!paper.read_with(cx, |paper, _| paper.has_prepared()));
    assert_eq!(paper.read_with(cx, |paper, _| paper.glimpses()), glimpses);
}

#[gpui::test]
async fn a_save_without_the_key_shows_the_prepared_page(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    let glimpses = paper.read_with(cx, |paper, _| paper.glimpses());
    let shown = loads(&paper, cx);
    save(&workspace, &editor, cx).await;
    rebuilt(&paper, cx).await;
    let shown = shown.borrow();
    let (glimpse, count, words) = &shown[0];
    assert!(glimpse);
    assert!(*count <= glimpses + 1);
    assert!(words.contains("TidesWepresent"), "{words}");
}

#[gpui::test]
async fn a_prepare_that_lands_after_the_exact_build_changes_nothing(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    let held = paper.update(cx, |paper, _| paper.hold());
    paper.update(cx, |paper, cx| paper.save_key(&[folder.root()], cx));
    assert!(paper.read_with(cx, |paper, _| paper.is_preparing()));
    save(&workspace, &editor, cx).await;
    assert!(paper.read_with(cx, |paper, _| paper.is_preparing()));
    rebuilt(&paper, cx).await;
    let shown = loads(&paper, cx);
    let revision = paper.read_with(cx, |paper, _| paper.revision());
    drop(held);
    wait(cx, |cx| paper.read_with(cx, |paper, _| !paper.is_preparing())).await;
    cx.run_until_parked();
    assert!(shown.borrow().is_empty(), "{:?}", shown.borrow());
    let now = paper.read_with(cx, |paper, _| (paper.shows_glimpse(), paper.revision()));
    assert_eq!(now, (false, revision));
}

fn edit_buffer(editor: &Entity<Editor>, from: &str, to: &str, cx: &mut VisualTestContext) {
    let buffer = editor.read_with(cx, |editor, cx| editor.buffer().read(cx).as_singleton().unwrap());
    buffer.update(cx, |buffer, cx| {
        let at = buffer.text().find(from).unwrap();
        buffer.edit([(at..at + from.len(), to)], None, cx);
    });
}

async fn keyed_page<'a>(folder: &Folder, cx: &'a mut TestAppContext) -> (Entity<Workspace>, Entity<Editor>, Entity<Paper>, &'a mut VisualTestContext) {
    let (workspace, editor, _, paper, cx) = editing(folder, cx).await;
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    paper.update(cx, |paper, cx| paper.save_key(&[folder.root()], cx));
    assert!(paper.read_with(cx, |paper, _| paper.shows_glimpse()));
    (workspace, editor, paper, cx)
}

#[gpui::test]
async fn a_repeated_save_key_keeps_its_deadline(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, _, paper, cx) = keyed_page(&folder, cx).await;
    paper.update(cx, |paper, cx| paper.save_key(&[folder.root()], cx));
    assert_eq!(paper.read_with(cx, |paper, _| paper.expiries()), 1);
}

#[gpui::test]
async fn a_change_of_another_file_keeps_the_deadline_of_the_key(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, _, paper, cx) = keyed_page(&folder, cx).await;
    let refs = folder.root().with_file_name("refs.bib");
    std::fs::write(&refs, std::fs::read_to_string(&refs).unwrap()).unwrap();
    paper.update(cx, |paper, cx| paper.build_saved(&[refs], cx));
    assert!(paper.read_with(cx, |paper, _| paper.is_keyed() && paper.shows_glimpse()));
    cx.executor().advance_clock(Duration::from_millis(2100));
    cx.run_until_parked();
    assert!(!paper.read_with(cx, |paper, _| paper.shows_glimpse()));
}

async fn two_files<'a>(folder: &Folder, cx: &'a mut TestAppContext) -> (Entity<Workspace>, Entity<Editor>, Entity<Editor>, Entity<Paper>, &'a mut VisualTestContext) {
    let (workspace, editor, _, paper, cx) = editing(folder, cx).await;
    let section = folder.root().with_file_name("sections").join("observations.tex");
    let other = open(&workspace, &section, cx).await;
    type_in(&other, "Gauges ", cx);
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    paper.update(cx, |paper, cx| paper.save_key(&[folder.root(), section], cx));
    assert!(paper.read_with(cx, |paper, _| paper.shows_glimpse()));
    (workspace, editor, other, paper, cx)
}

#[gpui::test]
async fn a_save_of_one_of_two_keyed_files_keeps_the_page_only_until_the_deadline(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, _, _, paper, cx) = two_files(&folder, cx).await;
    let root = folder.root();
    std::fs::write(&root, std::fs::read_to_string(&root).unwrap()).unwrap();
    paper.update(cx, |paper, cx| paper.build_saved(&[root], cx));
    assert!(paper.read_with(cx, |paper, _| paper.is_keyed() && paper.shows_glimpse()));
    cx.executor().advance_clock(Duration::from_millis(2100));
    cx.run_until_parked();
    assert!(!paper.read_with(cx, |paper, _| paper.shows_glimpse()));
}

#[gpui::test]
async fn a_save_of_two_keyed_files_keeps_the_page_across_both(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, other, paper, cx) = two_files(&folder, cx).await;
    let shown = loads(&paper, cx);
    let (first, second) = (start_save(&workspace, &editor, cx), start_save(&workspace, &other, cx));
    first.await.unwrap();
    second.await.unwrap();
    rebuilt(&paper, cx).await;
    let shown = shown.borrow();
    assert!(!shown.is_empty());
    assert!(shown.iter().all(|(_, _, words)| words.contains("TidesWe")), "{shown:?}");
}

#[gpui::test]
async fn a_save_that_trims_line_ends_keeps_the_page(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides \n", cx);
    prepared(&paper, cx).await;
    paper.update(cx, |paper, cx| paper.save_key(&[folder.root()], cx));
    assert!(paper.read_with(cx, |paper, _| paper.shows_glimpse()));
    let shown = loads(&paper, cx);
    edit_buffer(&editor, "Tides \n", "Tides\n", cx);
    assert!(paper.read_with(cx, |paper, _| paper.shows_glimpse()));
    save(&workspace, &editor, cx).await;
    rebuilt(&paper, cx).await;
    let shown = shown.borrow();
    assert!(!shown.is_empty());
    assert!(shown.iter().all(|(_, _, words)| words.contains("TidesWe")), "{shown:?}");
}

#[gpui::test]
async fn an_edit_through_the_buffer_drops_the_prepared_page(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    edit_buffer(&editor, "Tides ", "Waves ", cx);
    assert!(!paper.read_with(cx, |paper, _| paper.has_prepared()));
}

#[gpui::test]
async fn a_saved_event_inside_the_editor_reads_no_editor(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, editor, paper, cx) = keyed_page(&folder, cx).await;
    let builds = paper.read_with(cx, |paper, _| paper.builds());
    std::fs::write(folder.root(), editor.read_with(cx, |editor, cx| editor.text(cx))).unwrap();
    editor.update(cx, |_, cx| cx.emit(editor::EditorEvent::Saved));
    cx.run_until_parked();
    assert!(paper.read_with(cx, |paper, _| paper.builds()) > builds);
}

#[gpui::test]
async fn a_file_touched_outside_shows_no_unsaved_page(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (_, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    prepared(&paper, cx).await;
    let builds = paper.read_with(cx, |paper, _| paper.builds());
    let shown = loads(&paper, cx);
    let root = folder.root();
    std::fs::write(&root, std::fs::read_to_string(&root).unwrap()).unwrap();
    wait(cx, |cx| paper.read_with(cx, |paper, _| paper.builds() > builds)).await;
    rebuilt(&paper, cx).await;
    assert!(editor.read_with(cx, |editor, cx| editor.is_dirty(cx)));
    let shown = shown.borrow();
    assert!(shown.iter().all(|(_, _, words)| !words.contains("TidesWe")), "{shown:?}");
}

#[gpui::test]
async fn a_save_without_the_key_during_a_prepare_keeps_it_and_shows_its_page(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, _, paper, cx) = editing(&folder, cx).await;
    type_in(&editor, "Tides ", cx);
    let shown = loads(&paper, cx);
    let held = paper.update(cx, |paper, _| paper.hold());
    cx.executor().advance_clock(Duration::from_millis(300));
    wait(cx, |cx| paper.read_with(cx, |paper, _| paper.is_preparing() && paper.waits())).await;
    let builds = paper.read_with(cx, |paper, _| paper.builds());
    let project = workspace.read_with(cx, |workspace, _| workspace.project().clone());
    let saving = editor.update_in(cx, |editor, window, cx| {
        editor.save(SaveOptions::default(), project, window, cx)
    });
    let start = Instant::now();
    while paper.read_with(cx, |paper, _| paper.builds() == builds) {
        if !cx.executor().tick() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(start.elapsed() < PATIENCE);
    }
    assert!(paper.read_with(cx, |paper, _| paper.is_preparing() && paper.state() == BuildState::Building));
    drop(held);
    glimpsed(&paper, cx);
    saving.await.unwrap();
    rebuilt(&paper, cx).await;
    let shown = shown.borrow();
    assert!(!shown.is_empty());
    let (glimpse, _, words) = &shown[0];
    assert!(glimpse, "{shown:?}");
    assert!(words.contains("TidesWepresent"), "{words}");
}

#[gpui::test]
async fn a_cold_glimpse_runs_beside_the_exact_build_and_three_quick_saves_each_show_a_page(cx: &mut TestAppContext) {
    let (folder, paper, _view, mut window) = standing(cx).await;
    let cx = &mut window;
    let section = folder.root().with_file_name("sections").join("observations.tex");
    let text = std::fs::read_to_string(&section).unwrap();
    std::fs::write(&section, text.replacen("A fuller account", "Later A fuller account", 1)).unwrap();
    paper.update(cx, |paper, cx| paper.build_saved(&[section], cx));
    wait(cx, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready && paper.has_standby())
    })
    .await;

    let root = edit(&folder, "We present", "Tides We present");
    paper.update(cx, |paper, cx| paper.build_saved(&[root], cx));
    glimpsed(&paper, cx);
    assert_eq!(paper.read_with(cx, |paper, _| paper.state()), BuildState::Building);
    assert!(words(&paper, 0, cx).contains("TidesWepresent"));
    wait(cx, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready && paper.has_standby())
    })
    .await;

    for (from, to, expected) in [
        ("Tides ", "Tides One ", "TidesOne"),
        ("Tides One ", "Tides Two ", "TidesTwo"),
        ("Tides Two ", "Tides Three ", "TidesThree"),
    ] {
        let root = edit(&folder, from, to);
        paper.update(cx, |paper, cx| paper.build_saved(&[root], cx));
        glimpsed(&paper, cx);
        let page = words(&paper, 0, cx);
        assert!(page.contains(expected), "{expected} missing in {page}");
    }
    wait(cx, |cx| {
        paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready && paper.has_standby())
    })
    .await;
    assert!(words(&paper, 0, cx).contains("TidesThree"));
    let start = Instant::now();
    while engines(&folder) != 1 {
        assert!(start.elapsed() < Duration::from_secs(5), "{}", engines(&folder));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
async fn an_undo_saved_during_a_build_stays_on_the_page(cx: &mut TestAppContext) {
    let (folder, paper, _view, mut window) = standing(cx).await;
    let cx = &mut window;
    let root = edit(&folder, "We present", "Tides We present");
    paper.update(cx, |paper, cx| paper.build_saved(&[root], cx));

    let (rc, started) = (folder.root().with_file_name("latexmkrc"), folder.root().with_file_name("started"));
    let held = "$pdflatex = 'internal held %O %S';\nsub held { system('pdflatex', @_); open(my $f, '>', 'started'); close $f; exec('sleep', '30'); }\n";
    std::fs::write(&rc, held).unwrap();
    let (target, cancel) = (build::paper(&folder.root()), build::Cancel::default());
    std::thread::scope(|scope| {
        let building = scope.spawn(|| target.build(&build::Options::default(), &cancel));
        let start = Instant::now();
        while !started.exists() && start.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(5));
        }
        cancel.cancel();
        assert!(matches!(building.join().unwrap(), Err(build::Error::Cancelled)));
    });
    std::fs::remove_file(&rc).unwrap();

    let root = edit(&folder, "Tides We present", "We present");
    let shown = loads(&paper, cx);
    paper.update(cx, |paper, cx| paper.build_saved(&[root], cx));
    wait(cx, |cx| paper.read_with(cx, |paper, _| paper.state() == BuildState::Ready)).await;
    let page = words(&paper, 0, cx);
    assert!(page.contains("AbstractWepresent"), "{page}");
    assert!(shown.borrow().iter().all(|(_, _, words)| !words.contains("TidesWepresent")), "{:?}", shown.borrow());
}

#[gpui::test]
async fn typing_moves_standby_forward_and_restarts_on_upward_edit(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let (workspace, editor, _, paper, cx) = editing(&folder, cx).await;
    assert!(paper.read_with(cx, |paper, _| paper.has_standby()));
    edit_buffer(&editor, "\\end{document}", "\nLater note.\n\n\\end{document}", cx);
    assert!(paper.read_with(cx, |paper, _| paper.has_standby()));
    prepared(&paper, cx).await;
    save(&workspace, &editor, cx).await;
    rebuilt(&paper, cx).await;
    wait(cx, |cx| paper.read_with(cx, |paper, _| paper.has_standby())).await;

    let shown = loads(&paper, cx);
    edit_buffer(&editor, "We present", "Early We present", cx);
    prepared(&paper, cx).await;
    save(&workspace, &editor, cx).await;
    rebuilt(&paper, cx).await;
    let shown = shown.borrow();
    assert!(shown.iter().any(|(glimpse, _, words)| *glimpse && words.contains("EarlyWepresent")), "{shown:?}");
    let start = Instant::now();
    while engines(&folder) != 1 {
        assert!(start.elapsed() < Duration::from_secs(5), "{}", engines(&folder));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
}

