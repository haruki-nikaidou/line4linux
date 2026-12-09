//! The message entity.

use serde::{Deserialize, Serialize};

use crate::objects::content::{ContentMetadata, ContentType};
use crate::objects::e2ee::E2eeState;
use crate::objects::id::{ChatId, ClientMsgId, MessageId, Mid, Timestamp};
use crate::objects::message::RelatedMessage;
use crate::objects::reaction::Reaction;
use crate::objects::rich::RichContent;
use crate::redacted::Redacted;

/// A message as stored by the engine and shown by the GUI.
///
/// Invariants: `chat` follows [`ChatId::for_message`]; `metadata` never holds key material;
/// `text` is the plaintext (opened if it was sealed) and is `None` for non-text content or
/// when it could not be decrypted; `rich` is set only on Flex, rich and HTML messages whose
/// content parsed within the engine's limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// Server id.
    pub id: MessageId,
    /// The conversation it belongs to.
    pub chat: ChatId,
    /// Sender (`from`).
    pub from: Mid,
    /// Recipient (`to`): peer, group or room.
    pub to: Mid,
    /// `createdTime`.
    pub created_at: Timestamp,
    /// `contentType`.
    pub content_type: ContentType,
    /// Plaintext body.
    pub text: Option<Redacted<String>>,
    /// `contentMetadata` without key material.
    pub metadata: ContentMetadata,
    /// The parsed `FLEX_JSON`, `MARKUP_JSON` or `HTML_CONTENT`; `None` when absent,
    /// malformed or over the limits, and the GUI falls back to `ALT_TEXT`.
    pub rich: Option<Redacted<RichContent>>,
    /// Reply or forward target.
    pub related: Option<RelatedMessage>,
    /// Current reactions.
    pub reactions: Vec<Reaction>,
    /// Group read count, when known.
    pub read_count: Option<u32>,
    /// Encryption state.
    pub e2ee: E2eeState,
    /// Unsent by its sender (送信取消); the local copy is kept.
    pub unsent: bool,
    /// Set on our own messages sent from this client, to match the pending bubble.
    pub client_msg_id: Option<ClientMsgId>,
}
