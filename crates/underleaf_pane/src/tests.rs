use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use editor::Editor;
use gpui::{
    AppContext as _, Entity, Focusable as _, HeadlessAppContext, KeyBinding, NoopTextSystem,
    Render, RenderImage, TestAppContext, VisualTestContext, Window, actions, canvas, div,
    prelude::*, px, size,
};
use image::{Frame, Rgba, RgbaImage};
use language::Point;
use project::{FakeFs, Project, RealFs};
use underleaf::build::{Finding, Kind};
use workspace::{AppState, MultiWorkspace, Workspace};

use crate::{
    Jump,
    diagnostics::Panel,
    paper::{BuildState, Paper},
    pdf_view::PdfView,
};

actions!(underleaf_test, [First, Both, Alone]);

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

struct Keys {
    focus: gpui::FocusHandle,
    seen: Vec<&'static str>,
}

impl Render for Keys {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("Keys")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &First, _, _| this.seen.push("g")))
            .on_action(cx.listener(|this, _: &Both, _, _| this.seen.push("g d")))
            .on_action(cx.listener(|this, _: &Alone, _, _| this.seen.push("d")))
    }
}

#[gpui::test]
fn a_binding_of_two_keys_keeps_its_first_key(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.bind_keys([
            KeyBinding::new("g d", Both, Some("Keys")),
            KeyBinding::new("g g", First, Some("Keys")),
            KeyBinding::new("d", Alone, Some("Keys")),
        ])
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Keys {
            focus,
            seen: Vec::new(),
        }
    });
    cx.simulate_keystrokes("g d");
    cx.simulate_keystrokes("g g");
    cx.simulate_keystrokes("d");
    view.read_with(cx, |view, _| assert_eq!(view.seen, ["g d", "g", "d"]));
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
    let paper = cx.update(|cx| Paper::open(folder.root(), cx));
    let window = cx
        .open_window(size(px(700.0), px(900.0)), |window, cx| {
            cx.new(|cx| {
                PdfView::new(
                    paper.clone(),
                    None,
                    gpui::WeakEntity::new_invalid(),
                    window,
                    cx,
                )
            })
        })
        .unwrap();
    let start = Instant::now();
    loop {
        cx.run_until_parked();
        cx.update(|cx| cx.refresh_windows());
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
    let shot = cx.capture_screenshot(window.into()).unwrap();
    if let Some(path) = std::env::var_os("UNDERLEAF_SHOT") {
        shot.save(path).unwrap();
    }
    let dark = shot
        .pixels()
        .filter(|pixel| pixel.0[..3].iter().all(|channel| *channel < 90))
        .count();
    let white = shot
        .pixels()
        .filter(|pixel| pixel.0[..3].iter().all(|channel| *channel > 250))
        .count();
    let all = shot.pixels().len();
    assert!(white > all / 2, "{white} of {all}");
    assert!(dark > all / 200, "{dark} of {all}");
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

#[gpui::test]
async fn a_jump_and_its_way_back_end_on_the_same_character(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let folder = Folder::new();
    init(cx);
    let fs = RealFs::new(None, cx.executor());
    let project = Project::test(fs, [folder.root().parent().unwrap()], cx).await;
    let (windows, cx) =
        cx.add_window_view(|window, cx| MultiWorkspace::test_new(project.clone(), window, cx));
    let workspace = windows.read_with(cx, |windows, _| windows.workspace().clone());
    let editor = workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.open_abs_path(folder.root(), Default::default(), window, cx)
        })
        .await
        .unwrap()
        .downcast::<Editor>()
        .unwrap();
    let text = std::fs::read_to_string(folder.root()).unwrap();
    let (row, line) = text
        .lines()
        .enumerate()
        .skip_while(|(_, line)| !line.contains("\\begin{document}"))
        .find(|(_, line)| line.len() > 40 && !line.contains(['\\', '$', '%', '{']))
        .unwrap();
    let column = (line.len() / 2..line.len())
        .find(|column| line.as_bytes()[*column].is_ascii_alphabetic())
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
