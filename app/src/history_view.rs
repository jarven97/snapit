//! Desktop adapter for the shared `snapit_ui::history_view::HistoryView`.

use gpui_kit::{Context, Window};
pub use snapit_ui::history_view::HistoryView;

use crate::{appearance, history_store::HistoryStore, host::DesktopSnapItHost, settings::AppSettings};

pub fn new(window: &mut Window, cx: &mut Context<HistoryView>) -> HistoryView {
    let store = HistoryStore::global(cx);
    let extra_subscriptions = vec![
        cx.observe(&store, |_, _, cx| cx.notify()),
        cx.observe_global::<AppSettings>(|_, cx| cx.notify()),
        appearance::follow_system_theme(window),
    ];
    HistoryView::new(DesktopSnapItHost::shared(), extra_subscriptions, window, cx)
}
