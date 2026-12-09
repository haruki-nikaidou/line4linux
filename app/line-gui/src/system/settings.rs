//! Changing the settings the daemon owns (`Request::SetSettings`). Views never change
//! [`Store::settings`](crate::system::store::Store::settings) themselves: the daemon answers
//! with `AppEvent::Settings`, which the store applies, so every view and the next GUI start
//! see the same values.

use gpui::{App, Window};
use gpui_component::{WindowExt as _, notification::Notification};
use line_core::{AppError, Settings};
use line_ipc::{Request, RequestError};
use tracing::debug;

use crate::strings;
use crate::system::ipc::Daemon;

/// Asks the daemon to store `settings`; a refusal shows a toast.
pub fn save(settings: Settings, window: &mut Window, cx: &mut App) {
    let reply = cx
        .global::<Daemon>()
        .request(Request::SetSettings(settings));
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = reply.await {
                let _ = cx.update(|window, cx| failed(&error, window, cx));
            }
        })
        .detach();
}

/// Tells the user that `SetSettings` failed with `error`.
pub fn failed(error: &RequestError, window: &mut Window, cx: &mut App) {
    debug!("SetSettings failed: {error}");
    let message = match error {
        RequestError::Daemon(AppError::Invalid(_)) => strings::SETTINGS_INVALID,
        _ => strings::SETTINGS_FAILED,
    };
    window.push_notification(Notification::error(message), cx);
}
