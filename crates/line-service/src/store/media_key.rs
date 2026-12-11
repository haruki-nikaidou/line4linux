//! [`MediaKeyRepo`]: the E2EE media key material of each sealed media message.

use line_core::MessageId;
use line_protocol::e2ee::Secret32;

use super::StoreError;

/// The `keyMaterial` of sealed media messages by message id (`e2ee.md` §10, §17.3).
///
/// Written when a sealed media message is opened or sent, read when its media is fetched. The
/// key is never removed with its chat: it is keyed by message id, and the receive pipeline may
/// write it before the message row exists.
pub trait MediaKeyRepo: Send + Sync {
    /// Stores the key material of `message`, replacing an earlier one.
    fn put_media_key(
        &self,
        message: MessageId,
        key_material: &Secret32,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
    /// The key material of `message`, if stored.
    fn media_key(
        &self,
        message: MessageId,
    ) -> impl Future<Output = Result<Option<Secret32>, StoreError>> + Send;
}
