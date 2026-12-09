//! The logout confirmation, opened from the account menu.

use gpui::Window;
use gpui_component::{WindowExt as _, button::ButtonVariant, notification::Notification};
use line_ipc::{Request, Response};
use tracing::{debug, warn};

use crate::strings;
use crate::system::ipc::Daemon;

/// Opens the logout confirmation; logs out when the user confirms.
pub fn confirm_logout(window: &mut Window, cx: &mut gpui::App) {
    window.open_alert_dialog(cx, |alert, _, _| {
        alert
            .confirm()
            .title(strings::LOGOUT_TITLE)
            .description(strings::LOGOUT_DESCRIPTION)
            .ok_text(strings::LOGOUT)
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(strings::CANCEL)
            .on_ok(|_, window, cx| {
                let reply = cx.global::<Daemon>().request(Request::Logout);
                window
                    .spawn(cx, async move |cx| match reply.await {
                        Ok(Response::Done) => {}
                        Ok(_) => warn!("the daemon answered Logout with another kind"),
                        Err(error) => {
                            debug!("Logout failed: {error}");
                            let _ = cx.update(|window, cx| {
                                window.push_notification(
                                    Notification::error(strings::LOGOUT_FAILED),
                                    cx,
                                );
                            });
                        }
                    })
                    .detach();
                true
            })
    });
}
