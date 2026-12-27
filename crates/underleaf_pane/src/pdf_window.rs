use std::collections::HashMap;

use gpui::{
    Action, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, EntityId,
    Focusable as _, Global, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, TaskExt as _, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions,
    div, px, size,
};
use ui::ActiveTheme as _;
use util::ResultExt as _;
use workspace::{Workspace, item::Item as _};

use crate::{
    OpenPdf, ToggleWindow, count_words, dock, open_log, open_pdf, pdf_view::PdfView, save_copy,
    toggle_draft, toggle_stop_at_first_error, whole_paper,
};

struct Detached {
    number: usize,
    view: Entity<PdfView>,
    window: Option<AnyWindowHandle>,
}

#[derive(Default)]
struct AllDetached {
    views: HashMap<EntityId, Detached>,
    count: usize,
}

impl Global for AllDetached {}

impl AllDetached {
    fn has(&self, workspace: EntityId, number: usize) -> bool {
        let detached = self.views.get(&workspace);
        detached.is_some_and(|detached| detached.number == number)
    }
}

struct PdfWindow {
    view: Entity<PdfView>,
    main: AnyWindowHandle,
    workspace: WeakEntity<Workspace>,
}

pub fn workspace_of(window: &Window, cx: &App) -> Option<Entity<Workspace>> {
    window.root::<PdfWindow>().flatten()?.read(cx).workspace.upgrade()
}

pub fn shown_view(workspace: &Workspace, cx: &App) -> Option<Entity<PdfView>> {
    workspace.item_of_type::<PdfView>(cx).or_else(|| {
        let all = cx.try_global::<AllDetached>()?;
        let detached = all.views.get(&workspace.weak_handle().entity_id())?;
        Some(detached.view.clone())
    })
}

pub fn reveal(
    workspace: &mut Workspace,
    view: &Entity<PdfView>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    if workspace.activate_item(view, true, true, window, cx) {
        return;
    }
    let handle = cx
        .try_global::<AllDetached>()
        .and_then(|all| all.views.get(&cx.entity_id())?.window);
    let Some(handle) = handle else {
        return;
    };
    let focus = view.focus_handle(cx);
    cx.defer(move |cx| {
        handle
            .update(cx, |_, window, cx| {
                window.activate_window();
                window.focus(&focus, cx);
            })
            .log_err();
    });
}

pub fn close(workspace: EntityId, cx: &mut App) -> Option<Entity<PdfView>> {
    let all = cx.default_global::<AllDetached>();
    let detached = all.views.remove(&workspace)?;
    if let Some(handle) = detached.window {
        cx.defer(move |cx| {
            handle
                .update(cx, |_, window, _| window.remove_window())
                .ok();
        });
    }
    Some(detached.view)
}

pub fn toggle(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let id = cx.entity_id();
    if let Some(view) = close(id, cx) {
        dock(workspace, &view, window, cx);
        window.activate_window();
        workspace.activate_item(&view, true, true, window, cx);
        return;
    }
    let Some(view) = workspace.item_of_type::<PdfView>(cx) else {
        open_pdf(workspace, &OpenPdf, window, cx);
        return;
    };
    let Some(pane) = workspace.pane_for(&view) else {
        return;
    };
    let all = cx.default_global::<AllDetached>();
    all.count += 1;
    let number = all.count;
    let detached = Detached {
        number,
        view: view.clone(),
        window: None,
    };
    all.views.insert(id, detached);
    pane.update(cx, |pane, cx| {
        pane.remove_item(view.entity_id(), false, true, window, cx)
    });
    let options = options(&view, window, cx);
    let main = window.window_handle();
    let weak = cx.weak_entity();
    let opened = cx.open_window(options, move |window, cx| {
        let handle = window.window_handle();
        let all = cx.default_global::<AllDetached>();
        if all.has(id, number)
            && let Some(detached) = all.views.get_mut(&id)
        {
            detached.window = Some(handle);
        }
        cx.new(|cx| PdfWindow::new(view, main, weak, window, cx))
    });
    cx.spawn(async move |workspace, cx| {
        let opened = opened.await;
        let kept = cx.update(|cx| cx.default_global::<AllDetached>().has(id, number));
        match opened {
            Ok(_) if kept => Ok(()),
            Ok(handle) => {
                cx.update(|cx| handle.update(cx, |_, window, _| window.remove_window()).ok());
                Ok(())
            }
            Err(error) => {
                if kept {
                    main.update(cx, |_, window, cx| {
                        workspace.update(cx, |workspace, cx| {
                            if let Some(view) = close(id, cx) {
                                dock(workspace, &view, window, cx);
                            }
                        })
                    })??;
                }
                Err(error)
            }
        }
    })
    .detach_and_log_err(cx);
}

fn options(view: &Entity<PdfView>, window: &Window, cx: &App) -> WindowOptions {
    let own = window.display(cx).map(|display| display.id());
    let display = cx
        .displays()
        .into_iter()
        .find(|display| Some(display.id()) != own)
        .or_else(|| window.display(cx));
    let height = display
        .as_ref()
        .map_or(px(1000.0), |display| display.bounds().size.height * 0.85);
    let widest = display
        .as_ref()
        .map_or(px(800.0), |display| display.bounds().size.width * 0.9);
    let display_id = display.map(|display| display.id());
    let width = (height * 0.8).min(widest);
    let bounds = Bounds::centered(display_id, size(width, height), cx);
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(view.read(cx).tab_content_text(0, cx)),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(320.0), px(240.0))),
        display_id,
        ..Default::default()
    }
}

impl PdfWindow {
    fn new(
        view: Entity<PdfView>,
        main: AnyWindowHandle,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        window.focus(&view.focus_handle(cx), cx);
        cx.observe_in(&view, window, |_, view, window, cx| {
            window.set_window_title(&view.read(cx).tab_content_text(0, cx));
        })
        .detach();
        let this = Self {
            view,
            main,
            workspace,
        };
        let back = this.relay(crate::toggle_window);
        let workspace = this.workspace.clone();
        window.on_window_should_close(cx, move |window, cx| {
            let all = &mut cx.default_global::<AllDetached>().views;
            if let Some(detached) = all.get_mut(&workspace.entity_id()) {
                detached.window = None;
            }
            back(&ToggleWindow, window, cx);
            true
        });
        this
    }

    fn relay<A: Action>(
        &self,
        run: fn(&mut Workspace, &A, &mut Window, &mut Context<Workspace>),
    ) -> impl Fn(&A, &mut Window, &mut App) + use<A> {
        let (main, workspace) = (self.main, self.workspace.clone());
        move |action, _, cx| {
            main.update(cx, |_, window, cx| {
                workspace.update(cx, |workspace, cx| run(workspace, action, window, cx))
            })
            .and_then(|updated| updated)
            .log_err();
        }
    }
}

impl Render for PdfWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = theme_settings::setup_ui_font(window, cx);
        div()
            .key_context("UnderleafPdfWindow")
            .size_full()
            .font(font)
            .text_color(cx.theme().colors().text)
            .on_action(self.relay(crate::toggle_window))
            .on_action(self.relay(open_log))
            .on_action(self.relay(save_copy))
            .on_action(self.relay(count_words))
            .on_action(self.relay(whole_paper))
            .on_action(self.relay(toggle_draft))
            .on_action(self.relay(toggle_stop_at_first_error))
            .child(self.view.clone())
    }
}
