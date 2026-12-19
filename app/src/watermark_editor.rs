//! Desktop window launcher for the shared `snapit_ui::watermark_editor::WatermarkEditor`.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, DisplayId, Task, TitlebarOptions, Window,
    WindowBounds, WindowOptions, px, size,
};
use snapit_store::{WatermarkPreset, WatermarkTarget};
pub(crate) use snapit_ui::watermark_editor::{WatermarkEditor, init};

use crate::{appearance, controller::Controller, host::DesktopSnapItHost, settings::AppSettings};

pub(crate) fn open(
    window: &mut Window,
    cx: &mut App,
    target: WatermarkTarget,
    template_id: Option<String>,
    initial_preset: WatermarkPreset,
) {
    let display_id = window.display(cx).map(|display| display.id());
    Controller::global(cx).update(cx, |controller, cx| {
        controller.open_watermark_editor(target, template_id, initial_preset, display_id, cx);
    });
}

pub(crate) fn open_window(
    target: WatermarkTarget,
    template_id: Option<String>,
    initial_preset: WatermarkPreset,
    display_id: Option<DisplayId>,
    cx: &mut App,
) -> Task<anyhow::Result<AnyWindowHandle>> {
    let watermark = AppSettings::get(cx).watermark.clone();
    let preset = template_id
        .as_ref()
        .and_then(|id| watermark.templates.get(id))
        .map(|template| template.preset.clone())
        .unwrap_or(initial_preset);

    let fallback_name = template_id
        .as_deref()
        .and_then(|id| watermark.templates.get(id))
        .map(|template| template.name.clone())
        .unwrap_or_else(|| watermark.unique_template_name("Watermark"));

    let window_size = size(px(1080.), px(700.));
    let min_size = size(px(860.), px(580.));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            display_id,
            window_size,
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(t!("settings.watermark.editor.title").to_string().into()),
            ..Default::default()
        }),
        window_min_size: Some(min_size),
        display_id,
        ..Default::default()
    };
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| {
            WatermarkEditor::new(
                DesktopSnapItHost::shared(),
                target,
                template_id,
                fallback_name,
                preset,
                vec![appearance::follow_system_theme(window)],
                window,
                cx,
            )
        })
    });
    cx.spawn(async move |_| Ok(task.await?.0))
}
