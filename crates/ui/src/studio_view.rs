//! Shared SnapIt Studio workbench view mountable in desktop or web shells.
//!
//! Embeds the real shared GPUI panels from `snapit-ui`:
//! - **Studio**: capture mode launchers (Screenshot / Scroll / Record GIF) + pinned gallery
//! - **History**: shared [`HistoryView`]
//! - **Editor**: shared [`ImageEditorView`] (tile canvas, 2D crop, 7 annotation tools)
//! - **Settings**: shared [`SettingsView`]
//! - **Watermark**: shared [`WatermarkEditor`]

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    Context, Entity, ImageSource, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Window, div, hsla, img, prelude::FluentBuilder as _, px, rgb,
};
use snapit_core::RgbaImage;
use snapit_platform::{ExportFormat, SnapItHost};
use snapit_store::WatermarkTarget;

use crate::{
    history_view::HistoryView,
    image_editor::ImageEditorView,
    overlay_view::CaptureMode,
    pin_view::PinnedCard,
    settings_view::SettingsView,
    studio_panels::{
        StudioPanelRequest, StudioState, StudioTab, build_history_view, build_image_editor,
        build_settings_view, build_watermark_editor, synthesize_sample_editor_image,
    },
    watermark_editor::WatermarkEditor,
};

type StartModeCallback = Arc<dyn Fn(CaptureMode, &mut Window, &mut gpui_kit::App) + Send + Sync>;

/// SnapIt Studio view: mode launcher plus shared History, Image Editor,
/// Settings, and Watermark Editor panels, completely decoupled from OS backends.
pub struct SnapItStudioView {
    host: Arc<dyn SnapItHost>,
    on_start_mode: StartModeCallback,
    pinned_cards: Vec<PinnedCard>,
    state: Rc<RefCell<StudioState>>,
    active_tab: StudioTab,
    history_view: Option<Entity<HistoryView>>,
    settings_view: Option<Entity<SettingsView>>,
    watermark_editor: Option<Entity<WatermarkEditor>>,
    image_editor: Option<Entity<ImageEditorView>>,
}

impl SnapItStudioView {
    pub fn new(
        host: Arc<dyn SnapItHost>,
        on_start_mode: impl Fn(CaptureMode, &mut Window, &mut gpui_kit::App) + Send + Sync + 'static,
    ) -> Self {
        Self {
            host,
            on_start_mode: Arc::new(on_start_mode),
            pinned_cards: Vec::new(),
            state: Rc::new(RefCell::new(StudioState::default())),
            active_tab: StudioTab::Studio,
            history_view: None,
            settings_view: None,
            watermark_editor: None,
            image_editor: None,
        }
    }

    pub fn sync_pins(&mut self, pins: Vec<PinnedCard>) {
        self.state.borrow_mut().record_pins(&pins);
        self.pinned_cards = pins;
    }

    fn export_pin_png(&mut self, card: &PinnedCard) {
        let msg = match snapit_core::encode_png(&card.rgba) {
            Ok(bytes) => {
                let filename = format!("snapit-pin-{}.png", card.id);
                match self.host.export_bytes(&filename, ExportFormat::Png, &bytes) {
                    Ok(msg) => msg,
                    Err(err) => err.to_string(),
                }
            }
            Err(err) => format!("PNG encode error: {err}"),
        };
        self.state.borrow_mut().last_message = Some(msg.into());
    }

    fn notify_hook(&self, cx: &mut Context<Self>) -> Rc<dyn Fn(&mut gpui_kit::App)> {
        let weak = cx.entity().downgrade();
        Rc::new(move |cx| {
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
    }

    fn open_editor_with(
        &mut self,
        rgba: Arc<RgbaImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let notify = self.notify_hook(cx);
        let editor = build_image_editor(
            Rc::clone(&self.state),
            Arc::clone(&self.host),
            notify,
            rgba,
            window,
            cx,
        );
        self.image_editor = Some(editor);
        self.active_tab = StudioTab::Editor;
        cx.notify();
    }

    fn switch_tab(&mut self, tab: StudioTab, window: &mut Window, cx: &mut Context<Self>) {
        let notify = self.notify_hook(cx);
        match tab {
            StudioTab::Studio => {}
            StudioTab::History => {
                if self.history_view.is_none() {
                    self.history_view = Some(build_history_view(
                        Rc::clone(&self.state),
                        Arc::clone(&self.host),
                        notify,
                        window,
                        cx,
                    ));
                }
            }
            StudioTab::Settings => {
                if self.settings_view.is_none() {
                    self.settings_view = Some(build_settings_view(
                        Rc::clone(&self.state),
                        notify,
                        window,
                        cx,
                    ));
                }
            }
            StudioTab::Watermark => {
                if self.watermark_editor.is_none() {
                    let (target, template_id, preset) = {
                        let st = self.state.borrow();
                        let target = WatermarkTarget::Screenshot;
                        let template_id = st
                            .config
                            .watermark
                            .selected_template_id(target)
                            .map(str::to_string);
                        let preset = st
                            .config
                            .watermark
                            .preset(target)
                            .cloned()
                            .unwrap_or_default();
                        (target, template_id, preset)
                    };
                    self.watermark_editor = Some(build_watermark_editor(
                        Rc::clone(&self.state),
                        notify,
                        target,
                        template_id,
                        preset,
                        window,
                        cx,
                    ));
                }
            }
            StudioTab::Editor => {
                if self.image_editor.is_none() {
                    let rgba = self
                        .pinned_cards
                        .last()
                        .map(|c| Arc::clone(&c.rgba))
                        .unwrap_or_else(synthesize_sample_editor_image);
                    self.image_editor = Some(build_image_editor(
                        Rc::clone(&self.state),
                        Arc::clone(&self.host),
                        notify,
                        rgba,
                        window,
                        cx,
                    ));
                }
            }
        }
        self.active_tab = tab;
        cx.notify();
    }

    fn drain_pending_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let req = self.state.borrow_mut().pending_request.take();
        let Some(req) = req else {
            return;
        };
        match req {
            StudioPanelRequest::SwitchTab(tab) => self.switch_tab(tab, window, cx),
            StudioPanelRequest::OpenWatermark {
                target,
                template_id,
                preset,
            } => {
                let notify = self.notify_hook(cx);
                self.watermark_editor = Some(build_watermark_editor(
                    Rc::clone(&self.state),
                    notify,
                    target,
                    template_id,
                    preset,
                    window,
                    cx,
                ));
                self.active_tab = StudioTab::Watermark;
            }
            StudioPanelRequest::OpenEditor(rgba) => self.open_editor_with(rgba, window, cx),
            StudioPanelRequest::PinImage(rgba) => self.open_editor_with(rgba, window, cx),
        }
    }

    fn render_studio_home(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let caps = self.host.capabilities();
        let pin_count = self.pinned_cards.len();
        let last_message = self.state.borrow().last_message.clone();

        v_flex()
            .size_full()
            .p_5()
            .gap_4()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .p_3()
                            .gap_1()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.muted)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Scroll Stitcher"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .child(if caps.scroll_capture {
                                        "Ready (snapit-stitch)"
                                    } else {
                                        "Unavailable"
                                    }),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .p_3()
                            .gap_1()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.muted)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Screen Recorder"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .child(if caps.record_gif && caps.record_apng {
                                        "GIF / APNG ready"
                                    } else {
                                        "Unavailable"
                                    }),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .p_3()
                            .gap_1()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.muted)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Pinned Cards"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .child(format!("{pin_count} active")),
                            ),
                    ),
            )
            .when_some(last_message, |this, msg| {
                this.child(
                    div()
                        .w_full()
                        .px_3()
                        .py_1p5()
                        .rounded_md()
                        .bg(theme.accent.opacity(0.4))
                        .text_xs()
                        .child(msg),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(theme.muted_foreground)
                            .child("Recent Pinned Captures"),
                    )
                    .child(if self.pinned_cards.is_empty() {
                        v_flex()
                            .flex_1()
                            .w_full()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .p_4()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Choose Screenshot, Scroll, or Record GIF above to launch the shared SnapIt overlay."),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Or open History, Editor, Settings, or Watermark tabs to use SnapIt's shared GPUI panels directly."),
                            )
                            .into_any_element()
                    } else {
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap_3()
                            .children(self.pinned_cards.iter().map(|card| {
                                let card_for_dl = card.clone();
                                let rgba_for_edit = Arc::clone(&card.rgba);
                                v_flex()
                                    .w(px(184.0))
                                    .rounded_md()
                                    .overflow_hidden()
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.muted)
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(102.0))
                                            .bg(hsla(0.0, 0.0, 0.0, 0.25))
                                            .child(
                                                img(ImageSource::Render(Arc::clone(
                                                    &card.render_image,
                                                )))
                                                .size_full()
                                                .object_fit(gpui_kit::ObjectFit::Contain),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .px_2()
                                            .py_1()
                                            .items_center()
                                            .justify_between()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .truncate()
                                                    .child(format!(
                                                        "{}×{}",
                                                        card.width_px, card.height_px
                                                    )),
                                            )
                                            .child(
                                                h_flex()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .id(("studio-edit-pin", card.id))
                                                            .px_1p5()
                                                            .py_0p5()
                                                            .rounded_sm()
                                                            .bg(theme.secondary)
                                                            .text_color(theme.secondary_foreground)
                                                            .text_xs()
                                                            .cursor_pointer()
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                cx.listener(
                                                                    move |this,
                                                                          _: &MouseDownEvent,
                                                                          window,
                                                                          cx| {
                                                                        this.open_editor_with(
                                                                            Arc::clone(
                                                                                &rgba_for_edit,
                                                                            ),
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                ),
                                                            )
                                                            .child("Edit"),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(("studio-dl-pin", card.id))
                                                            .px_1p5()
                                                            .py_0p5()
                                                            .rounded_sm()
                                                            .bg(theme.primary)
                                                            .text_color(theme.primary_foreground)
                                                            .text_xs()
                                                            .cursor_pointer()
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                cx.listener(
                                                                    move |this,
                                                                          _: &MouseDownEvent,
                                                                          _,
                                                                          cx| {
                                                                        this.export_pin_png(
                                                                            &card_for_dl,
                                                                        );
                                                                        cx.notify();
                                                                    },
                                                                ),
                                                            )
                                                            .child("PNG"),
                                                    ),
                                            ),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
    }
}

impl Render for SnapItStudioView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_pending_request(window, cx);
        let theme = cx.theme().clone();
        let caps = self.host.capabilities();
        let active_tab = self.active_tab;

        let launch_btn = |id: &'static str,
                          label: &'static str,
                          accent: u32,
                          mode: CaptureMode,
                          enabled: bool| {
            let on_start = Arc::clone(&self.on_start_mode);
            div()
                .id(id)
                .px_2p5()
                .py_1()
                .rounded_md()
                .bg(if enabled {
                    rgb(accent)
                } else {
                    rgb(0x334155)
                })
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(if enabled { rgb(0x111827) } else { rgb(0x94a3b8) })
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.opacity(0.9))
                        .on_click(move |_, window, cx| on_start(mode, window, cx))
                })
                .child(label)
        };

        let tabs = [
            (StudioTab::Studio, "Studio"),
            (StudioTab::History, "History"),
            (StudioTab::Editor, "Editor"),
            (StudioTab::Settings, "Settings"),
            (StudioTab::Watermark, "Watermark"),
        ];

        let content = match active_tab {
            StudioTab::Studio => self.render_studio_home(cx).into_any_element(),
            StudioTab::History => self
                .history_view
                .clone()
                .map(|view| div().size_full().child(view).into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            StudioTab::Editor => self
                .image_editor
                .clone()
                .map(|view| div().size_full().child(view).into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            StudioTab::Settings => self
                .settings_view
                .clone()
                .map(|view| div().size_full().child(view).into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            StudioTab::Watermark => self
                .watermark_editor
                .clone()
                .map(|view| div().size_full().child(view).into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
        };

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_2()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.title_bar)
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .children(tabs.into_iter().map(|(tab, label)| {
                                let selected = active_tab == tab;
                                div()
                                    .id(SharedString::from(format!("studio-tab-{label}")))
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .text_xs()
                                    .font_weight(if selected {
                                        gpui_kit::FontWeight::SEMIBOLD
                                    } else {
                                        gpui_kit::FontWeight::MEDIUM
                                    })
                                    .bg(if selected {
                                        theme.secondary
                                    } else {
                                        hsla(0.0, 0.0, 0.0, 0.0)
                                    })
                                    .text_color(if selected {
                                        theme.secondary_foreground
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.switch_tab(tab, window, cx);
                                    }))
                                    .child(label)
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(launch_btn(
                                "snapit-studio-shot-btn",
                                "Screenshot",
                                0xf59e0b,
                                CaptureMode::Screenshot,
                                caps.capture_screen,
                            ))
                            .child(launch_btn(
                                "snapit-studio-scroll-btn",
                                "Scroll",
                                0x38bdf8,
                                CaptureMode::Scroll,
                                caps.scroll_capture,
                            ))
                            .child(launch_btn(
                                "snapit-studio-gif-btn",
                                "Record GIF",
                                0xf87171,
                                CaptureMode::RecordGif,
                                caps.record_gif,
                            )),
                    ),
            )
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(content))
    }
}
