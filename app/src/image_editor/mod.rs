//! Desktop window launcher and file loader for the shared `snapit_ui::image_editor::ImageEditorView`.

mod ocr;

use std::{path::PathBuf, sync::Arc};

use anyhow::Context as _;
use gpui_kit::component::TitleBar;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, DisplayId, Task, WindowBounds, WindowOptions,
    px, size,
};
use snapit_annotate::Shape;
use snapit_capture::{DiskImage, HdrImage, ImageSource};
use snapit_ui::image_editor::{ImageEditorOcrPlugin, ImageEditorView};

use crate::appearance;
use crate::controller::Controller;
use crate::host::DesktopSnapItHost;

pub fn init(cx: &mut App) {
    snapit_ui::image_editor::init(cx);
}

pub(crate) fn create_ocr_plugin() -> Box<dyn ImageEditorOcrPlugin> {
    Box::new(ocr::DesktopOcrPlugin::default())
}

#[allow(clippy::too_many_arguments)]
pub fn open(
    image: ImageSource,
    hdr: Option<Arc<HdrImage>>,
    scale: f32,
    display_id: Option<DisplayId>,
    shapes: Arc<Vec<Shape>>,
    initial_crop_mode: bool,
    already_recorded: bool,
    cx: &mut App,
) -> Task<anyhow::Result<AnyWindowHandle>> {
    let window_size = size(px(920.), px(720.));
    let min_size = size(px(720.), px(520.));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            display_id,
            window_size,
            cx,
        ))),
        window_min_size: Some(min_size),
        display_id,
        ..TitleBar::window_options()
    };
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| {
            ImageEditorView::new(
                image,
                hdr,
                scale,
                shapes,
                initial_crop_mode,
                already_recorded,
                DesktopSnapItHost::shared(),
                vec![appearance::follow_system_theme(window)],
                window,
                cx,
            )
        })
    });
    cx.spawn(async move |_| Ok(task.await?.0))
}

pub fn open_file(
    path: PathBuf,
    scale: f32,
    hdr: bool,
    display_id: Option<DisplayId>,
    cx: &mut App,
) {
    let load = cx.background_spawn(async move {
        let context = || t!("image_editor.read_failed", path = path.display()).to_string();
        let is_hdr = if hdr {
            true
        } else {
            crate::pin::png_has_hdr_cicp(&path).with_context(context)?
        };
        if is_hdr {
            let png = Arc::new(std::fs::read(&path).with_context(context)?);
            match snapit_capture::decode_hdr_png_preview(&png) {
                Ok(Some(preview)) => Ok(ImageSource::Memory(Arc::new(preview))),
                Ok(None) => Ok(ImageSource::Disk(Arc::new(
                    DiskImage::from_png(&path).with_context(context)?,
                ))),
                Err(err) => Err(err).with_context(context),
            }
        } else {
            Ok(ImageSource::Disk(Arc::new(
                DiskImage::from_png(&path).with_context(context)?,
            )))
        }
    });
    cx.spawn(async move |cx| {
        let loaded = load.await;
        cx.update(|cx| match loaded {
            Ok(image) => Controller::global(cx).update(cx, |controller, cx| {
                controller.open_image_editor_from_history(image, scale, display_id, cx);
            }),
            Err(err) => Controller::global(cx)
                .update(cx, |controller, cx| controller.fail(format!("{err:#}"), cx)),
        })
    })
    .detach();
}
