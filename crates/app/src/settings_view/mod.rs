//! The settings window, built on gpui-kit's `Settings` component.

mod capture_page;
mod click_effect;
mod pages;
#[cfg(test)]
mod tests;
mod watermark;

use std::{cell::Cell, rc::Rc};

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    kbd::Kbd,
    setting::{RenderOptions, SelectIndex, Settings},
};
use gpui_kit::{
    App, Context, ElementId, Entity, FocusHandle, IntoElement, Keystroke, Modifiers,
    ParentElement as _, Pixels, Point, Render, SharedString, Styled as _, Subscription, Window,
    div,
    prelude::FluentBuilder as _,
    prelude::{InteractiveElement as _, StatefulInteractiveElement as _},
    px,
};
use snapit_recorder::{ClickEffect, ClickEffectGroup};

use crate::{
    appearance,
    history_store::HistoryStore,
    hotkey::{self, HotkeyAction},
    settings::AppSettings,
};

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
    selected_toolbar_slot: Rc<Cell<Option<usize>>>,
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
            // Closing the window mid-recording must not leave hotkeys suspended.
            if view.recording.take().is_some() {
                hotkey::resume(cx);
            }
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
            selected_toolbar_slot: Rc::new(Cell::new(Some(0))),
            _subscriptions: subscriptions,
        }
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
    options: &RenderOptions,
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

    h_flex()
        .gap_1()
        .child(
            div()
                .id(ElementId::named_usize("hotkey-record", ix))
                .track_focus(&focus)
                .flex()
                .items_center()
                .gap_1()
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
                Button::new(ElementId::named_usize("hotkey-clear", ix))
                    .ghost()
                    .with_size(options.size())
                    .icon(Icon::new(IconName::CircleX))
                    .tooltip(t!("settings.hotkey.clear").to_string())
                    .on_click(move |_, _, cx| {
                        clear_view.update(cx, |view, cx| view.commit(action, String::new(), cx))
                    }),
            )
        })
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                        self.capture_page(),
                        self.watermark_page(cx),
                        self.recording_page(&view),
                        self.ocr_page(),
                        self.history_page(),
                        self.about_page(),
                    ]),
            )
    }
}

