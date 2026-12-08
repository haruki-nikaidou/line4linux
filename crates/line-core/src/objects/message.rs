//! Values attached to messages: reply/forward relations and read markers.
//!
//! Research: `docs/src/prepare/line-api.md` §5.2 (`Message`).

use serde::{Deserialize, Serialize};

use crate::macros::open_i32_enum;
use crate::objects::id::{ChatId, MessageId, Mid};

open_i32_enum! {
    /// `Message.messageRelationType`.
    pub enum RelationType {
        /// Forwarded from `related`.
        Forward = 0,
        /// Automatic reply.
        AutoReply = 1,
        /// Subordinate message.
        Subordinate = 2,
        /// Reply to `related`.
        Reply = 3,
    }
}

/// `relatedMessageId` + `messageRelationType` of a message (reply or forward target).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RelatedMessage {
    /// The target message.
    pub id: MessageId,
    /// How it relates.
    pub relation: RelationType,
}

/// Someone read a chat up to a message (`NOTIFIED_READ_MESSAGE`), or we did
/// (`SEND_CHAT_CHECKED`, `reader` = our mid).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReadMarker {
    /// The chat.
    pub chat: ChatId,
    /// Who read.
    pub reader: Mid,
    /// Last message read (inclusive).
    pub up_to: MessageId,
}
