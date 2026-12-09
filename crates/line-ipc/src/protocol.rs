//! Frames, requests, responses and events of the daemon ↔ GUI protocol.
//!
//! Research: `docs/src/prepare/linux-platform.md` §6.2. The payload types come from
//! `line_core::app` so the daemon forwards engine results without translation. Nothing
//! here carries tokens, private keys or media key material; the login PIN and QR URL cross
//! inside `Redacted` and are never logged.

use serde::{Deserialize, Serialize};

use line_core::{
    AppError, AppEvent, Chat, ChatId, ChatListEntry, ClientMsgId, Contact, HistoryPage,
    HistoryRequest, MediaFile, MediaRequest, MessageId, Mid, Outgoing, PickerCatalog,
    PlaintextConsent, PredefinedReaction, SearchHit, SearchQuery, Settings, Snapshot,
};

/// One postcard-encoded frame.
///
/// Postcard is not self-describing, so variants `Hello` (0) and `Welcome` (1) and their
/// fields are **frozen**: every protocol version must decode them, which is what makes a
/// version mismatch detectable. Add new variants only at the end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Frame {
    /// GUI → daemon, first frame.
    Hello {
        /// The client's [`crate::PROTO_VERSION`].
        proto: u32,
        /// Free-form client build string (for logs).
        build: String,
    },
    /// Daemon → GUI, answer to `Hello`. With `error` set the daemon closes the connection.
    Welcome {
        /// The daemon's [`crate::PROTO_VERSION`].
        proto: u32,
        /// Free-form daemon build string.
        build: String,
        /// Why the connection is refused (English, for logs).
        error: Option<String>,
    },
    /// GUI → daemon request. `id` is unique per connection.
    Req {
        /// Correlation id.
        id: u64,
        /// The request.
        body: Request,
    },
    /// Daemon → GUI response to the `Req` with the same `id`. Responses may arrive in any
    /// order.
    Resp {
        /// Correlation id.
        id: u64,
        /// The result.
        body: Result<Response, AppError>,
    },
    /// Daemon → GUI push.
    Event {
        /// Sequence number (see [`Event`]).
        seq: u64,
        /// The event.
        body: Event,
    },
}

/// Everything the GUI can ask. One variant per MVP journey; no automation commands
/// (hard rule 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    /// The chat list → [`Response::Chats`].
    ListChats,
    /// A group or room → [`Response::Chat`] (`None` for 1:1 chats).
    GetChat {
        /// The chat.
        chat: ChatId,
    },
    /// Contacts by mid → [`Response::Contacts`] (unknown mids are left out).
    GetContacts {
        /// The mids.
        mids: Vec<Mid>,
    },
    /// One page of history → [`Response::History`].
    LoadHistory(HistoryRequest),
    /// Queue a message → [`Response::Done`]; progress arrives as `AppEvent::Outbox`.
    Send(Outgoing),
    /// Retry a failed outbox entry → [`Response::Done`].
    RetrySend {
        /// The entry.
        client_msg_id: ClientMsgId,
    },
    /// Drop an unsent outbox entry → [`Response::Done`].
    DiscardSend {
        /// The entry.
        client_msg_id: ClientMsgId,
    },
    /// Send a read receipt up to `up_to` → [`Response::Done`].
    MarkRead {
        /// The chat.
        chat: ChatId,
        /// Last message read.
        up_to: MessageId,
    },
    /// React to a message → [`Response::Done`].
    React {
        /// The message.
        message: MessageId,
        /// The reaction.
        reaction: PredefinedReaction,
    },
    /// Remove our reaction → [`Response::Done`].
    Unreact {
        /// The message.
        message: MessageId,
    },
    /// Unsend one of our messages → [`Response::Done`].
    Unsend {
        /// The message.
        message: MessageId,
    },
    /// Download (and decrypt) media into the cache → [`Response::Media`].
    FetchMedia(MediaRequest),
    /// Local search → [`Response::SearchHits`].
    Search(SearchQuery),
    /// Start a QR + PIN login → [`Response::Done`]; steps arrive as `AppEvent::LoginStep`.
    StartLogin,
    /// Cancel the running login → [`Response::Done`].
    CancelLogin,
    /// Log out and forget the session → [`Response::Done`].
    Logout,
    /// Ask the Secret Service to unlock the collection → [`Response::Done`].
    UnlockKeyring,
    /// Current settings → [`Response::Settings`].
    GetSettings,
    /// Replace the settings → [`Response::Done`]; also published as `AppEvent::Settings`.
    SetSettings(Settings),
    /// Record the user's plaintext answer for a chat → [`Response::Done`].
    SetPlaintextConsent {
        /// The chat.
        chat: ChatId,
        /// The answer.
        consent: PlaintextConsent,
    },
    /// Raise the GUI (sent by a second GUI instance); the daemon publishes
    /// [`Event::Activate`] → [`Response::Done`].
    ActivateGui {
        /// xdg-activation token, if the launcher got one.
        token: Option<String>,
        /// Chat to open.
        chat: Option<ChatId>,
    },
    /// The stickers and emoji the composer offers → [`Response::Picker`].
    GetPicker,
    /// The chat the GUI shows in its active window, `None` when the window is inactive or
    /// shows no chat → [`Response::Done`]. The daemon shows no notification for it and
    /// forgets it when no GUI is connected; it never reaches the Backend.
    SetFocus {
        /// The focused chat.
        chat: Option<ChatId>,
    },
}

/// Successful results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    /// The request was carried out (or queued).
    Done,
    /// The chat list.
    Chats(Vec<ChatListEntry>),
    /// A group or room; `None` for 1:1 chats.
    Chat(Option<Chat>),
    /// Contacts.
    Contacts(Vec<Contact>),
    /// A history page.
    History(HistoryPage),
    /// A media file in the cache.
    Media(MediaFile),
    /// Search results.
    SearchHits(Vec<SearchHit>),
    /// Settings.
    Settings(Settings),
    /// The sticker and emoji catalogue.
    Picker(PickerCatalog),
}

/// Pushed state. `seq` semantics:
///
/// - Every published event gets the next number of one daemon-wide counter.
/// - [`Event::Snapshot`] and [`Event::ResyncRequired`] carry the number of the last event
///   already reflected and do not consume a number.
/// - After a snapshot, a client sees consecutive numbers; the daemon never skips one
///   silently: when a client's queue overflows it sends `ResyncRequired` followed by a new
///   `Snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// Full state; replace everything (first event of every connection).
    Snapshot(Box<Snapshot>),
    /// An engine event.
    App(AppEvent),
    /// Raise the window, with an xdg-activation token when one is available.
    Activate {
        /// The token.
        token: Option<String>,
        /// Chat to open.
        chat: Option<ChatId>,
    },
    /// This client fell behind and events were dropped; a new `Snapshot` follows.
    ResyncRequired,
    /// The daemon is quitting at the user's request (the tray's 「終了」): the GUI quits too
    /// and does not reconnect, which would start the daemon again through socket activation.
    Quit,
}
