//! A synthetic account: our profile, friends, groups, message boxes, identity keys and the
//! operation log the [`services::talk`](crate::services::talk) and
//! [`services::sync`](crate::services::sync) fakes serve, plus records of what clients sent.
//! Every value comes from [`fixtures`] (AGENTS.md hard rule 3).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bytes::Bytes;
use line_protocol::e2ee::{Secret32, public_key, wrap_group_key};
use line_protocol::idl::sync_service::SyncArgs;
use line_protocol::idl::talk_service::{
    CancelReactionArgs, DetermineMediaMessageFlowArgs, GetAllChatMidsArgs, GetChatsArgs,
    GetContactsV2Args, GetE2EEGroupSharedKeyArgs, GetE2EEPublicKeyArgs,
    GetLastE2EEGroupSharedKeyArgs, GetLastE2EEPublicKeysArgs, GetMessageBoxesArgs,
    GetMessageReadRangeArgs, GetPreviousMessagesV2WithRequestArgs, GetRecentMessagesV2Args,
    NegotiateE2EEPublicKeyArgs, ReactArgs, RegisterE2EEGroupKeyArgs, SendChatCheckedArgs,
    SendMessageArgs, UnsendMessageArgs,
};
use line_protocol::idl::{
    Chat, Contact, ContactEntry, ContentType, DetermineMediaMessageFlowResponse,
    E2EEGroupSharedKey, E2EENegotiationResult, E2EEPublicKey, ErrorCode, ExtendedMessageBox,
    FullSyncResponse, GetAllChatMidsResponse, GetChatsResponse, GetContactsV2Response, MIDType,
    MediaMessageFlow, Message, MessageBoxList, MessageBoxV2MessageId, OpType, Operation,
    OperationResponse, Profile, SyncRequest, SyncResponse, SyncTriggerReason, TGlobalEvents,
    TIndividualEvents, TMessageReadRange, TMessageReadRangeEntry, TalkException,
};
use line_protocol::thrift::Reply;
use tokio::sync::watch;
use tokio::time::{Instant, timeout_at};

use crate::fixtures::{self, MidKind};

/// Most mids or chats one `getContactsV2` / `getChats` call accepts; more is `INVALID_LENGTH`.
const MAX_TARGETS: usize = 100;

/// How long `sync` holds a request without news before it answers `410`, unless
/// [`Account::set_sync_hold`] changes it. Synthetic: LINE's own hold is unverified, only known
/// to be shorter than the client's 180 s (docs/src/prepare/line-protocol.md §3.6).
pub const DEFAULT_SYNC_HOLD: Duration = Duration::from_secs(30);

/// One generation of our identity key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityKey {
    /// `E2EEPublicKey.keyId`.
    pub key_id: i32,
    /// X25519 private key (synthetic).
    pub private: [u8; 32],
    /// X25519 public key.
    pub public: [u8; 32],
}

/// A Talk reply.
pub(crate) type TalkReply<S> = Reply<S, TalkException>;

/// `TalkException` with `code`, its name as `reason`, and an empty parameter map.
pub(crate) fn talk_error<S>(code: ErrorCode) -> TalkReply<S> {
    Reply::Exception(TalkException {
        code: Some(code),
        reason: code.name().map(str::to_owned),
        parameter_map: Some(BTreeMap::new()),
    })
}

struct State {
    mid: String,
    profile: Profile,
    contacts: BTreeMap<String, Contact>,
    chats: BTreeMap<String, Chat>,
    member_chats: BTreeSet<String>,
    invited_chats: BTreeSet<String>,
    /// Message box id → messages, oldest first.
    boxes: BTreeMap<String, Vec<Message>>,
    own_keys: Vec<IdentityKey>,
    foreign_published: bool,
    /// Peer mid → its keys, current last.
    peer_keys: BTreeMap<String, Vec<E2EEPublicKey>>,
    /// Chat mid → its group keys, current last.
    group_keys: BTreeMap<String, Vec<E2EEGroupSharedKey>>,
    registered_group_keys: usize,
    media_flow: BTreeMap<ContentType, MediaMessageFlow>,
    last_op_revision: i64,
    /// The operation log, oldest first.
    operations: Vec<Operation>,
    /// Operations up to this revision are no longer in the log: an older cursor gets a full
    /// sync.
    forgotten_through: i64,
    sync_hold: Duration,
    sync_requests: Vec<SyncRequest>,
    /// Signalled whenever an operation is queued, to wake held `sync` requests.
    ops_queued: watch::Sender<()>,
    next_message: u64,
    sent: Vec<(i32, Message)>,
    unsent: Vec<String>,
    reactions: HashMap<String, i32>,
    read_marks: Vec<(String, String)>,
    /// Message box id → the last message we have read there (`lastSeenMessageId`).
    last_seen: BTreeMap<String, i64>,
    /// The raw private keys of the seeded group keys, by (chat mid, group key id).
    group_privates: BTreeMap<(String, i32), [u8; 32]>,
}

/// The synthetic account of one test. Cloning shares the state.
#[derive(Clone)]
pub struct Account {
    inner: Arc<Mutex<State>>,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("mid", &self.lock().mid)
            .finish_non_exhaustive()
    }
}

fn user(n: u64) -> String {
    fixtures::mid(MidKind::User, n)
}

/// The numeric id of a message; `0` when it has none.
fn id_of(message: &Message) -> i64 {
    message
        .id
        .as_deref()
        .and_then(|id| id.parse().ok())
        .unwrap_or(0)
}

fn public_of(private: [u8; 32]) -> [u8; 32] {
    public_key(&Secret32::from_bytes(private)).expect("X25519 of a fixed key")
}

fn wire_key(key_id: i32, public: &[u8; 32], created: i64) -> E2EEPublicKey {
    E2EEPublicKey {
        version: Some(1),
        key_id: Some(key_id),
        key_data: Some(Bytes::copy_from_slice(public)),
        created_time: Some(created),
    }
}

impl Account {
    /// The account of synthetic user `me`:
    /// - friends `me+1..=me+3`;
    /// - group `me` (members `me`, `me+1`, `me+2`) and an invitation to group `me+1`;
    /// - five text messages each in the 1:1 chat with `me+1` and in group `me`;
    /// - identity key generations 1 and 2 (current), one key per friend, group key 1 of the
    ///   member group, wrapped for our current key by ourselves (its private key:
    ///   [`group_private_key`](Account::group_private_key));
    /// - every media type on [`MediaMessageFlow::V2`];
    /// - last op revision 100 and an empty operation log: operations up to 100 are forgotten,
    ///   so a cursor below 100 gets a full sync; `sync` holds idle requests for
    ///   [`DEFAULT_SYNC_HOLD`].
    pub fn synthetic(me: u64) -> Account {
        let mid = user(me);
        let friends = [me + 1, me + 2, me + 3];
        let contacts = friends
            .iter()
            .map(|&n| (user(n), fixtures::contact(n)))
            .collect();

        let member = fixtures::group_chat(me, me, &[me + 1, me + 2]);
        let mut invited = fixtures::group_chat(me + 1, me + 3, &[]);
        if let Some(group) = invited.extra.as_mut().and_then(|e| e.group_extra.as_mut()) {
            group
                .invitee_mids
                .get_or_insert_default()
                .insert(mid.clone(), fixtures::time_millis(me + 1));
        }
        let member_mid = member.chat_mid.clone().unwrap_or_default();
        let invited_mid = invited.chat_mid.clone().unwrap_or_default();

        let mut next_message = 0;
        let mut boxes = BTreeMap::new();
        let peer = user(me + 1);
        let mut direct = Vec::new();
        let mut group = Vec::new();
        for i in 0..5 {
            next_message += 1;
            let (from, to) = if i % 2 == 0 {
                (mid.as_str(), peer.as_str())
            } else {
                (peer.as_str(), mid.as_str())
            };
            direct.push(delivered(fixtures::text_message(
                next_message,
                from,
                to,
                MidKind::User,
            )));
        }
        for i in 0..5 {
            next_message += 1;
            let from = if i % 2 == 0 { &mid } else { &peer };
            group.push(delivered(fixtures::text_message(
                next_message,
                from,
                &member_mid,
                MidKind::Group,
            )));
        }
        boxes.insert(peer.clone(), direct);
        boxes.insert(member_mid.clone(), group);

        let own_keys = (1..=2)
            .map(|generation| {
                let private = fixtures::identity_private_key(me, generation);
                IdentityKey {
                    key_id: fixtures::key_id(generation),
                    private,
                    public: public_of(private),
                }
            })
            .collect();
        let peer_keys = friends
            .iter()
            .map(|&n| {
                let public = public_of(fixtures::identity_private_key(n, 1));
                (
                    user(n),
                    vec![wire_key(
                        fixtures::key_id(1),
                        &public,
                        fixtures::time_millis(n),
                    )],
                )
            })
            .collect();
        let group_private = seeded_group_key(me);
        let own_current = Secret32::from_bytes(fixtures::identity_private_key(me, 2));
        let wrapped = wrap_group_key(
            &own_current,
            &public_of(fixtures::identity_private_key(me, 2)),
            &Secret32::from_bytes(group_private),
        )
        .expect("wraps a fixed key");
        let group_key = E2EEGroupSharedKey {
            key_version: Some(1),
            group_key_id: Some(1),
            creator: Some(mid.clone()),
            creator_key_id: Some(fixtures::key_id(2)),
            receiver: Some(mid.clone()),
            receiver_key_id: Some(fixtures::key_id(2)),
            encrypted_shared_key: Some(Bytes::copy_from_slice(&wrapped)),
            allowed_types: Some(sealable_types()),
            spec_version: Some(2),
        };
        let media_flow = [
            ContentType::IMAGE,
            ContentType::VIDEO,
            ContentType::AUDIO,
            ContentType::FILE,
        ]
        .into_iter()
        .map(|kind| (kind, MediaMessageFlow::V2))
        .collect();

        Account {
            inner: Arc::new(Mutex::new(State {
                profile: fixtures::profile(me),
                contacts,
                chats: BTreeMap::from([
                    (member_mid.clone(), member),
                    (invited_mid.clone(), invited),
                ]),
                member_chats: BTreeSet::from([member_mid.clone()]),
                invited_chats: BTreeSet::from([invited_mid]),
                boxes,
                own_keys,
                foreign_published: false,
                peer_keys,
                group_keys: BTreeMap::from([(member_mid.clone(), vec![group_key])]),
                registered_group_keys: 0,
                media_flow,
                last_op_revision: 100,
                operations: Vec::new(),
                forgotten_through: 100,
                sync_hold: DEFAULT_SYNC_HOLD,
                sync_requests: Vec::new(),
                ops_queued: watch::channel(()).0,
                next_message: 1000,
                sent: Vec::new(),
                unsent: Vec::new(),
                reactions: HashMap::new(),
                read_marks: Vec::new(),
                last_seen: BTreeMap::new(),
                group_privates: BTreeMap::from([((member_mid, 1), group_private)]),
                mid,
            })),
        }
    }

    /// [`synthetic`](Account::synthetic) with more friends and groups, for sync tests at
    /// scale:
    /// - friends `me+1..=me+friends`, each with one key at generation 1;
    /// - member groups `me+2..=me+1+groups` (group `k` has us and two friends), each with one
    ///   text message from a member;
    /// - a 1:1 message box with three text messages (friend, us, friend) for friends
    ///   `me+2..=me+1+min(friends-1, groups)`.
    ///
    /// Panics unless `3 <= friends <= 1000` and `groups <= 200`.
    pub fn synthetic_sized(me: u64, friends: u64, groups: u64) -> Account {
        assert!((3..=1000).contains(&friends) && groups <= 200);
        let account = Account::synthetic(me);
        {
            let mut state = account.lock();
            let own = state.mid.clone();
            for n in me + 4..=me + friends {
                state.contacts.insert(user(n), fixtures::contact(n));
                let public = public_of(fixtures::identity_private_key(n, 1));
                state.peer_keys.insert(
                    user(n),
                    vec![wire_key(
                        fixtures::key_id(1),
                        &public,
                        fixtures::time_millis(n),
                    )],
                );
            }
            // `synthetic` seeded messages 1..=10.
            let mut next_message = 10;
            let friend_of = |k: u64| me + 1 + (k % friends);
            for n in me + 2..=me + 1 + (friends - 1).min(groups) {
                let peer = user(n);
                let messages = [(&peer, &own), (&own, &peer), (&peer, &own)]
                    .into_iter()
                    .map(|(from, to)| {
                        next_message += 1;
                        delivered(fixtures::text_message(
                            next_message,
                            from,
                            to,
                            MidKind::User,
                        ))
                    })
                    .collect();
                state.boxes.insert(peer, messages);
            }
            for k in 1..=groups {
                let chat = fixtures::group_chat(me + 1 + k, me, &[friend_of(k), friend_of(k + 1)]);
                let chat_mid = chat.chat_mid.clone().unwrap_or_default();
                next_message += 1;
                let message = delivered(fixtures::text_message(
                    next_message,
                    &user(friend_of(k)),
                    &chat_mid,
                    MidKind::Group,
                ));
                state.boxes.insert(chat_mid.clone(), vec![message]);
                state.member_chats.insert(chat_mid.clone());
                state.chats.insert(chat_mid, chat);
            }
            assert!(
                next_message < state.next_message,
                "seeded ids reach sent ids"
            );
        }
        account
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Our mid.
    pub fn mid(&self) -> String {
        self.lock().mid.clone()
    }

    /// Our profile.
    pub fn profile(&self) -> Profile {
        self.lock().profile.clone()
    }

    /// The friends' mids, sorted.
    pub fn friend_mids(&self) -> Vec<String> {
        self.lock().contacts.keys().cloned().collect()
    }

    /// Groups we are a member of.
    pub fn member_chat_mids(&self) -> Vec<String> {
        self.lock().member_chats.iter().cloned().collect()
    }

    /// Groups we are invited to.
    pub fn invited_chat_mids(&self) -> Vec<String> {
        self.lock().invited_chats.iter().cloned().collect()
    }

    /// The messages of message box `chat`, oldest first.
    pub fn messages(&self, chat: &str) -> Vec<Message> {
        self.lock().boxes.get(chat).cloned().unwrap_or_default()
    }

    /// Our identity keys, current last.
    pub fn identity_keys(&self) -> Vec<IdentityKey> {
        self.lock().own_keys.clone()
    }

    /// Makes `getE2EEPublicKeys` publish another key's data under our current key id, as if
    /// the account's key changed after the hand-over.
    pub fn publish_foreign_key(&self) {
        self.lock().foreign_published = true;
    }

    /// Queues an operation for `sync` and wakes held requests; the last op revision follows
    /// it.
    pub fn push_operation(&self, op: Operation) {
        self.lock().queue(op);
    }

    /// Delivers `message` from a peer (to us, a group or a room): it joins its message box and
    /// a `RECEIVE_MESSAGE` operation carrying it is queued at the next revision, which is
    /// returned.
    pub fn deliver(&self, message: Message) -> i64 {
        let message = delivered(message);
        let chat = if message.to_type == Some(MIDType::USER) {
            message.from.clone()
        } else {
            message.to.clone()
        };
        let mut state = self.lock();
        state
            .boxes
            .entry(chat.unwrap_or_default())
            .or_default()
            .push(message.clone());
        let revision = state.last_op_revision + 1;
        state.queue(Operation {
            revision: Some(revision),
            created_time: message.created_time,
            r#type: Some(OpType::RECEIVE_MESSAGE),
            message: Some(message),
            ..Operation::default()
        });
        revision
    }

    /// Drops the operations up to and including `revision` from the log, as the server
    /// forgets old operations: a client whose cursor is older then gets a full sync.
    pub fn forget_operations_through(&self, revision: i64) {
        let mut state = self.lock();
        state
            .operations
            .retain(|op| op.revision.unwrap_or(0) > revision);
        state.forgotten_through = state.forgotten_through.max(revision);
        state.last_op_revision = state.last_op_revision.max(revision);
    }

    /// Sets how long `sync` holds a request without news before it answers `410`.
    pub fn set_sync_hold(&self, hold: Duration) {
        self.lock().sync_hold = hold;
    }

    /// Every `SyncRequest` received, oldest first.
    pub fn sync_requests(&self) -> Vec<SyncRequest> {
        self.lock().sync_requests.clone()
    }

    /// The current op revision (`getLastOpRevision`).
    pub fn last_op_revision(&self) -> i64 {
        self.lock().last_op_revision
    }

    /// Every `sendMessage` as `(seq, message as sent)`.
    pub fn sent(&self) -> Vec<(i32, Message)> {
        self.lock().sent.clone()
    }

    /// Ids of messages unsent through `unsendMessage`.
    pub fn unsent(&self) -> Vec<String> {
        self.lock().unsent.clone()
    }

    /// Our reaction (`MessageReactionType` value) on `message_id`.
    pub fn reaction(&self, message_id: &str) -> Option<i32> {
        self.lock().reactions.get(message_id).copied()
    }

    /// Every `sendChatChecked` as `(chat mid, last message id)`.
    pub fn read_marks(&self) -> Vec<(String, String)> {
        self.lock().read_marks.clone()
    }

    /// How many group keys `registerE2EEGroupKey` created.
    pub fn registered_group_keys(&self) -> usize {
        self.lock().registered_group_keys
    }

    /// Marks everything in message box `chat` up to `message_id` as read by us
    /// (`lastSeenMessageId`); the mark never moves back.
    pub fn set_last_seen(&self, chat: &str, message_id: i64) {
        self.lock().see(chat, message_id);
    }

    /// The raw private key of seeded group key `group_key_id` of `chat`, to seal group
    /// messages as a member. `None` for keys created through `registerE2EEGroupKey`, whose
    /// private keys the server never sees.
    pub fn group_private_key(&self, chat: &str, group_key_id: i32) -> Option<[u8; 32]> {
        self.lock()
            .group_privates
            .get(&(chat.to_owned(), group_key_id))
            .copied()
    }

    /// Gives friend `friend` a new current key: generation `g` = its key count + 1, key id
    /// [`fixtures::key_id`]`(g)`, private key [`fixtures::identity_private_key`]`(friend, g)`.
    /// Older generations stay available through `getE2EEPublicKey`.
    pub fn rotate_peer_key(&self, friend: u64) {
        let mut state = self.lock();
        let keys = state.peer_keys.entry(user(friend)).or_default();
        let generation = u32::try_from(keys.len()).expect("few generations") + 1;
        let public = public_of(fixtures::identity_private_key(friend, generation));
        keys.push(wire_key(
            fixtures::key_id(generation),
            &public,
            fixtures::time_millis(friend) + i64::from(generation),
        ));
    }

    /// Sets the media flow `determineMediaMessageFlow` answers for `content_type`.
    pub fn set_media_flow(&self, content_type: ContentType, flow: MediaMessageFlow) {
        self.lock().media_flow.insert(content_type, flow);
    }
}

/// The private key of the seeded group key of account `me`, clamped like a generated one.
fn seeded_group_key(me: u64) -> [u8; 32] {
    let mut key = fixtures::identity_private_key(me ^ 0x9e7, 1);
    key[0] &= 248;
    key[31] &= 127;
    key[31] |= 64;
    key
}

fn delivered(mut message: Message) -> Message {
    message.delivered_time = message.created_time;
    message
}

fn sealable_types() -> BTreeSet<ContentType> {
    [0, 1, 2, 3, 14, 15].into_iter().map(ContentType).collect()
}

/// The newest `count` of `messages` (oldest first), all when `count` is not positive.
fn newest(messages: &[Message], count: Option<i32>) -> Vec<Message> {
    let count = count
        .and_then(|c| usize::try_from(c).ok())
        .unwrap_or(messages.len());
    messages[messages.len().saturating_sub(count)..].to_vec()
}

/// Messages of `messages` from others after `last_seen`.
fn unread(messages: &[Message], me: &str, last_seen: Option<i64>) -> i64 {
    let last_seen = last_seen.unwrap_or(0);
    messages
        .iter()
        .filter(|m| m.from.as_deref() != Some(me) && id_of(m) > last_seen)
        .count() as i64
}

/// The Talk and Sync handlers.
impl Account {
    pub(crate) fn get_all_contact_ids(&self) -> TalkReply<Vec<String>> {
        Reply::Success(self.friend_mids())
    }

    pub(crate) fn get_contacts_v2(
        &self,
        args: GetContactsV2Args,
    ) -> TalkReply<GetContactsV2Response> {
        let targets = args
            .request
            .and_then(|r| r.target_user_mids)
            .unwrap_or_default();
        if targets.len() > MAX_TARGETS {
            return talk_error(ErrorCode::INVALID_LENGTH);
        }
        let state = self.lock();
        let contacts = targets
            .into_iter()
            .filter_map(|mid| {
                let contact = state.contacts.get(&mid)?.clone();
                Some((
                    mid,
                    ContactEntry {
                        contact: Some(contact),
                        ..ContactEntry::default()
                    },
                ))
            })
            .collect();
        Reply::Success(GetContactsV2Response {
            contacts: Some(contacts),
        })
    }

    pub(crate) fn get_all_chat_mids(
        &self,
        args: GetAllChatMidsArgs,
    ) -> TalkReply<GetAllChatMidsResponse> {
        let request = args.request.unwrap_or_default();
        let state = self.lock();
        Reply::Success(GetAllChatMidsResponse {
            member_chat_mids: (request.with_member_chats == Some(true))
                .then(|| state.member_chats.clone()),
            invited_chat_mids: (request.with_invited_chats == Some(true))
                .then(|| state.invited_chats.clone()),
        })
    }

    pub(crate) fn get_chats(&self, args: GetChatsArgs) -> TalkReply<GetChatsResponse> {
        let request = args.request.unwrap_or_default();
        let mids = request.chat_mids.unwrap_or_default();
        if mids.len() > MAX_TARGETS {
            return talk_error(ErrorCode::INVALID_LENGTH);
        }
        let state = self.lock();
        let chats = mids
            .iter()
            .filter_map(|mid| state.chats.get(mid).cloned())
            .map(|mut chat| {
                if let Some(group) = chat.extra.as_mut().and_then(|e| e.group_extra.as_mut()) {
                    if request.with_members != Some(true) {
                        group.member_mids = None;
                    }
                    if request.with_invitees != Some(true) {
                        group.invitee_mids = None;
                    }
                }
                chat
            })
            .collect();
        Reply::Success(GetChatsResponse { chats: Some(chats) })
    }

    pub(crate) fn get_message_boxes(&self, args: GetMessageBoxesArgs) -> TalkReply<MessageBoxList> {
        let request = args.message_box_list_request.unwrap_or_default();
        let limit = request
            .message_box_count_limit
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(usize::MAX);
        let state = self.lock();
        let me = state.mid.clone();
        let mut remaining = state
            .boxes
            .iter()
            .filter(|(id, _)| {
                request
                    .min_chat_id
                    .as_deref()
                    .is_none_or(|min| id.as_str() > min)
            })
            .peekable();
        let mut boxes = Vec::new();
        while boxes.len() < limit {
            let Some((id, messages)) = remaining.next() else {
                break;
            };
            let last = messages.last();
            boxes.push(ExtendedMessageBox {
                id: Some(id.clone()),
                mid_type: Some(if id.starts_with('c') {
                    MIDType::GROUP
                } else {
                    MIDType::USER
                }),
                last_delivered_message_id: last.map(|m| MessageBoxV2MessageId {
                    delivered_time: m.delivered_time,
                    message_id: Some(id_of(m)),
                }),
                last_seen_message_id: Some(state.last_seen.get(id).copied().unwrap_or(0)),
                unread_count: Some(unread(messages, &me, state.last_seen.get(id).copied())),
                last_messages: Some(newest(
                    messages,
                    request.last_messages_per_message_box_count,
                )),
                ..ExtendedMessageBox::default()
            });
        }
        Reply::Success(MessageBoxList {
            message_boxes: Some(boxes),
            has_next: Some(remaining.peek().is_some()),
        })
    }

    pub(crate) fn get_recent_messages(
        &self,
        args: GetRecentMessagesV2Args,
    ) -> TalkReply<Vec<Message>> {
        let state = self.lock();
        match args.message_box_id.and_then(|id| state.boxes.get(&id)) {
            Some(messages) => Reply::Success(newest(messages, args.messages_count)),
            None => talk_error(ErrorCode::NOT_FOUND),
        }
    }

    pub(crate) fn get_previous_messages(
        &self,
        args: GetPreviousMessagesV2WithRequestArgs,
    ) -> TalkReply<Vec<Message>> {
        let request = args.request.unwrap_or_default();
        let before = request
            .end_message_id
            .and_then(|end| end.message_id)
            .unwrap_or(i64::MAX);
        let state = self.lock();
        match request.message_box_id.and_then(|id| state.boxes.get(&id)) {
            Some(messages) => {
                let older: Vec<Message> = messages
                    .iter()
                    .filter(|m| id_of(m) < before)
                    .cloned()
                    .collect();
                Reply::Success(newest(&older, request.messages_count))
            }
            None => talk_error(ErrorCode::NOT_FOUND),
        }
    }

    pub(crate) fn send_message(&self, args: SendMessageArgs) -> TalkReply<Message> {
        let message = args.message.unwrap_or_default();
        let mut state = self.lock();
        state.next_message += 1;
        let n = state.next_message;
        let mut copy = message.clone();
        copy.id = Some(fixtures::message_id(n));
        copy.from = Some(state.mid.clone());
        copy.created_time = Some(fixtures::time_millis(n));
        copy.delivered_time = copy.created_time;
        let to = copy.to.clone().unwrap_or_default();
        state.boxes.entry(to).or_default().push(copy.clone());
        state.sent.push((args.seq.unwrap_or_default(), message));
        Reply::Success(copy)
    }

    pub(crate) fn unsend_message(&self, args: UnsendMessageArgs) -> TalkReply<()> {
        let id = args.message_id.unwrap_or_default();
        let mut state = self.lock();
        let me = state.mid.clone();
        for messages in state.boxes.values_mut() {
            if let Some(index) = messages.iter().position(|m| m.id.as_deref() == Some(&id)) {
                if messages[index].from.as_deref() != Some(me.as_str()) {
                    return talk_error(ErrorCode::NOT_YOUR_MESSAGE);
                }
                messages.remove(index);
                state.unsent.push(id);
                return Reply::Void;
            }
        }
        talk_error(ErrorCode::MESSAGE_NOT_FOUND)
    }

    /// The id string of the message with numeric id `id`.
    fn find_message(state: &State, id: Option<i64>) -> Option<String> {
        let id = id?;
        state
            .boxes
            .values()
            .flatten()
            .find(|m| id_of(m) == id)
            .and_then(|m| m.id.clone())
    }

    pub(crate) fn react(&self, args: ReactArgs) -> TalkReply<()> {
        let request = args.react_request.unwrap_or_default();
        let mut state = self.lock();
        let Some(id) = Self::find_message(&state, request.message_id) else {
            return talk_error(ErrorCode::MESSAGE_NOT_FOUND);
        };
        let reaction = request
            .reaction_type
            .and_then(|r| r.predefined_reaction_type)
            .map_or(0, |r| r.0);
        state.reactions.insert(id, reaction);
        Reply::Void
    }

    pub(crate) fn cancel_reaction(&self, args: CancelReactionArgs) -> TalkReply<()> {
        let request = args.cancel_reaction_request.unwrap_or_default();
        let mut state = self.lock();
        let Some(id) = Self::find_message(&state, request.message_id) else {
            return talk_error(ErrorCode::MESSAGE_NOT_FOUND);
        };
        state.reactions.remove(&id);
        Reply::Void
    }

    pub(crate) fn send_chat_checked(&self, args: SendChatCheckedArgs) -> TalkReply<()> {
        let chat = args.chat_mid.unwrap_or_default();
        let last = args.last_message_id.unwrap_or_default();
        let mut state = self.lock();
        if let Ok(id) = last.parse() {
            state.see(&chat, id);
        }
        state.read_marks.push((chat, last));
        Reply::Void
    }

    pub(crate) fn get_message_read_range(
        &self,
        args: GetMessageReadRangeArgs,
    ) -> TalkReply<Vec<TMessageReadRange>> {
        let state = self.lock();
        let ranges = args
            .chat_ids
            .unwrap_or_default()
            .into_iter()
            .filter_map(|chat| {
                let messages = state.boxes.get(&chat)?;
                let (first, last) = (messages.first()?, messages.last()?);
                let readers: Vec<&String> = match state.chats.get(&chat) {
                    Some(group) => group
                        .extra
                        .as_ref()
                        .and_then(|e| e.group_extra.as_ref())
                        .and_then(|g| g.member_mids.as_ref())
                        .map(|members| {
                            members
                                .keys()
                                .filter(|m| state.contacts.contains_key(*m))
                                .collect()
                        })
                        .unwrap_or_default(),
                    None => state.contacts.keys().filter(|m| **m == chat).collect(),
                };
                let entry = TMessageReadRangeEntry {
                    start_message_id: Some(id_of(first)),
                    end_message_id: Some(id_of(last)),
                    start_time: first.delivered_time,
                    end_time: last.delivered_time,
                };
                Some(TMessageReadRange {
                    ranges: Some(
                        readers
                            .into_iter()
                            .map(|reader| (reader.clone(), vec![entry.clone()]))
                            .collect(),
                    ),
                    chat_id: Some(chat),
                })
            })
            .collect();
        Reply::Success(ranges)
    }

    pub(crate) fn determine_media_flow(
        &self,
        args: DetermineMediaMessageFlowArgs,
    ) -> TalkReply<DetermineMediaMessageFlowResponse> {
        let chat = args.request.and_then(|r| r.chat_mid).unwrap_or_default();
        let state = self.lock();
        if !state.boxes.contains_key(&chat) && !state.chats.contains_key(&chat) {
            return talk_error(ErrorCode::NOT_FOUND);
        }
        Reply::Success(DetermineMediaMessageFlowResponse {
            flow_map: Some(state.media_flow.clone()),
            cache_ttl_millis: Some(86_400_000),
        })
    }

    pub(crate) fn get_own_public_keys(&self) -> TalkReply<Vec<E2EEPublicKey>> {
        let state = self.lock();
        let current = state.own_keys.last().map(|k| k.key_id);
        let foreign = public_of(fixtures::identity_private_key(0xF0E1, 1));
        let keys = state
            .own_keys
            .iter()
            .map(|key| {
                let public = if state.foreign_published && Some(key.key_id) == current {
                    &foreign
                } else {
                    &key.public
                };
                wire_key(key.key_id, public, fixtures::BASE_TIME_MILLIS)
            })
            .collect();
        Reply::Success(keys)
    }

    pub(crate) fn get_public_key(&self, args: GetE2EEPublicKeyArgs) -> TalkReply<E2EEPublicKey> {
        let state = self.lock();
        let found = args
            .mid
            .and_then(|mid| state.peer_keys.get(&mid))
            .and_then(|keys| keys.iter().find(|k| k.key_id == args.key_id));
        match found {
            Some(key) => Reply::Success(key.clone()),
            None => talk_error(ErrorCode::NOT_FOUND),
        }
    }

    pub(crate) fn negotiate_public_key(
        &self,
        args: NegotiateE2EEPublicKeyArgs,
    ) -> TalkReply<E2EENegotiationResult> {
        let state = self.lock();
        match args
            .mid
            .and_then(|mid| state.peer_keys.get(&mid))
            .and_then(|keys| keys.last())
        {
            Some(key) => Reply::Success(E2EENegotiationResult {
                allowed_types: Some(sealable_types()),
                public_key: Some(key.clone()),
                spec_version: Some(2),
            }),
            None => talk_error(ErrorCode::NOT_FOUND),
        }
    }

    pub(crate) fn get_last_public_keys(
        &self,
        args: GetLastE2EEPublicKeysArgs,
    ) -> TalkReply<BTreeMap<String, E2EEPublicKey>> {
        let state = self.lock();
        let Some(members) = args
            .chat_mid
            .and_then(|chat| state.chats.get(&chat))
            .and_then(|chat| chat.extra.as_ref())
            .and_then(|e| e.group_extra.as_ref())
            .and_then(|g| g.member_mids.as_ref())
        else {
            return talk_error(ErrorCode::NOT_FOUND);
        };
        let keys = members
            .keys()
            .filter(|mid| **mid != state.mid)
            .filter_map(|mid| Some((mid.clone(), state.peer_keys.get(mid)?.last()?.clone())))
            .collect();
        Reply::Success(keys)
    }

    pub(crate) fn get_group_shared_key(
        &self,
        args: GetE2EEGroupSharedKeyArgs,
    ) -> TalkReply<E2EEGroupSharedKey> {
        let state = self.lock();
        match args
            .chat_mid
            .and_then(|chat| state.group_keys.get(&chat))
            .and_then(|keys| keys.iter().find(|k| k.group_key_id == args.group_key_id))
        {
            Some(key) => Reply::Success(key.clone()),
            None => talk_error(ErrorCode::NOT_FOUND),
        }
    }

    pub(crate) fn get_last_group_shared_key(
        &self,
        args: GetLastE2EEGroupSharedKeyArgs,
    ) -> TalkReply<E2EEGroupSharedKey> {
        let state = self.lock();
        match args
            .chat_mid
            .and_then(|chat| state.group_keys.get(&chat))
            .and_then(|keys| keys.last())
        {
            Some(key) => Reply::Success(key.clone()),
            None => talk_error(ErrorCode::NOT_FOUND),
        }
    }

    pub(crate) fn register_group_key(
        &self,
        args: RegisterE2EEGroupKeyArgs,
    ) -> TalkReply<E2EEGroupSharedKey> {
        let chat = args.chat_mid.unwrap_or_default();
        let members = args.members.unwrap_or_default();
        let key_ids = args.key_ids.unwrap_or_default();
        let wrapped = args.encrypted_shared_keys.unwrap_or_default();
        let mut state = self.lock();
        let mine = members.iter().position(|m| *m == state.mid);
        let (Some(index), true) = (
            mine,
            members.len() == key_ids.len() && members.len() == wrapped.len(),
        ) else {
            return talk_error(ErrorCode::ILLEGAL_ARGUMENT);
        };
        let keys = state.group_keys.entry(chat).or_default();
        let id = keys
            .iter()
            .filter_map(|k| k.group_key_id)
            .max()
            .unwrap_or(0)
            + 1;
        let key = E2EEGroupSharedKey {
            key_version: args.key_version,
            group_key_id: Some(id),
            creator: Some(members[index].clone()),
            creator_key_id: Some(key_ids[index]),
            receiver: Some(members[index].clone()),
            receiver_key_id: Some(key_ids[index]),
            encrypted_shared_key: Some(wrapped[index].clone()),
            allowed_types: Some(sealable_types()),
            spec_version: Some(2),
        };
        keys.push(key.clone());
        state.registered_group_keys += 1;
        Reply::Success(key)
    }

    /// Answers a `sync` request ([`State::sync_answer`]). With nothing to answer, holds it until
    /// an operation is queued or the hold ends; `None` is the idle `410`.
    pub(crate) async fn sync(&self, args: SyncArgs) -> Option<SyncResponse> {
        let request = args.request.unwrap_or_default();
        // Subscribe before the first look, so an operation queued in between still wakes us.
        let (mut queued, hold) = {
            let mut state = self.lock();
            state.sync_requests.push(request.clone());
            (state.ops_queued.subscribe(), state.sync_hold)
        };
        let deadline = Instant::now() + hold;
        loop {
            let answer = self.lock().sync_answer(&request);
            if answer.is_some() {
                return answer;
            }
            match timeout_at(deadline, queued.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => return None,
            }
        }
    }
}

impl State {
    fn see(&mut self, chat: &str, message_id: i64) {
        let seen = self.last_seen.entry(chat.to_owned()).or_insert(0);
        *seen = (*seen).max(message_id);
    }

    fn queue(&mut self, op: Operation) {
        if let Some(revision) = op.revision {
            self.last_op_revision = self.last_op_revision.max(revision);
        }
        self.operations.push(op);
        self.ops_queued.send_replace(());
    }

    /// What `sync` answers now:
    /// - a full sync (`REVISION_GAP_TOO_LARGE_SERVER`, `nextRevision` = the last op revision,
    ///   as LINE answers; line-protocol.md §5.3)
    ///   when `lastRevision` is older than the log;
    /// - else the operations after `lastRevision`, at most `count` (100 when unset), with
    ///   `hasMoreOps` and the last op revision as global and individual revision;
    /// - `None` when there are none.
    fn sync_answer(&self, request: &SyncRequest) -> Option<SyncResponse> {
        let after = request.last_revision.unwrap_or(0);
        if after < self.forgotten_through {
            return Some(SyncResponse {
                full_sync_response: Some(FullSyncResponse {
                    reasons: Some([SyncTriggerReason::REVISION_GAP_TOO_LARGE_SERVER].into()),
                    next_revision: Some(self.last_op_revision),
                }),
                ..SyncResponse::default()
            });
        }
        let count = request
            .count
            .and_then(|c| usize::try_from(c).ok())
            .filter(|&c| c > 0)
            .unwrap_or(100);
        let pending: Vec<&Operation> = self
            .operations
            .iter()
            .filter(|op| op.revision.unwrap_or(0) > after)
            .collect();
        if pending.is_empty() {
            return None;
        }
        Some(SyncResponse {
            operation_response: Some(OperationResponse {
                operations: Some(pending.iter().take(count).map(|op| (*op).clone()).collect()),
                has_more_ops: Some(pending.len() > count),
                global_events: Some(TGlobalEvents {
                    events: None,
                    last_revision: Some(self.last_op_revision),
                }),
                individual_events: Some(TIndividualEvents {
                    events: None,
                    last_revision: Some(self.last_op_revision),
                }),
            }),
            ..SyncResponse::default()
        })
    }
}
