//! Browse past captures: re-copy, pin, reveal, delete, clear.

use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use chrono::Local;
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
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, FontWeight, ImageFormat,
    InteractiveElement as _, IntoElement, KeyDownEvent, ObjectFit, ParentElement as _, Render,
    RetainAllImageCache, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Subscription, UniformListScrollHandle, Window, div, img,
    prelude::FluentBuilder as _, px, uniform_list,
};
use snapit_store::{EntryKind, HistoryEntry};

use crate::{
    appearance, clipboard,
    controller::Controller,
    history_store::{HistoryStore, format_bytes},
    image_editor, pin,
    settings::AppSettings,
    settings_view::SettingsPage,
};

/// Which entries the list shows. Screenshots are PNGs; recordings are GIF / APNG / MP4.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum HistoryFilter {
    #[default]
    All,
    Screenshot,
    Recording,
}

impl HistoryFilter {
    const ALL: [Self; 3] = [Self::All, Self::Screenshot, Self::Recording];

    fn matches(self, kind: EntryKind) -> bool {
        match self {
            Self::All => true,
            Self::Screenshot => kind == EntryKind::Png,
            Self::Recording => kind.is_media(),
        }
    }

    fn label(self) -> String {
        match self {
            Self::All => t!("history.filter.all").to_string(),
            Self::Screenshot => t!("history.filter.screenshot").to_string(),
            Self::Recording => t!("history.filter.recording").to_string(),
        }
    }
}

pub struct HistoryView {
    store: Entity<HistoryStore>,
    filter: HistoryFilter,
    search_input: Entity<InputState>,
    search_query: String,
    cached_generation: Option<u64>,
    cached_entries: Arc<Vec<HistoryEntry>>,
    scroll_handle: UniformListScrollHandle,
    image_cache: Entity<RetainAllImageCache>,
    copy_serial: u64,
    _subscriptions: Vec<Subscription>,
}

impl HistoryView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = HistoryStore::global(cx);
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
        Self {
            _subscriptions: vec![
                search_subscription,
                cx.observe(&store, |_, _, cx| cx.notify()),
                cx.observe_global::<AppSettings>(|_, cx| cx.notify()),
                appearance::follow_system_theme(window),
            ],
            store,
            filter: HistoryFilter::default(),
            search_input,
            search_query: String::new(),
            cached_generation: None,
            cached_entries: Arc::new(Vec::new()),
            scroll_handle: UniformListScrollHandle::new(),
            image_cache: RetainAllImageCache::new(cx),
            copy_serial: 0,
        }
    }

    fn confirm_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let store = store.clone();
            dialog
                .title(t!("history.clear.title").to_string())
                .description(t!("history.clear.desc").to_string())
                .confirm()
                .ok_text(t!("history.clear.ok").to_string())
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t!("history.cancel").to_string())
                .on_ok(move |_, _, cx| {
                    store.update(cx, |store, cx| store.clear(cx));
                    true
                })
        });
    }

    fn render_header(&self, count: usize, bytes: u64, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let config = &AppSettings::get(cx).history;
        let summary = if !config.enabled {
            t!("history.summary.disabled", count = count).to_string()
        } else if config.max_items == 0 {
            // Zero keeps everything, so quoting a numeric cap would be a lie.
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
                items = config.max_items
            )
            .to_string()
        };
        let dir = store.dir().to_path_buf();
        // Clearing wipes every entry, not just the ones the filter shows.
        let is_empty = store.len() == 0;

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
                    .child(
                        Button::new("reveal-history")
                            .ghost()
                            .small()
                            .icon(IconName::FolderOpen)
                            .label(t!("history.open_folder").to_string())
                            .on_click(move |_, _, cx| cx.reveal_path(&dir)),
                    )
                    .child(
                        Button::new("history-settings")
                            .ghost()
                            .small()
                            .icon(IconName::Settings)
                            .tooltip(t!("history.settings").to_string())
                            .accessibility_label(t!("history.settings").to_string())
                            .on_click(|_, _, cx| {
                                Controller::global(cx).update(cx, |controller, cx| {
                                    controller.open_settings_page(SettingsPage::History, cx)
                                })
                            }),
                    )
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

    fn copy_image(&mut self, path: PathBuf, kind: EntryKind, cx: &mut Context<Self>) {
        let format = match kind {
            EntryKind::Png | EntryKind::Apng => ImageFormat::Png,
            EntryKind::Gif => ImageFormat::Gif,
            EntryKind::Mp4 => return,
        };
        self.copy_serial = self.copy_serial.wrapping_add(1);
        let serial = self.copy_serial;
        let view = cx.entity();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_spawn({
                    let path = path.clone();
                    async move { clipboard::read_image_file(&path, format) }
                })
                .await;
            view.update(cx, |this, cx| {
                if this.copy_serial != serial {
                    return;
                }
                match result {
                    Ok(image) => {
                        clipboard::write_image(image, cx);
                        Controller::global(cx).update(cx, |controller, cx| {
                            controller.inform(t!("history.copied").to_string(), cx)
                        });
                    }
                    Err(err) => Controller::global(cx).update(cx, |controller, cx| {
                        controller.inform(t!("history.copy_failed", error = err).to_string(), cx)
                    }),
                }
            });
        })
        .detach();
    }

    fn render_entry(&self, entry: &HistoryEntry, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let store = self.store.read(cx);
        let file = store.file_path(entry);
        let thumbnail = store.thumbnail_path(entry);
        let created = format_local_timestamp(entry);
        let details = format!(
            "{} × {} · {}",
            entry.width,
            entry.height,
            format_bytes(entry.bytes)
        );
        let kind = entry.kind;
        let id = SharedString::from(entry.id.clone());
        let hover = theme.list_hover;
        let (pin_path, pin_scale) = store.pin_source(entry);
        let crop_path = file.clone();
        let crop_scale = entry.scale_factor;
        let crop_hdr = entry.hdr;
        // Clicking the thumbnail or the details opens the original file in the
        // system's default app. The buttons sit outside those two regions, so
        // they never trigger an open (GPUI dispatches a parent's click before
        // its children's, which makes stop_propagation unreliable here).
        let open_file = file.clone();
        let open_details = file.clone();
        let card = h_flex()
            .id(SharedString::from(format!("history-{id}")))
            .gap_3()
            .p_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .hover(move |this| this.bg(hover))
            .child(
                div()
                    .id(SharedString::from(format!("{id}-thumb")))
                    .flex_none()
                    .w(px(128.))
                    .h(px(80.))
                    .rounded(theme.radius)
                    .overflow_hidden()
                    .bg(theme.muted)
                    .cursor_pointer()
                    .on_click(move |_, _, _| open_with_system(&open_file))
                    .child(
                        img(thumbnail)
                            .image_cache(&self.image_cache)
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .child(
                v_flex()
                    .id(SharedString::from(format!("{id}-details")))
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .cursor_pointer()
                    .on_click(move |_, _, _| open_with_system(&open_details))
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
                            .child(div().text_sm().child(created)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(details),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .when(kind == EntryKind::Png, |this| {
                        this.child(
                            Button::new(SharedString::from(format!("{id}-crop")))
                                .ghost()
                                .small()
                                .icon(LucideIcon::Crop)
                                .tooltip(t!("history.crop").to_string())
                                .accessibility_label(t!("history.crop").to_string())
                                .on_click(move |_, window, cx| {
                                    let display_id = window.display(cx).map(|d| d.id());
                                    image_editor::open_file(
                                        crop_path.clone(),
                                        crop_scale,
                                        crop_hdr,
                                        display_id,
                                        cx,
                                    );
                                }),
                        )
                    })
                    .when(kind != EntryKind::Mp4, |this| {
                        this.child(
                            Button::new(SharedString::from(format!("{id}-copy")))
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .tooltip(t!("history.copy_image").to_string())
                                .on_click({
                                    let file = file.clone();
                                    cx.listener(move |this, _, _, cx| {
                                        this.copy_image(file.clone(), kind, cx)
                                    })
                                }),
                        )
                    })
                    .when(kind == EntryKind::Mp4, |this| {
                        this.child(
                            Button::new(SharedString::from(format!("{id}-copy-file")))
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .tooltip(t!("history.copy_file").to_string())
                                .on_click({
                                    let file = file.clone();
                                    move |_, window, cx| copy_file_to_clipboard(&file, window, cx)
                                }),
                        )
                    })
                    .child(
                        Button::new(SharedString::from(format!("{id}-pin")))
                            .ghost()
                            .small()
                            .icon(LucideIcon::Pin)
                            .tooltip(t!("history.pin").to_string())
                            .on_click(move |_, _, cx| {
                                pin::open_file(pin_path.clone(), pin_scale, cx)
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-reveal")))
                            .ghost()
                            .small()
                            .icon(IconName::FolderOpen)
                            .tooltip(t!("history.reveal").to_string())
                            .on_click(move |_, _, cx| cx.reveal_path(&file)),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-delete")))
                            .ghost()
                            .small()
                            .icon(IconName::Delete)
                            .tooltip(t!("history.delete").to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.store.update(cx, |store, cx| store.remove(&id, cx))
                            })),
                    ),
            );
        div().w_full().pb_2().child(card).into_any_element()
    }
}

/// Hand the original file to whatever the OS registered for it: Preview.app,
/// the default GIF viewer, the default video player and so on.
fn open_with_system(path: &Path) {
    #[cfg(target_os = "macos")]
    if let Err(err) = std::process::Command::new("open").arg("--").arg(path).spawn() {
        log::error!("cannot open {}: {err}", path.display());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt as _;
        use std::ptr;
        use windows_sys::Win32::{
            Foundation::GetLastError,
            UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        };

        let file = path
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        // ShellExecuteW treats the path as data; cmd.exe would parse shell metacharacters.
        let opened = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                ptr::null(),
                file.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        } as usize;
        if opened <= 32 {
            log::error!(
                "cannot open {}: ShellExecuteW returned {opened}, error {}",
                path.display(),
                unsafe { GetLastError() }
            );
        }
    }
}

fn copy_file_to_clipboard(path: &Path, window: &mut Window, cx: &mut App) {
    let message = match clipboard::copy_file_reference(path, cx) {
        Ok(clipboard::FileCopy::File) => t!("history.copied_file").to_string(),
        Ok(clipboard::FileCopy::PathText) => t!("history.copied_path").to_string(),
        Err(err) => {
            log::error!("copy file: {err:#}");
            t!("history.copy_file_failed", error = err).to_string()
        }
    };
    window.push_notification(message, cx);
}

impl Render for HistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter;
        let tokens = parse_search_tokens(&self.search_query);
        let (matching, bytes, error) = {
            let store = self.store.read(cx);
            if self.cached_generation != Some(store.generation()) {
                self.cached_entries = Arc::new(store.entries().cloned().collect());
                self.cached_generation = Some(store.generation());
            }
            let matching: Vec<usize> = self
                .cached_entries
                .iter()
                .enumerate()
                .filter_map(|(ix, entry)| {
                    (filter.matches(entry.kind)
                        && (tokens.is_empty()
                            || entry_matches_tokens(
                                entry,
                                &format_local_timestamp(entry),
                                &tokens,
                            )))
                    .then_some(ix)
                })
                .collect();
            let bytes = matching
                .iter()
                .map(|&ix| self.cached_entries[ix].bytes)
                .sum();
            let error = store.error().map(str::to_string);
            (matching, bytes, error)
        };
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
                    // Key the virtualized list by filter so switching tabs resets
                    // the scroll offset without keeping an older tab's offset.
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
            .size_full()
            .p_4()
            .gap_3()
            .bg(background)
            .text_color(foreground)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.render_header(count, bytes, cx))
            .child(self.render_filter_bar(cx))
            .when_some(error, |this, error| {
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

fn format_local_timestamp(entry: &HistoryEntry) -> String {
    entry
        .created_at
        .with_timezone(&Local)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

fn parse_search_tokens(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect()
}

fn entry_matches_tokens(entry: &HistoryEntry, created_local: &str, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let kind = match entry.kind {
        EntryKind::Png => "png",
        EntryKind::Gif => "gif",
        EntryKind::Apng => "apng",
        EntryKind::Mp4 => "mp4",
    };
    let file_lower = entry.file.to_lowercase();
    let created_lower = created_local.to_lowercase();
    let ocr_lower = entry.ocr_text.as_deref().map(str::to_lowercase);
    tokens.iter().all(|token| {
        ocr_lower
            .as_ref()
            .is_some_and(|text| text.contains(token.as_str()))
            || file_lower.contains(token.as_str())
            || created_lower.contains(token.as_str())
            || kind.contains(token.as_str())
            || (entry.hdr && "hdr".contains(token.as_str()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone as _, Utc};

    fn sample_entry(file: &str, kind: EntryKind, ocr_text: Option<&str>, hdr: bool) -> HistoryEntry {
        let json = serde_json::json!({
            "id": "entry-1",
            "kind": kind,
            "created_at": Utc.with_ymd_and_hms(2026, 12, 15, 8, 30, 0).unwrap(),
            "file": file,
            "width": 1280,
            "height": 720,
            "bytes": 4096,
            "ocr_text": ocr_text,
            "hdr": hdr,
        });
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn search_tokens_match_ocr_filename_date_kind_and_hdr() {
        let entry = sample_entry(
            "shot-2026.png",
            EntryKind::Png,
            Some("Invoice #42\nHello Rust\nTotal $19.00"),
            true,
        );
        assert!(entry_matches_tokens(&entry, "2026-12-15 16:30:00", &[]));
        assert!(entry_matches_tokens(
            &entry,
            "2026-12-15 16:30:00",
            &parse_search_tokens("hello hdr 2026-12-15")
        ));
        assert!(entry_matches_tokens(
            &entry,
            "2026-12-15 16:30:00",
            &parse_search_tokens("shot png")
        ));
        assert!(!entry_matches_tokens(
            &entry,
            "2026-12-15 16:30:00",
            &parse_search_tokens("hello python")
        ));
    }
}
