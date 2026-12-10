//! Domain events: what changed in LINE's state, as decoded from sync operations.
//!
//! Research: `docs/src/prepare/line-api.md` §5.7 (`OpType` table).

use serde::{Deserialize, Serialize};

use crate::entities::chat::Chat;
use crate::entities::contact::Contact;
use crate::entities::message::Message;
use crate::entities::profile::Profile;
use crate::objects::e2ee::KeyFingerprint;
use crate::objects::id::{ChatId, MessageId, Mid, Timestamp};
use crate::objects::message::ReadMarker;
use crate::objects::reaction::ReactionKind;

/// How a chat's membership changed (OpTypes 60/61, 123–133).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MembershipChange {
    /// Joined (`NOTIFIED_JOIN_CHAT`, `ACCEPT_CHAT_INVITATION`).
    Joined,
    /// Left (`NOTIFIED_LEAVE_CHAT`, `DELETE_SELF_FROM_CHAT`).
    Left,
    /// Invited (`INVITE_INTO_CHAT`).
    Invited,
    /// Invitation cancelled (`CANCEL_CHAT_INVITATION`).
    InvitationCancelled,
    /// Invitation rejected (`REJECT_CHAT_INVITATION`).
    InvitationRejected,
    /// Removed by someone else (`DELETE_OTHER_FROM_CHAT`).
    Removed {
        /// Who removed the member, when known.
        by: Option<Mid>,
    },
}

/// A change in LINE's state. The engine persists it before emitting it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DomainEvent {
    /// A message was received, sent (also from another device), edited, or its reactions
    /// or read count changed. Replaces any earlier copy with the same id.
    MessageUpserted(Message),
    /// A message was unsent by its sender (送信取消); the local copy is kept, marked unsent.
    MessageUnsent {
        /// The chat.
        chat: ChatId,
        /// The message.
        message: MessageId,
    },
    /// A reaction was set, replaced, or removed (`reaction == None`).
    ReactionChanged {
        /// The chat.
        chat: ChatId,
        /// The message.
        message: MessageId,
        /// Who reacted.
        actor: Mid,
        /// The reaction now in place.
        reaction: Option<ReactionKind>,
    },
    /// A read marker moved.
    Read(ReadMarker),
    /// Someone joined, left, was invited or removed.
    Membership {
        /// The group or room.
        chat: ChatId,
        /// The member concerned.
        member: Mid,
        /// What happened.
        change: MembershipChange,
    },
    /// A contact's profile or our relation to it changed.
    ContactUpdated(Contact),
    /// Our own profile changed.
    ProfileUpdated(Profile),
    /// A group or room changed (name, picture, settings, members).
    ChatUpdated(Chat),
    /// A chat was deleted (here or on another device).
    ChatRemoved {
        /// The chat.
        chat: ChatId,
    },
    /// A peer's E2EE key changed (shown as "key changed" in the chat).
    KeyChanged {
        /// The peer.
        mid: Mid,
        /// Fingerprint of the new key, when known.
        fingerprint: Option<KeyFingerprint>,
    },
    /// A call we did not answer.
    MissedCall {
        /// The chat.
        chat: ChatId,
        /// The caller.
        caller: Mid,
        /// When the call came in.
        at: Timestamp,
    },
    /// Our own E2EE identity key was replaced on another device (the phone re-registered
    /// it): messages sealed to the new key cannot be opened until the user logs in again,
    /// which hands the new keychain over (`e2ee.md` §4.4).
    OwnKeyChanged,
}
