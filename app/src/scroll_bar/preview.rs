//! Incremental live preview strip window for scrolling screenshots.

use std::{
    cell::Cell,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    Bounds, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, RenderImage, ScrollHandle, Styled as _, Subscription, Window, canvas, div, point, px,
};
use snapit_capture::RgbaImage;
use snapit_scroll::{ScrollDirection, ScrollStatus};
#[cfg(test)]
pub(super) use snapit_ui::scroll_bar::preview_tile_range;
pub(super) use snapit_ui::scroll_bar::{
    ScrollPreviewTileRender, anchored_preview_offset, desired_preview_request,
    render_scroll_preview_card, synced_preview_offset,
};

use crate::annotate;
use crate::controller::Controller;
use crate::recording_bar::exclude_from_capture;
use crate::session;

use super::{
    PREVIEW_AREA_PADDING, PREVIEW_CHROME_HEIGHT, PREVIEW_CONTENT_WIDTH, ScrollStatusTone,
    scroll_status_info,
};

#[derive(Clone)]
pub(super) struct CachedPreviewTile {
    pub(super) revision: u64,
    pub(super) source_start: u32,
    pub(super) source_rows: u32,
    pub(super) total_height: u32,
    pub(super) image: Arc<RgbaImage>,
    pub(super) render: Arc<RenderImage>,
    pub(super) width: u32,
}

pub(super) fn preview_display_height(tile: Option<&CachedPreviewTile>, snap_height: u32) -> u32 {
    tile.map_or(snap_height, |tile| {
        tile.total_height
            .max(tile.source_start.saturating_add(tile.source_rows))
    })
    .min(snap_height)
    .max(1)
}

fn scroll_top(handle: &ScrollHandle) -> f32 {
    (-handle.offset().y.as_f32()).max(0.0)
}

fn set_scroll_top(handle: &ScrollHandle, top: f32) {
    handle.set_offset(point(px(0.), px(-top.max(0.0))));
}

pub struct ScrollPreview {
    controller: Entity<Controller>,
    tile: Option<CachedPreviewTile>,
    last_revision: u64,
    last_height: u32,
    display_height: u32,
    last_content_shift: u32,
    last_frames: usize,
    last_viewport_origin_y: i64,
    follow_live: bool,
    last_applied_top: f32,
    last_seen_scroll_top: Rc<Cell<f32>>,
    requested_range: (u32, u32, bool),
    scroll_handle: ScrollHandle,
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    viewport_height: Rc<Cell<Option<f32>>>,
    mosaics: Arc<Mutex<annotate::MosaicCache>>,
    _subscription: Subscription,
}

impl ScrollPreview {
    pub fn new(
        controller: Entity<Controller>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::overlay::set_floating_window_level(window);
        exclude_from_capture(window);
        let _subscription = cx.observe(&controller, |_, _, cx| cx.notify());
        Self {
            controller,
            tile: None,
            last_revision: 0,
            last_height: 0,
            display_height: 1,
            last_content_shift: 0,
            last_frames: 0,
            last_viewport_origin_y: 0,
            follow_live: true,
            last_applied_top: 0.0,
            last_seen_scroll_top: Rc::new(Cell::new(0.0)),
            requested_range: (0, 1, true),
            scroll_handle: ScrollHandle::new(),
            canvas_bounds: Rc::new(Cell::new(None)),
            viewport_height: Rc::new(Cell::new(None)),
            mosaics: Arc::new(Mutex::new(annotate::MosaicCache::default())),
            _subscription,
        }
    }

    fn drag(&mut self, window: &mut Window) {
        #[cfg(target_os = "macos")]
        window.start_window_move();
        #[cfg(target_os = "windows")]
        crate::recording_bar::native_drag(window);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = window;
    }

    fn content_width(&self) -> f32 {
        self.canvas_bounds
            .get()
            .map(|bounds| bounds.size.width.as_f32())
            .filter(|width| width.is_finite() && *width > 0.0)
            .unwrap_or(PREVIEW_CONTENT_WIDTH)
    }

    fn sync_tile(&mut self, cx: &mut Context<Self>, window: &mut Window) {
        let Some(snap) = self.controller.read(cx).scroll_snapshot() else {
            return;
        };
        if snap.height == 0 || snap.width == 0 {
            return;
        }
        let reset = snap.frames < self.last_frames;
        if reset {
            self.tile = None;
            self.last_revision = 0;
            self.last_height = 0;
            self.display_height = 1;
            self.follow_live = true;
        }
        if snap.preview_revision != self.last_revision
            && let Some(preview) = &snap.preview
        {
            let (width, _) = preview.image.dimensions();
            self.tile = Some(CachedPreviewTile {
                revision: preview.revision,
                source_start: preview.source_start,
                source_rows: preview.source_rows,
                total_height: preview.total_height,
                image: preview.image.clone(),
                render: session::render_image(&preview.image),
                width,
            });
            self.last_revision = snap.preview_revision;
        }

        let display_height = preview_display_height(self.tile.as_ref(), snap.height);
        let content_w = self.content_width();
        let logical_per_source = content_w / snap.width as f32;
        let outer_viewport_h = self
            .viewport_height
            .get()
            .filter(|height| height.is_finite() && *height > 1.0)
            .unwrap_or_else(|| {
                (window.viewport_size().height.as_f32()
                    - (PREVIEW_CHROME_HEIGHT - PREVIEW_AREA_PADDING))
                    .max(1.0)
            });
        let inner_viewport_h = (outer_viewport_h - PREVIEW_AREA_PADDING).max(1.0);
        let current_top = scroll_top(&self.scroll_handle);
        if self.last_height > 0 && (current_top - self.last_applied_top).abs() > 3.0 {
            let old_max =
                (self.last_height as f32 * logical_per_source - inner_viewport_h).max(0.0);
            self.follow_live = match snap.direction {
                ScrollDirection::Down => current_top >= old_max - 4.0,
                ScrollDirection::Up => current_top <= 4.0,
            };
        }

        let target_top = if reset {
            0.0
        } else if self.follow_live {
            synced_preview_offset(
                snap.viewport_origin_y,
                snap.frame_height.max(1),
                display_height,
                snap.direction,
                inner_viewport_h,
                logical_per_source,
            )
        } else {
            anchored_preview_offset(
                current_top,
                self.last_height,
                display_height,
                i64::from(snap.content_shift) - i64::from(self.last_content_shift),
                snap.direction,
                inner_viewport_h,
                logical_per_source,
            )
        };
        if reset || (target_top - current_top).abs() > 0.5 {
            set_scroll_top(&self.scroll_handle, target_top);
        }
        self.last_applied_top = target_top;
        self.last_seen_scroll_top.set(target_top);
        self.last_height = display_height;
        self.display_height = display_height;
        self.last_content_shift = snap.content_shift;
        self.last_frames = snap.frames;
        self.last_viewport_origin_y = snap.viewport_origin_y;

        let next_request = desired_preview_request(
            self.follow_live,
            target_top,
            inner_viewport_h,
            logical_per_source,
            display_height,
        );
        if reset || self.requested_range != next_request {
            self.requested_range = next_request;
            self.controller.update(cx, |controller, _| {
                controller.set_scroll_preview_range_with_follow(
                    next_request.0,
                    next_request.1,
                    next_request.2,
                )
            });
        }
    }
}

impl Render for ScrollPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.controller.read(cx).has_scroll() {
            return div().id("scroll-preview").size_full();
        }
        self.sync_tile(cx, window);
        let controller = self.controller.read(cx);
        let snap = controller.scroll_snapshot();
        let layer = controller.scroll_annotations().cloned();
        let scale = controller.scroll_annotation_scale().unwrap_or(1.0);
        let dims = snap
            .as_ref()
            .filter(|snapshot| snapshot.started)
            .map(|snapshot| format!("{} × {}", snapshot.width, snapshot.height));
        let is_annotating = controller.is_scroll_annotating();
        let status_info = snap.as_ref().map(|snapshot| {
            let mut info = scroll_status_info(snapshot);
            if is_annotating && info.warning.is_none() {
                info.label = t!("scroll.annotating").to_string();
                info.tone = ScrollStatusTone::Active;
            }
            let highlight_warning =
                info.warning.is_some() || snapshot.status == ScrollStatus::Failed;
            (info, highlight_warning)
        });
        let theme = cx.theme().clone();
        let highlight_warning = status_info.as_ref().is_some_and(|(_, warning)| *warning);
        let dot_color = status_info.as_ref().map(|(info, _)| match info.tone {
            ScrollStatusTone::Active => theme.primary,
            ScrollStatusTone::Success => theme.success,
            ScrollStatusTone::Warning => theme.warning,
        });
        let prompt = status_info
            .as_ref()
            .map(|(info, _)| info.label.clone())
            .unwrap_or_else(|| t!("scroll.preview_title").to_string());
        let image_width = snap.as_ref().map_or(1, |snapshot| snapshot.width.max(1));
        let image_height = if self.tile.is_some() {
            self.display_height
        } else {
            snap.as_ref().map_or(1, |snapshot| snapshot.height.max(1))
        };
        let tile = self.tile.clone();
        let canvas_bounds = self.canvas_bounds.clone();
        let viewport_height = self.viewport_height.clone();
        let last_seen_scroll_top = self.last_seen_scroll_top.clone();
        let prepaint_view = cx.entity();
        let mosaics = self.mosaics.clone();
        let scroll_handle = self.scroll_handle.clone();
        let viewport_scroll_handle = scroll_handle.clone();
        let content_w = self.content_width();
        let zoom = scale * content_w / image_width as f32;

        let tile_render = tile.as_ref().map(|tile| ScrollPreviewTileRender {
            image: tile.render.clone(),
            source_start: tile.source_start,
            source_rows: tile.source_rows,
        });
        let overlay_canvas = div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        canvas_bounds.set(Some(bounds));
                        let new_vp_h = viewport_scroll_handle.bounds().size.height.as_f32();
                        let prev_vp_h = viewport_height.get();
                        let vp_changed = new_vp_h.is_finite()
                            && new_vp_h > 1.0
                            && prev_vp_h.is_none_or(|old| (old - new_vp_h).abs() > 1.0);
                        viewport_height.set(Some(new_vp_h));
                        let live_top = (-viewport_scroll_handle.offset().y.as_f32()).max(0.0);
                        let scroll_changed = (live_top - last_seen_scroll_top.get()).abs() > 2.0;
                        if vp_changed || scroll_changed {
                            last_seen_scroll_top.set(live_top);
                            let view = prepaint_view.clone();
                            cx.defer(move |cx| {
                                view.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    move |bounds, _, window, cx| {
                        let Some(layer) = layer.as_ref() else {
                            return;
                        };
                        let viewport = scroll_handle.bounds();
                        let visible_top = (viewport.top() - bounds.top()).as_f32();
                        let clip = [
                            0.0,
                            visible_top / zoom,
                            image_width as f32 / scale,
                            (visible_top + viewport.size.height.as_f32()) / zoom,
                        ];
                        let mut guard = mosaics.lock().ok();
                        let mut fallback = annotate::MosaicCache::default();
                        let cache = guard.as_deref_mut().unwrap_or(&mut fallback);
                        let source = tile
                            .as_ref()
                            .filter(|_| layer.needs_source())
                            .map(|tile| {
                                annotate::MosaicSource::source_at_with_ratio(
                                    &tile.image,
                                    tile.revision,
                                    [0.0, tile.source_start as f32 / scale],
                                    tile.width as f32 * scale / image_width as f32,
                                )
                            });
                        if source.is_none() {
                            cache.clear();
                        }
                        annotate::paint_layer_zoomed_clipped(
                            layer,
                            bounds.origin,
                            scale,
                            zoom,
                            clip,
                            source,
                            cache,
                            window,
                            cx,
                        );
                    },
                )
                .size_full(),
            )
            .into_any_element();

        render_scroll_preview_card(
            "scroll",
            prompt,
            dims,
            dot_color,
            highlight_warning,
            image_width,
            image_height,
            content_w,
            tile_render,
            &self.scroll_handle,
            Some(overlay_canvas),
            cx.listener(|this, _, window, _| this.drag(window)),
            cx.listener(|this, _, _, cx| {
                this.controller
                    .update(cx, |controller, cx| controller.toggle_scroll_preview(cx));
            }),
            &theme,
        )
        .size_full()
    }
}
