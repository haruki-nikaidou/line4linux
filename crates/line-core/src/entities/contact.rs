//! The contact entity.

use serde::{Deserialize, Serialize};

use crate::objects::contact::{ContactRelation, ContactStatus};
use crate::objects::id::Mid;

/// Subset of `Contact` the client shows (no phone numbers or e-mail addresses).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Contact {
    /// The contact's mid.
    pub mid: Mid,
    /// `displayName` as the contact set it.
    pub display_name: String,
    /// `displayNameOverridden`: our own name for the contact.
    pub display_name_override: Option<String>,
    /// `statusMessage`.
    pub status_message: Option<String>,
    /// `picturePath` (append to the profile CDN host; fetched by the daemon).
    pub picture_path: Option<String>,
    /// Friendship / block state.
    pub status: ContactStatus,
    /// Relation, when sent.
    pub relation: Option<ContactRelation>,
    /// Marked as favourite.
    pub favorite: bool,
}

impl Contact {
    /// The name to show: our override, else the contact's own display name.
    pub fn name(&self) -> &str {
        self.display_name_override
            .as_deref()
            .unwrap_or(&self.display_name)
    }
}
