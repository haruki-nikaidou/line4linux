//! App-facing view types shared by the engine `Backend` (line-service) and the IPC
//! protocol (line-ipc), so the daemon forwards results and events without translation.
//!
//! Research: `docs/src/prepare/linux-platform.md` §6.2 (requests, events, paging, media as
//! paths), `gpui-ce.md` §8.3 (snapshot on connect), `line-api.md` §3 (QR + PIN login) and
//! §4.4 (plaintext consent).

use std::ops::RangeInclusive;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::entities::message::Message;
use crate::entities::profile::Profile;
use crate::event::DomainEvent;
use crate::objects::content::{ContentType, Mention, Sticker, StickerImage, StickerKind, Sticon};
use crate::objects::e2ee::{E2eeState, PlaintextConsent};
use crate::objects::id::{ChatId, ClientMsgId, MessageId, Mid, Timestamp};
use crate::objects::send::SendState;
use crate::redacted::Redacted;

/// Messages per history page unless the GUI asks otherwise (`linux-platform.md` §6.2).
pub const HISTORY_PAGE_SIZE: u16 = 50;

/// Whether a chat is end-to-end encrypted, for the chat list and header badge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChatEncryption {
    /// Not probed yet.
    #[default]
    Unknown,
    /// Letter Sealing works for this chat.
    Sealed,
    /// The peer or group cannot use Letter Sealing; carries the user's plaintext answer.
    /// The GUI shows the persistent 「暗号化されていません」 badge.
    NotSealed(PlaintextConsent),
}

/// The last message of a chat, as shown in the chat list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagePreview {
    /// The message.
    pub id: MessageId,
    /// Sender.
    pub from: Mid,
    /// `createdTime`.
    pub at: Timestamp,
    /// Kind of content; the GUI renders a label for non-text kinds.
    pub content_type: ContentType,
    /// Text (possibly truncated by the engine), for text messages; the `ALT_TEXT` of Flex,
    /// rich and HTML messages.
    pub text: Option<Redacted<String>>,
    /// Encryption state.
    pub e2ee: E2eeState,
    /// Unsent by its sender.
    pub unsent: bool,
}

/// One row of the chat list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatListEntry {
    /// The chat.
    pub chat: ChatId,
    /// Display name (group name, or the peer's contact name).
    pub name: String,
    /// Whether the chat has a picture; fetch it with
    /// `MediaSource::Picture(chat.mid().clone())`.
    pub has_picture: bool,
    /// Last message.
    pub last_message: Option<MessagePreview>,
    /// Unread messages.
    pub unread: u32,
    /// Encryption badge state.
    pub encryption: ChatEncryption,
    /// Notifications disabled.
    pub muted: bool,
    /// Pinned as favourite.
    pub favorite: bool,
    /// Sort key: time of the last activity, newest first.
    pub last_activity: Timestamp,
}

/// Position in a chat's history: page strictly before this message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct HistoryCursor {
    /// `createdTime` of the boundary message.
    pub created_at: Timestamp,
    /// Its id (tie-breaker for equal times).
    pub id: MessageId,
}

impl HistoryCursor {
    /// The cursor just before `message`.
    pub fn before(message: &Message) -> Self {
        HistoryCursor {
            created_at: message.created_at,
            id: message.id,
        }
    }
}

/// A request for one page of history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryRequest {
    /// The chat.
    pub chat: ChatId,
    /// Load messages older than this; `None` = the newest page.
    pub before: Option<HistoryCursor>,
    /// Maximum messages (see [`HISTORY_PAGE_SIZE`]).
    pub limit: u16,
}

/// One page of history, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPage {
    /// The chat.
    pub chat: ChatId,
    /// Messages, ascending by `(created_at, id)`.
    pub messages: Vec<Message>,
    /// Cursor for the next older page; `None` once the beginning is reached.
    pub older: Option<HistoryCursor>,
}

/// What to send. Media is given as a local file path the daemon reads (same uid).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutgoingContent {
    /// Text with mentions and inline LINE emoji (both with UTF-16 offsets into `text`).
    Text {
        /// Body.
        text: Redacted<String>,
        /// Mentions.
        mentions: Vec<Mention>,
        /// Inline LINE emoji (`REPLACE` sticons); each covers its placeholder in `text`.
        sticons: Vec<Sticon>,
    },
    /// A sticker.
    Sticker(Sticker),
    /// An image file.
    Image {
        /// Local path.
        path: PathBuf,
    },
    /// A video file.
    Video {
        /// Local path.
        path: PathBuf,
    },
    /// An audio file.
    Audio {
        /// Local path.
        path: PathBuf,
    },
    /// Any file.
    File {
        /// Local path.
        path: PathBuf,
    },
    /// A location (`LOCATION`, content type 15). Coordinates in micro-degrees so the type
    /// stays `Eq`.
    Location(Redacted<LocationShare>),
}

/// A location to send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocationShare {
    /// Place name.
    pub title: Option<String>,
    /// Street address.
    pub address: Option<String>,
    /// Latitude in millionths of a degree.
    pub latitude_e6: i64,
    /// Longitude in millionths of a degree.
    pub longitude_e6: i64,
}

/// A message the user asked to send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outgoing {
    /// Chosen by the GUI; idempotency key across retries.
    pub client_msg_id: ClientMsgId,
    /// Target chat.
    pub chat: ChatId,
    /// Content.
    pub content: OutgoingContent,
    /// Reply target.
    pub reply_to: Option<MessageId>,
}

/// An outgoing message in the engine's send queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxEntry {
    /// What to send.
    pub outgoing: Outgoing,
    /// When it was queued.
    pub queued_at: Timestamp,
    /// Where it is.
    pub state: SendState,
}

/// What a media request is for.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaSource {
    /// The attachment of a message (image, video, audio, file).
    Message(MessageId),
    /// A sticker image.
    Sticker {
        /// `STKID`.
        sticker_id: String,
        /// `STKHASH`, when the message or package carries one.
        hash: Option<String>,
        /// Which image.
        image: StickerImage,
    },
    /// The profile or group picture of a mid.
    Picture(Mid),
    /// An inline LINE emoji (sticon) image.
    Sticon {
        /// Product id.
        product_id: String,
        /// Emoji id inside the product.
        sticon_id: String,
    },
}

/// A sticker package the user can send from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StickerPackage {
    /// `STKPKGID`.
    pub package_id: String,
    /// `STKVER`.
    pub version: Option<String>,
    /// Display name.
    pub name: String,
    /// What the stickers show and play; sent as `STKOPT`.
    pub kind: StickerKind,
    /// `STKHASH`: the package's `stickerHash`.
    pub hash: Option<String>,
    /// `STKID`s, in display order.
    pub stickers: Vec<String>,
}

impl StickerPackage {
    /// The `Sticker` to send for `sticker_id` of this package.
    pub fn sticker(&self, sticker_id: &str) -> Sticker {
        Sticker {
            package_id: self.package_id.clone(),
            sticker_id: sticker_id.to_owned(),
            version: self.version.clone(),
            text: None,
            option: self.kind.option().map(str::to_owned),
            hash: self.hash.clone(),
        }
    }

    /// The still image of `sticker_id` of this package, as the picker shows it.
    pub fn still_image(&self, sticker_id: &str) -> MediaSource {
        MediaSource::Sticker {
            sticker_id: sticker_id.to_owned(),
            hash: self.hash.clone(),
            image: StickerImage::Still,
        }
    }
}

/// An inline LINE emoji (sticon) product the user can type from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EmojiPackage {
    /// `productId`.
    pub product_id: String,
    /// Product version.
    pub version: Option<u32>,
    /// Display name.
    pub name: String,
    /// `sticonId`s, in display order.
    pub emojis: Vec<String>,
}

/// Most stickers in each of the picker's recent lists.
pub const RECENT_STICKERS: usize = 24;

/// What the composer's sticker and emoji pickers offer (`Request::GetPicker`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PickerCatalog {
    /// Sticker packages, in display order.
    pub stickers: Vec<StickerPackage>,
    /// Emoji products, in display order.
    pub emojis: Vec<EmojiPackage>,
    /// Stickers we sent, newest first, at most [`RECENT_STICKERS`].
    pub recent_used: Vec<Sticker>,
    /// Stickers others sent us, newest first, distinct, at most [`RECENT_STICKERS`].
    pub recent_received: Vec<Sticker>,
}

/// Thumbnail or original.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaVariant {
    /// Preview size.
    Thumbnail,
    /// Original file.
    Full,
}

/// A media fetch.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MediaRequest {
    /// What.
    pub source: MediaSource,
    /// Which size.
    pub variant: MediaVariant,
}

/// A downloaded (and decrypted) media file in the daemon's cache. The file is written
/// atomically before this is returned and is never rewritten in place (`gpui-ce.md` §8.3).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MediaFile {
    /// Absolute path, readable by the same user only.
    pub path: PathBuf,
}

/// A local full-text search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    /// Search text.
    pub text: Redacted<String>,
    /// Restrict to one chat.
    pub chat: Option<ChatId>,
    /// Maximum hits.
    pub limit: u16,
}

/// A byte range in a string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TextRange {
    /// Start byte (inclusive).
    pub start: u32,
    /// End byte (exclusive).
    pub end: u32,
}

/// One search result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    /// The chat.
    pub chat: ChatId,
    /// The message.
    pub message: MessageId,
    /// Sender.
    pub from: Mid,
    /// `createdTime`.
    pub at: Timestamp,
    /// Excerpt around the match.
    pub snippet: Redacted<String>,
    /// Matches inside `snippet` (byte offsets).
    pub matches: Vec<TextRange>,
}

/// Why a login attempt ended without success. Login is never retried automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LoginFailure {
    /// The QR code or PIN expired.
    Timeout,
    /// Cancelled by the user (here or on the phone).
    Cancelled,
    /// No Secret Service provider; credentials cannot be stored.
    NoSecretService,
    /// The keyring is locked.
    KeyringLocked,
    /// The client version is too old (`line-api.md` §1.1.1).
    UpgradeRequired,
    /// Network error.
    Network,
    /// A Talk-service RPC rejected the login with this code.
    Rejected {
        /// `TalkException.code` (`ErrorCode`), never a QR-login code.
        code: i32,
    },
    /// The QR-login service (`/acct/lgn/sq/v1`) rejected the login with this code. The
    /// numbers are their own namespace (`line-api.md` §3.2): e.g. 3 is
    /// `NOT_ALLOWED_QR_CODE_LOGIN` ("allow login" off on the phone), not `ErrorCode` 3.
    QrRejected {
        /// `SecondaryQrCodeException.code` (`SecondaryQrCodeErrorCode`).
        code: i32,
    },
}

/// One step of the QR + PIN login.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoginStep {
    /// Show this URL as a QR code to scan with the phone.
    Qr {
        /// The login URL (short-lived; never logged).
        url: Redacted<String>,
    },
    /// Show this PIN; the user enters it on the phone. Never logged or persisted.
    Pin {
        /// The PIN.
        pin: Redacted<String>,
    },
    /// Logged in.
    Done {
        /// Our profile.
        me: Profile,
    },
    /// The attempt ended; the user may start a new one.
    Error(LoginFailure),
}

/// Secret Service availability (`linux-platform.md` §3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyringState {
    /// No provider on the session bus: the daemon refuses to log in and explains setup.
    #[default]
    NoSecretService,
    /// The collection is locked; the user must unlock it.
    NeedsUnlock,
    /// Usable.
    Ready,
}

/// Event sync status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SyncState {
    /// Not syncing (logged out).
    #[default]
    Idle,
    /// Connecting to the server.
    Connecting,
    /// Fetching missed operations.
    CatchingUp,
    /// Up to date and receiving.
    Live,
    /// Disconnected; backing off.
    Offline {
        /// Seconds until the next attempt, when scheduled.
        retry_in_secs: Option<u32>,
    },
}

/// Why the session ended remotely.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KickReason {
    /// Another client took the login slot (e.g. official LINE for Windows/Mac).
    OtherDevice,
    /// Logged out or revoked from the phone or the server.
    Revoked,
    /// Any other reason, with the server code when there is one.
    Other {
        /// `TalkException.code`.
        code: Option<i32>,
    },
}

/// LINE session state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionState {
    /// No session.
    #[default]
    LoggedOut,
    /// A login is in progress (see [`LoginStep`]).
    LoggingIn,
    /// Logged in.
    LoggedIn {
        /// Our profile.
        me: Profile,
    },
    /// The session was ended remotely; the user must log in again.
    Kicked {
        /// Why.
        reason: KickReason,
    },
    /// The server requires a newer client; the daemon stopped and does not retry.
    UpgradeRequired,
}

/// The daemon's overall state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonState {
    /// Session.
    pub session: SessionState,
    /// Keyring.
    pub keyring: KeyringState,
    /// Sync.
    pub sync: SyncState,
    /// Running the synthetic demo backend (`line-daemon --demo`).
    pub demo: bool,
}

/// How much of a message a desktop notification shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NotificationPreview {
    /// Sender and text.
    #[default]
    Full,
    /// Sender only.
    SenderOnly,
    /// Neither.
    Hidden,
}

/// Device type the client identifies as (owner decision: `DESKTOPWIN` by default; never a
/// primary type). Takes effect at the next login.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceKind {
    /// `DESKTOPWIN` (shares the login slot with official LINE for Windows/Mac).
    #[default]
    DesktopWin,
    /// `IOSIPAD` (separate slot).
    IosIpad,
    /// `ANDROIDSECONDARY` (separate slot).
    AndroidSecondary,
}

impl DeviceKind {
    /// Whether logging in takes the login slot of official LINE for Windows/Mac, signing
    /// that session out (owner decision, AGENTS.md). The GUI warns before login when true.
    pub const fn shares_pc_login_slot(self) -> bool {
        matches!(self, DeviceKind::DesktopWin)
    }
}

/// What the Enter key does in the composer. Shift+Enter always inserts a newline and
/// Ctrl+Enter always sends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EnterKey {
    /// Enter sends.
    #[default]
    Send,
    /// Enter inserts a newline.
    Newline,
}

/// Which palette the GUI draws with (`ui-oklch.md` §5.6).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ColorScheme {
    /// Follow the desktop's colour scheme (the portal's `color-scheme`).
    #[default]
    System,
    /// Always the light palette.
    Light,
    /// Always the dark palette.
    Dark,
}

/// Values of the identity profile (`line-api.md` §1.1.1) that the user overrides. `None`
/// keeps the pinned default of the device type, or the machine's own name. The daemon
/// rejects a value no official client of the device type would send.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IdentityOverride {
    /// App version in `x-line-application` and `user-agent`.
    pub app_version: Option<String>,
    /// `systemVersion` in `x-line-application`.
    pub system_version: Option<String>,
    /// Login `systemName`, the device name shown on the phone (default: the hostname).
    pub hostname: Option<String>,
    /// Login `modelName` (default: the DMI product name).
    pub model: Option<String>,
}

/// The UI font sizes the GUI offers, in pixels per rem (`ui-oklch.md` §6).
pub const FONT_SIZES: RangeInclusive<u8> = 14..=20;

/// The default UI font size, gpui's own rem size.
pub const DEFAULT_FONT_SIZE: u8 = 16;

/// User settings the daemon owns, so they survive GUI restarts.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Settings {
    /// Desktop notifications on; off mutes every notification.
    pub notifications: bool,
    /// Notification content.
    pub notification_preview: NotificationPreview,
    /// Device type for the next login.
    pub device: DeviceKind,
    /// Identity values that replace the device type's pinned ones (next request or login).
    pub identity: IdentityOverride,
    /// The composer's Enter key.
    pub enter_key: EnterKey,
    /// The GUI's rem size in pixels, within [`FONT_SIZES`].
    pub font_size: u8,
    /// The GUI's palette.
    pub color_scheme: ColorScheme,
    /// Start the daemon with the graphical session (`linux-platform.md` §5.4).
    pub autostart: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            notifications: true,
            notification_preview: NotificationPreview::default(),
            device: DeviceKind::default(),
            identity: IdentityOverride::default(),
            enter_key: EnterKey::default(),
            font_size: DEFAULT_FONT_SIZE,
            color_scheme: ColorScheme::default(),
            autostart: true,
        }
    }
}

impl Settings {
    /// These settings with `device` for the next login. Choosing another device type drops
    /// the version overrides, whose shape depends on the device type; the names stay.
    pub fn with_device(mut self, device: DeviceKind) -> Settings {
        if device != self.device {
            self.device = device;
            self.identity.app_version = None;
            self.identity.system_version = None;
        }
        self
    }
}

/// The full state the daemon pushes first on every connection (and after a resync).
/// The GUI replaces all of its state with it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Daemon state.
    pub state: DaemonState,
    /// Login in progress, if any.
    pub login: Option<LoginStep>,
    /// Settings.
    pub settings: Settings,
    /// Chat list, newest activity first.
    pub chats: Vec<ChatListEntry>,
    /// Messages not yet sent (or failed).
    pub outbox: Vec<OutboxEntry>,
}

/// Everything the engine reports after the snapshot. Events are idempotent: applying one
/// that the snapshot already reflects is harmless.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppEvent {
    /// A change in LINE's state.
    Domain(DomainEvent),
    /// A chat-list row changed or appeared.
    ChatListUpdated(ChatListEntry),
    /// An outbox entry was added or changed state.
    Outbox(OutboxEntry),
    /// An outbox entry is gone (sent and replaced by the server copy, or discarded).
    OutboxRemoved {
        /// The entry.
        client_msg_id: ClientMsgId,
    },
    /// Login progress.
    LoginStep(LoginStep),
    /// Session state changed, including session kicked ([`SessionState::Kicked`]) and
    /// upgrade required ([`SessionState::UpgradeRequired`]).
    Session(SessionState),
    /// Sync state changed.
    Sync(SyncState),
    /// Keyring state changed (`NoSecretService`, `NeedsUnlock`, `Ready`).
    Keyring(KeyringState),
    /// Settings changed.
    Settings(Settings),
    /// The picker's catalogue changed (the owned products were refreshed, or a sticker was
    /// sent and leads 最近使ったスタンプ); a shown picker asks `GetPicker` again.
    PickerUpdated,
}

/// Why a request failed. Shared by the engine `Backend` and IPC responses. Messages are
/// for developers (English); the GUI maps variants to Japanese text.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Error, Serialize, Deserialize)]
pub enum AppError {
    /// The request needs a session.
    #[error("not logged in")]
    NotLoggedIn,
    /// No Secret Service provider.
    #[error("no Secret Service provider")]
    NoSecretService,
    /// The keyring is locked.
    #[error("keyring locked")]
    KeyringLocked,
    /// A login is already running, or none is to cancel.
    #[error("login state does not allow this")]
    LoginState,
    /// The chat, message or media does not exist.
    #[error("not found")]
    NotFound,
    /// The request is malformed or not allowed.
    #[error("invalid request: {0}")]
    Invalid(String),
    /// Rate limited.
    #[error("rate limited")]
    RateLimited,
    /// Network error.
    #[error("network error")]
    Network,
    /// The client is too old for the server.
    #[error("upgrade required")]
    UpgradeRequired,
    /// A Talk-service RPC answered with a `TalkException` code.
    #[error("server error {code}")]
    Server {
        /// `TalkException.code` (`ErrorCode`), never a QR-login code.
        code: i32,
    },
    /// The QR-login service answered with a `SecondaryQrCodeException` code (a separate
    /// namespace from [`AppError::Server`], `line-api.md` §3.2).
    #[error("QR login rejected with code {code}")]
    QrLoginRejected {
        /// `SecondaryQrCodeException.code` (`SecondaryQrCodeErrorCode`).
        code: i32,
    },
    /// The backend does not support this (e.g. in the demo).
    #[error("unsupported")]
    Unsupported,
    /// A bug or unexpected local failure.
    #[error("internal error: {0}")]
    Internal(String),
}
