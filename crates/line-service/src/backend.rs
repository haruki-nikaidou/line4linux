//! The engine interface `line-daemon` serves over IPC.
//!
//! [`Backend`] has one method per `line_ipc::Request` variant that reaches the engine (all
//! but `ActivateGui` and `SetFocus`, which the daemon handles itself), plus
//! [`Backend::snapshot`] and the [`AppEvent`] stream. It speaks only `line-core` types so the
//! daemon maps it to the IPC `Handler` without translation (contract decision 1 in the M1
//! context; research: `docs/src/prepare/linux-platform.md` §6.2).

use line_core::{
    AppError, AppEvent, Chat, ChatId, ChatListEntry, ClientMsgId, Contact, FONT_SIZES, HistoryPage,
    HistoryRequest, MediaFile, MediaRequest, MessageId, Mid, Outgoing, PickerCatalog,
    PlaintextConsent, PredefinedReaction, SearchHit, SearchQuery, Settings, Snapshot,
};
use line_protocol::identity::{DeviceNames, IdentityProfile};
use tokio::sync::broadcast;

/// Capacity of the [`Backend::subscribe`] channel used by the implementations in this crate.
///
/// A subscriber that falls this far behind gets `RecvError::Lagged` and must resync
/// (take a new [`Backend::snapshot`]).
pub const EVENT_CHANNEL_CAPACITY: usize = 1024;

/// The daemon engine as seen by `line-daemon`.
///
/// Contract:
///
/// - **Events.** Every state change is published as an [`AppEvent`] on the broadcast channel
///   returned by [`subscribe`](Backend::subscribe); any number of subscribers (IPC clients,
///   notifications, the tray) receive every event emitted after they subscribed, in order.
///   Domain changes are persisted before they are emitted.
/// - **Snapshot consistency.** Subscribe first, then take the [`snapshot`](Backend::snapshot):
///   the snapshot reflects at least every event emitted before it was taken, and events are
///   idempotent, so applying one the snapshot already reflects is harmless. A subscriber
///   that gets `RecvError::Lagged` takes a new snapshot.
/// - **Commands** (send, read, react, unsend, login, settings, consent) return once the
///   command is accepted or queued; their effects arrive as events. Each command method
///   documents which events it emits.
/// - **Errors** are [`AppError`]: `NotLoggedIn` for session-bound requests without a
///   session, `NotFound` for unknown chats, messages or outbox entries, `Invalid` for
///   requests that are not allowed (for example unsending someone else's message),
///   `Unsupported` when an implementation cannot do something.
/// - **Concurrency.** Methods take `&self` and may run concurrently (the IPC server
///   dispatches requests of one connection concurrently).
pub trait Backend: Send + Sync + 'static {
    /// Full current state for a new IPC connection or after a resync.
    fn snapshot(&self) -> impl Future<Output = Snapshot> + Send;

    /// A new subscription to the event stream (see the trait docs for ordering and lag).
    fn subscribe(&self) -> broadcast::Receiver<AppEvent>;

    /// The chat list, newest activity first (`Request::ListChats`).
    fn list_chats(&self) -> impl Future<Output = Result<Vec<ChatListEntry>, AppError>> + Send;

    /// A group or room; `Ok(None)` for a known 1:1 chat, `NotFound` for an unknown chat
    /// (`Request::GetChat`).
    fn get_chat(&self, chat: ChatId)
    -> impl Future<Output = Result<Option<Chat>, AppError>> + Send;

    /// Contacts by mid, in the order asked; unknown mids are left out
    /// (`Request::GetContacts`).
    fn get_contacts(
        &self,
        mids: Vec<Mid>,
    ) -> impl Future<Output = Result<Vec<Contact>, AppError>> + Send;

    /// One page of history, oldest first, strictly before `request.before`; `older` is the
    /// cursor of the next older page, `None` once the beginning is reached
    /// (`Request::LoadHistory`).
    fn load_history(
        &self,
        request: HistoryRequest,
    ) -> impl Future<Output = Result<HistoryPage, AppError>> + Send;

    /// Queues a message (`Request::Send`). Emits `AppEvent::Outbox` for each state change
    /// and, once sent, `DomainEvent::MessageUpserted` with `client_msg_id` set followed by
    /// `AppEvent::OutboxRemoved`. A repeated `client_msg_id` is idempotent while the entry
    /// is still in the outbox. A send to a chat that cannot be sealed waits in
    /// `SendState::AwaitingConsent` until the user answers, and fails with
    /// `SendFailure::PlaintextRefused` if the answer is refused.
    fn send(&self, outgoing: Outgoing) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Requeues a failed outbox entry (`Request::RetrySend`); `Invalid` unless it failed.
    fn retry_send(
        &self,
        client_msg_id: ClientMsgId,
    ) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Drops an outbox entry that is not sent yet (`Request::DiscardSend`); emits
    /// `AppEvent::OutboxRemoved`.
    fn discard_send(
        &self,
        client_msg_id: ClientMsgId,
    ) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Sends a read receipt up to `up_to` (`Request::MarkRead`); emits
    /// `DomainEvent::Read` with our mid and the updated `AppEvent::ChatListUpdated`.
    fn mark_read(
        &self,
        chat: ChatId,
        up_to: MessageId,
    ) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Sets or replaces our reaction (`Request::React`); emits
    /// `DomainEvent::ReactionChanged`.
    fn react(
        &self,
        message: MessageId,
        reaction: PredefinedReaction,
    ) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Removes our reaction (`Request::Unreact`); emits `DomainEvent::ReactionChanged`
    /// with `reaction: None`.
    fn unreact(&self, message: MessageId) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Unsends one of our messages (`Request::Unsend`); emits `DomainEvent::MessageUnsent`.
    /// The local copy is kept, marked unsent.
    fn unsend(&self, message: MessageId) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Downloads (and decrypts) media into the cache and returns its path
    /// (`Request::FetchMedia`). The file is complete when this returns and is never
    /// rewritten in place.
    fn fetch_media(
        &self,
        request: MediaRequest,
    ) -> impl Future<Output = Result<MediaFile, AppError>> + Send;

    /// Local full-text search, newest first, at most `query.limit` hits (`Request::Search`).
    fn search(
        &self,
        query: SearchQuery,
    ) -> impl Future<Output = Result<Vec<SearchHit>, AppError>> + Send;

    /// Starts a QR + PIN login (`Request::StartLogin`); steps arrive as
    /// `AppEvent::LoginStep`, the result as `AppEvent::Session`. `LoginState` if a login is
    /// running or a session exists; `NoSecretService` / `KeyringLocked` when credentials
    /// cannot be stored. Never retried automatically.
    fn start_login(&self) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Cancels the running login (`Request::CancelLogin`); `LoginState` if none runs.
    fn cancel_login(&self) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Logs out and forgets the account (`Request::Logout`): its database and every keyring
    /// item (`session`, `e2ee-self`, `db-key`). Emits `AppEvent::Session(LoggedOut)`.
    fn logout(&self) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Asks the Secret Service to unlock the collection (`Request::UnlockKeyring`); emits
    /// `AppEvent::Keyring` when the state changes.
    fn unlock_keyring(&self) -> impl Future<Output = Result<(), AppError>> + Send;

    /// Current settings (`Request::GetSettings`).
    fn settings(&self) -> impl Future<Output = Result<Settings, AppError>> + Send;

    /// Replaces the settings (`Request::SetSettings`); emits `AppEvent::Settings`. Settings
    /// that [`validate_settings`] rejects fail with `Invalid` and change nothing.
    fn set_settings(&self, settings: Settings)
    -> impl Future<Output = Result<(), AppError>> + Send;

    /// Records the user's plaintext answer for a chat (`Request::SetPlaintextConsent`);
    /// emits the updated `AppEvent::ChatListUpdated` and releases or fails the outbox
    /// entries waiting in `SendState::AwaitingConsent` for that chat.
    fn set_plaintext_consent(
        &self,
        chat: ChatId,
        consent: PlaintextConsent,
    ) -> impl Future<Output = Result<(), AppError>> + Send;

    /// The sticker packages and emoji products the user can send from, in display order
    /// (`Request::GetPicker`). Images come through [`fetch_media`](Backend::fetch_media)
    /// with `MediaSource::Sticker` and `MediaSource::Sticon`.
    fn picker(&self) -> impl Future<Output = Result<PickerCatalog, AppError>> + Send;
}

/// Checks settings before a [`Backend`] stores them: the font size is within
/// [`FONT_SIZES`], and the identity overrides give a profile that
/// [`IdentityProfile::validate`] accepts for the chosen device type, so the client never
/// claims values no official client sends. `AppError::Invalid` otherwise.
pub fn validate_settings(settings: &Settings) -> Result<(), AppError> {
    if !FONT_SIZES.contains(&settings.font_size) {
        return Err(AppError::Invalid(format!(
            "font size {} is outside {}..={}",
            settings.font_size,
            FONT_SIZES.start(),
            FONT_SIZES.end()
        )));
    }
    // The machine's names are valid by construction; only the overrides are checked.
    IdentityProfile::for_device(settings.device.into(), DeviceNames::from_raw(None, None))
        .with_override(&settings.identity)
        .validate()
        .map_err(|error| AppError::Invalid(error.to_string()))
}

#[cfg(test)]
mod tests {
    use line_core::{DeviceKind, IdentityOverride};

    use super::*;

    fn with_identity(device: DeviceKind, identity: IdentityOverride) -> Settings {
        Settings {
            device,
            identity,
            ..Settings::default()
        }
    }

    #[test]
    fn font_size_must_be_within_the_offered_range() {
        for (size, ok) in [(13, false), (14, true), (20, true), (21, false)] {
            let settings = Settings {
                font_size: size,
                ..Settings::default()
            };
            assert_eq!(validate_settings(&settings).is_ok(), ok, "{size} px");
        }
    }

    #[test]
    fn identity_overrides_must_match_the_device_type() {
        let windows = IdentityOverride {
            app_version: Some("26.7.0.4100".to_owned()),
            system_version: Some("10.0.22631-11NT".to_owned()),
            hostname: Some("workstation".to_owned()),
            model: Some("ThinkPad".to_owned()),
        };
        let settings = with_identity(DeviceKind::DesktopWin, windows.clone());
        assert_eq!(validate_settings(&settings), Ok(()));
        // A Windows version on an iPad profile is refused …
        assert!(matches!(
            validate_settings(&with_identity(DeviceKind::IosIpad, windows.clone())),
            Err(AppError::Invalid(_))
        ));
        // … which is why choosing another device type drops the version overrides.
        let ipad = settings.with_device(DeviceKind::IosIpad);
        assert_eq!(validate_settings(&ipad), Ok(()));
        assert_eq!(ipad.identity.hostname, windows.hostname);

        for bad in [
            IdentityOverride {
                app_version: Some("26.7.0".to_owned()),
                ..IdentityOverride::default()
            },
            IdentityOverride {
                system_version: Some("11".to_owned()),
                ..IdentityOverride::default()
            },
            IdentityOverride {
                hostname: Some(" ".to_owned()),
                ..IdentityOverride::default()
            },
        ] {
            assert!(matches!(
                validate_settings(&with_identity(DeviceKind::DesktopWin, bad)),
                Err(AppError::Invalid(_))
            ));
        }
    }
}
