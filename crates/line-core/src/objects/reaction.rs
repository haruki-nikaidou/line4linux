//! Reactions: `Message.reactions` entries and the `SEND_REACTION` / `NOTIFIED_SEND_REACTION`
//! operation's `param2` JSON.
//!
//! Research: `docs/src/prepare/line-api.md` §4.4 (`react`, `MessageReactionType`) and §5.7
//! (OpType 139/140: `{"chatMid", "curr": {...} | null}`, `curr == null` = removed).

use serde::{Deserialize, Serialize};

use crate::macros::open_i32_enum;
use crate::objects::content::MetadataError;
use crate::objects::id::{Mid, Timestamp};

open_i32_enum! {
    /// `MessageReactionType` values a user can react with. `ALL = 0` and `UNDO = 1` are
    /// request-side values and map to `Unknown`.
    pub enum PredefinedReaction {
        /// `NICE = 2`.
        Nice = 2,
        /// `LOVE = 3`.
        Love = 3,
        /// `FUN = 4`.
        Fun = 4,
        /// `AMAZING = 5`.
        Amazing = 5,
        /// `SAD = 6`.
        Sad = 6,
        /// `OMG = 7`.
        Omg = 7,
    }
}

/// A paid (emoji product) reaction.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PaidReaction {
    /// Emoji product id.
    pub product_id: String,
    /// Emoji id inside the product.
    pub emoji_id: String,
    /// Resource type value, if sent.
    pub resource_type: Option<i32>,
    /// Product version, if sent.
    pub version: Option<i32>,
}

/// What a reaction is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReactionKind {
    /// One of the built-in reactions.
    Predefined(PredefinedReaction),
    /// A paid emoji reaction.
    Paid(PaidReaction),
}

/// One reaction on a message (`Message.reactions`, `Reaction{fromUserMid, atMillis,
/// reactionType}`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Reaction {
    /// Who reacted.
    pub from: Mid,
    /// When.
    pub at: Timestamp,
    /// The reaction.
    pub kind: ReactionKind,
}

/// The decoded `param2` of OpType 139/140.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReactionChange {
    /// `chatMid` as sent (apply the chat-id rule before using it as a chat).
    pub chat_mid: Mid,
    /// The reaction now in place; `None` when `curr` is `null` or absent (removed).
    pub current: Option<ReactionKind>,
}

impl ReactionChange {
    /// Parses `param2`. `predefinedReactionType` may be a number or a decimal string.
    pub fn parse(json: &str) -> Result<Self, MetadataError> {
        const KEY: &str = "param2";
        let invalid = |reason| MetadataError::Invalid { key: KEY, reason };
        let raw: wire::Payload = serde_json::from_str(json).map_err(|e| MetadataError::Json {
            key: KEY,
            reason: format!("{:?} at column {}", e.classify(), e.column()),
        })?;
        let chat_mid = Mid::parse(&raw.chat_mid).map_err(|_| invalid("chatMid is not a mid"))?;
        let current = match raw.curr {
            None => None,
            Some(detail) => Some(
                match (detail.predefined_reaction_type, detail.paid_reaction_type) {
                    (Some(n), _) => ReactionKind::Predefined(PredefinedReaction::from_i32(
                        n.get()
                            .ok_or_else(|| invalid("predefinedReactionType is not an i32"))?,
                    )),
                    (None, Some(paid)) => ReactionKind::Paid(PaidReaction {
                        product_id: paid.product_id,
                        emoji_id: paid.emoji_id,
                        resource_type: paid.resource_type.and_then(|n| n.get()),
                        version: paid.version.and_then(|n| n.get()),
                    }),
                    (None, None) => return Err(invalid("curr has no reaction type")),
                },
            ),
        };
        Ok(ReactionChange { chat_mid, current })
    }
}

mod wire {
    use serde::Deserialize;

    /// An integer sent either as a JSON number or as a decimal string.
    #[derive(Deserialize)]
    #[serde(untagged)]
    pub(super) enum FlexInt {
        Int(i64),
        Str(String),
    }

    impl FlexInt {
        pub(super) fn get(&self) -> Option<i32> {
            match self {
                FlexInt::Int(n) => i32::try_from(*n).ok(),
                FlexInt::Str(s) => s.parse().ok(),
            }
        }
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct Payload {
        pub(super) chat_mid: String,
        #[serde(default)]
        pub(super) curr: Option<Detail>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct Detail {
        pub(super) predefined_reaction_type: Option<FlexInt>,
        pub(super) paid_reaction_type: Option<Paid>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct Paid {
        pub(super) product_id: String,
        pub(super) emoji_id: String,
        pub(super) resource_type: Option<FlexInt>,
        pub(super) version: Option<FlexInt>,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUP: &str = "c00112233445566778899aabbccddeeff";

    #[test]
    fn reaction_param2_with_curr() {
        let json = format!(r#"{{"chatMid":"{GROUP}","curr":{{"predefinedReactionType":3}}}}"#);
        let change = ReactionChange::parse(&json).unwrap();
        assert_eq!(change.chat_mid.as_str(), GROUP);
        assert_eq!(
            change.current,
            Some(ReactionKind::Predefined(PredefinedReaction::Love))
        );

        let as_string =
            format!(r#"{{"chatMid":"{GROUP}","curr":{{"predefinedReactionType":"7"}}}}"#);
        assert_eq!(
            ReactionChange::parse(&as_string).unwrap().current,
            Some(ReactionKind::Predefined(PredefinedReaction::Omg))
        );

        let paid = format!(
            r#"{{"chatMid":"{GROUP}","curr":{{"paidReactionType":{{"productId":"p1","emojiId":"e1","resourceType":1,"version":"4"}}}}}}"#
        );
        assert_eq!(
            ReactionChange::parse(&paid).unwrap().current,
            Some(ReactionKind::Paid(PaidReaction {
                product_id: "p1".into(),
                emoji_id: "e1".into(),
                resource_type: Some(1),
                version: Some(4),
            }))
        );
    }

    #[test]
    fn reaction_param2_without_curr_means_removed() {
        let null = format!(r#"{{"chatMid":"{GROUP}","curr":null}}"#);
        assert_eq!(ReactionChange::parse(&null).unwrap().current, None);
        let absent = format!(r#"{{"chatMid":"{GROUP}"}}"#);
        assert_eq!(ReactionChange::parse(&absent).unwrap().current, None);
    }

    #[test]
    fn reaction_param2_rejects_malformed_payloads() {
        let empty_curr = format!(r#"{{"chatMid":"{GROUP}","curr":{{}}}}"#);
        assert!(ReactionChange::parse(&empty_curr).is_err());
        assert!(ReactionChange::parse(r#"{"chatMid":"nope","curr":null}"#).is_err());
        assert!(ReactionChange::parse("[]").is_err());
    }
}
