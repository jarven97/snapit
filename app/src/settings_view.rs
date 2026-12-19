//! Desktop adapter for the shared `snapit_ui::settings_view::SettingsView`.

use gpui_kit::{Context, Window};
pub use snapit_ui::settings_view::{SettingsPage, SettingsView, ocr_languages};

use crate::{appearance, history_store::HistoryStore, host::DesktopSnapItHost, settings::AppSettings};

pub fn new_with_page(
    initial_page: SettingsPage,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> SettingsView {
    let extra_subscriptions = vec![
        cx.observe_global::<AppSettings>(|_, cx| cx.notify()),
        cx.observe(&HistoryStore::global(cx), |_, _, cx| cx.notify()),
        appearance::follow_system_theme(window),
    ];
    SettingsView::new_with_page(
        DesktopSnapItHost::shared(),
        initial_page,
        extra_subscriptions,
        window,
        cx,
    )
}
