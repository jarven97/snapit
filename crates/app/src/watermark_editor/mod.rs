use std::{
    cell::Cell,
    collections::BTreeSet,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::AppContext as _;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, IndexPath, Selectable as _, Sizable as _,
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    h_flex,
    input::{AnyInputState, Input, InputEvent, InputState, NumberInput, Textarea, TextareaState},
    label::Label,
    scroll::ScrollableElement as _,
    searchable_list::SearchableVec,
    select::{Select, SelectEvent, SelectState},
    slider::{Slider, SliderEvent, SliderState, SliderValue},
    switch::Switch,
    tab::{Tab, TabBar},
    toolbar::Toolbar,
    v_flex,
};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AsyncApp, Bounds, ClipboardEntry, Context, CursorStyle,
    DisplayId, ElementId, Entity, ExternalPaths, FocusHandle, Hsla, InteractiveElement as _,
    IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    ParentElement as _, PathPromptOptions, PinchEvent, Pixels, Point, Render, RenderImage,
    ScrollEvent, SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    Subscription, Task, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions, actions,
    canvas, container_query, div, fill, img, point, prelude::FluentBuilder as _, px, rgb, size,
};
use snapit_capture::ElementBounds;
use snapit_store::{
    WatermarkConfig, WatermarkElement, WatermarkKind, WatermarkPlacement, WatermarkPreset,
    WatermarkTarget,
};

use crate::{appearance, controller::Controller, settings::AppSettings};

const CONTEXT: &str = "SnapItWatermarkEditor";
const PREVIEW_SCALE: f32 = 2.0;
const CHECKER_TILE_PX: f32 = 12.0;
const HIT_SLOP_PX: f32 = 4.0;
const HANDLE_HIT_RADIUS_PX: f32 = 8.0;
const ROTATE_STEM_PX: f32 = 18.0;
const SNAP_THRESHOLD_PX: f32 = 5.0;
const MAX_UNDO_STEPS: usize = 50;
const TEMPLATE_VARIABLES: [&str; 4] = ["{date}", "{time}", "{datetime}", "{year}"];

actions!(
    snapit_watermark_editor,
    [
        DeleteElement,
        DuplicateElement,
        UndoEdit,
        RedoEdit,
        PasteImage,
        NudgeUp,
        NudgeDown,
        NudgeLeft,
        NudgeRight,
        NudgeUpFast,
        NudgeDownFast,
        NudgeLeftFast,
        NudgeRightFast,
        CloseEditor
    ]
);


mod canvas;
mod elements;
mod render_canvas;
mod render_inspector;
mod render_layout;
mod state;
mod types;
#[cfg(test)]
mod tests;

pub(crate) use types::{
    WatermarkChoice, WatermarkStarter, placement_label, template_choices,
};
use types::*;

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", DeleteElement, Some(CONTEXT)),
        KeyBinding::new("delete", DeleteElement, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("d"), DuplicateElement, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("z"), UndoEdit, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("shift-z"), RedoEdit, Some(CONTEXT)),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-y", RedoEdit, Some(CONTEXT)),
        KeyBinding::new(crate::shortcut!("v"), PasteImage, Some(CONTEXT)),
        KeyBinding::new("up", NudgeUp, Some(CONTEXT)),
        KeyBinding::new("down", NudgeDown, Some(CONTEXT)),
        KeyBinding::new("left", NudgeLeft, Some(CONTEXT)),
        KeyBinding::new("right", NudgeRight, Some(CONTEXT)),
        KeyBinding::new("shift-up", NudgeUpFast, Some(CONTEXT)),
        KeyBinding::new("shift-down", NudgeDownFast, Some(CONTEXT)),
        KeyBinding::new("shift-left", NudgeLeftFast, Some(CONTEXT)),
        KeyBinding::new("shift-right", NudgeRightFast, Some(CONTEXT)),
        KeyBinding::new("escape", CloseEditor, Some(CONTEXT)),
    ]);
}


pub(crate) struct WatermarkEditor {
    window_handle: AnyWindowHandle,
    target: WatermarkTarget,
    template_id: Option<String>,
    fallback_name: String,
    name_input: Entity<InputState>,
    name_error: Option<String>,
    template_select: Entity<SelectState<SearchableVec<WatermarkChoice>>>,
    last_template_choices: Vec<WatermarkChoice>,
    preset: WatermarkPreset,
    undo_stack: Vec<WatermarkPreset>,
    redo_stack: Vec<WatermarkPreset>,
    slider_undo_snapshot: Option<WatermarkPreset>,
    selected_id: Option<String>,
    canvas_focus: FocusHandle,
    text_input: Entity<TextareaState>,
    text_focus: FocusHandle,
    color: Entity<ColorPickerState>,
    stroke_color: Entity<ColorPickerState>,
    background_color: Entity<ColorPickerState>,
    sliders: [Entity<SliderState>; 5],
    number_inputs: [Entity<InputState>; 9],
    shown_numbers: [f64; 9],
    syncing_controls: bool,
    mode: EditorMode,
    zoom_override: Option<f32>,
    preview: Option<StampPreview>,
    preview_revision: u64,
    requested_preview_revision: u64,
    preview_pending: bool,
    preview_error: Option<String>,
    preview_worker_running: bool,
    preview_task: Option<Task<()>>,
    layout_preview: Option<Arc<RenderImage>>,
    layout_preview_revision: u64,
    requested_layout_preview_revision: u64,
    layout_preview_error: Option<String>,
    layout_preview_worker_running: bool,
    layout_preview_task: Option<Task<()>>,
    layout_drag: Option<LayoutPreviewDrag>,
    pending_assets: PendingWatermarkAssets,
    preview_layout: Rc<Cell<Option<PreviewLayout>>>,
    gesture: Option<CanvasGesture>,
    snap_guides: Vec<SnapGuide>,
    hover_cursor: CursorStyle,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl WatermarkEditor {
    fn new(
        target: WatermarkTarget,
        template_id: Option<String>,
        fallback_name: String,
        preset: WatermarkPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selected_id = preset.elements.first().map(|el| el.id.clone());
        let first_text = preset.elements.first().map(|el| &el.text);
        let initial_text = first_text
            .map(|text| text.content.clone())
            .unwrap_or_default();
        let initial_color = first_text.map_or(0xFF_FF_FF, |text| text.color);
        let initial_stroke_color = first_text.map_or(0x00_00_00, |text| text.stroke_color);
        let initial_bg_color = first_text.map_or(0x0F_17_2A, |text| text.background_color);

        let canvas_focus = cx.focus_handle();
        let text_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(initial_text)
                .placeholder(t!("settings.watermark.text_content").to_string())
        });
        let text_focus = AnyInputState::Textarea(text_input.clone()).focus_handle(cx);
        let text_subscription = cx.subscribe(&text_input, |this, input, event, cx| {
            if this.syncing_controls || !matches!(event, InputEvent::Change) {
                return;
            }
            let value = input.read(cx).value().to_string();
            let changed = this
                .selected_element()
                .is_some_and(|el| el.kind == WatermarkKind::Text && el.text.content != value);
            if changed {
                this.push_undo_snapshot();
                if let Some(element) = this.selected_element_mut() {
                    element.text.content = value;
                }
                this.error = None;
                this.refresh_preview(cx);
            }
        });

        let color = cx.new(|cx| {
            ColorPickerState::new(window, cx).default_value(Hsla::from(rgb(initial_color)))
        });
        let color_subscription = cx.subscribe(&color, |this, _, event, cx| {
            if this.syncing_controls {
                return;
            }
            let ColorPickerEvent::Change(Some(color)) = event else {
                return;
            };
            let rgb_value = color_to_rgb(*color);
            let changed = this
                .selected_element()
                .is_some_and(|el| el.kind == WatermarkKind::Text && el.text.color != rgb_value);
            if changed {
                this.push_undo_snapshot();
                if let Some(element) = this.selected_element_mut() {
                    element.text.color = rgb_value;
                }
                this.refresh_preview(cx);
            }
        });

        let stroke_color = cx.new(|cx| {
            ColorPickerState::new(window, cx).default_value(Hsla::from(rgb(initial_stroke_color)))
        });
        let stroke_color_subscription = cx.subscribe(&stroke_color, |this, _, event, cx| {
            if this.syncing_controls {
                return;
            }
            let ColorPickerEvent::Change(Some(color)) = event else {
                return;
            };
            let rgb_value = color_to_rgb(*color);
            let changed = this.selected_element().is_some_and(|el| {
                el.kind == WatermarkKind::Text && el.text.stroke_color != rgb_value
            });
            if changed {
                this.push_undo_snapshot();
                if let Some(element) = this.selected_element_mut() {
                    element.text.stroke_color = rgb_value;
                }
                this.refresh_preview(cx);
            }
        });

        let background_color = cx.new(|cx| {
            ColorPickerState::new(window, cx).default_value(Hsla::from(rgb(initial_bg_color)))
        });
        let background_color_subscription =
            cx.subscribe(&background_color, |this, _, event, cx| {
                if this.syncing_controls {
                    return;
                }
                let ColorPickerEvent::Change(Some(color)) = event else {
                    return;
                };
                let rgb_value = color_to_rgb(*color);
                let changed = this.selected_element().is_some_and(|el| {
                    el.kind == WatermarkKind::Text && el.text.background_color != rgb_value
                });
                if changed {
                    this.push_undo_snapshot();
                    if let Some(element) = this.selected_element_mut() {
                        element.text.background_color = rgb_value;
                    }
                    this.refresh_preview(cx);
                }
            });

        let sliders = std::array::from_fn(|index| {
            let field = SLIDER_FIELDS[index];
            let (min, max, step) = slider_range(field);
            let default_value = match field {
                SliderField::Rotation => preset
                    .elements
                    .first()
                    .map_or(preset.rotation_degrees, |el| el.rotation_degrees),
                SliderField::Scale => preset.scale,
                SliderField::Opacity => preset.elements.first().map_or(0.65, |el| el.opacity),
                SliderField::BackgroundOpacity => first_text.map_or(0.55, |t| t.background_opacity),
                SliderField::CornerRadius => preset
                    .elements
                    .first()
                    .map_or(0.0, |el| el.image.corner_radius),
            };
            cx.new(|_| {
                SliderState::new()
                    .min(min)
                    .max(max)
                    .step(step)
                    .default_value(default_value)
            })
        });

        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(fallback_name.clone())
                .placeholder(t!("settings.watermark.template.name").to_string())
        });
        let name_subscription = cx.subscribe(&name_input, |this, input, event, cx| {
            if this.syncing_controls || !matches!(event, InputEvent::Change) {
                return;
            }
            this.fallback_name = input.read(cx).value().to_string();
            this.name_error = None;
            cx.notify();
        });

        let choices = template_choices(&AppSettings::get(cx).watermark);
        let selected_index = template_id
            .as_deref()
            .and_then(|id| choices.iter().position(|choice| choice.value == id))
            .map(|index| IndexPath::default().row(index));
        let template_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::from(choices.clone()),
                selected_index,
                window,
                cx,
            )
            .searchable(true)
        });
        let template_subscription = cx.subscribe_in(
            &template_select,
            window,
            |this, _, event: &SelectEvent<SearchableVec<WatermarkChoice>>, window, cx| {
                let SelectEvent::Confirm(Some(id)) = event else {
                    return;
                };
                if this.template_id.as_deref() == Some(id.as_str()) {
                    return;
                }
                this.confirm_discard(window, cx, TemplateAction::Load(id.clone()));
            },
        );

        let mut subscriptions = vec![
            appearance::follow_system_theme(window),
            text_subscription,
            color_subscription,
            stroke_color_subscription,
            background_color_subscription,
            name_subscription,
            template_subscription,
        ];
        for (index, state) in sliders.iter().enumerate() {
            let field = SLIDER_FIELDS[index];
            subscriptions.push(cx.subscribe(state, move |this, _, event, cx| {
                if this.syncing_controls {
                    return;
                }
                match event {
                    SliderEvent::Change(SliderValue::Single(value)) => {
                        if this.slider_undo_snapshot.is_none() {
                            this.slider_undo_snapshot = Some(this.preset.clone());
                        }
                        this.set_slider(field, *value);
                        this.refresh_preview(cx);
                    }
                    SliderEvent::Release(SliderValue::Single(value)) => {
                        let start = this
                            .slider_undo_snapshot
                            .take()
                            .unwrap_or_else(|| this.preset.clone());
                        this.set_slider(field, *value);
                        if this.preset != start {
                            this.push_specific_undo(start);
                        }
                        this.refresh_preview(cx);
                    }
                    _ => {}
                }
            }));
        }

        let shown_numbers = [
            24.0,
            120.0,
            0.0,
            0.0,
            0.0,
            preset.margin_x as f64,
            preset.margin_y as f64,
            preset.tile_spacing_x as f64,
            preset.tile_spacing_y as f64,
        ];
        let number_inputs = std::array::from_fn(|index| {
            let field = NUMBER_FIELDS[index];
            let (min, max, step) = number_range(field);
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(shown_numbers[index].to_string())
                    .step(step)
                    .min(min)
                    .max(max)
            });
            subscriptions.push(cx.subscribe(&input, move |this, input, event, cx| {
                if this.syncing_controls || !matches!(event, InputEvent::Change) {
                    return;
                }
                let text = input.read(cx).value();
                if text == format_number(this.shown_numbers[index]) {
                    return;
                }
                let Ok(parsed) = text.parse::<f64>() else {
                    return;
                };
                if !parsed.is_finite() {
                    return;
                }
                let parsed = parsed.clamp(min, max);
                this.push_undo_snapshot();
                this.set_number(field, parsed);
                this.shown_numbers[index] = parsed;
                if field.is_layout() {
                    this.refresh_layout_preview(cx);
                } else {
                    this.refresh_preview(cx);
                }
            }));
            input
        });

        let mut editor = Self {
            window_handle: window.window_handle(),
            target,
            template_id,
            fallback_name,
            name_input,
            name_error: None,
            template_select,
            last_template_choices: choices,
            preset,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            slider_undo_snapshot: None,
            selected_id,
            canvas_focus,
            text_input,
            text_focus,
            color,
            stroke_color,
            background_color,
            sliders,
            number_inputs,
            shown_numbers,
            syncing_controls: false,
            mode: EditorMode::Design,
            zoom_override: None,
            preview: None,
            preview_revision: 0,
            requested_preview_revision: 0,
            preview_pending: false,
            preview_error: None,
            preview_worker_running: false,
            preview_task: None,
            layout_preview: None,
            layout_preview_revision: 0,
            requested_layout_preview_revision: 0,
            layout_preview_error: None,
            layout_preview_worker_running: false,
            layout_preview_task: None,
            layout_drag: None,
            pending_assets: PendingWatermarkAssets::new(&AppSettings::get(cx).watermark),
            preview_layout: Rc::new(Cell::new(None)),
            gesture: None,
            snap_guides: Vec::new(),
            hover_cursor: CursorStyle::Arrow,
            error: None,
            _subscriptions: subscriptions,
        };
        editor.sync_controls(window, cx);
        editor.refresh_preview(cx);
        editor.canvas_focus.focus(window, cx);
        editor
    }

}

impl Render for WatermarkEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let can_save = self.can_save();
        let editor = cx.entity();

        let choices = template_choices(&AppSettings::get(cx).watermark);
        let selected_value = self.template_id.clone().unwrap_or_default();
        self.template_select.update(cx, |state, cx| {
            if choices != self.last_template_choices {
                self.last_template_choices = choices.clone();
                state.set_items(choices.into(), window, cx);
            }
            if state.selected_value() != Some(&selected_value) {
                state.set_selected_value(&selected_value, window, cx);
            }
        });
        let can_delete = self
            .template_id
            .as_deref()
            .is_some_and(|id| id != WatermarkConfig::DEFAULT_TEMPLATE_ID);

        let template_bar = h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(Label::new(
                t!("settings.watermark.editor.template").to_string(),
            ))
            .child(div().w(px(190.)).child(Select::new(&self.template_select)))
            .child(div().w(px(170.)).child(Input::new(&self.name_input)))
            .children(
                self.name_error
                    .clone()
                    .map(|error| div().text_sm().text_color(cx.theme().danger).child(error)),
            )
            .child(
                Button::new("watermark-template-new")
                    .small()
                    .label(t!("settings.watermark.template.new").to_string())
                    .on_click({
                        let editor = editor.clone();
                        move |_, window, cx| {
                            editor.update(cx, |this, cx| {
                                this.confirm_discard(window, cx, TemplateAction::New);
                            });
                        }
                    }),
            )
            .child(
                Button::new("watermark-template-duplicate")
                    .small()
                    .label(t!("settings.watermark.template.duplicate").to_string())
                    .on_click({
                        let editor = editor.clone();
                        move |_, window, cx| {
                            editor.update(cx, |this, cx| {
                                this.confirm_discard(window, cx, TemplateAction::Duplicate);
                            });
                        }
                    }),
            )
            .child(
                Button::new("watermark-template-delete")
                    .small()
                    .label(t!("settings.watermark.template.delete").to_string())
                    .disabled(!can_delete)
                    .on_click({
                        let editor = editor.clone();
                        move |_, window, cx| {
                            editor.update(cx, |this, cx| this.confirm_delete(window, cx));
                        }
                    }),
            );

        let selected_mode_ix = match self.mode {
            EditorMode::Design => 0,
            EditorMode::Layout => 1,
        };
        let mode_tabs = TabBar::new("watermark-editor-mode")
            .segmented()
            .selected_index(selected_mode_ix)
            .children([
                Tab::new().label(t!("settings.watermark.editor.mode.design").to_string()),
                Tab::new().label(t!("settings.watermark.editor.mode.layout").to_string()),
            ])
            .on_click(move |ix, window, cx| {
                let next = match *ix {
                    0 => EditorMode::Design,
                    1 => EditorMode::Layout,
                    _ => return,
                };
                editor.update(cx, |this, cx| this.set_mode(next, window, cx));
            });

        v_flex()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(template_bar)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(mode_tabs)
                    .child(match self.mode {
                        EditorMode::Design => self.render_toolbar(cx),
                        EditorMode::Layout => self.render_layout_toolbar(cx),
                    }),
            )
            .child(match self.mode {
                EditorMode::Design => h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_layers_pane(cx))
                    .child(self.render_center_pane(cx))
                    .child(self.render_inspector(cx)),
                EditorMode::Layout => h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_layout_preview_pane(cx))
                    .child(self.render_layout_inspector(cx)),
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("watermark-editor-cancel")
                            .label(t!("settings.watermark.editor.cancel").to_string())
                            .on_click(|_, window, _| crate::overlay::close_window(window)),
                    )
                    .child(
                        Button::new("watermark-editor-save")
                            .label(t!("settings.watermark.editor.save").to_string())
                            .primary()
                            .disabled(!can_save)
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.save(window, cx) {
                                    crate::overlay::close_window(window);
                                }
                            })),
                    ),
            )
    }
}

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
        cx.new(|cx| WatermarkEditor::new(target, template_id, fallback_name, preset, window, cx))
    });
    cx.spawn(async move |_| Ok(task.await?.0))
}

