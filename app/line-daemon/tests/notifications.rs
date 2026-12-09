//! Desktop notifications against a fake `org.freedesktop.Notifications` server on a private
//! D-Bus session bus, like `dbus-run-session`: the test starts its own `dbus-daemon` (from the
//! dev shell) with a configuration that activates no services, so the user's real bus and
//! notification server are never touched.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use line_core::{
    AppError, AppEvent, ChatEncryption, ChatId, ChatListEntry, ContentType, DaemonState, E2eeState,
    MessageId, MessagePreview, Mid, NotificationPreview, Outgoing, OutgoingContent, Profile,
    Redacted, SessionState, Settings, Snapshot, Timestamp,
};
use line_daemon::notifications::proxy::{BUS_NAME, INTERFACE, PATH};
use line_daemon::notifications::{self, Host};
use line_daemon::strings;
use tempfile::TempDir;
use tokio::sync::{broadcast, mpsc};
use zbus::OwnedVariant;

const TIMEOUT: Duration = Duration::from_secs(10);

const ME: &str = "u00000000000000000000000000000001";
const PEER: &str = "u00000000000000000000000000000002";
const MEMBER: &str = "u00000000000000000000000000000003";
const GROUP: &str = "c00000000000000000000000000000004";

/// A private session bus; killed on drop.
struct Bus {
    child: Child,
    address: String,
    _dir: TempDir,
}

impl Bus {
    fn start() -> Bus {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("bus.conf");
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                dir.path().join("bus").display()
            ),
        )
        .unwrap();
        let mut child = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon (in the dev shell) must be on PATH");
        let mut address = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Bus {
            child,
            address: address.trim().to_owned(),
            _dir: dir,
        }
    }

    async fn connect(&self) -> zbus::Connection {
        zbus::connection::Builder::address(self.address.as_str())
            .build()
            .await
            .unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One `Notify` call as the server saw it.
#[derive(Debug, Clone, PartialEq)]
struct Notification {
    app_name: String,
    replaces_id: u32,
    summary: String,
    body: String,
    actions: Vec<String>,
    /// The string hints.
    hints: HashMap<String, String>,
    urgency: Option<u8>,
}

#[derive(Debug, Clone, PartialEq)]
enum ServerCall {
    Notify(Notification),
    Close(u32),
}

/// A notification server that records what it is asked and hands out ids from 1.
struct FakeServer {
    capabilities: Vec<String>,
    next_id: u32,
    calls: mpsc::UnboundedSender<ServerCall>,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl FakeServer {
    fn get_capabilities(&self) -> Vec<String> {
        self.capabilities.clone()
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        app_name: String,
        replaces_id: u32,
        _app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedVariant>,
        _expire_timeout: i32,
    ) -> u32 {
        let id = if replaces_id == 0 {
            self.next_id += 1;
            self.next_id
        } else {
            replaces_id
        };
        let urgency = hints.get("urgency").and_then(|v| u8::try_from(v).ok());
        let hints = hints
            .iter()
            .filter_map(|(key, value)| {
                Some((key.clone(), <&str>::try_from(value).ok()?.to_owned()))
            })
            .collect();
        let _ = self.calls.send(ServerCall::Notify(Notification {
            app_name,
            replaces_id,
            summary,
            body,
            actions,
            hints,
            urgency,
        }));
        id
    }

    fn close_notification(&mut self, id: u32) {
        let _ = self.calls.send(ServerCall::Close(id));
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        ("fake".into(), "line4linux".into(), "0".into(), "1.3".into())
    }
}

/// What the notifier asked the rest of the daemon to do.
#[derive(Debug, Clone, PartialEq)]
enum HostCall {
    Open(ChatId, Option<String>),
    MarkRead(ChatId, MessageId),
    Send(ChatId, String),
}

struct FakeHost {
    snapshot: Snapshot,
    focused: Mutex<Option<ChatId>>,
    calls: mpsc::UnboundedSender<HostCall>,
}

impl Host for FakeHost {
    async fn snapshot(&self) -> Snapshot {
        self.snapshot.clone()
    }

    async fn contact_name(&self, mid: Mid) -> Option<String> {
        (mid.as_str() == MEMBER).then(|| "メンバー".to_owned())
    }

    async fn mark_read(&self, chat: ChatId, up_to: MessageId) -> Result<(), AppError> {
        let _ = self.calls.send(HostCall::MarkRead(chat, up_to));
        Ok(())
    }

    async fn send(&self, outgoing: Outgoing) -> Result<(), AppError> {
        let OutgoingContent::Text { text, .. } = outgoing.content else {
            panic!("an inline reply is text");
        };
        let _ = self
            .calls
            .send(HostCall::Send(outgoing.chat, text.into_inner()));
        Ok(())
    }

    fn focused_chat(&self) -> Option<ChatId> {
        self.focused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn open_chat(&self, chat: ChatId, token: Option<String>) {
        let _ = self.calls.send(HostCall::Open(chat, token));
    }
}

fn chat(value: &str) -> ChatId {
    value.parse().unwrap()
}

fn message_id(value: i64) -> MessageId {
    MessageId::new(value).unwrap()
}

fn entry(
    chat_mid: &str,
    name: &str,
    unread: u32,
    id: i64,
    from: &str,
    text: &str,
) -> ChatListEntry {
    ChatListEntry {
        chat: chat(chat_mid),
        name: name.to_owned(),
        has_picture: false,
        last_message: Some(MessagePreview {
            id: message_id(id),
            from: from.parse().unwrap(),
            at: Timestamp::from_millis(id),
            content_type: ContentType::Text,
            text: Some(Redacted::new(text.to_owned())),
            e2ee: E2eeState::Plain,
            unsent: false,
        }),
        unread,
        encryption: ChatEncryption::Unknown,
        muted: false,
        favorite: false,
        last_activity: Timestamp::from_millis(id),
    }
}

fn snapshot(preview: NotificationPreview) -> Snapshot {
    Snapshot {
        state: DaemonState {
            session: SessionState::LoggedIn {
                me: Profile {
                    mid: ME.parse().unwrap(),
                    display_name: "自分".to_owned(),
                    status_message: None,
                    picture_path: None,
                },
            },
            ..DaemonState::default()
        },
        settings: Settings {
            notification_preview: preview,
            ..Settings::default()
        },
        chats: vec![
            entry(PEER, "ピア", 0, 1, PEER, "前のメッセージ"),
            entry(GROUP, "グループ", 0, 2, MEMBER, "前のメッセージ"),
        ],
        ..Snapshot::default()
    }
}

/// A running notifier with a fake server and host on a private bus.
struct Harness {
    server: zbus::Connection,
    server_calls: mpsc::UnboundedReceiver<ServerCall>,
    host: Arc<FakeHost>,
    host_calls: mpsc::UnboundedReceiver<HostCall>,
    events: broadcast::Sender<AppEvent>,
    _notifier: tokio::task::JoinHandle<zbus::Result<()>>,
    _bus: Bus,
}

impl Harness {
    async fn start(capabilities: &[&str], preview: NotificationPreview) -> Harness {
        let bus = Bus::start();
        let (server_tx, server_calls) = mpsc::unbounded_channel();
        let server = zbus::connection::Builder::address(bus.address.as_str())
            .name(BUS_NAME)
            .serve_at(
                PATH,
                FakeServer {
                    capabilities: capabilities.iter().map(|&c| c.to_owned()).collect(),
                    next_id: 0,
                    calls: server_tx,
                },
            )
            .build()
            .await
            .unwrap();

        let (host_tx, host_calls) = mpsc::unbounded_channel();
        let host = Arc::new(FakeHost {
            snapshot: snapshot(preview),
            focused: Mutex::new(None),
            calls: host_tx,
        });
        let (events, receiver) = broadcast::channel(64);
        let connection = bus.connect().await;
        let notifier = tokio::spawn({
            let host = Arc::clone(&host);
            async move { notifications::run(&connection, &*host, receiver).await }
        });
        Harness {
            server,
            server_calls,
            host,
            host_calls,
            events,
            _notifier: notifier,
            _bus: bus,
        }
    }

    fn update(&self, entry: ChatListEntry) {
        self.events.send(AppEvent::ChatListUpdated(entry)).unwrap();
    }

    async fn server_call(&mut self) -> ServerCall {
        tokio::time::timeout(TIMEOUT, self.server_calls.recv())
            .await
            .expect("no call reached the notification server")
            .unwrap()
    }

    async fn notification(&mut self) -> Notification {
        match self.server_call().await {
            ServerCall::Notify(notification) => notification,
            other => panic!("expected Notify, got {other:?}"),
        }
    }

    async fn host_call(&mut self) -> HostCall {
        tokio::time::timeout(TIMEOUT, self.host_calls.recv())
            .await
            .expect("the notifier asked the daemon for nothing")
            .unwrap()
    }

    /// Emits a notification signal with an id and a string (`ActionInvoked`,
    /// `ActivationToken`, `NotificationReplied`). Signals reach the notifier in order.
    async fn emit(&self, signal: &str, id: u32, text: &str) {
        self.server
            .emit_signal(None::<&str>, PATH, INTERFACE, signal, &(id, text))
            .await
            .unwrap();
    }

    /// Emits `NotificationClosed`.
    async fn emit_closed(&self, id: u32, reason: u32) {
        self.server
            .emit_signal(
                None::<&str>,
                PATH,
                INTERFACE,
                "NotificationClosed",
                &(id, reason),
            )
            .await
            .unwrap();
    }
}

fn actions(list: &[&str]) -> Vec<String> {
    list.iter().map(|&action| action.to_owned()).collect()
}

#[tokio::test]
async fn notifications_follow_the_chat_list_and_answer_actions_and_replies() {
    let mut h = Harness::start(
        &[
            "actions",
            "body",
            "body-markup",
            "inline-reply",
            "persistence",
        ],
        NotificationPreview::Full,
    )
    .await;

    // A new 1:1 message: one notification with every action the server supports.
    h.update(entry(PEER, "ピア", 1, 10, PEER, "こんにちは"));
    let first = h.notification().await;
    assert_eq!(first.app_name, strings::NOTIFICATION_APP_NAME);
    assert_eq!(first.replaces_id, 0);
    assert_eq!(first.summary, "ピア");
    assert_eq!(first.body, "こんにちは");
    assert_eq!(
        first.actions,
        actions(&[
            "default",
            strings::ACTION_OPEN,
            "mark-read",
            strings::ACTION_MARK_READ,
            "inline-reply",
            strings::ACTION_REPLY,
        ])
    );
    assert_eq!(first.hints["desktop-entry"], line_ipc::APP_ID);
    assert_eq!(first.hints["category"], "im.received");
    assert_eq!(first.hints["sound-name"], "message-new-instant");
    assert_eq!(
        first.hints["x-kde-reply-placeholder-text"],
        strings::REPLY_PLACEHOLDER
    );
    assert_eq!(first.urgency, Some(1));

    // A group message names its sender and is escaped for the body markup.
    h.update(entry(GROUP, "グループ", 1, 11, MEMBER, "<b>&</b>"));
    let group = h.notification().await;
    assert_eq!(group.replaces_id, 0);
    assert_eq!(group.summary, "グループ");
    assert_eq!(group.body, "メンバー: &lt;b&gt;&amp;&lt;/b&gt;");

    // The next 1:1 message replaces the chat's notification (id 1).
    h.update(entry(PEER, "ピア", 2, 12, PEER, "元気？"));
    let replaced = h.notification().await;
    assert_eq!(replaced.replaces_id, 1);
    assert_eq!(replaced.body, "元気？");

    // A click: the activation token comes first, then the default action.
    h.emit("ActivationToken", 1, "token-1").await;
    h.emit("ActionInvoked", 1, "default").await;
    assert_eq!(
        h.host_call().await,
        HostCall::Open(chat(PEER), Some("token-1".to_owned()))
    );

    // 「既読にする」 reads the group up to the message it showed.
    h.emit("ActionInvoked", 2, "mark-read").await;
    assert_eq!(
        h.host_call().await,
        HostCall::MarkRead(chat(GROUP), message_id(11))
    );

    // An inline reply is sent to the chat; signals for ids that are not ours are ignored.
    h.emit("ActionInvoked", 99, "default").await;
    h.emit("NotificationReplied", 1, "了解").await;
    assert_eq!(
        h.host_call().await,
        HostCall::Send(chat(PEER), "了解".to_owned())
    );

    // Reading the chat closes its notification.
    h.update(entry(PEER, "ピア", 0, 12, PEER, "元気？"));
    assert_eq!(h.server_call().await, ServerCall::Close(1));

    // Nothing for the chat the GUI shows in its active window, nor for our own messages.
    *h.host.focused.lock().unwrap() = Some(chat(GROUP));
    h.update(entry(GROUP, "グループ", 2, 13, MEMBER, "見てる？"));
    h.update(entry(PEER, "ピア", 0, 14, ME, "自分の発言"));
    h.update(entry(PEER, "ピア", 1, 15, PEER, "次"));
    let next = h.notification().await;
    assert_eq!((next.replaces_id, next.body.as_str()), (0, "次"));

    // A closed notification is forgotten: its actions do nothing (the group's 「既読にする」
    // after it is the next call; it still reads up to the message its notification showed)
    // and the next message shows a new one.
    h.emit_closed(3, 2).await;
    h.emit("ActionInvoked", 3, "mark-read").await;
    h.emit("ActionInvoked", 2, "mark-read").await;
    assert_eq!(
        h.host_call().await,
        HostCall::MarkRead(chat(GROUP), message_id(11))
    );
    h.update(entry(PEER, "ピア", 2, 16, PEER, "まだ？"));
    assert_eq!(h.notification().await.replaces_id, 0);
}

#[tokio::test]
async fn a_server_without_actions_and_a_hidden_preview_reveal_nothing() {
    let mut h = Harness::start(&["body"], NotificationPreview::Hidden).await;
    h.update(entry(GROUP, "グループ", 1, 10, MEMBER, "秘密"));
    let notification = h.notification().await;
    assert_eq!(notification.summary, strings::NOTIFICATION_APP_NAME);
    assert_eq!(notification.body, strings::NEW_MESSAGE);
    assert!(notification.actions.is_empty());
    assert!(
        !notification
            .hints
            .contains_key("x-kde-reply-placeholder-text")
    );

    // Turning notifications off closes what is shown.
    h.events
        .send(AppEvent::Settings(Settings {
            notifications: false,
            ..Settings::default()
        }))
        .unwrap();
    assert_eq!(h.server_call().await, ServerCall::Close(1));
}
