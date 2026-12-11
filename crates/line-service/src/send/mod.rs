//! The send pipeline and the media seam it calls ([`MediaSend`]).
//!
//! Research: `docs/src/prepare/line-api.md` §4.4 (sealed and plain sends), §6.2 (error
//! codes); `e2ee.md` §10 (media), §18 (send pipeline). Contract:
//! `docs/src/architecture/service.md` ("Send pipeline").

mod policy;
mod queue;

pub use policy::MAX_RETRIES;
pub use queue::SendQueue;

use std::fmt;

use line_api::ApiError;
use line_core::{ChatId, ContentMetadata, ContentType, MessageId, OutgoingContent, SendFailure};
use line_protocol::e2ee::Secret32;

/// Whether media to a chat goes the E2EE way or the plain way (`determineMediaMessageFlow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaFlow {
    /// Message first, then the upload to `m/<message id>`.
    Plain,
    /// Encrypted upload first, then a sealed `sendMessage` carrying the key material.
    Sealed,
}

/// An encrypted upload, ready for a sealed `sendMessage`. `Debug` is manual (no key material).
pub struct SealedUpload {
    /// The message's content type.
    pub content_type: ContentType,
    /// `SID`, `OID`, `FILE_SIZE`, … for the envelope's `contentMetadata`.
    pub metadata: ContentMetadata,
    /// The media key material that goes into the sealed payload.
    pub key_material: Secret32,
    /// The file name that goes into the sealed payload.
    pub file_name: Option<String>,
}

impl fmt::Debug for SealedUpload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SealedUpload")
            .field("content_type", &self.content_type)
            .field("metadata", &self.metadata)
            .finish_non_exhaustive()
    }
}

/// What the send pipeline needs from the media pipeline.
pub trait MediaSend: Send + Sync {
    /// The flow for `content_type` in `chat` (`determineMediaMessageFlow`, cached for
    /// `cacheTtlMillis`).
    fn flow(
        &self,
        chat: &ChatId,
        content_type: ContentType,
    ) -> impl Future<Output = Result<MediaFlow, ApiError>> + Send;
    /// Forgets the cached flow of `chat` (error 122 `REFRESH_MEDIA_FLOW`).
    fn refresh_flow(&self, chat: &ChatId) -> impl Future<Output = ()> + Send;
    /// E2EE flow: encrypts the file and uploads it with its preview or hash sidecar.
    fn upload_sealed(
        &self,
        chat: &ChatId,
        content: &OutgoingContent,
    ) -> impl Future<Output = Result<SealedUpload, SendFailure>> + Send;
    /// Plain flow, message first: the `contentMetadata` for `sendMessage`.
    fn plain_metadata(
        &self,
        content: &OutgoingContent,
    ) -> impl Future<Output = Result<ContentMetadata, SendFailure>> + Send;
    /// Plain flow: uploads the file to `m/<message>` after `sendMessage` returned.
    fn upload_plain(
        &self,
        message: MessageId,
        content: &OutgoingContent,
    ) -> impl Future<Output = Result<(), SendFailure>> + Send;
}
