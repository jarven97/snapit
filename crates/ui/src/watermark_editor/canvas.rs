use super::*;

impl WatermarkEditor {
    pub(super) fn selected_screen_rect(
        &self,
        layout: &PreviewLayout,
        preview: &StampPreview,
    ) -> Option<Bounds<Pixels>> {
        let selected_id = self.selected_id.as_deref()?;
        let (_, b) = preview
            .element_bounds
            .iter()
            .find(|(id, _)| id == selected_id)?;
        Some(Bounds::new(
            point(
                layout.stamp_origin.x + px(b.x * layout.zoom),
                layout.stamp_origin.y + px(b.y * layout.zoom),
            ),
            size(px(b.width * layout.zoom), px(b.height * layout.zoom)),
        ))
    }

    pub(super) fn hit_test_handles(&self, pos: Point<Pixels>, rect: Bounds<Pixels>) -> HandleHit {
        let rot_pt = point(
            rect.origin.x + rect.size.width * 0.5,
            rect.origin.y - px(ROTATE_STEM_PX),
        );
        let r_dx = (pos.x - rot_pt.x).as_f32();
        let r_dy = (pos.y - rot_pt.y).as_f32();
        if (r_dx * r_dx + r_dy * r_dy).sqrt() <= HANDLE_HIT_RADIUS_PX {
            return HandleHit::Rotate;
        }
        let corners = [
            (rect.origin.x, rect.origin.y, true),
            (rect.right(), rect.origin.y, false),
            (rect.origin.x, rect.bottom(), false),
            (rect.right(), rect.bottom(), true),
        ];
        for (cx, cy, nwse) in corners {
            if (pos.x - cx).as_f32().abs() <= HANDLE_HIT_RADIUS_PX
                && (pos.y - cy).as_f32().abs() <= HANDLE_HIT_RADIUS_PX
            {
                return HandleHit::Corner(nwse);
            }
        }
        HandleHit::None
    }

    pub(super) fn begin_canvas_gesture(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.canvas_focus.focus(window, cx);
        let Some(layout) = self.preview_layout.get() else {
            return;
        };
        let Some(preview) = self.preview.clone() else {
            return;
        };

        if let Some(rect) = self.selected_screen_rect(&layout, &preview)
            && let Some(element) = self.selected_element().cloned()
        {
            let center = point(
                rect.origin.x + rect.size.width * 0.5,
                rect.origin.y + rect.size.height * 0.5,
            );
            match self.hit_test_handles(event.position, rect) {
                HandleHit::Rotate => {
                    let start_angle = (event.position.y - center.y)
                        .as_f32()
                        .atan2((event.position.x - center.x).as_f32())
                        .to_degrees();
                    self.gesture = Some(CanvasGesture::Rotate {
                        element_id: element.id,
                        center,
                        start_angle,
                        start_rotation: element.rotation_degrees,
                        zoom: layout.zoom,
                        camera_center: layout.camera_center,
                        start_preset: self.preset.clone(),
                    });
                    cx.stop_propagation();
                    return;
                }
                HandleHit::Corner(_) => {
                    let start_dist = (event.position.x - center.x)
                        .as_f32()
                        .hypot((event.position.y - center.y).as_f32())
                        .max(8.0);
                    let start_size = match element.kind {
                        WatermarkKind::Text => element.text.font_size * element.scale,
                        WatermarkKind::Image => element.image.width * element.scale,
                    };
                    self.gesture = Some(CanvasGesture::Resize {
                        element_id: element.id,
                        center,
                        start_dist,
                        start_size,
                        zoom: layout.zoom,
                        camera_center: layout.camera_center,
                        start_preset: self.preset.clone(),
                    });
                    cx.stop_propagation();
                    return;
                }
                HandleHit::None => {}
            }
        }

        let local_x = (event.position.x - layout.stamp_origin.x).as_f32() / layout.zoom;
        let local_y = (event.position.y - layout.stamp_origin.y).as_f32() / layout.zoom;
        let slop = HIT_SLOP_PX / layout.zoom;
        let hit_id = preview
            .element_bounds
            .iter()
            .rev()
            .find(|(_, bounds)| {
                local_x >= bounds.x - slop
                    && local_x <= bounds.x + bounds.width + slop
                    && local_y >= bounds.y - slop
                    && local_y <= bounds.y + bounds.height + slop
            })
            .map(|(id, _)| id.clone());

        let Some(hit_id) = hit_id else {
            self.select_element(None, window, cx);
            cx.stop_propagation();
            return;
        };

        self.select_element(Some(hit_id.clone()), window, cx);
        if event.click_count >= 2
            && self
                .selected_element()
                .is_some_and(|el| el.kind == WatermarkKind::Text)
        {
            self.text_focus.focus(window, cx);
            cx.stop_propagation();
            return;
        }
        if let Some(element) = self.selected_element().cloned() {
            let mut start_world_box = None;
            let mut siblings = Vec::new();
            for (id, b) in &preview.element_bounds {
                let wb = WorldBox {
                    x: layout.stamp_world_origin.0 + b.x,
                    y: layout.stamp_world_origin.1 + b.y,
                    width: b.width,
                    height: b.height,
                };
                if id == &hit_id {
                    start_world_box = Some(wb);
                } else {
                    siblings.push(wb);
                }
            }
            if let Some(start_world_box) = start_world_box {
                self.gesture = Some(CanvasGesture::Move {
                    element_id: hit_id,
                    press: event.position,
                    start_x: element.x,
                    start_y: element.y,
                    start_world_box,
                    siblings,
                    zoom: layout.zoom,
                    camera_center: layout.camera_center,
                    start_preset: self.preset.clone(),
                });
            }
        }
        cx.stop_propagation();
    }

    pub(super) fn move_canvas_gesture(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gesture) = self.gesture.clone() else {
            self.update_hover_cursor(event.position, cx);
            return;
        };
        self.snap_guides.clear();
        match gesture {
            CanvasGesture::Move {
                element_id,
                press,
                start_x,
                start_y,
                start_world_box,
                siblings,
                zoom,
                ..
            } => {
                let screen_dx = (event.position.x - press.x).as_f32();
                let screen_dy = (event.position.y - press.y).as_f32();
                let (mut dx, mut dy) = inverse_stamp_delta(
                    screen_dx,
                    screen_dy,
                    zoom,
                    self.preset.scale,
                    self.preset.rotation_degrees,
                );
                if self.preset.rotation_degrees.abs() <= 0.01 && !siblings.is_empty() {
                    let scale = self.preset.scale.max(0.1);
                    let threshold = SNAP_THRESHOLD_PX / zoom.max(0.1);
                    let cand_x = start_world_box.x + dx * scale;
                    let cand_y = start_world_box.y + dy * scale;
                    let (snap_dx, x_guide) =
                        snap_axis(cand_x, start_world_box.width, &siblings, true, threshold);
                    let (snap_dy, y_guide) =
                        snap_axis(cand_y, start_world_box.height, &siblings, false, threshold);
                    dx += snap_dx / scale;
                    dy += snap_dy / scale;
                    if let Some(pos) = x_guide {
                        self.snap_guides.push(SnapGuide {
                            vertical: true,
                            world_pos: pos,
                        });
                    }
                    if let Some(pos) = y_guide {
                        self.snap_guides.push(SnapGuide {
                            vertical: false,
                            world_pos: pos,
                        });
                    }
                }
                if let Some(element) = self.preset.elements.iter_mut().find(|e| e.id == element_id)
                {
                    element.x = (start_x + dx).round().clamp(-4096.0, 4096.0);
                    element.y = (start_y + dy).round().clamp(-4096.0, 4096.0);
                }
                self.hover_cursor = CursorStyle::ClosedHand;
            }
            CanvasGesture::Resize {
                element_id,
                center,
                start_dist,
                start_size,
                ..
            } => {
                let dist = (event.position.x - center.x)
                    .as_f32()
                    .hypot((event.position.y - center.y).as_f32())
                    .max(4.0);
                let ratio = (dist / start_dist).clamp(0.1, 10.0);
                let next = (start_size * ratio).round();
                if let Some(element) = self.preset.elements.iter_mut().find(|e| e.id == element_id)
                {
                    match element.kind {
                        WatermarkKind::Text => {
                            element.text.font_size = next.clamp(8.0, 256.0);
                        }
                        WatermarkKind::Image => {
                            element.image.width = next.clamp(8.0, 2048.0);
                        }
                    }
                    element.scale = 1.0;
                }
            }
            CanvasGesture::Rotate {
                element_id,
                center,
                start_angle,
                start_rotation,
                ..
            } => {
                let current_angle = (event.position.y - center.y)
                    .as_f32()
                    .atan2((event.position.x - center.x).as_f32())
                    .to_degrees();
                let mut next = normalize_angle(start_rotation + (current_angle - start_angle));
                if event.modifiers.shift {
                    next = (next / 15.0).round() * 15.0;
                }
                if let Some(element) = self.preset.elements.iter_mut().find(|e| e.id == element_id)
                {
                    element.rotation_degrees = next.round().clamp(-180.0, 180.0);
                }
                self.hover_cursor = CursorStyle::ClosedHand;
            }
        }
        self.sync_controls(window, cx);
        self.refresh_preview(cx);
        cx.stop_propagation();
    }

    pub(super) fn end_canvas_gesture(
        &mut self,
        _event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(gesture) = self.gesture.take() {
            let start = gesture.start_preset().clone();
            if self.preset != start {
                self.push_specific_undo(start);
            }
            self.snap_guides.clear();
            self.hover_cursor = CursorStyle::OpenHand;
            self.sync_controls(window, cx);
            cx.notify();
            cx.stop_propagation();
        }
    }

    pub(super) fn update_hover_cursor(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let mut next = CursorStyle::Arrow;
        if let (Some(layout), Some(preview)) = (self.preview_layout.get(), &self.preview) {
            if let Some(rect) = self.selected_screen_rect(&layout, preview) {
                match self.hit_test_handles(pos, rect) {
                    HandleHit::Rotate => next = CursorStyle::OpenHand,
                    HandleHit::Corner(true) => next = CursorStyle::ResizeUpLeftDownRight,
                    HandleHit::Corner(false) => next = CursorStyle::ResizeUpRightDownLeft,
                    HandleHit::None => {}
                }
            }
            if next == CursorStyle::Arrow {
                let local_x = (pos.x - layout.stamp_origin.x).as_f32() / layout.zoom;
                let local_y = (pos.y - layout.stamp_origin.y).as_f32() / layout.zoom;
                let slop = HIT_SLOP_PX / layout.zoom;
                if preview.element_bounds.iter().any(|(_, b)| {
                    local_x >= b.x - slop
                        && local_x <= b.x + b.width + slop
                        && local_y >= b.y - slop
                        && local_y <= b.y + b.height + slop
                }) {
                    next = CursorStyle::OpenHand;
                }
            }
        }
        if next != self.hover_cursor {
            self.hover_cursor = next;
            cx.notify();
        }
    }

    pub(super) fn on_canvas_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = event.delta.pixel_delta(window.line_height()).y.as_f32();
        if delta.abs() < 0.01 {
            return;
        }
        let base = self
            .zoom_override
            .unwrap_or_else(|| self.preview_layout.get().map_or(1.0, |layout| layout.zoom));
        let next = (base * (delta * 0.004).exp()).clamp(0.25, 4.0);
        self.zoom_override = Some(next);
        cx.notify();
        cx.stop_propagation();
    }

    /// Trackpad pinch (macOS `magnifyWithEvent:`, Windows DirectManipulation).
    /// `delta` is a relative step: 0.1 means 10 % larger.
    pub(super) fn on_canvas_pinch(&mut self, event: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        // The camera is locked while an element is being dragged.
        if self.gesture.is_some() || !event.delta.is_finite() || event.delta.abs() < 0.0001 {
            return;
        }
        let base = self
            .zoom_override
            .unwrap_or_else(|| self.preview_layout.get().map_or(1.0, |layout| layout.zoom));
        let next = pinch_zoom(base, event.delta);
        if (next - base).abs() > f32::EPSILON {
            self.zoom_override = Some(next);
            cx.notify();
        }
        cx.stop_propagation();
    }

    pub(super) fn adjust_zoom(&mut self, factor: Option<f32>, cx: &mut Context<Self>) {
        match factor {
            None => self.zoom_override = None,
            Some(mult) => {
                let base = self
                    .zoom_override
                    .unwrap_or_else(|| self.preview_layout.get().map_or(1.0, |layout| layout.zoom));
                self.zoom_override = Some((base * mult).clamp(0.25, 4.0));
            }
        }
        cx.notify();
    }

}

pub(super) fn build_stamp_preview(
    preset: &WatermarkPreset,
    image_dir: &Path,
) -> std::result::Result<StampPreview, String> {
    if preset.elements.is_empty() {
        return Err(t!("settings.watermark.elements.required").to_string());
    }
    let spec =
        crate::watermark_preview::watermark_spec(preset, image_dir).map_err(|err| err.to_string())?;
    let stamp = spec
        .compose_stamp(PREVIEW_SCALE)
        .map_err(|err| err.to_string())?;
    let logical_size = (
        stamp.image.width() as f32 / PREVIEW_SCALE,
        stamp.image.height() as f32 / PREVIEW_SCALE,
    );
    let element_bounds = preset
        .elements
        .iter()
        .zip(stamp.rendered_element_bounds)
        .map(|(el, bounds)| (el.id.clone(), bounds))
        .collect();
    Ok(StampPreview {
        image: snapit_annotate::rgba_to_render_image(&stamp.image),
        logical_size,
        origin: (stamp.logical_origin_x, stamp.logical_origin_y),
        element_bounds,
    })
}

pub(super) fn checkerboard_colors(background: Hsla, _foreground: Hsla) -> (Hsla, Hsla) {
    if background.l < 0.5 {
        let light = Hsla {
            l: (background.l + 0.14).clamp(0.18, 0.34),
            s: 0.0,
            a: 1.0,
            ..background
        };
        let dark = Hsla {
            l: (background.l + 0.02).clamp(0.08, 0.20),
            s: 0.0,
            a: 1.0,
            ..background
        };
        (light, dark)
    } else {
        let light = Hsla {
            l: (background.l - 0.24).clamp(0.56, 0.75),
            s: 0.0,
            a: 1.0,
            ..background
        };
        let dark = Hsla {
            l: (background.l - 0.44).clamp(0.38, 0.55),
            s: 0.0,
            a: 1.0,
            ..background
        };
        (light, dark)
    }
}

pub(super) fn paint_rect_outline(rect: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let t = px(1.);
    let x = rect.origin.x;
    let y = rect.origin.y;
    let w = rect.size.width;
    let h = rect.size.height;
    for edge in [
        Bounds::new(point(x, y), size(w, t)),
        Bounds::new(point(x, y + h - t), size(w, t)),
        Bounds::new(point(x, y), size(t, h)),
        Bounds::new(point(x + w - t, y), size(t, h)),
    ] {
        window.paint_quad(fill(edge, color));
    }
}

pub(super) fn paint_selection_handles(
    rect: Bounds<Pixels>,
    primary: Hsla,
    handle_fill: Hsla,
    window: &mut Window,
) {
    paint_rect_outline(rect, primary, window);
    let stem_x = rect.origin.x + rect.size.width * 0.5;
    let stem_top = rect.origin.y - px(ROTATE_STEM_PX);
    window.paint_quad(fill(
        Bounds::new(
            point(stem_x - px(0.5), stem_top),
            size(px(1.), px(ROTATE_STEM_PX)),
        ),
        primary,
    ));
    let rot_size = px(8.);
    let rot_box = Bounds::new(
        point(stem_x - rot_size * 0.5, stem_top - rot_size * 0.5),
        size(rot_size, rot_size),
    );
    window.paint_quad(fill(rot_box, handle_fill));
    paint_rect_outline(rot_box, primary, window);

    let handle_size = px(7.);
    let half = handle_size * 0.5;
    for (cx, cy) in [
        (rect.origin.x, rect.origin.y),
        (rect.right(), rect.origin.y),
        (rect.origin.x, rect.bottom()),
        (rect.right(), rect.bottom()),
    ] {
        let box_bounds = Bounds::new(point(cx - half, cy - half), size(handle_size, handle_size));
        window.paint_quad(fill(box_bounds, handle_fill));
        paint_rect_outline(box_bounds, primary, window);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HandleHit {
    None,
    Rotate,
    Corner(bool),
}

pub(super) fn snap_axis(
    cand_start: f32,
    cand_size: f32,
    siblings: &[WorldBox],
    horizontal: bool,
    threshold: f32,
) -> (f32, Option<f32>) {
    let cand_edges = [
        cand_start,
        cand_start + cand_size * 0.5,
        cand_start + cand_size,
    ];
    let mut best_dist = threshold;
    let mut best_delta = 0.0f32;
    let mut best_guide = None;

    for sib in siblings {
        let (s0, s_size) = if horizontal {
            (sib.x, sib.width)
        } else {
            (sib.y, sib.height)
        };
        let sib_edges = [s0, s0 + s_size * 0.5, s0 + s_size];
        for &ce in &cand_edges {
            for &se in &sib_edges {
                let delta = se - ce;
                let dist = delta.abs();
                if dist < best_dist {
                    best_dist = dist;
                    best_delta = delta;
                    best_guide = Some(se);
                }
            }
        }
    }
    (best_delta, best_guide)
}

pub(super) fn apply_align_op(elements: &mut [WatermarkElement], sizes: &[(f32, f32)], op: AlignOp) {
    if elements.len() < 2 || elements.len() != sizes.len() {
        return;
    }
    let min_x = elements.iter().map(|e| e.x).fold(f32::INFINITY, f32::min);
    let max_right = elements
        .iter()
        .zip(sizes)
        .map(|(e, (w, _))| e.x + w)
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y = elements.iter().map(|e| e.y).fold(f32::INFINITY, f32::min);
    let max_bottom = elements
        .iter()
        .zip(sizes)
        .map(|(e, (_, h))| e.y + h)
        .fold(f32::NEG_INFINITY, f32::max);

    match op {
        AlignOp::Left => {
            for el in elements {
                el.x = min_x.round();
            }
        }
        AlignOp::CenterH => {
            let cx = (min_x + max_right) * 0.5;
            for (el, (w, _)) in elements.iter_mut().zip(sizes) {
                el.x = (cx - w * 0.5).round();
            }
        }
        AlignOp::CenterV => {
            let cy = (min_y + max_bottom) * 0.5;
            for (el, (_, h)) in elements.iter_mut().zip(sizes) {
                el.y = (cy - h * 0.5).round();
            }
        }
        AlignOp::Row => {
            let cy = (min_y + max_bottom) * 0.5;
            let mut order: Vec<usize> = (0..elements.len()).collect();
            order.sort_by(|&a, &b| elements[a].x.total_cmp(&elements[b].x));
            let mut cursor_x = min_x;
            for ix in order {
                let (w, h) = sizes[ix];
                elements[ix].x = cursor_x.round();
                elements[ix].y = (cy - h * 0.5).round();
                cursor_x += w + 12.0;
            }
        }
        AlignOp::Column => {
            let cx = (min_x + max_right) * 0.5;
            let mut order: Vec<usize> = (0..elements.len()).collect();
            order.sort_by(|&a, &b| elements[a].y.total_cmp(&elements[b].y));
            let mut cursor_y = min_y;
            for ix in order {
                let (w, h) = sizes[ix];
                elements[ix].x = (cx - w * 0.5).round();
                elements[ix].y = cursor_y.round();
                cursor_y += h + 10.0;
            }
        }
    }
}

pub(super) fn pinch_zoom(base: f32, delta: f32) -> f32 {
    (base * (1.0 + delta).max(0.01)).clamp(0.25, 4.0)
}

pub(super) fn normalize_angle(mut angle: f32) -> f32 {
    while angle > 180.0 {
        angle -= 360.0;
    }
    while angle < -180.0 {
        angle += 360.0;
    }
    angle
}

pub(super) fn inverse_stamp_delta(
    screen_dx: f32,
    screen_dy: f32,
    zoom: f32,
    stamp_scale: f32,
    rotation_degrees: f32,
) -> (f32, f32) {
    let factor = (zoom * stamp_scale).max(0.01);
    let sx = screen_dx / factor;
    let sy = screen_dy / factor;
    let (sin, cos) = rotation_degrees.to_radians().sin_cos();
    (sx * cos + sy * sin, -sx * sin + sy * cos)
}

