//! [`SendQueue`]: the outbox, one worker per chat, and the way of each message to
//! `sendMessage`: sealed, or plain after the user's consent, with the retry table of
//! [`policy`](super::policy).
//!
//! Research: `docs/src/prepare/line-api.md` §1.4 (`reqSeq`), §4.4 (building `sendMessage`),
//! §6.2 and `e2ee.md` §4.3 (error codes), §8 (the sealed envelope), §11 (what is sealed), §16
//! D7 (plaintext consent). Contract: `docs/src/architecture/service.md` ("Send pipeline").

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use line_api::{ApiError, ReqSeq, TalkApi};
use line_core::objects::content::keys;
use line_core::{
    AppError, AppEvent, ChatId, ChatKind, ClientMsgId, ContentMetadata, ContentType, DomainEvent,
    E2eeState, Message, MessageId, Mid, OutboxEntry, Outgoing, OutgoingContent, PlaintextConsent,
    RelatedMessage, RelationType, SendFailure, SendState, Timestamp,
};
use line_protocol::e2ee::{LocationPayload, Payload, SealVersion};
use line_protocol::idl;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use super::policy::{self, Fix, Recovery};
use super::{MediaSend, SealedUpload};
use crate::e2ee::{Invalidate, KeyError, SealKey, SealKeys, SealPlan, seal};
use crate::limit::RateLimiter;
use crate::store::{Store, StoreError, StoreReqSeq, Upsert};
use crate::sync::SentEchoes;

/// `contentMetadata` key of a sealed message's numeric content type (`e2ee.md` §8.3).
const CONTENT_TYPE_KEY: &str = "contentType";

/// The send queue of one session: the outbox state machine and its workers. Clones share it.
///
/// Entries live in the store's outbox ([`OutboxRepo`](crate::store::OutboxRepo)), so they
/// survive restarts. One worker task per chat with pending entries sends them in queue order.
pub struct SendQueue<A, S, K, M> {
    inner: Arc<Inner<A, S, K, M>>,
}

impl<A, S, K, M> Clone for SendQueue<A, S, K, M> {
    fn clone(&self) -> Self {
        SendQueue {
            inner: Arc::clone(&self.inner),
        }
    }
}

struct Inner<A, S, K, M> {
    me: Mid,
    api: A,
    store: S,
    req_seq: StoreReqSeq<S>,
    keys: K,
    media: M,
    limiter: RateLimiter,
    echoes: SentEchoes,
    events: broadcast::Sender<AppEvent>,
    /// Serializes outbox state changes of the workers and the commands, so a discard or a
    /// consent answer never races a worker taking the same entry.
    transitions: tokio::sync::Mutex<()>,
    workers: Mutex<HashMap<ChatId, Worker>>,
    /// Set once: by `shutdown`, or when the session is gone.
    stopped: watch::Sender<bool>,
}

struct Worker {
    /// Something was queued for the chat since the worker last looked.
    woken: bool,
    handle: JoinHandle<()>,
}

/// What a worker does after an entry.
enum Next {
    Continue,
    /// The session is gone (`LoggedOut`, `MustUpgrade`): the whole queue stops.
    Stop,
}

/// Why an entry's way to `sendMessage` ended without success.
enum Halt {
    /// The entry fails with this reason (not recorded yet).
    Fail(SendFailure),
    /// The entry fails (`Network`) and the queue stops.
    Stop,
    /// Already recorded: parked for consent, or discarded meanwhile.
    Done,
    /// The store failed; the worker gives up.
    Store(StoreError),
}

impl From<StoreError> for Halt {
    fn from(error: StoreError) -> Self {
        Halt::Store(error)
    }
}

impl Halt {
    /// A call other than `sendMessage` failed (key plan, media flow, nonce): no retry.
    fn api(error: &ApiError) -> Self {
        match policy::recovery(error, true) {
            Recovery::Stop => Halt::Stop,
            Recovery::Fail(reason) => Halt::Fail(reason),
            Recovery::Retry(_) => Halt::Fail(policy::exhausted(error)),
        }
    }

    fn key(error: KeyError) -> Self {
        match error {
            KeyError::Api(error) => Halt::api(&error),
            error => {
                warn!(%error, "send queue: the key store failed");
                Halt::Fail(SendFailure::Network)
            }
        }
    }
}

/// The media step of the current route, kept across retries while the route stays.
enum Prepared {
    None,
    Sealed(SealedUpload),
    Plain(ContentMetadata),
}

/// A message ready for `sendMessage` and the metadata of its local copy.
struct Built {
    wire: idl::Message,
    local: ContentMetadata,
}

impl<A, S, K, M> SendQueue<A, S, K, M>
where
    A: TalkApi + 'static,
    S: Store + Clone + 'static,
    K: SealKeys + 'static,
    M: MediaSend + 'static,
{
    /// A queue sending as `me` through `api` (wrapped in [`Limited`](crate::limit::Limited)
    /// with `limiter` by the engine), with `reqSeq` values from `store`'s `talk` counter.
    // Each argument is a separate seam the engine wires; a builder would only rename them.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        me: Mid,
        api: A,
        store: S,
        keys: K,
        media: M,
        limiter: RateLimiter,
        echoes: SentEchoes,
        events: broadcast::Sender<AppEvent>,
    ) -> Self {
        SendQueue {
            inner: Arc::new(Inner {
                me,
                api,
                req_seq: StoreReqSeq::talk(store.clone()),
                store,
                keys,
                media,
                limiter,
                echoes,
                events,
                transitions: tokio::sync::Mutex::new(()),
                workers: Mutex::new(HashMap::new()),
                stopped: watch::Sender::new(false),
            }),
        }
    }

    /// Recovers the outbox after a restart and starts the workers; call once, before the
    /// first command. An entry still `Sending` becomes `Failed { Network }`: it may or may not
    /// have reached LINE, so resending is the user's call. `Queued` entries are sent;
    /// `AwaitingConsent` and `Failed` entries stay as they are.
    pub async fn start(&self) -> Result<(), AppError> {
        let inner = &self.inner;
        let mut chats = Vec::new();
        {
            let _transitions = inner.transitions.lock().await;
            for entry in inner.store.outbox().await? {
                let id = entry.outgoing.client_msg_id;
                match entry.state {
                    SendState::Sending => {
                        let failed = SendState::Failed {
                            reason: SendFailure::Network,
                        };
                        inner.transition(id, failed).await?;
                    }
                    // Stored and marked sent; only the removal was missing.
                    SendState::Sent { .. } => {
                        inner.store.remove_outbox(id).await?;
                        inner.emit(AppEvent::OutboxRemoved { client_msg_id: id });
                    }
                    SendState::Queued if !chats.contains(&entry.outgoing.chat) => {
                        chats.push(entry.outgoing.chat);
                    }
                    SendState::Queued | SendState::AwaitingConsent | SendState::Failed { .. } => {}
                }
            }
        }
        for chat in chats {
            inner.wake(chat);
        }
        Ok(())
    }

    /// Queues `outgoing` and returns; its states arrive as `AppEvent::Outbox`. An empty text
    /// is `Invalid`, a group or room this account does not know `NotFound`. A `client_msg_id`
    /// already in the outbox is accepted again without effect.
    pub async fn send(&self, outgoing: Outgoing) -> Result<(), AppError> {
        let inner = &self.inner;
        if let OutgoingContent::Text { text, .. } = &outgoing.content
            && text.expose().trim().is_empty()
        {
            return Err(AppError::Invalid("empty text".into()));
        }
        if outgoing.chat.kind() != ChatKind::Peer
            && inner.store.chat(&outgoing.chat).await?.is_none()
        {
            return Err(AppError::NotFound);
        }
        let chat = outgoing.chat.clone();
        let entry = OutboxEntry {
            outgoing,
            queued_at: now(),
            state: SendState::Queued,
        };
        if inner.store.enqueue(entry.clone()).await? == Upsert::Unchanged {
            return Ok(());
        }
        inner.emit(AppEvent::Outbox(entry));
        inner.wake(chat);
        Ok(())
    }

    /// Queues a failed entry again (a new attempt with a new `reqSeq`). `NotFound` when absent,
    /// `Invalid` unless it failed.
    pub async fn retry(&self, id: ClientMsgId) -> Result<(), AppError> {
        let inner = &self.inner;
        let chat = {
            let _transitions = inner.transitions.lock().await;
            let entry = inner
                .store
                .outbox_entry(id)
                .await?
                .ok_or(AppError::NotFound)?;
            if !matches!(entry.state, SendState::Failed { .. }) {
                return Err(AppError::Invalid("only failed sends can be retried".into()));
            }
            inner.transition(id, SendState::Queued).await?;
            entry.outgoing.chat
        };
        inner.wake(chat);
        Ok(())
    }

    /// Drops an entry that is not being sent. `NotFound` when absent, `Invalid` while
    /// `Sending`.
    pub async fn discard(&self, id: ClientMsgId) -> Result<(), AppError> {
        let inner = &self.inner;
        let chat = {
            let _transitions = inner.transitions.lock().await;
            let entry = inner
                .store
                .outbox_entry(id)
                .await?
                .ok_or(AppError::NotFound)?;
            if entry.state == SendState::Sending {
                return Err(AppError::Invalid("the message is being sent".into()));
            }
            inner.store.remove_outbox(id).await?;
            entry.outgoing.chat
        };
        inner.emit(AppEvent::OutboxRemoved { client_msg_id: id });
        // Entries queued behind one that awaited consent may go now.
        inner.wake(chat);
        Ok(())
    }

    /// Stores the user's plaintext answer for `chat` (asked once per chat) and publishes the
    /// chat's row. `Granted` queues the chat's entries awaiting consent again (each starts a
    /// new attempt); `Refused` fails them with `PlaintextRefused`.
    pub async fn set_consent(
        &self,
        chat: ChatId,
        consent: PlaintextConsent,
    ) -> Result<(), AppError> {
        let inner = &self.inner;
        {
            let _transitions = inner.transitions.lock().await;
            inner.store.set_plaintext_consent(&chat, consent).await?;
            inner.emit_list(&chat).await?;
            let released = match consent {
                PlaintextConsent::Granted => Some(SendState::Queued),
                PlaintextConsent::Refused => Some(SendState::Failed {
                    reason: SendFailure::PlaintextRefused,
                }),
                PlaintextConsent::NotAsked => None,
            };
            if let Some(state) = released {
                for entry in inner.store.outbox().await? {
                    if entry.outgoing.chat == chat && entry.state == SendState::AwaitingConsent {
                        inner
                            .transition(entry.outgoing.client_msg_id, state)
                            .await?;
                    }
                }
            }
        }
        inner.wake(chat);
        Ok(())
    }

    /// Stops the workers once their current entry is done (a worker waiting for a rate-limit
    /// pause stops at once) and waits for them. Entries left `Queued` are sent after the next
    /// [`start`](Self::start).
    pub async fn shutdown(&self) {
        let handles = self.inner.stop();
        for handle in handles {
            if let Err(error) = handle.await {
                warn!(%error, "send queue: a worker panicked");
            }
        }
    }
}

impl<A, S, K, M> Inner<A, S, K, M>
where
    A: TalkApi + 'static,
    S: Store + Clone + 'static,
    K: SealKeys + 'static,
    M: MediaSend + 'static,
{
    fn emit(&self, event: AppEvent) {
        // No subscriber is not an error: the events are also in the store.
        let _ = self.events.send(event);
    }

    async fn emit_list(&self, chat: &ChatId) -> Result<(), StoreError> {
        if let Some(entry) = self.store.list_entry(chat).await? {
            self.emit(AppEvent::ChatListUpdated(entry));
        }
        Ok(())
    }

    /// Moves entry `id` to `state` and publishes it; `false` when it was discarded meanwhile.
    async fn transition(&self, id: ClientMsgId, state: SendState) -> Result<bool, StoreError> {
        match self.store.set_outbox_state(id, state).await {
            Ok(entry) => {
                self.emit(AppEvent::Outbox(entry));
                Ok(true)
            }
            Err(StoreError::NotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn workers(&self) -> MutexGuard<'_, HashMap<ChatId, Worker>> {
        self.workers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopped(&self) -> bool {
        *self.stopped.borrow()
    }

    /// Sets the stop flag and takes the running workers' handles.
    fn stop(&self) -> Vec<JoinHandle<()>> {
        self.stopped.send_replace(true);
        self.workers()
            .drain()
            .map(|(_, worker)| worker.handle)
            .collect()
    }

    /// Makes sure a worker looks at `chat`'s entries: starts one, or tells the running one to
    /// look again before it ends.
    fn wake(self: &Arc<Self>, chat: ChatId) {
        let mut workers = self.workers();
        if self.stopped() {
            return;
        }
        match workers.entry(chat) {
            Entry::Occupied(mut slot) => slot.get_mut().woken = true,
            Entry::Vacant(slot) => {
                // Spawned under the lock, so the task cannot end before its slot exists.
                let handle = tokio::spawn(Arc::clone(self).run(slot.key().clone()));
                slot.insert(Worker {
                    woken: false,
                    handle,
                });
            }
        }
    }

    /// The worker found nothing to send: it ends unless it was woken meanwhile.
    fn idle(&self, chat: &ChatId) -> bool {
        let mut workers = self.workers();
        match workers.get_mut(chat) {
            Some(worker) if worker.woken && !self.stopped() => {
                worker.woken = false;
                false
            }
            _ => {
                workers.remove(chat);
                true
            }
        }
    }

    /// One chat's worker: its entries in queue order until none is left to send.
    async fn run(self: Arc<Self>, chat: ChatId) {
        let mut stopped = self.stopped.subscribe();
        loop {
            if self.stopped() {
                break;
            }
            let entry = match self.next_queued(&chat).await {
                Ok(Some(entry)) => entry,
                Ok(None) if self.idle(&chat) => return,
                Ok(None) => continue,
                Err(error) => {
                    warn!(%error, "send queue: reading the outbox failed");
                    break;
                }
            };
            let ready = tokio::select! {
                ready = self.limiter.wait_ready() => ready,
                _ = stopped.wait_for(|stopped| *stopped) => break,
            };
            let next = match ready {
                Ok(()) => self.process(entry).await,
                // `ABUSE_BLOCK`: nothing will be sent in this process.
                Err(_) => self.fail_queued(&chat).await.map(|()| Next::Continue),
            };
            match next {
                Ok(Next::Continue) => {}
                Ok(Next::Stop) => {
                    self.stopped.send_replace(true);
                    break;
                }
                Err(error) => {
                    warn!(%error, "send queue: storage failed");
                    break;
                }
            }
        }
        self.workers().remove(&chat);
    }

    /// The chat's next entry to send: its first `Queued` entry, unless an entry awaiting
    /// consent comes first (later entries wait behind it). Failed entries are passed over.
    async fn next_queued(&self, chat: &ChatId) -> Result<Option<OutboxEntry>, StoreError> {
        for entry in self.store.outbox().await? {
            if entry.outgoing.chat != *chat {
                continue;
            }
            match entry.state {
                SendState::Queued => return Ok(Some(entry)),
                SendState::AwaitingConsent => return Ok(None),
                SendState::Sending | SendState::Sent { .. } | SendState::Failed { .. } => {}
            }
        }
        Ok(None)
    }

    /// Fails every entry of `chat` still queued with `RateLimited` (`ABUSE_BLOCK`).
    async fn fail_queued(&self, chat: &ChatId) -> Result<(), StoreError> {
        let _transitions = self.transitions.lock().await;
        for entry in self.store.outbox().await? {
            if entry.outgoing.chat == *chat && entry.state == SendState::Queued {
                let failed = SendState::Failed {
                    reason: SendFailure::RateLimited,
                };
                self.transition(entry.outgoing.client_msg_id, failed)
                    .await?;
            }
        }
        Ok(())
    }

    /// Sends one entry and records how that ended.
    async fn process(&self, entry: OutboxEntry) -> Result<Next, StoreError> {
        let id = entry.outgoing.client_msg_id;
        let (reason, next) = match self.deliver(&entry.outgoing).await {
            Ok(()) | Err(Halt::Done) => return Ok(Next::Continue),
            Err(Halt::Store(error)) => return Err(error),
            Err(Halt::Fail(reason)) => (reason, Next::Continue),
            Err(Halt::Stop) => (SendFailure::Network, Next::Stop),
        };
        debug!(%id, ?reason, "send queue: a send failed");
        self.transition(id, SendState::Failed { reason }).await?;
        Ok(next)
    }

    /// One attempt: the route, a fresh `reqSeq`, then `sendMessage` with retries.
    async fn deliver(&self, outgoing: &Outgoing) -> Result<(), Halt> {
        let id = outgoing.client_msg_id;
        let chat = &outgoing.chat;
        let content_type = policy::content_type(&outgoing.content);
        let key = self.route(id, chat, content_type).await?;
        {
            let _transitions = self.transitions.lock().await;
            if !self.transition(id, SendState::Sending).await? {
                return Err(Halt::Done);
            }
        }
        let seq = ReqSeq::next(&self.req_seq).await?;
        self.echoes.expect(seq, chat.clone());
        let result = self
            .send_with_retries(outgoing, content_type, seq, key)
            .await;
        if result.is_err() {
            self.echoes.forget(seq);
        }
        result
    }

    /// How the message goes out now: `Some(key)` sealed, `None` plain. A type that is never
    /// sealed goes plain without consent. Otherwise the key plan and, for media, the flow
    /// decide, the chat's badge is stored, and a message that is not sealed takes the consent
    /// path.
    async fn route(
        &self,
        id: ClientMsgId,
        chat: &ChatId,
        content_type: ContentType,
    ) -> Result<Option<SealKey>, Halt> {
        if !policy::sealable(content_type) {
            return Ok(None);
        }
        let plan = self.keys.seal_plan(chat).await.map_err(Halt::key)?;
        let flow = if policy::is_media(content_type) && policy::plan_allows(&plan, content_type) {
            let flow = self.media.flow(chat, content_type).await;
            Some(flow.map_err(|error| Halt::api(&error))?)
        } else {
            None
        };
        let sealable = matches!(plan, SealPlan::Sealed(_));
        self.store.set_sealable(chat, sealable).await?;
        match policy::seal_key(plan, content_type, flow) {
            Some(key) => Ok(Some(key)),
            None => self.consent(id, chat).await.map(|()| None),
        }
    }

    /// The consent path (`e2ee.md` §16 D7): `Ok` sends plain (`Granted`), `Refused` fails,
    /// `NotAsked` parks the entry in `AwaitingConsent`, the GUI's cue to ask once for the chat.
    async fn consent(&self, id: ClientMsgId, chat: &ChatId) -> Result<(), Halt> {
        {
            // Read and park under the lock, so a concurrent answer is never missed.
            let _transitions = self.transitions.lock().await;
            match self.store.plaintext_consent(chat).await? {
                PlaintextConsent::Granted => return Ok(()),
                PlaintextConsent::Refused => {
                    return Err(Halt::Fail(SendFailure::PlaintextRefused));
                }
                PlaintextConsent::NotAsked => {
                    self.transition(id, SendState::AwaitingConsent).await?;
                }
            }
        }
        // The badge now reads 「暗号化されていません」.
        self.emit_list(chat).await?;
        Err(Halt::Done)
    }

    /// `sendMessage` with `seq` and the fixes of the retry table, at most
    /// [`MAX_RETRIES`](policy::MAX_RETRIES) times; `key` is the first route.
    async fn send_with_retries(
        &self,
        outgoing: &Outgoing,
        content_type: ContentType,
        seq: ReqSeq,
        mut key: Option<SealKey>,
    ) -> Result<(), Halt> {
        let id = outgoing.client_msg_id;
        let chat = &outgoing.chat;
        let sealable = policy::sealable(content_type);
        let mut prepared = Prepared::None;
        let mut retries = 0;
        loop {
            let built = self
                .build(outgoing, content_type, key.as_ref(), &mut prepared)
                .await?;
            let error = match self.api.send_message(seq, built.wire).await {
                Ok(server) => {
                    return self
                        .sent(
                            outgoing,
                            content_type,
                            key.as_ref(),
                            &prepared,
                            built.local,
                            server,
                        )
                        .await;
                }
                Err(error) => error,
            };
            let fix = match policy::recovery(&error, sealable) {
                Recovery::Fail(reason) => return Err(Halt::Fail(reason)),
                Recovery::Stop => return Err(Halt::Stop),
                Recovery::Retry(_) if retries == policy::MAX_RETRIES => {
                    return Err(Halt::Fail(policy::exhausted(&error)));
                }
                Recovery::Retry(fix) => fix,
            };
            retries += 1;
            debug!(%id, retry = retries, ?fix, "send queue: sending again");
            key = match fix {
                Fix::Reseal if key.is_some() => key,
                // A plain send into a chat that requires sealing: plan again with a fresh
                // negotiation; plaintext is no answer here.
                Fix::Reseal => {
                    self.keys.invalidate(chat, Invalidate::Negotiation).await;
                    match self.route(id, chat, content_type).await? {
                        Some(key) => Some(key),
                        None => return Err(Halt::Fail(policy::exhausted(&error))),
                    }
                }
                Fix::Renegotiate => {
                    self.keys.invalidate(chat, Invalidate::Negotiation).await;
                    self.route(id, chat, content_type).await?
                }
                Fix::NotAllowed => {
                    self.keys.mark_not_allowed(chat).await;
                    self.store.set_sealable(chat, false).await?;
                    self.consent(id, chat).await?;
                    None
                }
                Fix::RecreateGroupKey => {
                    self.keys.invalidate(chat, Invalidate::GroupKey).await;
                    self.route(id, chat, content_type).await?
                }
                Fix::RefreshMediaFlow => {
                    self.media.refresh_flow(chat).await;
                    prepared = Prepared::None;
                    self.route(id, chat, content_type).await?
                }
            };
        }
    }

    /// The `sendMessage` argument for `key` (sealed) or plain, after the media step.
    async fn build(
        &self,
        outgoing: &Outgoing,
        content_type: ContentType,
        key: Option<&SealKey>,
        prepared: &mut Prepared,
    ) -> Result<Built, Halt> {
        let chat = &outgoing.chat;
        if policy::is_media(content_type) {
            *prepared = match (key, std::mem::replace(prepared, Prepared::None)) {
                (Some(_), Prepared::Sealed(upload)) => Prepared::Sealed(upload),
                (None, Prepared::Plain(metadata)) => Prepared::Plain(metadata),
                (Some(_), _) => Prepared::Sealed(
                    self.media
                        .upload_sealed(chat, &outgoing.content)
                        .await
                        .map_err(Halt::Fail)?,
                ),
                (None, _) => Prepared::Plain(
                    self.media
                        .plain_metadata(&outgoing.content)
                        .await
                        .map_err(Halt::Fail)?,
                ),
            };
        }
        let mut metadata = match prepared {
            Prepared::Sealed(upload) => upload.metadata.clone(),
            Prepared::Plain(metadata) => metadata.clone(),
            Prepared::None => ContentMetadata::new(),
        };
        let mut message = idl::Message {
            to: Some(chat.as_str().to_owned()),
            content_type: Some(idl::ContentType(content_type.to_i32())),
            ..idl::Message::default()
        };
        if let Some(reply_to) = outgoing.reply_to {
            message.related_message_id = Some(reply_to.to_string());
            message.message_relation_type = Some(idl::MessageRelationType::REPLY);
            message.related_message_service_code = Some(idl::ServiceCode::TALK);
        }
        match &outgoing.content {
            OutgoingContent::Text {
                mentions, sticons, ..
            } => {
                // `MENTION` stays plaintext in both modes (`e2ee.md` §11).
                metadata.set_mentions(mentions);
                metadata.set_sticons(sticons);
            }
            OutgoingContent::Sticker(sticker) => metadata.set_sticker(sticker),
            _ => {}
        }
        let Some(key) = key else {
            message.from = Some(self.me.as_str().to_owned());
            match &outgoing.content {
                OutgoingContent::Text { text, .. } => message.text = Some(text.expose().clone()),
                OutgoingContent::Location(share) => {
                    let share = share.expose();
                    message.location = Some(idl::Location {
                        title: share.title.clone(),
                        address: share.address.clone(),
                        latitude: Some(degrees(share.latitude_e6)),
                        longitude: Some(degrees(share.longitude_e6)),
                        ..idl::Location::default()
                    });
                }
                _ => {}
            }
            message.content_metadata = Some(wire_map(&metadata));
            return Ok(Built {
                wire: message,
                local: metadata,
            });
        };

        // Sealed: `from`, `text` and `location` stay off the wire (`e2ee.md` §8.1); `REPLACE`
        // and the media key go inside the ciphertext.
        let mut local = metadata.clone();
        let payload = match (&outgoing.content, &*prepared) {
            (OutgoingContent::Text { text, .. }, _) => Payload::Text {
                text: text.expose().clone(),
                replace: metadata.remove(keys::REPLACE).map(|replace| {
                    serde_json::from_str(&replace).expect("set_sticons writes valid JSON")
                }),
            },
            (OutgoingContent::Location(share), _) => {
                let share = share.expose();
                Payload::Location(LocationPayload {
                    title: share.title.clone(),
                    address: share.address.clone(),
                    latitude: degrees(share.latitude_e6),
                    longitude: degrees(share.longitude_e6),
                    phone: None,
                    category_id: None,
                    provider: None,
                    accuracy: None,
                    altitude_meters: None,
                })
            }
            (_, Prepared::Sealed(upload)) => {
                if let Some(name) = &upload.file_name {
                    local.insert(keys::FILE_NAME, name.clone());
                }
                Payload::Media {
                    key_material: upload.key_material.clone(),
                    file_name: upload.file_name.clone(),
                }
            }
            (_, Prepared::None | Prepared::Plain(_)) => {
                unreachable!("only text, locations and media are sealable")
            }
        };
        let version = match key.version {
            SealVersion::V1 => "1",
            SealVersion::V2 => "2",
        };
        for target in [&mut metadata, &mut local] {
            target.insert(keys::E2EE_VERSION, version);
            target.insert(CONTENT_TYPE_KEY, content_type.to_i32().to_string());
        }
        // v1 has no nonce counter; v2's is persisted before it is used.
        let nonce = match key.version {
            SealVersion::V1 => 0,
            SealVersion::V2 => self.keys.next_nonce(chat).await.map_err(Halt::key)?,
        };
        let chunks = seal(
            key,
            nonce,
            chat.as_str(),
            self.me.as_str(),
            content_type.to_i32(),
            &payload,
        )
        .map_err(|error| {
            warn!(%error, "send queue: sealing failed");
            Halt::Fail(SendFailure::Network)
        })?;
        message.chunks = Some(chunks.into_iter().map(Into::into).collect());
        message.content_metadata = Some(wire_map(&metadata));
        Ok(Built {
            wire: message,
            local,
        })
    }

    /// `sendMessage` succeeded: the plain media upload, then the local copy and the events.
    async fn sent(
        &self,
        outgoing: &Outgoing,
        content_type: ContentType,
        key: Option<&SealKey>,
        prepared: &Prepared,
        metadata: ContentMetadata,
        server: idl::Message,
    ) -> Result<(), Halt> {
        let id = outgoing.client_msg_id;
        let chat = &outgoing.chat;
        let Some(message_id) = server
            .id
            .as_deref()
            .and_then(|id| id.parse::<MessageId>().ok())
        else {
            // It went out; its echo will be stored like a message from another device.
            warn!(%id, "send queue: sendMessage returned no message id");
            return Err(Halt::Fail(SendFailure::Network));
        };
        if let Prepared::Plain(_) = prepared {
            // Message first, then the file (`line-api.md` §4.5, plain flow (b)); two tries.
            let mut tries = 0;
            while let Err(reason) = self.media.upload_plain(message_id, &outgoing.content).await {
                tries += 1;
                warn!(%id, ?reason, tries, "send queue: the media upload failed");
                if tries == 2 {
                    // The message exists without its file.
                    return Err(Halt::Fail(SendFailure::Network));
                }
            }
        }
        let message = Message {
            id: message_id,
            chat: chat.clone(),
            from: self.me.clone(),
            to: chat.mid().clone(),
            created_at: server
                .created_time
                .filter(|&millis| millis > 0)
                .map_or_else(now, Timestamp::from_millis),
            content_type,
            text: match &outgoing.content {
                OutgoingContent::Text { text, .. } => Some(text.clone()),
                _ => None,
            },
            metadata,
            rich: None,
            related: outgoing.reply_to.map(|id| RelatedMessage {
                id,
                relation: RelationType::Reply,
            }),
            reactions: Vec::new(),
            read_count: None,
            e2ee: key.map_or(E2eeState::Plain, |key| {
                E2eeState::Sealed(match key.version {
                    SealVersion::V1 => line_core::SealVersion::V1,
                    SealVersion::V2 => line_core::SealVersion::V2,
                })
            }),
            unsent: false,
            client_msg_id: Some(id),
        };
        if let Prepared::Sealed(upload) = prepared {
            self.store
                .put_media_key(message_id, &upload.key_material)
                .await?;
        }
        self.store.upsert_message(message.clone()).await?;
        if let OutgoingContent::Sticker(sticker) = &outgoing.content {
            match self
                .store
                .record_sticker_use(sticker, message.created_at)
                .await
            {
                Ok(()) => self.emit(AppEvent::PickerUpdated),
                Err(error) => warn!(%error, "send queue: recording the recent sticker failed"),
            }
        }
        let stored = self.store.message(message_id).await?.unwrap_or(message);
        self.transition(id, SendState::Sent { id: message_id })
            .await?;
        self.emit(AppEvent::Domain(DomainEvent::MessageUpserted(stored)));
        if self.store.remove_outbox(id).await? {
            self.emit(AppEvent::OutboxRemoved { client_msg_id: id });
        }
        self.emit_list(chat).await?;
        Ok(())
    }
}

/// Micro-degrees to degrees.
fn degrees(e6: i64) -> f64 {
    e6 as f64 / 1e6
}

fn wire_map(metadata: &ContentMetadata) -> std::collections::BTreeMap<String, String> {
    metadata
        .iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

fn now() -> Timestamp {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        });
    Timestamp::from_millis(millis)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::time::Duration;

    use line_api::RateLimit;
    use line_api::fake::{ApiCall, FakeLineApi};
    use line_core::{
        Chat, ChatEncryption, GroupExtra, Mention, MentionTarget, Redacted, Sticker, Sticon,
    };
    use line_protocol::e2ee::{
        Envelope, SEALABLE_CONTENT_TYPES, SealedChunks, Secret32, decode_payload, open_v2,
        public_key, x25519,
    };
    use line_protocol::idl::ErrorCode;
    use mocked_server::fixtures::{self, MidKind};
    use tokio::time::{Instant, sleep, timeout};

    use super::*;
    use crate::e2ee::NotSealable;
    use crate::limit::{Limited, LimiterState};
    use crate::send::MediaFlow;
    use crate::store::{ChatRepo, FakeStore, MediaKeyRepo, MessageRepo, OutboxRepo};

    /// Media key material of [`FakeMediaSend`]'s sealed uploads.
    const KM: [u8; 32] = [7; 32];

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum KeyCall {
        Plan,
        Invalidate(Invalidate),
        NotAllowed,
        Nonce,
    }

    /// Scripted [`SealKeys`]: plans per chat in order (the last one repeats), a counting nonce,
    /// and the calls made. `mark_not_allowed` makes later plans `NotSealable(NotAllowed)`, as
    /// the key store does. Clones share the state.
    #[derive(Clone, Default)]
    struct FakeSealKeys {
        state: Arc<Mutex<KeysState>>,
    }

    #[derive(Default)]
    struct KeysState {
        plans: HashMap<ChatId, VecDeque<SealPlan>>,
        calls: Vec<KeyCall>,
        nonce: u64,
    }

    impl FakeSealKeys {
        fn script(&self, chat: &ChatId, plans: impl IntoIterator<Item = SealPlan>) {
            self.lock()
                .plans
                .entry(chat.clone())
                .or_default()
                .extend(plans);
        }

        fn calls(&self) -> Vec<KeyCall> {
            self.lock().calls.clone()
        }

        fn lock(&self) -> MutexGuard<'_, KeysState> {
            self.state.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    impl SealKeys for FakeSealKeys {
        async fn seal_plan(&self, chat: &ChatId) -> Result<SealPlan, KeyError> {
            let mut state = self.lock();
            state.calls.push(KeyCall::Plan);
            let plans = state.plans.entry(chat.clone()).or_default();
            let plan = if plans.len() > 1 {
                plans.pop_front()
            } else {
                plans.front().cloned()
            };
            Ok(plan.unwrap_or(SealPlan::NotSealable(NotSealable::NoKeychain)))
        }

        async fn invalidate(&self, _: &ChatId, what: Invalidate) {
            self.lock().calls.push(KeyCall::Invalidate(what));
        }

        async fn mark_not_allowed(&self, chat: &ChatId) {
            let mut state = self.lock();
            state.calls.push(KeyCall::NotAllowed);
            let not_allowed = SealPlan::NotSealable(NotSealable::NotAllowed);
            state
                .plans
                .insert(chat.clone(), VecDeque::from([not_allowed]));
        }

        async fn next_nonce(&self, _: &ChatId) -> Result<u64, KeyError> {
            let mut state = self.lock();
            state.calls.push(KeyCall::Nonce);
            state.nonce += 1;
            Ok(state.nonce)
        }
    }

    /// Scripted [`MediaSend`]: flows in order (then `Sealed`), uploads that succeed unless
    /// `plain_upload_failures` says otherwise, and the calls made. Clones share the state.
    #[derive(Clone, Default)]
    struct FakeMediaSend {
        state: Arc<Mutex<MediaState>>,
    }

    #[derive(Default)]
    struct MediaState {
        flows: VecDeque<MediaFlow>,
        plain_upload_failures: u32,
        calls: Vec<&'static str>,
    }

    impl FakeMediaSend {
        fn lock(&self) -> MutexGuard<'_, MediaState> {
            self.state.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    impl MediaSend for FakeMediaSend {
        async fn flow(&self, _: &ChatId, _: ContentType) -> Result<MediaFlow, ApiError> {
            let mut state = self.lock();
            state.calls.push("flow");
            Ok(state.flows.pop_front().unwrap_or(MediaFlow::Sealed))
        }

        async fn refresh_flow(&self, _: &ChatId) {
            self.lock().calls.push("refresh_flow");
        }

        async fn upload_sealed(
            &self,
            _: &ChatId,
            _: &OutgoingContent,
        ) -> Result<SealedUpload, SendFailure> {
            self.lock().calls.push("upload_sealed");
            let metadata = [
                (keys::SID, "emi"),
                (keys::OID, "0b1d"),
                (keys::FILE_SIZE, "3"),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
            Ok(SealedUpload {
                content_type: ContentType::Image,
                metadata,
                key_material: Secret32::from_bytes(KM),
                file_name: Some("photo.jpg".into()),
            })
        }

        async fn plain_metadata(
            &self,
            _: &OutgoingContent,
        ) -> Result<ContentMetadata, SendFailure> {
            self.lock().calls.push("plain_metadata");
            let mut metadata = ContentMetadata::new();
            metadata.insert(keys::FILE_SIZE, "3");
            Ok(metadata)
        }

        async fn upload_plain(&self, _: MessageId, _: &OutgoingContent) -> Result<(), SendFailure> {
            let mut state = self.lock();
            state.calls.push("upload_plain");
            if state.plain_upload_failures > 0 {
                state.plain_upload_failures -= 1;
                return Err(SendFailure::Network);
            }
            Ok(())
        }
    }

    type Queue = SendQueue<Limited<FakeLineApi>, FakeStore, FakeSealKeys, FakeMediaSend>;

    struct Harness {
        api: FakeLineApi,
        store: FakeStore,
        keys: FakeSealKeys,
        media: FakeMediaSend,
        limiter: RateLimiter,
        events: broadcast::Receiver<AppEvent>,
        queue: Queue,
    }

    fn harness() -> Harness {
        let api = FakeLineApi::new();
        let store = FakeStore::new();
        let keys = FakeSealKeys::default();
        let media = FakeMediaSend::default();
        let limiter = RateLimiter::new();
        let (sender, events) = broadcast::channel(1024);
        let queue = SendQueue::new(
            me(),
            Limited::new(api.clone(), limiter.clone()),
            store.clone(),
            keys.clone(),
            media.clone(),
            limiter.clone(),
            SentEchoes::new(),
            sender,
        );
        Harness {
            api,
            store,
            keys,
            media,
            limiter,
            events,
            queue,
        }
    }

    impl Harness {
        /// The events up to and including the first one `last` accepts.
        async fn until(&mut self, last: impl Fn(&AppEvent) -> bool) -> Vec<AppEvent> {
            let mut seen = Vec::new();
            let wait = async {
                loop {
                    let event = self.events.recv().await.expect("the queue is alive");
                    let done = last(&event);
                    seen.push(event);
                    if done {
                        break;
                    }
                }
            };
            timeout(Duration::from_secs(3600), wait)
                .await
                .expect("the expected event arrives");
            seen
        }

        fn script_sends(&self, results: impl IntoIterator<Item = Result<idl::Message, ApiError>>) {
            self.api.script(|s| s.send_message.extend(results));
        }

        /// Every `sendMessage` so far.
        fn sends(&self) -> Vec<(ReqSeq, idl::Message)> {
            self.api
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    ApiCall::SendMessage { seq, message } => Some((seq, *message)),
                    _ => None,
                })
                .collect()
        }

        async fn state(&self, id: ClientMsgId) -> Option<SendState> {
            let entry = self.store.outbox_entry(id).await.unwrap();
            entry.map(|entry| entry.state)
        }
    }

    fn mid(kind: MidKind, n: u64) -> Mid {
        Mid::parse(&fixtures::mid(kind, n)).unwrap()
    }

    fn me() -> Mid {
        mid(MidKind::User, 1)
    }

    fn peer(n: u64) -> ChatId {
        ChatId::new(mid(MidKind::User, n)).unwrap()
    }

    fn our_private() -> Secret32 {
        Secret32::from_bytes(fixtures::identity_private_key(1, 2))
    }

    fn peer_private() -> Secret32 {
        Secret32::from_bytes(fixtures::identity_private_key(2, 1))
    }

    /// A v2 plan with the real 1:1 secret of us (generation 2) and peer 2 (generation 1).
    fn sealed(receiver_key_id: i32) -> SealPlan {
        let peer_public = public_key(&peer_private()).unwrap();
        SealPlan::Sealed(SealKey {
            version: SealVersion::V2,
            secret: x25519(&our_private(), &peer_public).unwrap(),
            sender_key_id: fixtures::key_id(2),
            receiver_key_id,
            allowed_types: SEALABLE_CONTENT_TYPES.into_iter().collect(),
        })
    }

    fn not_sealable() -> SealPlan {
        SealPlan::NotSealable(NotSealable::PeerDisabled)
    }

    fn text(chat: &ChatId, body: &str) -> Outgoing {
        Outgoing {
            client_msg_id: ClientMsgId::new_random(),
            chat: chat.clone(),
            content: OutgoingContent::Text {
                text: Redacted::new(body.into()),
                mentions: Vec::new(),
                sticons: Vec::new(),
            },
            reply_to: None,
        }
    }

    /// The server copy `sendMessage` answers with.
    fn copy(id: i64) -> Result<idl::Message, ApiError> {
        Ok(idl::Message {
            id: Some(id.to_string()),
            created_time: Some(1_700_000_000_000 + id),
            ..idl::Message::default()
        })
    }

    fn e2ee(code: i32) -> Result<idl::Message, ApiError> {
        Err(ApiError::E2ee {
            code: ErrorCode(code),
        })
    }

    /// A message from the peer, so the chat is listed.
    async fn seed(store: &FakeStore, chat: &ChatId) {
        let message = Message {
            id: MessageId::new(1).unwrap(),
            chat: chat.clone(),
            from: chat.mid().clone(),
            to: me(),
            created_at: Timestamp::from_millis(1),
            content_type: ContentType::Text,
            text: Some(Redacted::new("x".into())),
            metadata: ContentMetadata::new(),
            rich: None,
            related: None,
            reactions: Vec::new(),
            read_count: None,
            e2ee: E2eeState::Plain,
            unsent: false,
            client_msg_id: None,
        };
        store.upsert_message(message).await.unwrap();
    }

    fn removed(id: ClientMsgId) -> impl Fn(&AppEvent) -> bool {
        move |event| matches!(event, AppEvent::OutboxRemoved { client_msg_id: gone } if *gone == id)
    }

    fn reaches(id: ClientMsgId, state: fn(&SendState) -> bool) -> impl Fn(&AppEvent) -> bool {
        move |event| {
            matches!(event, AppEvent::Outbox(entry)
                if entry.outgoing.client_msg_id == id && state(&entry.state))
        }
    }

    fn failed(state: &SendState) -> bool {
        matches!(state, SendState::Failed { .. })
    }

    fn awaiting_consent(state: &SendState) -> bool {
        *state == SendState::AwaitingConsent
    }

    fn sending(state: &SendState) -> bool {
        *state == SendState::Sending
    }

    fn chunks(message: &idl::Message) -> SealedChunks {
        let chunks: Vec<Vec<u8>> = message
            .chunks
            .as_ref()
            .expect("sealed")
            .iter()
            .map(|chunk| chunk.to_vec())
            .collect();
        SealedChunks::from_wire(&chunks).unwrap()
    }

    fn metadata(message: &idl::Message) -> &std::collections::BTreeMap<String, String> {
        message.content_metadata.as_ref().unwrap()
    }

    /// A sealed text: `REPLACE` moves into the ciphertext, which the peer opens with its own
    /// key; `MENTION` stays plaintext; the local copy keeps everything; events in order.
    #[tokio::test(start_paused = true)]
    async fn sealed_text_carries_sticons_inside_the_ciphertext() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.script_sends([copy(10)]);
        let body = "hi $ @peer";
        let sticons = vec![Sticon {
            start: 3,
            end: 4,
            product_id: "p1".into(),
            sticon_id: "s1".into(),
            version: Some(1),
            resource_type: Some("STATIC".into()),
        }];
        let mut outgoing = text(&chat, body);
        outgoing.content = OutgoingContent::Text {
            text: Redacted::new(body.into()),
            mentions: vec![Mention {
                start: 5,
                end: 10,
                target: MentionTarget::User(chat.mid().clone()),
            }],
            sticons: sticons.clone(),
        };
        let id = outgoing.client_msg_id;
        h.queue.send(outgoing).await.unwrap();
        let events = h
            .until(|event| matches!(event, AppEvent::ChatListUpdated(_)))
            .await;

        let kinds: Vec<&str> = events
            .iter()
            .map(|event| match event {
                AppEvent::Outbox(entry) => match entry.state {
                    SendState::Queued => "Queued",
                    SendState::Sending => "Sending",
                    SendState::Sent { .. } => "Sent",
                    _ => "other state",
                },
                AppEvent::Domain(DomainEvent::MessageUpserted(_)) => "MessageUpserted",
                AppEvent::OutboxRemoved { .. } => "OutboxRemoved",
                AppEvent::ChatListUpdated(_) => "ChatListUpdated",
                _ => "other event",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "Queued",
                "Sending",
                "Sent",
                "MessageUpserted",
                "OutboxRemoved",
                "ChatListUpdated"
            ]
        );

        let [(_, wire)] = h.sends().try_into().unwrap();
        assert_eq!(wire.from, None);
        assert_eq!(wire.text, None);
        assert_eq!(wire.to.as_deref(), Some(chat.as_str()));
        assert_eq!(wire.content_type, Some(idl::ContentType::NONE));
        let sent = metadata(&wire);
        assert_eq!(sent.get("e2eeVersion").map(String::as_str), Some("2"));
        assert_eq!(sent.get("contentType").map(String::as_str), Some("0"));
        assert!(sent.contains_key(keys::MENTION));
        assert!(sent.contains_key(keys::STICON_OWNERSHIP));
        assert!(!sent.contains_key(keys::REPLACE), "REPLACE is sealed");

        let peer_secret = x25519(&peer_private(), &public_key(&our_private()).unwrap()).unwrap();
        let me = me();
        let envelope = Envelope {
            to: chat.as_str(),
            from: me.as_str(),
            sender_key_id: fixtures::key_id(2),
            receiver_key_id: fixtures::key_id(1),
            content_type: 0,
        };
        let plaintext = open_v2(&peer_secret, &envelope, &chunks(&wire)).unwrap();
        let Payload::Text { text, replace } = decode_payload(0, &plaintext).unwrap() else {
            panic!("not a text payload");
        };
        assert_eq!(text, body);
        let mut expected = ContentMetadata::new();
        expected.set_sticons(&sticons);
        let expected: serde_json::Value =
            serde_json::from_str(expected.get(keys::REPLACE).unwrap()).unwrap();
        assert_eq!(replace, Some(expected));

        let stored = h.store.message(MessageId::new(10).unwrap()).await.unwrap();
        let stored = stored.expect("the local copy is stored");
        assert_eq!(stored.e2ee, E2eeState::Sealed(line_core::SealVersion::V2));
        assert_eq!(
            stored.text.as_ref().map(|t| t.expose().as_str()),
            Some(body)
        );
        assert!(stored.metadata.get(keys::REPLACE).is_some());
        assert_eq!(stored.client_msg_id, Some(id));
        assert_eq!(h.state(id).await, None, "the entry is gone");
    }

    /// A sticker is never sealed: it goes plain in a sealed chat, with no key plan and no
    /// consent question.
    #[tokio::test(start_paused = true)]
    async fn a_sticker_goes_plain_without_consent() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.script_sends([copy(10)]);
        let mut outgoing = text(&chat, "");
        outgoing.content = OutgoingContent::Sticker(Sticker {
            package_id: "11537".into(),
            sticker_id: "52002734".into(),
            version: Some("1".into()),
            text: None,
            option: None,
            hash: None,
        });
        let id = outgoing.client_msg_id;
        h.queue.send(outgoing).await.unwrap();
        let events = h.until(removed(id)).await;

        assert!(!events.iter().any(reaches(id, awaiting_consent)));
        assert!(h.keys.calls().is_empty());
        let [(_, wire)] = h.sends().try_into().unwrap();
        assert_eq!(wire.content_type, Some(idl::ContentType::STICKER));
        assert_eq!(wire.from.as_deref(), Some(me().as_str()));
        assert_eq!(wire.chunks, None);
        assert_eq!(
            metadata(&wire).get(keys::STKID).map(String::as_str),
            Some("52002734")
        );
        let stored = h.store.message(MessageId::new(10).unwrap()).await.unwrap();
        assert_eq!(stored.unwrap().e2ee, E2eeState::Plain);
    }

    /// 82: sealed again with a fresh nonce and sent again with the same `reqSeq`.
    #[tokio::test(start_paused = true)]
    async fn retry_encrypt_reseals_with_a_fresh_nonce_and_the_same_seq() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.script_sends([e2ee(82), copy(10)]);
        let outgoing = text(&chat, "hello");
        let id = outgoing.client_msg_id;
        h.queue.send(outgoing).await.unwrap();
        h.until(removed(id)).await;

        let [(first_seq, first), (second_seq, second)] = h.sends().try_into().unwrap();
        assert_eq!(first_seq, second_seq);
        assert_eq!(chunks(&first).into_wire()[2][..8], 1u64.to_be_bytes());
        assert_eq!(chunks(&second).into_wire()[2][..8], 2u64.to_be_bytes());
        assert_eq!(
            h.keys.calls(),
            [KeyCall::Plan, KeyCall::Nonce, KeyCall::Nonce]
        );
    }

    /// 84: the negotiated key is dropped, the plan is made again, and the message is sealed
    /// for the new key and sent with the same `reqSeq`.
    #[tokio::test(start_paused = true)]
    async fn stale_receiver_key_renegotiates_and_resends() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(
            &chat,
            [sealed(fixtures::key_id(1)), sealed(fixtures::key_id(2))],
        );
        h.script_sends([e2ee(84), copy(10)]);
        let outgoing = text(&chat, "hello");
        let id = outgoing.client_msg_id;
        h.queue.send(outgoing).await.unwrap();
        h.until(removed(id)).await;

        let [(first_seq, first), (second_seq, second)] = h.sends().try_into().unwrap();
        assert_eq!(first_seq, second_seq);
        assert_eq!(chunks(&first).key_ids().unwrap().1, fixtures::key_id(1));
        assert_eq!(chunks(&second).key_ids().unwrap().1, fixtures::key_id(2));
        assert_eq!(
            h.keys.calls(),
            [
                KeyCall::Plan,
                KeyCall::Nonce,
                KeyCall::Invalidate(Invalidate::Negotiation),
                KeyCall::Plan,
                KeyCall::Nonce,
            ]
        );
    }

    /// 99: a new group key is registered by the key store, then the message is resealed and
    /// sent with the same `reqSeq`.
    #[tokio::test(start_paused = true)]
    async fn recreate_group_key_replans_and_resends() {
        let mut h = harness();
        let group = ChatId::new(mid(MidKind::Group, 1)).unwrap();
        h.store
            .upsert_chat(Chat {
                id: group.clone(),
                name: "group".into(),
                picture_path: None,
                created_at: None,
                notifications_disabled: false,
                favorite_at: None,
                group: Some(GroupExtra::default()),
            })
            .await
            .unwrap();
        h.keys.script(&group, [sealed(1), sealed(2)]);
        h.script_sends([e2ee(99), copy(10)]);
        let outgoing = text(&group, "hello");
        let id = outgoing.client_msg_id;
        h.queue.send(outgoing).await.unwrap();
        h.until(removed(id)).await;

        let [(first_seq, _), (second_seq, second)] = h.sends().try_into().unwrap();
        assert_eq!(first_seq, second_seq);
        assert_eq!(chunks(&second).key_ids().unwrap().1, 2, "the new group key");
        assert_eq!(
            h.keys.calls(),
            [
                KeyCall::Plan,
                KeyCall::Nonce,
                KeyCall::Invalidate(Invalidate::GroupKey),
                KeyCall::Plan,
                KeyCall::Nonce,
            ]
        );
    }

    /// 98: sealing is refused for the chat, so the message waits for plaintext consent (never
    /// silently plain); once granted it goes plain in a new attempt with a new `reqSeq`.
    #[tokio::test(start_paused = true)]
    async fn retry_plain_asks_for_consent_and_resends_with_a_new_seq() {
        let mut h = harness();
        let chat = peer(2);
        seed(&h.store, &chat).await;
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.script_sends([e2ee(98), copy(10)]);
        let outgoing = text(&chat, "hello");
        let id = outgoing.client_msg_id;
        h.queue.send(outgoing).await.unwrap();
        h.until(reaches(id, awaiting_consent)).await;
        assert_eq!(h.sends().len(), 1);
        assert!(h.keys.calls().contains(&KeyCall::NotAllowed));
        let entry = h.store.list_entry(&chat).await.unwrap().unwrap();
        assert_eq!(
            entry.encryption,
            ChatEncryption::NotSealed(PlaintextConsent::NotAsked)
        );

        h.queue
            .set_consent(chat.clone(), PlaintextConsent::Granted)
            .await
            .unwrap();
        h.until(removed(id)).await;
        let [(first_seq, _), (second_seq, second)] = h.sends().try_into().unwrap();
        assert!(
            second_seq > first_seq,
            "a released entry starts a new attempt"
        );
        assert_eq!(second.text.as_deref(), Some("hello"));
        assert_eq!(second.chunks, None);
        let stored = h.store.message(MessageId::new(10).unwrap()).await.unwrap();
        assert_eq!(stored.unwrap().e2ee, E2eeState::Plain);
    }

    /// 122: the media flow is asked again and the file uploaded again before the same
    /// `reqSeq` is resent. The sealed upload's key material is kept for the media fetch, and
    /// the file name only travels inside the ciphertext.
    #[tokio::test(start_paused = true)]
    async fn refresh_media_flow_redoes_the_media_step() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.script_sends([
            Err(ApiError::Retryable(line_api::Retry::RefreshMediaFlow)),
            copy(10),
        ]);
        let mut outgoing = text(&chat, "");
        outgoing.content = OutgoingContent::Image {
            path: "/nonexistent/photo.jpg".into(),
        };
        let id = outgoing.client_msg_id;
        h.queue.send(outgoing).await.unwrap();
        h.until(removed(id)).await;

        assert_eq!(
            h.media.lock().calls,
            [
                "flow",
                "upload_sealed",
                "refresh_flow",
                "flow",
                "upload_sealed"
            ]
        );
        let [(first_seq, _), (second_seq, wire)] = h.sends().try_into().unwrap();
        assert_eq!(first_seq, second_seq);
        let sent = metadata(&wire);
        assert_eq!(sent.get(keys::OID).map(String::as_str), Some("0b1d"));
        assert_eq!(sent.get("contentType").map(String::as_str), Some("1"));
        assert!(!sent.contains_key(keys::FILE_NAME));
        let message = MessageId::new(10).unwrap();
        let stored = h.store.message(message).await.unwrap().unwrap();
        assert_eq!(stored.metadata.get(keys::FILE_NAME), Some("photo.jpg"));
        let key = h.store.media_key(message).await.unwrap().unwrap();
        assert_eq!(key.expose(), &KM);
    }

    /// Plain media goes message first, then the file to the new message, with one more try
    /// when the upload fails.
    #[tokio::test(start_paused = true)]
    async fn plain_media_uploads_after_the_message_and_retries_once() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.store
            .set_plaintext_consent(&chat, PlaintextConsent::Granted)
            .await
            .unwrap();
        {
            let mut media = h.media.lock();
            media.flows.push_back(MediaFlow::Plain);
            media.plain_upload_failures = 1;
        }
        h.script_sends([copy(10)]);
        let mut outgoing = text(&chat, "");
        outgoing.content = OutgoingContent::Image {
            path: "/nonexistent/photo.jpg".into(),
        };
        let id = outgoing.client_msg_id;
        h.queue.send(outgoing).await.unwrap();
        h.until(removed(id)).await;

        assert_eq!(
            h.media.lock().calls,
            ["flow", "plain_metadata", "upload_plain", "upload_plain"]
        );
        let [(_, wire)] = h.sends().try_into().unwrap();
        assert_eq!(wire.chunks, None);
        assert_eq!(
            metadata(&wire).get(keys::FILE_SIZE).map(String::as_str),
            Some("3")
        );
    }

    /// Errors that end an entry, and a manual retry that starts a new attempt.
    #[tokio::test(start_paused = true)]
    async fn errors_fail_the_entry_per_the_retry_table() {
        for (error, reason) in [
            (
                ApiError::Transport(line_protocol::transport::TransportError::Connection(
                    "refused".into(),
                )),
                SendFailure::Network,
            ),
            (
                ApiError::InvalidRequest {
                    code: Some(ErrorCode::NOT_A_MEMBER),
                },
                SendFailure::Rejected { code: 10 },
            ),
            (
                ApiError::E2ee {
                    code: ErrorCode::E2EE_INVALID_PROTOCOL,
                },
                SendFailure::Rejected { code: 81 },
            ),
        ] {
            let mut h = harness();
            let chat = peer(2);
            h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
            h.script_sends([Err(error), copy(10)]);
            let outgoing = text(&chat, "hello");
            let id = outgoing.client_msg_id;
            h.queue.send(outgoing).await.unwrap();
            h.until(reaches(id, failed)).await;
            assert_eq!(h.state(id).await, Some(SendState::Failed { reason }));
            assert_eq!(h.sends().len(), 1, "{reason:?} is not retried");

            h.queue.retry(id).await.unwrap();
            h.until(removed(id)).await;
            let [(first_seq, _), (second_seq, _)] = h.sends().try_into().unwrap();
            assert!(second_seq > first_seq);
        }
    }

    /// After three retries the entry is rejected with the code that kept coming back.
    #[tokio::test(start_paused = true)]
    async fn retries_stop_after_three() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.script_sends([e2ee(82), e2ee(82), e2ee(82), e2ee(82), copy(10)]);
        let outgoing = text(&chat, "hello");
        let id = outgoing.client_msg_id;
        h.queue.send(outgoing).await.unwrap();
        h.until(reaches(id, failed)).await;

        let sends = h.sends();
        assert_eq!(sends.len(), 1 + policy::MAX_RETRIES as usize);
        assert!(sends.iter().all(|(seq, _)| *seq == sends[0].0));
        assert_eq!(
            h.state(id).await,
            Some(SendState::Failed {
                reason: SendFailure::Rejected { code: 82 }
            })
        );
    }

    /// A session that is gone fails the entry and stops the queue: nothing else is sent.
    #[tokio::test(start_paused = true)]
    async fn logged_out_stops_the_queue() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.script_sends([
            Err(ApiError::LoggedOut {
                reason: line_api::LogoutReason::NotAuthorizedDevice,
            }),
            copy(10),
        ]);
        let first = text(&chat, "one");
        let second = text(&chat, "two");
        let (first_id, second_id) = (first.client_msg_id, second.client_msg_id);
        h.queue.send(first).await.unwrap();
        h.queue.send(second).await.unwrap();
        h.until(reaches(first_id, failed)).await;
        sleep(Duration::from_secs(60)).await;

        assert_eq!(h.sends().len(), 1);
        assert_eq!(
            h.state(first_id).await,
            Some(SendState::Failed {
                reason: SendFailure::Network
            })
        );
        assert_eq!(h.state(second_id).await, Some(SendState::Queued));
    }

    /// A rate-limit answer fails the entry; the next one waits until the pause (5 minutes
    /// ±20 %) is over, then goes out.
    #[tokio::test(start_paused = true)]
    async fn a_rate_limit_pauses_the_next_entry() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.script_sends([
            Err(ApiError::RateLimited(RateLimit::Http { status: 429 })),
            copy(10),
        ]);
        let first = text(&chat, "one");
        let second = text(&chat, "two");
        let (first_id, second_id) = (first.client_msg_id, second.client_msg_id);
        h.queue.send(first).await.unwrap();
        h.queue.send(second).await.unwrap();

        // The second entry's `Sending` comes only after the pause.
        h.until(reaches(first_id, failed)).await;
        let failed_at = Instant::now();
        assert_eq!(
            h.state(first_id).await,
            Some(SendState::Failed {
                reason: SendFailure::RateLimited
            })
        );
        h.until(reaches(second_id, sending)).await;
        let waited = failed_at.elapsed();
        assert!(
            waited >= Duration::from_secs(240) && waited <= Duration::from_secs(360),
            "{waited:?}"
        );
        h.until(removed(second_id)).await;
    }

    /// `ABUSE_BLOCK` fails the entry and every one queued behind it, without another request.
    #[tokio::test(start_paused = true)]
    async fn abuse_block_fails_the_remaining_entries() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.script_sends([Err(ApiError::RateLimited(RateLimit::Code(
            ErrorCode::ABUSE_BLOCK,
        )))]);
        let entries: Vec<Outgoing> = (0..3).map(|n| text(&chat, &format!("m{n}"))).collect();
        let last = entries[2].client_msg_id;
        for entry in entries.iter().cloned() {
            h.queue.send(entry).await.unwrap();
        }
        h.until(reaches(last, failed)).await;

        assert_eq!(h.sends().len(), 1);
        assert_eq!(h.limiter.state(), LimiterState::Blocked);
        for entry in &entries {
            assert_eq!(
                h.state(entry.client_msg_id).await,
                Some(SendState::Failed {
                    reason: SendFailure::RateLimited
                })
            );
        }
    }

    /// Plaintext consent: the first unsealable message parks and holds the chat's later ones;
    /// `Granted` sends them in order and is not asked again; `Refused` fails the parked one.
    #[tokio::test(start_paused = true)]
    async fn consent_is_asked_once_per_chat() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [not_sealable()]);
        h.script_sends([copy(10), copy(11), copy(12)]);
        let first = text(&chat, "one");
        let second = text(&chat, "two");
        let (first_id, second_id) = (first.client_msg_id, second.client_msg_id);
        h.queue.send(first).await.unwrap();
        h.until(reaches(first_id, awaiting_consent)).await;
        h.queue.send(second).await.unwrap();
        sleep(Duration::from_secs(60)).await;
        assert!(h.sends().is_empty());
        assert_eq!(h.state(second_id).await, Some(SendState::Queued));

        h.queue
            .set_consent(chat.clone(), PlaintextConsent::Granted)
            .await
            .unwrap();
        h.until(removed(second_id)).await;
        let third = text(&chat, "three");
        let third_id = third.client_msg_id;
        h.queue.send(third).await.unwrap();
        let events = h.until(removed(third_id)).await;
        assert!(!events.iter().any(reaches(third_id, awaiting_consent)));
        let sends = h.sends();
        let texts: Vec<_> = sends.iter().map(|(_, m)| m.text.as_deref()).collect();
        assert_eq!(texts, [Some("one"), Some("two"), Some("three")]);
        assert!(sends.windows(2).all(|pair| pair[0].0 < pair[1].0));

        let other = peer(3);
        h.keys.script(&other, [not_sealable()]);
        let refused = text(&other, "four");
        let refused_id = refused.client_msg_id;
        h.queue.send(refused).await.unwrap();
        h.until(reaches(refused_id, awaiting_consent)).await;
        h.queue
            .set_consent(other, PlaintextConsent::Refused)
            .await
            .unwrap();
        assert_eq!(
            h.state(refused_id).await,
            Some(SendState::Failed {
                reason: SendFailure::PlaintextRefused
            })
        );
        assert_eq!(h.sends().len(), 3);
    }

    /// A repeated `client_msg_id` still in the outbox is accepted without a second send.
    #[tokio::test(start_paused = true)]
    async fn send_is_idempotent_by_client_msg_id() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.script_sends([copy(10), copy(11)]);
        let outgoing = text(&chat, "hello");
        let id = outgoing.client_msg_id;
        h.queue.send(outgoing.clone()).await.unwrap();
        h.queue.send(outgoing).await.unwrap();
        let events = h.until(removed(id)).await;

        let queued = events
            .iter()
            .filter(|event| reaches(id, |s| *s == SendState::Queued)(event))
            .count();
        assert_eq!(queued, 1);
        assert_eq!(h.sends().len(), 1);
    }

    /// After a restart an entry caught `Sending` fails (`Network`, resend is manual), queued
    /// entries go out, and parked or failed ones stay.
    #[tokio::test(start_paused = true)]
    async fn start_recovers_the_outbox() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [sealed(fixtures::key_id(1))]);
        h.script_sends([copy(10)]);
        let entry = |outgoing: Outgoing, state| OutboxEntry {
            outgoing,
            queued_at: Timestamp::from_millis(1),
            state,
        };
        let failed = SendState::Failed {
            reason: SendFailure::RateLimited,
        };
        let entries = [
            entry(text(&chat, "in flight"), SendState::Sending),
            entry(text(&chat, "queued"), SendState::Queued),
            entry(text(&peer(3), "parked"), SendState::AwaitingConsent),
            entry(text(&peer(4), "failed"), failed),
        ];
        for entry in &entries {
            h.store.enqueue(entry.clone()).await.unwrap();
        }
        let id = |n: usize| entries[n].outgoing.client_msg_id;

        h.queue.start().await.unwrap();
        h.until(removed(id(1))).await;
        assert_eq!(
            h.state(id(0)).await,
            Some(SendState::Failed {
                reason: SendFailure::Network
            })
        );
        assert_eq!(h.state(id(2)).await, Some(SendState::AwaitingConsent));
        assert_eq!(h.state(id(3)).await, Some(failed));
        let [(_, wire)] = h.sends().try_into().unwrap();
        assert!(wire.chunks.is_some(), "the queued entry went out");
    }

    /// One chat's entries go out in queue order, and a failed one does not hold the rest.
    #[tokio::test(start_paused = true)]
    async fn a_chat_sends_in_order_past_failures() {
        let mut h = harness();
        let chat = peer(2);
        h.keys.script(&chat, [not_sealable()]);
        h.store
            .set_plaintext_consent(&chat, PlaintextConsent::Granted)
            .await
            .unwrap();
        h.script_sends([
            Err(ApiError::InvalidRequest { code: None }),
            copy(10),
            copy(11),
        ]);
        let entries: Vec<Outgoing> = ["one", "two", "three"]
            .iter()
            .map(|body| text(&chat, body))
            .collect();
        for entry in entries.iter().cloned() {
            h.queue.send(entry).await.unwrap();
        }
        h.until(removed(entries[2].client_msg_id)).await;

        let texts: Vec<_> = h
            .sends()
            .iter()
            .map(|(_, m)| m.text.clone().unwrap())
            .collect();
        assert_eq!(texts, ["one", "two", "three"]);
        assert_eq!(
            h.state(entries[0].client_msg_id).await,
            Some(SendState::Failed {
                reason: SendFailure::Rejected { code: 0 }
            })
        );
    }
}
