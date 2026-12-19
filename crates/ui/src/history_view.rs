//! Shared capture history browser: filter, search, re-copy, pin, crop, reveal, delete, clear.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight,
    ImageSource, InteractiveElement as _, IntoElement, KeyDownEvent, ObjectFit,
    ParentElement as _, Render, RetainAllImageCache, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription,
    UniformListScrollHandle, Window, div, img, prelude::FluentBuilder as _, px, uniform_list,
};
use snapit_store::EntryKind;

use crate::host::SnapItUiHost;

/// Which entries the list shows. Screenshots are PNGs; recordings are GIF / APNG / MP4.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryFilter {
    #[default]
    All,
    Screenshot,
    Recording,
}

impl HistoryFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::Screenshot, Self::Recording];

    pub fn matches(self, kind: EntryKind) -> bool {
        match self {
            Self::All => true,
            Self::Screenshot => kind == EntryKind::Png,
            Self::Recording => kind.is_media(),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::All => t!("history.filter.all").to_string(),
            Self::Screenshot => t!("history.filter.screenshot").to_string(),
            Self::Recording => t!("history.filter.recording").to_string(),
        }
    }
}

/// Platform-neutral display item for a single history entry.
#[derive(Clone)]
pub struct HistoryItem {
    pub id: String,
    pub file: String,
    pub kind: EntryKind,
    pub created_local: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub ocr_text: Option<String>,
    pub hdr: bool,
    pub thumbnail: ImageSource,
}

/// Snapshot of history store & settings state read on each render.
pub struct HistorySnapshot {
    pub generation: u64,
    pub entries: Vec<HistoryItem>,
    pub total_count: usize,
    pub enabled: bool,
    pub max_items: usize,
    pub error: Option<String>,
}

impl HistorySnapshot {
    pub fn empty() -> Self {
        Self {
            generation: 0,
            entries: Vec::new(),
            total_count: 0,
            enabled: true,
            max_items: 0,
            error: None,
        }
    }
}

pub struct HistoryView {
    host: Rc<dyn SnapItUiHost>,
    focus_handle: FocusHandle,
    filter: HistoryFilter,
    search_input: Entity<InputState>,
    search_query: String,
    cached_generation: Option<u64>,
    cached_entries: Arc<Vec<HistoryItem>>,
    scroll_handle: UniformListScrollHandle,
    image_cache: Entity<RetainAllImageCache>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for HistoryView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl HistoryView {
    pub fn new(
        host: Rc<dyn SnapItUiHost>,
        extra_subscriptions: Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("history.search.placeholder").to_string())
        });
        let search_subscription = cx.subscribe(&search_input, |this, input, event, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            this.search_query = input.read(cx).value().to_string();
            this.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        });
        let mut subscriptions = vec![search_subscription];
        subscriptions.extend(extra_subscriptions);
        Self {
            host,
            focus_handle,
            filter: HistoryFilter::default(),
            search_input,
            search_query: String::new(),
            cached_generation: None,
            cached_entries: Arc::new(Vec::new()),
            scroll_handle: UniformListScrollHandle::new(),
            image_cache: RetainAllImageCache::new(cx),
            _subscriptions: subscriptions,
        }
    }

    fn confirm_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let host = host.clone();
            dialog
                .title(t!("history.clear.title").to_string())
                .description(t!("history.clear.desc").to_string())
                .confirm()
                .ok_text(t!("history.clear.ok").to_string())
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t!("history.cancel").to_string())
                .on_ok(move |_, window, cx| {
                    host.history_clear(window, cx);
                    true
                })
        });
    }

    fn render_header(
        &self,
        count: usize,
        bytes: u64,
        total_count: usize,
        enabled: bool,
        max_items: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let summary = if !enabled {
            t!("history.summary.disabled", count = count).to_string()
        } else if max_items == 0 {
            t!(
                "history.summary.unlimited",
                count = count,
                size = format_bytes(bytes)
            )
            .to_string()
        } else {
            t!(
                "history.summary",
                count = count,
                size = format_bytes(bytes),
                items = max_items
            )
            .to_string()
        };
        let is_empty = total_count == 0;
        let caps = self.host.history_capabilities();
        let folder_host = self.host.clone();
        let settings_host = self.host.clone();

        h_flex()
            .justify_between()
            .gap_3()
            .child(
                v_flex()
                    .gap_0p5()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t!("history.title").to_string()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .when(caps.open_folder, |this| {
                        this.child(
                            Button::new("reveal-history")
                                .ghost()
                                .small()
                                .icon(IconName::FolderOpen)
                                .label(t!("history.open_folder").to_string())
                                .on_click(move |_, window, cx| {
                                    folder_host.history_open_folder(window, cx);
                                }),
                        )
                    })
                    .when(caps.open_settings, |this| {
                        this.child(
                            Button::new("history-settings")
                                .ghost()
                                .small()
                                .icon(IconName::Settings)
                                .tooltip(t!("history.settings").to_string())
                                .accessibility_label(t!("history.settings").to_string())
                                .on_click(move |_, window, cx| {
                                    settings_host.history_open_settings(window, cx);
                                }),
                        )
                    })
                    .child(
                        Button::new("clear-history")
                            .danger()
                            .small()
                            .icon(IconName::Delete)
                            .label(t!("history.clear.ok").to_string())
                            .disabled(is_empty)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.confirm_clear(window, cx)),
                            ),
                    ),
            )
    }

    fn render_filter_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.filter;
        h_flex()
            .justify_between()
            .items_center()
            .gap_2()
            .child(h_flex().gap_1().children(HistoryFilter::ALL.map(|filter| {
                let selected = current == filter;
                Button::new(SharedString::from(format!("history-filter-{filter:?}")))
                    .small()
                    .label(filter.label())
                    .with_variant(if selected {
                        ButtonVariant::Secondary
                    } else {
                        ButtonVariant::Ghost
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = filter;
                        this.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify();
                    }))
            })))
            .child(
                div().flex_1().max_w(px(280.)).child(
                    Input::new(&self.search_input)
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).small()),
                ),
            )
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let primary = if cfg!(target_os = "macos") {
            stroke.modifiers.platform
        } else {
            stroke.modifiers.control
        };
        if primary && !stroke.modifiers.alt && !stroke.modifiers.shift && stroke.key.as_str() == "f"
        {
            self.search_input.read(cx).focus_handle(cx).focus(window, cx);
            cx.stop_propagation();
        } else if stroke.key.as_str() == "escape" && !self.search_query.is_empty() {
            self.search_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            cx.stop_propagation();
        }
    }

    fn render_entry(&self, entry: &HistoryItem, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let details = format!(
            "{} × {} · {}",
            entry.width,
            entry.height,
            format_bytes(entry.bytes)
        );
        let kind = entry.kind;
        let id = SharedString::from(entry.id.clone());
        let hover = theme.list_hover;

        let caps = self.host.history_capabilities();
        let h_thumb = self.host.clone();
        let h_details = self.host.clone();
        let h_crop = self.host.clone();
        let h_copy_img = self.host.clone();
        let h_copy_file = self.host.clone();
        let h_pin = self.host.clone();
        let h_reveal = self.host.clone();
        let h_delete = self.host.clone();

        let id_thumb = entry.id.clone();
        let id_details = entry.id.clone();
        let id_crop = entry.id.clone();
        let id_copy_img = entry.id.clone();
        let id_copy_file = entry.id.clone();
        let id_pin = entry.id.clone();
        let id_reveal = entry.id.clone();
        let id_delete = entry.id.clone();

        let thumb = div()
            .id(SharedString::from(format!("{id}-thumb")))
            .flex_none()
            .w(px(128.))
            .h(px(80.))
            .rounded(theme.radius)
            .overflow_hidden()
            .bg(theme.muted)
            .when(caps.open_entry, |this| {
                this.cursor_pointer().on_click(move |_, window, cx| {
                    h_thumb.history_open_entry(&id_thumb, window, cx);
                })
            })
            .child(
                img(entry.thumbnail.clone())
                    .image_cache(&self.image_cache)
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );

        let details_col = v_flex()
            .id(SharedString::from(format!("{id}-details")))
            .flex_1()
            .min_w_0()
            .gap_1()
            .when(caps.open_entry, |this| {
                this.cursor_pointer().on_click(move |_, window, cx| {
                    h_details.history_open_entry(&id_details, window, cx);
                })
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .px_1p5()
                            .rounded(theme.radius)
                            .bg(theme.secondary)
                            .text_xs()
                            .child(match kind {
                                EntryKind::Png => "PNG",
                                EntryKind::Gif => "GIF",
                                EntryKind::Apng => "APNG",
                                EntryKind::Mp4 => "MP4",
                            }),
                    )
                    .child(div().text_sm().child(entry.created_local.clone())),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(details),
            );

        let card = h_flex()
            .id(SharedString::from(format!("history-{id}")))
            .gap_3()
            .p_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .hover(move |this| this.bg(hover))
            .child(thumb)
            .child(details_col)
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .when(kind == EntryKind::Png && caps.crop_entry, |this| {
                        this.child(
                            Button::new(SharedString::from(format!("{id}-crop")))
                                .ghost()
                                .small()
                                .icon(LucideIcon::Crop)
                                .tooltip(t!("history.crop").to_string())
                                .accessibility_label(t!("history.crop").to_string())
                                .on_click(move |_, window, cx| {
                                    h_crop.history_crop_entry(&id_crop, window, cx);
                                }),
                        )
                    })
                    .when(kind != EntryKind::Mp4 && caps.copy_image, |this| {
                        this.child(
                            Button::new(SharedString::from(format!("{id}-copy")))
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .tooltip(t!("history.copy_image").to_string())
                                .on_click(move |_, window, cx| {
                                    h_copy_img.history_copy_image(&id_copy_img, window, cx);
                                }),
                        )
                    })
                    .when(kind == EntryKind::Mp4 && caps.copy_file, |this| {
                        this.child(
                            Button::new(SharedString::from(format!("{id}-copy-file")))
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .tooltip(t!("history.copy_file").to_string())
                                .on_click(move |_, window, cx| {
                                    h_copy_file.history_copy_file(&id_copy_file, window, cx);
                                }),
                        )
                    })
                    .when(caps.pin_entry, |this| {
                        this.child(
                            Button::new(SharedString::from(format!("{id}-pin")))
                                .ghost()
                                .small()
                                .icon(LucideIcon::Pin)
                                .tooltip(t!("history.pin").to_string())
                                .on_click(move |_, window, cx| {
                                    h_pin.history_pin_entry(&id_pin, window, cx);
                                }),
                        )
                    })
                    .when(caps.reveal_entry, |this| {
                        this.child(
                            Button::new(SharedString::from(format!("{id}-reveal")))
                                .ghost()
                                .small()
                                .icon(IconName::FolderOpen)
                                .tooltip(t!("history.reveal").to_string())
                                .on_click(move |_, window, cx| {
                                    h_reveal.history_reveal_entry(&id_reveal, window, cx);
                                }),
                        )
                    })
                    .child(
                        Button::new(SharedString::from(format!("{id}-delete")))
                            .ghost()
                            .small()
                            .icon(IconName::Delete)
                            .tooltip(t!("history.delete").to_string())
                            .on_click(move |_, window, cx| {
                                h_delete.history_delete_entry(&id_delete, window, cx);
                            }),
                    ),
            );
        div().w_full().pb_2().child(card).into_any_element()
    }
}

impl Render for HistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter;
        let tokens = parse_search_tokens(&self.search_query);
        let snapshot = self.host.history_snapshot(cx);
        if self.cached_generation != Some(snapshot.generation) {
            self.cached_entries = Arc::new(snapshot.entries);
            self.cached_generation = Some(snapshot.generation);
        }
        let matching: Vec<usize> = self
            .cached_entries
            .iter()
            .enumerate()
            .filter_map(|(ix, entry)| {
                (filter.matches(entry.kind)
                    && (tokens.is_empty()
                        || entry_matches_tokens(
                            &entry.file,
                            entry.kind,
                            entry.ocr_text.as_deref(),
                            entry.hdr,
                            &entry.created_local,
                            &tokens,
                        )))
                .then_some(ix)
            })
            .collect();
        let bytes: u64 = matching
            .iter()
            .map(|&ix| self.cached_entries[ix].bytes)
            .sum();
        let count = matching.len();
        let entries = self.cached_entries.clone();
        let theme = cx.theme();
        let (background, foreground, muted, danger) = (
            theme.background,
            theme.foreground,
            theme.muted_foreground,
            theme.danger,
        );

        let body = if count == 0 {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(muted)
                .child(if !tokens.is_empty() {
                    t!("history.empty.search").to_string()
                } else if filter == HistoryFilter::All {
                    t!("history.empty").to_string()
                } else {
                    t!("history.empty.filtered").to_string()
                })
                .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list(
                        SharedString::from(format!("history-list-{filter:?}")),
                        count,
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            range
                                .filter_map(|ix| matching.get(ix).copied())
                                .filter_map(|entry_ix| entries.get(entry_ix))
                                .map(|entry| this.render_entry(entry, cx))
                                .collect()
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.scroll_handle),
                )
                .vertical_scrollbar(&self.scroll_handle)
                .into_any_element()
        };

        v_flex()
            .id("history-view")
            .track_focus(&self.focus_handle)
            .size_full()
            .p_4()
            .gap_3()
            .bg(background)
            .text_color(foreground)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.render_header(
                count,
                bytes,
                snapshot.total_count,
                snapshot.enabled,
                snapshot.max_items,
                cx,
            ))
            .child(self.render_filter_bar(cx))
            .when_some(snapshot.error, |this, error| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(danger)
                        .child(t!("history.unavailable", error = error).to_string()),
                )
            })
            .child(body)
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let bytes = bytes as f64;
    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < KB * KB {
        format!("{:.0} KB", bytes / KB)
    } else {
        format!("{:.1} MB", bytes / KB / KB)
    }
}

pub fn parse_search_tokens(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect()
}

pub fn entry_matches_tokens(
    file: &str,
    kind: EntryKind,
    ocr_text: Option<&str>,
    hdr: bool,
    created_local: &str,
    tokens: &[String],
) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let kind_str = match kind {
        EntryKind::Png => "png",
        EntryKind::Gif => "gif",
        EntryKind::Apng => "apng",
        EntryKind::Mp4 => "mp4",
    };
    let file_lower = file.to_lowercase();
    let created_lower = created_local.to_lowercase();
    let ocr_lower = ocr_text.map(str::to_lowercase);
    tokens.iter().all(|token| {
        ocr_lower
            .as_ref()
            .is_some_and(|text| text.contains(token.as_str()))
            || file_lower.contains(token.as_str())
            || created_lower.contains(token.as_str())
            || kind_str.contains(token.as_str())
            || (hdr && "hdr".contains(token.as_str()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_tokens_match_ocr_filename_date_kind_and_hdr() {
        assert!(entry_matches_tokens(
            "shot-2026.png",
            EntryKind::Png,
            Some("Invoice #42\nHello Rust\nTotal $19.00"),
            true,
            "2026-12-15 16:30:00",
            &[],
        ));
        assert!(entry_matches_tokens(
            "shot-2026.png",
            EntryKind::Png,
            Some("Invoice #42\nHello Rust\nTotal $19.00"),
            true,
            "2026-12-15 16:30:00",
            &parse_search_tokens("hello hdr 2026-12-15"),
        ));
        assert!(entry_matches_tokens(
            "shot-2026.png",
            EntryKind::Png,
            Some("Invoice #42\nHello Rust\nTotal $19.00"),
            true,
            "2026-12-15 16:30:00",
            &parse_search_tokens("shot png"),
        ));
        assert!(!entry_matches_tokens(
            "shot-2026.png",
            EntryKind::Png,
            Some("Invoice #42\nHello Rust\nTotal $19.00"),
            true,
            "2026-12-15 16:30:00",
            &parse_search_tokens("hello python"),
        ));
    }
}
