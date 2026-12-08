//! Entities: mutable data with an identity. An entity keeps its id while its fields change
//! (a message's reactions, read count and unsent flag; a contact's names; a group's
//! members), and the latest copy with the same id replaces the earlier one.
//!
//! - [`message`]: `Message`, keyed by `MessageId`.
//! - [`contact`]: `Contact`, keyed by its mid.
//! - [`profile`]: our own `Profile`, keyed by our mid.
//! - [`chat`]: `Chat` (groups and rooms) and its `GroupExtra`, keyed by `ChatId`.
//!
//! Research: `docs/src/prepare/line-api.md` §5.2 (`Message`), §5.5 (`Contact`, `Profile`),
//! §5.6 (`Chat`, `GroupExtra`).

pub mod chat;
pub mod contact;
pub mod message;
pub mod profile;
