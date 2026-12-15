//! The settings window, built on gpui-kit's `Settings` component.

mod capture_page;
mod click_effect;
mod pages;
#[cfg(test)]
mod tests;
mod toolbar_editor;
mod watermark;

use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    color_picker::{ColorPickerEvent, ColorPickerState},
    h_flex,
    kbd::Kbd,
    setting::{RenderOptions, SelectIndex, Settings},
    slider::{SliderEvent, SliderState, SliderValue},
};
use gpui_kit::{
    App, AppContext as _, AsyncApp, Context, ElementId, Entity, FocusHandle, Hsla, IntoElement,
    Keystroke, Modifiers, MouseButton, ParentElement as _, Pixels, Point, Render, SharedString,
    Styled as _, Subscription, WeakEntity, Window, div,
    prelude::FluentBuilder as _,
    prelude::{InteractiveElement as _, StatefulInteractiveElement as _},
    px, rgb,
};
use snapit_recorder::{ClickEffect, ClickEffectGroup};
use snapit_store::{AnnotationStyle, AnnotationTool};

use crate::{
    annotate::Tool,
    appearance, capture_toolbar,
    history_store::HistoryStore,
    hotkey::{self, HotkeyAction},
    settings::AppSettings,
};

const STYLE_PERSIST_DELAY: Duration = Duration::from_millis(250);

pub use self::pages::ocr_languages;
pub(crate) use self::watermark::{
    build_watermark_preview_scaled, import_watermark_image, import_watermark_image_bytes,
    preview_margin_axes, watermark_preview_size,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub enum SettingsPage {
    #[default]
    General = 0,
    Hotkeys = 1,
    Capture = 2,
    Watermark = 3,
    Recording = 4,
    Ocr = 5,
    History = 6,
    About = 7,
}

impl SettingsPage {
    pub const fn index(self) -> usize {
        self as usize
    }
}

pub struct SettingsView {
    hotkey_focus: [FocusHandle; HotkeyAction::COUNT],
    /// The action whose field is waiting for keys.
    recording: Option<HotkeyAction>,
    /// Modifiers held right now, shown live while recording.
    held_modifiers: Modifiers,
    hotkey_errors: [Option<SharedString>; HotkeyAction::COUNT],
    click_effect_group: ClickEffectGroup,
    click_preview_trigger: Option<(ClickEffect, u64, Point<Pixels>)>,
    initial_page: SettingsPage,
    selection_epoch: u64,
    preview_tool: Tool,
    preview_style_open: bool,
    preview_more_open: bool,
    preview_color_picker: Entity<ColorPickerState>,
    preview_size_sliders: Vec<Entity<SliderState>>,
    preview_color_shown: u32,
    preview_size_shown: [f32; AnnotationTool::ALL.len()],
    preview_style_dirty: bool,
    preview_persist_generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new_with_page(
        initial_page: SettingsPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hotkey_focus = HotkeyAction::ALL.map(|_| cx.focus_handle());
        let mut subscriptions = vec![
            cx.observe_global::<AppSettings>(|_, cx| cx.notify()),
            cx.observe(&HistoryStore::global(cx), |_, _, cx| cx.notify()),
            appearance::follow_system_theme(window),
        ];

        // Keys must be caught before the keymap so ⌘Q, ⌘, and friends do not fire
        // while a combination is being recorded.
        let view = cx.entity();
        subscriptions.push(cx.intercept_keystrokes({
            let view = view.clone();
            move |event, window, cx| {
                let (action, focused) = {
                    let this = view.read(cx);
                    let Some(action) = this.recording else {
                        return;
                    };
                    (
                        action,
                        this.hotkey_focus[action as usize].is_focused(window),
                    )
                };
                if !focused || event.keystroke.is_modifier_key() {
                    return;
                }
                let stroke = event.keystroke.clone();
                view.update(cx, |view, cx| view.record(action, &stroke, cx));
                cx.stop_propagation();
            }
        }));
        subscriptions.push(cx.observe_release(&view, |view, _, cx| {
            // Closing the window mid-recording must not leave hotkeys suspended,
            // and pending annotation style edits must be flushed to disk.
            if view.recording.take().is_some() {
                hotkey::resume(cx);
            }
            view.flush_preview_style_persist(cx);
        }));
        for (ix, focus) in hotkey_focus.iter().enumerate() {
            subscriptions.push(window.on_focus_out(focus, cx, {
                let view = view.clone();
                move |_, _, cx| {
                    view.update(cx, |view, cx| {
                        view.stop_recording(HotkeyAction::ALL[ix], cx)
                    })
                }
            }));
        }

        let preview_tool = Tool::Rect;
        let annotations = AppSettings::get(cx).annotations.clone();
        let preview_color = annotations.get(preview_tool.key()).color;
        let preview_color_picker = cx.new(|cx| {
            ColorPickerState::new(window, cx).default_value(Hsla::from(rgb(preview_color)))
        });
        subscriptions.push(cx.subscribe(
            &preview_color_picker,
            |this, _, event: &ColorPickerEvent, cx| {
                let ColorPickerEvent::Change(Some(color)) = event else {
                    return;
                };
                let rgb_color = capture_toolbar::color_to_rgb(*color);
                if this.preview_color_shown == rgb_color {
                    return;
                }
                this.preview_color_shown = rgb_color;
                this.preview_style_dirty = true;
                this.schedule_preview_style_persist(cx);
                cx.notify();
            },
        ));
        let mut preview_size_sliders = Vec::with_capacity(AnnotationTool::ALL.len());
        let mut preview_size_shown = [0.0; AnnotationTool::ALL.len()];
        for (ix, key) in AnnotationTool::ALL.into_iter().enumerate() {
            let (min, max) = key.size_range();
            let value = annotations.get(key).size as f32;
            preview_size_shown[ix] = value;
            let state = cx.new(|_| {
                SliderState::new()
                    .min(min as f32)
                    .max(max as f32)
                    .step(1.)
                    .default_value(value)
            });
            subscriptions.push(cx.subscribe(&state, move |this, _, event: &SliderEvent, cx| {
                let (value, release) = match event {
                    SliderEvent::Change(SliderValue::Single(value)) => (*value, false),
                    SliderEvent::Release(SliderValue::Single(value)) => (*value, true),
                    _ => return,
                };
                if this.preview_tool.style_index() != ix {
                    return;
                }
                this.preview_size_shown[ix] = value;
                this.preview_style_dirty = true;
                if release {
                    this.flush_preview_style_persist(cx);
                } else {
                    this.schedule_preview_style_persist(cx);
                }
                cx.notify();
            }));
            preview_size_sliders.push(state);
        }

        let click_effect =
            ClickEffect::parse(&AppSettings::get(cx).recording.click_effect).unwrap_or_default();
        Self {
            hotkey_focus,
            recording: None,
            held_modifiers: Modifiers::none(),
            hotkey_errors: Default::default(),
            click_effect_group: click_effect.group(),
            click_preview_trigger: None,
            initial_page,
            selection_epoch: 0,
            preview_tool,
            preview_style_open: false,
            preview_more_open: false,
            preview_color_picker,
            preview_size_sliders,
            preview_color_shown: preview_color,
            preview_size_shown,
            preview_style_dirty: false,
            preview_persist_generation: 0,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn select_preview_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        if self.preview_tool == tool {
            self.preview_style_open = !self.preview_style_open;
        } else {
            self.flush_preview_style_persist(cx);
            self.preview_tool = tool;
            self.preview_style_open = true;
        }
        cx.notify();
    }

    fn sync_preview_style_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview_style_dirty {
            return;
        }
        let style = AppSettings::get(cx)
            .annotations
            .get(self.preview_tool.key());
        let ix = self.preview_tool.style_index();
        if self.preview_color_shown != style.color {
            self.preview_color_shown = style.color;
            let color = Hsla::from(rgb(style.color));
            self.preview_color_picker
                .update(cx, |state, cx| state.set_value(color, window, cx));
        }
        let target_size = style.size as f32;
        if self.preview_size_shown[ix] != target_size {
            self.preview_size_shown[ix] = target_size;
            self.preview_size_sliders[ix].update(cx, |state, cx| {
                state.set_value(target_size, window, cx);
            });
        }
    }

    fn schedule_preview_style_persist(&mut self, cx: &mut Context<Self>) {
        self.preview_persist_generation = self.preview_persist_generation.wrapping_add(1);
        let generation = self.preview_persist_generation;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(STYLE_PERSIST_DELAY).await;
            this.update(cx, |this, cx| {
                if this.preview_persist_generation == generation {
                    this.flush_preview_style_persist(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn flush_preview_style_persist(&mut self, cx: &mut Context<Self>) {
        self.preview_persist_generation = self.preview_persist_generation.wrapping_add(1);
        if !self.preview_style_dirty {
            return;
        }
        self.preview_style_dirty = false;
        let key = self.preview_tool.key();
        let ix = self.preview_tool.style_index();
        let style = AnnotationStyle {
            color: self.preview_color_shown,
            size: self.preview_size_shown[ix].round() as u32,
        };
        AppSettings::update(cx, |config| {
            config.annotations.set(key, style);
        });
    }

    pub fn select_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        self.initial_page = page;
        self.selection_epoch = self.selection_epoch.wrapping_add(1);
        cx.notify();
    }

    fn toggle_recording(
        &mut self,
        action: HotkeyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recording == Some(action) {
            self.stop_recording(action, cx);
            return;
        }
        self.recording = Some(action);
        self.held_modifiers = Modifiers::none();
        self.hotkey_errors[action as usize] = None;
        hotkey::suspend(cx);
        self.hotkey_focus[action as usize].focus(window, cx);
        cx.notify();
    }

    fn stop_recording(&mut self, action: HotkeyAction, cx: &mut Context<Self>) {
        if self.recording != Some(action) {
            return;
        }
        self.recording = None;
        self.held_modifiers = Modifiers::none();
        hotkey::resume(cx);
        cx.notify();
    }

    fn held_modifiers_changed(
        &mut self,
        action: HotkeyAction,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        if self.recording != Some(action) {
            return;
        }
        self.held_modifiers = modifiers;
        cx.notify();
    }

    fn record(&mut self, action: HotkeyAction, stroke: &Keystroke, cx: &mut Context<Self>) {
        let plain = !stroke.modifiers.modified();
        if plain && stroke.key == "escape" {
            self.stop_recording(action, cx);
            return;
        }
        if plain && matches!(stroke.key.as_str(), "backspace" | "delete") {
            self.commit(action, String::new(), cx);
            return;
        }
        match hotkey::from_keystroke(stroke) {
            Ok(binding) => self.commit(action, binding, cx),
            Err(err) => {
                self.hotkey_errors[action as usize] = Some(err.into());
                self.held_modifiers = stroke.modifiers;
                cx.notify();
            }
        }
    }

    fn commit(&mut self, action: HotkeyAction, binding: String, cx: &mut Context<Self>) {
        let ix = action as usize;
        let mut candidate = AppSettings::get(cx).hotkeys.clone();
        action.set_binding(&mut candidate, binding);
        match hotkey::check(action, &candidate) {
            Ok(_) => {
                self.hotkey_errors[ix] = None;
                self.recording = None;
                self.held_modifiers = Modifiers::none();
                AppSettings::update(cx, |config| config.hotkeys = candidate);
                hotkey::resume(cx);
                cx.notify();
            }
            Err(err) => {
                self.hotkey_errors[ix] = Some(err.into());
                cx.notify();
            }
        }
    }

    pub(super) fn hotkey_description(&self, action: HotkeyAction, cx: &App) -> String {
        let ix = action as usize;
        if let Some(err) = &self.hotkey_errors[ix] {
            return format!("⚠ {err}");
        }
        if self.recording == Some(action) {
            return if cfg!(target_os = "macos") {
                t!("settings.hotkey.record_hint.macos").to_string()
            } else {
                t!("settings.hotkey.record_hint.other").to_string()
            };
        }
        if let Some(reason) = hotkey::unavailable_reason(cx) {
            return format!("⚠ {reason}");
        }
        if let Some(err) = hotkey::error(action, cx) {
            return format!("⚠ {err}");
        }
        if action
            .binding(&AppSettings::get(cx).hotkeys)
            .trim()
            .is_empty()
        {
            return t!("settings.hotkey.disabled").to_string();
        }
        t!("settings.hotkey.idle").to_string()
    }

}

/// Records a shortcut by pressing it; `Kbd` renders the caps for this platform.
pub(super) fn hotkey_recorder(
    view: &Entity<SettingsView>,
    action: HotkeyAction,
    _options: &RenderOptions,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let ix = action as usize;
    let (recording, held, error, focus, binding) = {
        let this = view.read(cx);
        (
            this.recording == Some(action),
            this.held_modifiers,
            this.hotkey_errors[ix].is_some(),
            this.hotkey_focus[ix].clone(),
            action.binding(&AppSettings::get(cx).hotkeys).to_string(),
        )
    };
    let caps = if recording {
        hotkey::modifier_caps(held)
    } else {
        hotkey::caps(&binding)
    };
    let theme = cx.theme();
    let click_view = view.clone();
    let keys_view = view.clone();
    let clear_view = view.clone();
    let group_name: SharedString = format!("hotkey-recorder-{ix}").into();

    div()
        .id(ElementId::named_usize("hotkey-record", ix))
        .group(group_name.clone())
        .track_focus(&focus)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .h(px(32.))
        .min_w(px(150.))
        .px_2()
        .rounded_md()
        .border_1()
        .border_color(match (error, recording) {
            (true, _) => theme.danger,
            (false, true) => theme.ring,
            (false, false) => theme.border,
        })
        .bg(if recording {
            theme.selection
        } else {
            theme.background
        })
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            click_view.update(cx, |view, cx| view.toggle_recording(action, window, cx))
        })
        .on_modifiers_changed(move |event, _, cx| {
            let modifiers = event.modifiers;
            keys_view.update(cx, |view, cx| {
                view.held_modifiers_changed(action, modifiers, cx)
            })
        })
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .when(caps.is_empty(), |this| {
                    this.child(div().text_sm().text_color(theme.muted_foreground).child(
                        if recording {
                            t!("settings.hotkey.recording").to_string()
                        } else {
                            t!("settings.hotkey.unset").to_string()
                        },
                    ))
                })
                .children(caps.into_iter().map(|stroke| Kbd::new(stroke).outline())),
        )
        .when(!recording && !binding.trim().is_empty(), |this| {
            this.child(
                div()
                    .opacity(0.0)
                    .group_hover(group_name, |s| s.opacity(1.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new(ElementId::named_usize("hotkey-clear", ix))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::CircleX))
                            .tooltip(t!("settings.hotkey.clear").to_string())
                            .on_click(move |_, _, cx| {
                                clear_view
                                    .update(cx, |view, cx| view.commit(action, String::new(), cx))
                            }),
                    ),
            )
        })
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_preview_style_controls(window, cx);
        let view = cx.entity();
        div()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                Settings::new(("snapit-settings", self.selection_epoch))
                    .default_selected_index(SelectIndex {
                        page_ix: self.initial_page.index(),
                        group_ix: None,
                    })
                    .sidebar_width(px(180.))
                    .pages([
                        self.general_page(),
                        self.hotkey_page(&view, cx),
                        self.capture_page(&view),
                        self.watermark_page(cx),
                        self.recording_page(&view),
                        self.ocr_page(),
                        self.history_page(),
                        self.about_page(),
                    ]),
            )
    }
}

