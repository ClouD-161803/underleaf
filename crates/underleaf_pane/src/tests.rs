use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    AppContext as _, Entity, HeadlessAppContext, KeyBinding, Render, RenderImage, TestAppContext,
    VisualTestContext, Window, actions, canvas, div, prelude::*, px, size,
};
use image::{Frame, Rgba, RgbaImage};
use project::{FakeFs, Project};
use underleaf::build::{Finding, Kind};
use workspace::{AppState, MultiWorkspace, Workspace};

use crate::diagnostics::Panel;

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
    let text = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(
        text,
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
