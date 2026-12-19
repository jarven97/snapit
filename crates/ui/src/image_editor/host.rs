//! Optional OCR plugin and export payload for the shared `ImageEditorView`.

use std::{any::Any, sync::Arc};

use gpui_kit::{
    AnyElement, App, Context, Div, KeyDownEvent, Modifiers, Pixels, Point, Window,
    component::Theme,
};
use snapit_annotate::Shape;
use snapit_core::{HdrImage, ImageSource, WatermarkSpec};

use super::ImageEditorView;

/// Exported image payload produced by `ImageEditorView` when copying, saving,
/// pinning, or recording into history.
pub struct ImageEditorExport {
    pub image: ImageSource,
    pub hdr: Option<HdrImage>,
    pub scale: f32,
    pub shapes: Option<Arc<Vec<Shape>>>,
    pub watermark: WatermarkSpec,
}

/// Optional platform plugin providing inline OCR overlay/bar interaction inside
/// `ImageEditorView` (desktop wires native OCR + companion text window; web
/// leaves it `None`).
pub trait ImageEditorOcrPlugin: Any {
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn is_active(&self) -> bool;
    fn has_hovered_block(&self) -> bool;
    fn clear(&mut self);
    fn exit(&mut self, cx: &mut Context<ImageEditorView>);
    fn on_close(&mut self, cx: &mut App);
    fn toggle(
        &mut self,
        view: &mut ImageEditorView,
        window: &mut Window,
        cx: &mut Context<ImageEditorView>,
    );
    fn copy_text(&mut self, view: &mut ImageEditorView, cx: &mut Context<ImageEditorView>) -> bool;
    fn on_mouse_down(
        &mut self,
        view: &ImageEditorView,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<ImageEditorView>,
    ) -> bool;
    fn on_mouse_move(
        &mut self,
        view: &ImageEditorView,
        position: Point<Pixels>,
        pressed: bool,
        cx: &mut Context<ImageEditorView>,
    ) -> bool;
    fn on_mouse_up(&mut self, cx: &mut Context<ImageEditorView>) -> bool;
    fn on_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<ImageEditorView>) -> bool;
    fn render_overlay(
        &self,
        view: &ImageEditorView,
        theme: &Theme,
        cx: &mut Context<ImageEditorView>,
    ) -> Option<Div>;
    fn render_bar(
        &self,
        view: &ImageEditorView,
        theme: &Theme,
        cx: &mut Context<ImageEditorView>,
    ) -> Option<AnyElement>;
}
