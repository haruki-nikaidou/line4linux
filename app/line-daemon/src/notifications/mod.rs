//! Desktop notifications, owned by the daemon so they work while the GUI is closed
//! (`linux-platform.md` §2.1, §7.1–§7.3, §7.6).
//!
//! [`run`] follows the Backend's events through [`policy::Policy`] and shows one notification
//! per chat through our own `org.freedesktop.Notifications` proxy ([`proxy`]), replacing it
//! (`replaces_id`) for each new message and closing it once the chat is read. It asks the
//! server for its capabilities once and caches them until the server changes:
//!
//! - `actions`: `default` (open the chat) and `mark-read` (「既読にする」, always offered,
//!   owner decision D2);
//! - `inline-reply` (KDE Plasma, swaync): an `inline-reply` action whose text arrives as
//!   `NotificationReplied` and is sent to the chat;
//! - `body-markup`: the body is escaped.
//!
//! An `ActivationToken` that precedes an `ActionInvoked` is handed to the GUI launch/raise path
//! with the chat ([`Host::open_chat`]). All signals arrive on one match-rule stream, so a token
//! is always seen before the action it belongs to.

pub mod policy;
pub mod proxy;

use std::collections::HashMap;
use std::sync::Arc;

use futures::StreamExt as _;
use line_core::{
    AppError, AppEvent, ChatId, ChatListEntry, ClientMsgId, MessageId, Mid, NotificationPreview,
    Outgoing, OutgoingContent, Redacted, Snapshot,
};
use line_service::Backend;
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;
use zbus::{Connection, MatchRule, MessageStream, Variant, fdo, message};

use crate::adapter::BackendHandler;
use crate::gui::Gui;
use crate::strings;

use policy::{Decision, Policy};
use proxy::{
    ActionInvoked, ActivationToken, NotificationClosed, NotificationReplied, NotificationsProxy,
};

/// Action key of a click on the notification: open the chat.
pub const ACTION_DEFAULT: &str = "default";

/// Action key of 「既読にする」.
pub const ACTION_MARK_READ: &str = "mark-read";

/// Action key of the inline reply (KDE convention, also swaync).
pub const ACTION_INLINE_REPLY: &str = "inline-reply";

/// `category` hint of a received instant message.
pub const CATEGORY: &str = "im.received";

/// `sound-name` hint from the freedesktop sound naming specification.
pub const SOUND_NAME: &str = "message-new-instant";

/// `urgency` hint: normal.
const URGENCY_NORMAL: u8 = 1;

/// `expire_timeout`: the server's default.
const EXPIRE_DEFAULT: i32 = -1;

/// What the notifier needs from the rest of the daemon.
pub trait Host: Send + Sync + 'static {
    /// The Backend's current state.
    fn snapshot(&self) -> impl Future<Output = Snapshot> + Send;

    /// The name of a group member, if known.
    fn contact_name(&self, mid: Mid) -> impl Future<Output = Option<String>> + Send;

    /// 「既読にする」: sends a read receipt up to `up_to`.
    fn mark_read(
        &self,
        chat: ChatId,
        up_to: MessageId,
    ) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Sends an inline reply.
    fn send(&self, outgoing: Outgoing) -> impl Future<Output = Result<(), AppError>> + Send;

    /// The chat the GUI shows in its active window.
    fn focused_chat(&self) -> Option<ChatId>;

    /// Raises or starts the GUI on `chat`, with the server's activation token.
    fn open_chat(&self, chat: ChatId, token: Option<String>);
}

/// The daemon's [`Host`]: the served Backend and the GUI.
#[derive(Debug)]
pub struct DaemonHost<B> {
    handler: Arc<BackendHandler<B>>,
    gui: Arc<Gui>,
}

impl<B: Backend> DaemonHost<B> {
    /// Notifies from the Backend that `handler` serves, and raises `gui`.
    pub fn new(handler: Arc<BackendHandler<B>>, gui: Arc<Gui>) -> Self {
        DaemonHost { handler, gui }
    }
}

impl<B: Backend> Host for DaemonHost<B> {
    async fn snapshot(&self) -> Snapshot {
        self.handler.backend().snapshot().await
    }

    async fn contact_name(&self, mid: Mid) -> Option<String> {
        let contacts = self.handler.backend().get_contacts(vec![mid]).await.ok()?;
        contacts.first().map(|contact| contact.name().to_owned())
    }

    async fn mark_read(&self, chat: ChatId, up_to: MessageId) -> Result<(), AppError> {
        self.handler.backend().mark_read(chat, up_to).await
    }

    async fn send(&self, outgoing: Outgoing) -> Result<(), AppError> {
        self.handler.backend().send(outgoing).await
    }

    fn focused_chat(&self) -> Option<ChatId> {
        self.gui.focused_chat()
    }

    fn open_chat(&self, chat: ChatId, token: Option<String>) {
        if let Err(error) = self.gui.activate(token, Some(chat)) {
            tracing::error!(%error, "raising the GUI failed");
        }
    }
}

/// What the notification server supports, from `GetCapabilities`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// `actions`.
    pub actions: bool,
    /// `body-markup`: the body is interpreted as markup.
    pub body_markup: bool,
    /// `inline-reply` (KDE convention).
    pub inline_reply: bool,
}

impl Capabilities {
    /// Reads the capability list.
    pub fn from_list(list: &[String]) -> Self {
        let has = |name: &str| list.iter().any(|capability| capability == name);
        Capabilities {
            actions: has("actions"),
            body_markup: has("body-markup"),
            inline_reply: has("inline-reply"),
        }
    }
}

/// Shows notifications for the Backend events on `events` (subscribed before this is called)
/// over `connection` until the Backend closes its event channel. Fails only if the signals
/// of the notification server cannot be subscribed to; a missing server is logged and the
/// next notification tries again.
pub async fn run<H: Host>(
    connection: &Connection,
    host: &H,
    mut events: broadcast::Receiver<AppEvent>,
) -> zbus::Result<()> {
    let rule = MatchRule::builder()
        .msg_type(message::Type::Signal)
        .interface(proxy::INTERFACE)
        .path(proxy::PATH)
        .build()?;
    let mut signals = MessageStream::for_match_rule(rule, connection, None).await?;
    let dbus = fdo::DBusProxy::new(connection).await?;
    let mut owner_changes = dbus
        .receive_name_owner_changed_with_args(&[(0, proxy::BUS_NAME)])
        .await?;
    let mut notifier = Notifier {
        host,
        server: NotificationsProxy::new(connection).await?,
        policy: Policy::default(),
        capabilities: None,
        shown: HashMap::new(),
        chats: HashMap::new(),
        tokens: HashMap::new(),
    };
    notifier.reset().await;
    loop {
        tokio::select! {
            event = events.recv() => match event {
                // A session change replaces the chat list wholesale; a lag lost events.
                Ok(AppEvent::Session(_)) | Err(RecvError::Lagged(_)) => notifier.reset().await,
                Ok(event) => notifier.apply(&event).await,
                Err(RecvError::Closed) => return Ok(()),
            },
            Some(signal) = signals.next() => match signal {
                Ok(signal) => notifier.signal(signal).await,
                Err(error) => tracing::debug!(%error, "unreadable notification signal"),
            },
            Some(change) = owner_changes.next() => {
                // A server that only appeared (D-Bus activation by our first `Notify`)
                // replaced none, so what is shown stays valid.
                if change.args().is_ok_and(|args| args.old_owner().is_some()) {
                    notifier.server_changed();
                }
            }
        }
    }
}

/// The notification shown for a chat.
#[derive(Debug, Clone, Copy)]
struct Shown {
    id: u32,
    /// The message 「既読にする」 reads up to.
    up_to: MessageId,
}

struct Notifier<'a, H> {
    host: &'a H,
    server: NotificationsProxy<'a>,
    policy: Policy,
    capabilities: Option<Capabilities>,
    shown: HashMap<ChatId, Shown>,
    /// Notification id → chat, for the signals.
    chats: HashMap<u32, ChatId>,
    /// Activation tokens waiting for their action, by notification id.
    tokens: HashMap<u32, String>,
}

impl<H: Host> Notifier<'_, H> {
    async fn reset(&mut self) {
        let snapshot = self.host.snapshot().await;
        for decision in self.policy.reset(snapshot) {
            self.carry_out(decision).await;
        }
    }

    async fn apply(&mut self, event: &AppEvent) {
        let focused = self.host.focused_chat();
        if let Some(decision) = self.policy.apply(event, focused.as_ref()) {
            self.carry_out(decision).await;
        }
    }

    async fn carry_out(&mut self, decision: Decision) {
        match decision {
            Decision::Show(entry) => self.show(entry).await,
            Decision::Close(chat) => self.close(&chat).await,
            Decision::CloseAll => {
                let chats: Vec<ChatId> = self.shown.keys().cloned().collect();
                for chat in chats {
                    self.close(&chat).await;
                }
            }
        }
    }

    async fn capabilities(&mut self) -> Option<Capabilities> {
        if self.capabilities.is_none() {
            match self.server.get_capabilities().await {
                Ok(list) => {
                    tracing::debug!(capabilities = ?list, "notification server capabilities");
                    self.capabilities = Some(Capabilities::from_list(&list));
                }
                Err(error) => {
                    tracing::warn!(%error, "no notification server; the notification is dropped");
                }
            }
        }
        self.capabilities
    }

    async fn show(&mut self, entry: ChatListEntry) {
        let Some(last) = entry.last_message.as_ref() else {
            return;
        };
        let Some(capabilities) = self.capabilities().await else {
            return;
        };
        let preview = self.policy.settings().notification_preview;
        let sender = if policy::names_sender(&entry) && preview != NotificationPreview::Hidden {
            self.host.contact_name(last.from.clone()).await
        } else {
            None
        };
        let content = policy::content(&entry, sender.as_deref(), preview, capabilities.body_markup);

        let mut actions = Vec::new();
        if capabilities.actions {
            actions.extend([
                ACTION_DEFAULT,
                strings::ACTION_OPEN,
                ACTION_MARK_READ,
                strings::ACTION_MARK_READ,
            ]);
        }
        // Replying blind makes no sense when the notification hides whose message it is.
        let reply = capabilities.inline_reply && preview != NotificationPreview::Hidden;
        if reply {
            actions.extend([ACTION_INLINE_REPLY, strings::ACTION_REPLY]);
        }
        let mut hints = HashMap::from([
            ("desktop-entry", Variant::from(line_ipc::APP_ID)),
            ("category", Variant::from(CATEGORY)),
            ("sound-name", Variant::from(SOUND_NAME)),
            ("urgency", Variant::from(URGENCY_NORMAL)),
        ]);
        if reply {
            hints.insert(
                "x-kde-reply-placeholder-text",
                Variant::from(strings::REPLY_PLACEHOLDER),
            );
        }

        let replaces = self.shown.get(&entry.chat).map_or(0, |shown| shown.id);
        let result = self
            .server
            .notify(
                strings::NOTIFICATION_APP_NAME,
                replaces,
                "",
                &content.summary,
                &content.body,
                &actions,
                hints,
                EXPIRE_DEFAULT,
            )
            .await;
        let id = match result {
            Ok(id) => id,
            Err(error) => {
                tracing::warn!(%error, "showing a notification failed");
                // The server may be gone; ask the next one for its capabilities.
                self.capabilities = None;
                return;
            }
        };
        if replaces != 0 && replaces != id {
            self.forget_id(replaces);
        }
        let up_to = last.id;
        self.chats.insert(id, entry.chat.clone());
        self.shown.insert(entry.chat, Shown { id, up_to });
    }

    async fn close(&mut self, chat: &ChatId) {
        let Some(shown) = self.shown.remove(chat) else {
            return;
        };
        self.forget_id(shown.id);
        if let Err(error) = self.server.close_notification(shown.id).await {
            tracing::debug!(%error, "closing a notification failed");
        }
    }

    fn forget_id(&mut self, id: u32) {
        self.chats.remove(&id);
        self.tokens.remove(&id);
    }

    /// The server that showed our notifications went away: its ids and capabilities are not
    /// valid for the next one.
    fn server_changed(&mut self) {
        tracing::debug!("the notification server changed");
        self.capabilities = None;
        self.shown.clear();
        self.chats.clear();
        self.tokens.clear();
    }

    async fn signal(&mut self, message: zbus::Message) {
        if let Some(signal) = ActivationToken::from_message(message.clone()) {
            let Ok(args) = signal.args() else { return };
            if self.chats.contains_key(&args.id) {
                self.tokens
                    .insert(args.id, args.activation_token.to_owned());
            }
        } else if let Some(signal) = ActionInvoked::from_message(message.clone()) {
            let Ok(args) = signal.args() else { return };
            self.action(args.id, args.action_key).await;
        } else if let Some(signal) = NotificationReplied::from_message(message.clone()) {
            let Ok(args) = signal.args() else { return };
            self.reply(args.id, args.text).await;
        } else if let Some(signal) = NotificationClosed::from_message(message) {
            let Ok(args) = signal.args() else { return };
            if let Some(chat) = self.chats.get(&args.id).cloned() {
                self.shown.remove(&chat);
                self.forget_id(args.id);
            }
        }
    }

    async fn action(&mut self, id: u32, key: &str) {
        let Some(chat) = self.chats.get(&id).cloned() else {
            return;
        };
        match key {
            ACTION_DEFAULT => {
                tracing::debug!("notification clicked; opening the chat");
                let token = self.tokens.remove(&id);
                self.host.open_chat(chat, token);
            }
            ACTION_MARK_READ => {
                let Some(shown) = self.shown.get(&chat).copied() else {
                    return;
                };
                if let Err(error) = self.host.mark_read(chat, shown.up_to).await {
                    tracing::warn!(%error, "marking a chat read from its notification failed");
                }
            }
            // The text comes as `NotificationReplied`.
            _ => {}
        }
    }

    async fn reply(&mut self, id: u32, text: &str) {
        let Some(chat) = self.chats.get(&id).cloned() else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        let outgoing = Outgoing {
            client_msg_id: ClientMsgId::new_random(),
            chat,
            content: OutgoingContent::Text {
                text: Redacted::new(text.to_owned()),
                mentions: Vec::new(),
                sticons: Vec::new(),
            },
            reply_to: None,
        };
        if let Err(error) = self.host.send(outgoing).await {
            tracing::warn!(%error, "sending an inline reply failed");
        }
    }
}
