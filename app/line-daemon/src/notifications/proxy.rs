//! Our own zbus 6 proxy for `org.freedesktop.Notifications` (spec 1.3), with the
//! `ActivationToken` signal and the KDE/swaync `NotificationReplied` extension that
//! `notify-rust` lacks (`linux-platform.md` §7.1, §7.3).

// `Notify` has eight arguments in the specification.
#![allow(clippy::too_many_arguments)]

use std::collections::HashMap;

use zbus::Variant;

/// Well-known name of the notification server.
pub const BUS_NAME: &str = "org.freedesktop.Notifications";

/// Object path of the notification server.
pub const PATH: &str = "/org/freedesktop/Notifications";

/// Interface of the notification server.
pub const INTERFACE: &str = "org.freedesktop.Notifications";

/// `org.freedesktop.Notifications`.
#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
pub trait Notifications {
    /// Optional features of the server (`actions`, `body-markup`, `inline-reply`, …).
    fn get_capabilities(&self) -> zbus::Result<Vec<String>>;

    /// Shows a notification, replacing `replaces_id` when it is not 0; returns its id.
    /// `actions` alternates keys and labels.
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Variant<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;

    /// Closes a notification.
    fn close_notification(&self, id: u32) -> zbus::Result<()>;

    /// The user invoked an action (`default` is a click on the notification itself).
    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action_key: &str) -> zbus::Result<()>;

    /// An xdg-activation token (Wayland) or startup id (X11) for the action invoked next.
    #[zbus(signal)]
    fn activation_token(&self, id: u32, activation_token: &str) -> zbus::Result<()>;

    /// A notification was closed (1 expired, 2 dismissed, 3 closed by a call, 4 other).
    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;

    /// The text of an inline reply (KDE Plasma, swaync).
    #[zbus(signal)]
    fn notification_replied(&self, id: u32, text: &str) -> zbus::Result<()>;
}
