//! Value objects: immutable data without an identity of its own. Two values with equal
//! fields are the same value, and a change replaces the whole value.
//!
//! - [`id`]: mids, chat ids (with the chat-id rule), message ids, client message ids,
//!   timestamps.
//! - [`content`]: `ContentType` and typed `contentMetadata` helpers (mentions with UTF-16
//!   offsets, stickers, sticons, media keys, edit markers).
//! - [`reaction`]: reactions and the reaction operation's `param2` JSON.
//! - [`message`]: reply/forward relations and read markers.
//! - [`contact`]: contact status and relation.
//! - [`e2ee`]: per-message encryption state, key fingerprints, plaintext consent.
//! - [`rich`]: the tree a Flex, rich or HTML message is drawn from, and its web links.
//! - [`send`]: send-queue state.

pub mod contact;
pub mod content;
pub mod e2ee;
pub mod id;
pub mod message;
pub mod reaction;
pub mod rich;
pub mod send;
