//! Send-queue values: where an outgoing message is and why it failed.

use serde::{Deserialize, Serialize};

use crate::objects::id::MessageId;

/// Why an outgoing message failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SendFailure {
    /// The chat cannot be sealed and the user refused plaintext.
    PlaintextRefused,
    /// Rate limited; retry later.
    RateLimited,
    /// Network or server unavailable.
    Network,
    /// The local media file could not be read.
    MediaUnreadable,
    /// The server rejected the message with this `TalkException` code.
    Rejected {
        /// `TalkException.code`.
        code: i32,
    },
}

/// Lifecycle of an outgoing message in the engine's send queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SendState {
    /// Waiting in the queue.
    Queued,
    /// The chat cannot be sealed; waiting for the user's plaintext consent.
    AwaitingConsent,
    /// Being sent (media upload or RPC in flight).
    Sending,
    /// Accepted by the server under this id.
    Sent {
        /// The server id.
        id: MessageId,
    },
    /// Failed; the GUI may retry or discard it.
    Failed {
        /// Why.
        reason: SendFailure,
    },
}
