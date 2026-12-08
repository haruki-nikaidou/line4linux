//! The chat entity (groups and rooms).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::objects::id::{ChatId, Mid, Timestamp};

/// Subset of `GroupExtra`: the mutable group part of a [`Chat`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupExtra {
    /// `creator`.
    pub creator: Option<Mid>,
    /// `memberMids` with join time.
    pub members: BTreeMap<Mid, Timestamp>,
    /// `inviteeMids` with invitation time.
    pub invitees: BTreeMap<Mid, Timestamp>,
    /// `preventedJoinByTicket`.
    pub prevented_join_by_ticket: bool,
    /// `autoName`: the name is generated from member names.
    pub auto_name: bool,
}

/// Subset of `Chat` (groups and rooms; 1:1 chats have no `Chat` object).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    /// `chatMid`.
    pub id: ChatId,
    /// `chatName`.
    pub name: String,
    /// `picturePath`.
    pub picture_path: Option<String>,
    /// `createdTime`.
    pub created_at: Option<Timestamp>,
    /// `notificationDisabled`.
    pub notifications_disabled: bool,
    /// `favoriteTimestamp`, when favourite.
    pub favorite_at: Option<Timestamp>,
    /// `extra.groupExtra`.
    pub group: Option<GroupExtra>,
}
