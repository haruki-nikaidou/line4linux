//! Application start-up: platform, components, keymap, font, theme, store and main window.

use anyhow::Context as _;
use gpui::{
    App, AppContext as _, QuitMode, SharedString, TitlebarOptions, WindowBounds, WindowDecorations,
    WindowOptions, px, size,
};
use gpui_component::{Root, WindowExt as _, notification::Notification};
use line_core::ChatId;
use tracing::{error, warn};

use crate::system::fonts::{self, UiFont};
use crate::system::ipc::{self, Bridge};
use crate::system::keymap;
use crate::system::store::Store;
use crate::system::terms::TermsNotice;
use crate::system::{images, media};
use crate::{assets::Assets, strings, theme, views::RootView};

/// Runs the gpui event loop until the last window closes, selecting `open_chat` first. The
/// daemon keeps running.
pub fn run(bridge: Bridge, open_chat: Option<ChatId>) {
    gpui_ce_platform::application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            if let Err(err) = init(bridge, open_chat, cx) {
                error!("start-up failed: {err:#}");
                cx.quit();
            }
        });
}

fn init(bridge: Bridge, open_chat: Option<ChatId>, cx: &mut App) -> anyhow::Result<()> {
    // No `set_locale`: the kit has no `ja` locale, our views pass labels from `strings`.
    gpui_component::init(cx);
    keymap::init(cx);

    let ui_font = UiFont::detect(&cx.text_system().all_font_names());
    if ui_font.primary_missing {
        warn!(
            fallback = %ui_font.family,
            "system font {:?} is not installed",
            fonts::PRIMARY_FAMILY
        );
    }
    let theme_notice = theme::init(cx.window_appearance(), ui_font.family.clone(), cx);
    cx.set_global(ui_font.clone());
    cx.set_global(TermsNotice::load());

    let Bridge { daemon, ev_rx } = bridge;
    cx.set_global(daemon);
    let store = cx.new(|_| Store::default());
    if let Some(chat) = open_chat {
        // Shown as soon as the snapshot lists it.
        store.update(cx, |store, cx| store.select(chat, cx));
    }
    ipc::pump(ev_rx, store.downgrade(), cx);
    media::init(&store, cx);
    images::init(cx);

    let options = WindowOptions::default()
        .app_id(line_ipc::APP_ID.to_owned())
        .titlebar(TitlebarOptions::default().title(SharedString::from(strings::APP_NAME)))
        .window_bounds(WindowBounds::centered(size(px(1000.), px(700.)), cx))
        .window_min_size(size(px(640.), px(420.)))
        .window_decorations(WindowDecorations::Server);
    let window = cx
        .open_window(options, |window, cx| {
            let view = cx.new(|cx| RootView::new(store, window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        })
        .context("open the main window")?;
    window
        .update(cx, |_, window, cx| {
            if ui_font.primary_missing {
                window.push_notification(
                    Notification::warning(strings::FONT_MISSING_HINT).title(strings::FONT_MISSING),
                    cx,
                );
            }
            if let Some(notice) = theme_notice {
                window.push_notification(notice.notification(), cx);
            }
        })
        .context("show the start-up notices")?;
    cx.activate(true);
    Ok(())
}
