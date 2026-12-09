//! The tray icon and the unread badge, owned by the daemon so they work while the GUI is closed
//! (`linux-platform.md` §2.1, §7.4, §7.5).
//!
//! [`run`] follows the Backend's events through [`state::State`] and shows the unread total of
//! the chats that are not muted:
//!
//! - a StatusNotifierItem through `ksni`: `NeedsAttention` while anything is unread, 「未読 N件」
//!   in the title and tooltip, the logo as pixmaps ([`icon`]); a click opens the GUI with the
//!   host's xdg-activation token, and the menu offers 開く, 通知を一時停止 (the inverse of
//!   `Settings::notifications`) and 終了 (quits the daemon and the GUI);
//! - the `com.canonical.Unity.LauncherEntry` badge ([`badge`]) on the session bus.
//!
//! The tray is spawned with `assume_sni_available(true)`: without a tray host (no
//! `org.kde.StatusNotifierWatcher`, e.g. a bar without a tray module) it waits for one and
//! appears when one starts. Without a session bus there is neither tray nor badge; the daemon
//! keeps serving either way.

pub mod badge;
pub mod icon;
pub mod state;

use std::time::Duration;

use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::{Category, Icon, MenuItem, OfflineReason, Status, ToolTip, TrayMethods as _};
use line_core::{AppEvent, Settings};
use line_service::Backend;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, broadcast, mpsc};
use zbus::Connection;

use crate::gui::Gui;
use crate::strings;

use state::{State, View};

/// Shows the tray and the badge for the Backend events on `events` (subscribed before this
/// is called) until the Backend closes its event channel. `session` carries the badge;
/// 終了 in the tray menu wakes `quit`.
pub async fn run<B: Backend>(
    backend: &B,
    gui: &Gui,
    session: Option<&Connection>,
    mut events: broadcast::Receiver<AppEvent>,
    quit: &Notify,
) {
    let mut state = State::new(&backend.snapshot().await);
    let mut shown = state.view();
    let (actions_tx, mut actions) = mpsc::unbounded_channel();
    let tray = LineTray {
        view: shown,
        actions: actions_tx,
    };
    // Fails only without a session bus; a missing tray host is not an error (module docs).
    let handle = match tray.assume_sni_available(true).spawn().await {
        Ok(handle) => Some(handle),
        Err(error) => {
            tracing::warn!(%error, "the tray is off");
            None
        }
    };
    // Also clears a badge a previous run left behind.
    show_badge(session, shown.unread).await;

    loop {
        tokio::select! {
            event = events.recv() => {
                match event {
                    // A session change replaces the chat list wholesale; a lag lost events.
                    Ok(AppEvent::Session(_)) | Err(RecvError::Lagged(_)) => {
                        state = State::new(&backend.snapshot().await);
                    }
                    Ok(event) => state.apply(&event),
                    Err(RecvError::Closed) => break,
                }
                let view = state.view();
                if view != shown {
                    if let Some(handle) = &handle {
                        handle.update(|tray| tray.view = view).await;
                    }
                    if view.unread != shown.unread {
                        show_badge(session, view.unread).await;
                    }
                    shown = view;
                }
            }
            // `None` once the tray service is gone; the branch is then disabled.
            Some(action) = actions.recv() => match action {
                Action::Open(token) => {
                    tracing::debug!(token = token.is_some(), "tray: open");
                    if let Err(error) = gui.activate(token, None) {
                        tracing::error!(%error, "raising the GUI failed");
                    }
                }
                Action::PauseNotifications(pause) => pause_notifications(backend, pause).await,
                Action::Quit => {
                    tracing::info!("quit from the tray");
                    quit.notify_one();
                }
            },
        }
    }
    if let Some(handle) = handle {
        handle.shutdown().await;
    }
}

/// Sends the badge; failures are logged.
async fn show_badge(session: Option<&Connection>, unread: u64) {
    let Some(connection) = session else { return };
    if let Err(error) = badge::update(connection, unread).await {
        tracing::debug!(%error, "updating the launcher badge failed");
    }
}

/// 通知を一時停止: turns `Settings::notifications` off (`pause`) or back on.
async fn pause_notifications<B: Backend>(backend: &B, pause: bool) {
    let result = async {
        let settings = backend.settings().await?;
        if settings.notifications == !pause {
            return Ok(());
        }
        backend
            .set_settings(Settings {
                notifications: !pause,
                ..settings
            })
            .await
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(%error, pause, "changing notifications from the tray failed");
    }
}

/// What the user asked for in the tray; carried out by [`run`], because the tray's callbacks
/// must not block.
#[derive(Debug)]
enum Action {
    /// Raise or start the GUI, with the host's xdg-activation token.
    Open(Option<String>),
    /// Turn notifications off (`true`) or back on.
    PauseNotifications(bool),
    /// Quit the daemon and the GUI.
    Quit,
}

/// The StatusNotifierItem.
struct LineTray {
    view: View,
    actions: mpsc::UnboundedSender<Action>,
}

impl LineTray {
    fn send(&self, action: Action) {
        // Fails only while `run` is ending.
        let _ = self.actions.send(action);
    }
}

impl ksni::Tray for LineTray {
    fn id(&self) -> String {
        line_ipc::APP_ID.to_owned()
    }

    fn category(&self) -> Category {
        Category::Communications
    }

    fn title(&self) -> String {
        strings::tray_title(self.view.unread)
    }

    fn status(&self) -> Status {
        if self.view.unread > 0 {
            Status::NeedsAttention
        } else {
            Status::Active
        }
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        icon::pixmaps()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: strings::TRAY_NAME.to_owned(),
            description: strings::unread(self.view.unread),
            ..ToolTip::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Action::Open(activation_token()));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: strings::TRAY_OPEN.to_owned(),
                activate: Box::new(|tray: &mut Self| {
                    tray.send(Action::Open(activation_token()));
                }),
                ..StandardItem::default()
            }
            .into(),
            CheckmarkItem {
                label: strings::TRAY_PAUSE_NOTIFICATIONS.to_owned(),
                checked: self.view.paused,
                activate: Box::new(|tray: &mut Self| {
                    tray.send(Action::PauseNotifications(!tray.view.paused));
                }),
                ..CheckmarkItem::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: strings::TRAY_QUIT.to_owned(),
                activate: Box::new(|tray: &mut Self| tray.send(Action::Quit)),
                ..StandardItem::default()
            }
            .into(),
        ]
    }

    fn watcher_online(&self) {
        tracing::debug!("a tray host appeared; the tray is shown");
    }

    fn watcher_offline(&self, reason: OfflineReason) -> bool {
        tracing::debug!(?reason, "no tray host; the tray appears when one starts");
        // Keep the item, so it registers with the next watcher.
        true
    }
}

/// The xdg-activation token of the tray event being handled. Some hosts deliver it just after
/// the event, so ksni's own example looks again after 1 ms
/// ([ksni xdg_activation_token.rs](https://docs.rs/crate/ksni/0.3.8/source/examples/xdg_activation_token.rs)).
fn activation_token() -> Option<String> {
    ksni::current_xdg_activation_token().or_else(|| {
        std::thread::sleep(Duration::from_millis(1));
        ksni::current_xdg_activation_token()
    })
}
