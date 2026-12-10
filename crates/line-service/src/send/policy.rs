//! The send pipeline's decisions as pure functions: the content type of a message, whether it
//! is sealed, and what a failed `sendMessage` leads to (the retry table).
//!
//! Research: `docs/src/prepare/e2ee.md` §4.3 (E2EE error codes), §11 (what is sealed), §18
//! (send pipeline); `line-api.md` §4.4 (sealed or plain), §6.2 (error codes). Where the two
//! pages disagree, the table in `docs/src/architecture/service.md` ("Send pipeline") decides.

use line_api::{ApiError, Retry};
use line_core::{ContentType, OutgoingContent, SendFailure};
use line_protocol::e2ee::SEALABLE_CONTENT_TYPES;
use line_protocol::idl::ErrorCode;

use super::MediaFlow;
use crate::e2ee::{SealKey, SealPlan};

/// Retries of one send attempt after its first `sendMessage`, all with the same `reqSeq`
/// (`e2ee.md` §4.3: at most 3; `line-api.md` §4.4: the same `reqSeq`).
pub const MAX_RETRIES: u32 = 3;

/// The wire content type of `content` (`line-api.md` §4.4, §5.3).
pub(super) fn content_type(content: &OutgoingContent) -> ContentType {
    match content {
        OutgoingContent::Text { .. } => ContentType::Text,
        OutgoingContent::Sticker(_) => ContentType::Sticker,
        OutgoingContent::Image { .. } => ContentType::Image,
        OutgoingContent::Video { .. } => ContentType::Video,
        OutgoingContent::Audio { .. } => ContentType::Audio,
        OutgoingContent::File { .. } => ContentType::File,
        OutgoingContent::Location(_) => ContentType::Location,
    }
}

/// Content whose file goes through [`MediaSend`](super::MediaSend).
pub(super) fn is_media(content_type: ContentType) -> bool {
    matches!(
        content_type,
        ContentType::Image | ContentType::Video | ContentType::Audio | ContentType::File
    )
}

/// Whether `content_type` can be sealed at all (`e2ee.md` §11). Other types (the sticker) always
/// go out plain, without asking for consent.
pub(super) fn sealable(content_type: ContentType) -> bool {
    SEALABLE_CONTENT_TYPES.contains(&content_type.to_i32())
}

/// Whether `plan` would seal `content_type`, before the media flow is known: the media flow is
/// only asked for when this holds.
pub(super) fn plan_allows(plan: &SealPlan, content_type: ContentType) -> bool {
    matches!(plan, SealPlan::Sealed(key) if accepts(key, content_type))
}

/// The key to seal with, or `None` when the message is not sealed and needs plaintext consent.
/// Sealed iff the plan is sealed, the peer accepts the type sealed (`allowedTypes`) and, for
/// media, the flow is the E2EE one (`e2ee.md` §18 send step 1).
pub(super) fn seal_key(
    plan: SealPlan,
    content_type: ContentType,
    flow: Option<MediaFlow>,
) -> Option<SealKey> {
    let flow_seals = !is_media(content_type) || flow == Some(MediaFlow::Sealed);
    match plan {
        SealPlan::Sealed(key) if flow_seals && accepts(&key, content_type) => Some(key),
        _ => None,
    }
}

fn accepts(key: &SealKey, content_type: ContentType) -> bool {
    key.allowed_types.contains(&content_type.to_i32())
}

/// What a failed `sendMessage` leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Recovery {
    /// Fix the cause, then send again with the same `reqSeq`.
    Retry(Fix),
    /// The entry fails.
    Fail(SendFailure),
    /// The entry fails (`Network`) and the queue stops: the session is gone.
    Stop,
}

/// What to fix before sending again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fix {
    /// 82 `E2EE_RETRY_ENCRYPT`: seal (again) with a fresh nonce.
    Reseal,
    /// 83, 84, 86, 87, 88, 90: drop the negotiated key and plan again.
    Renegotiate,
    /// 89, 98, 100: the server refuses sealing in this chat; plaintext needs consent.
    NotAllowed,
    /// 99 `E2EE_RECREATE_GROUP_KEY`: register a new group key and plan again.
    RecreateGroupKey,
    /// 122 `REFRESH_MEDIA_FLOW`: ask for the media flow again and redo the media step.
    RefreshMediaFlow,
}

/// The retry table. `sealable` is whether the message's type can be sealed at all: E2EE
/// errors on a type that never is cannot be fixed by sealing, so they reject it.
pub(super) fn recovery(error: &ApiError, sealable: bool) -> Recovery {
    match error {
        ApiError::E2ee { code } => {
            let fix = match *code {
                ErrorCode::E2EE_RETRY_ENCRYPT => Fix::Reseal,
                ErrorCode::E2EE_UPDATE_SENDER_KEY
                | ErrorCode::E2EE_UPDATE_RECEIVER_KEY
                | ErrorCode::E2EE_INVALID_VERSION
                | ErrorCode::E2EE_SENDER_DISABLED
                | ErrorCode::E2EE_RECEIVER_DISABLED
                | ErrorCode::E2EE_RECEIVER_NOT_ALLOWED => Fix::Renegotiate,
                ErrorCode::E2EE_SENDER_NOT_ALLOWED
                | ErrorCode::E2EE_RETRY_PLAIN
                | ErrorCode::E2EE_GROUP_TOO_MANY_MEMBERS => Fix::NotAllowed,
                ErrorCode::E2EE_RECREATE_GROUP_KEY => Fix::RecreateGroupKey,
                code => return Recovery::Fail(rejected(Some(code))),
            };
            if sealable {
                Recovery::Retry(fix)
            } else {
                Recovery::Fail(rejected(Some(*code)))
            }
        }
        ApiError::Retryable(Retry::RefreshMediaFlow) => Recovery::Retry(Fix::RefreshMediaFlow),
        ApiError::RateLimited(_) => Recovery::Fail(SendFailure::RateLimited),
        ApiError::Transport(_) | ApiError::Protocol(_) | ApiError::Retryable(_) => {
            Recovery::Fail(SendFailure::Network)
        }
        ApiError::InvalidRequest { code } => Recovery::Fail(rejected(*code)),
        ApiError::NotFound { code } => Recovery::Fail(rejected(Some(*code))),
        ApiError::LoggedOut { .. } | ApiError::MustUpgrade => Recovery::Stop,
        // `NotCapable`, and login-only errors no send can answer with.
        ApiError::NotCapable
        | ApiError::LoginRejected { .. }
        | ApiError::LoginExpired
        | ApiError::KeyHandOver(_) => Recovery::Fail(rejected(None)),
    }
}

/// How an entry fails when `error` asked for a retry but none is left, or the retry cannot
/// help: rejected with the error's code.
pub(super) fn exhausted(error: &ApiError) -> SendFailure {
    match error {
        ApiError::E2ee { code } | ApiError::NotFound { code } => rejected(Some(*code)),
        ApiError::InvalidRequest { code } => rejected(*code),
        ApiError::Retryable(Retry::RefreshMediaFlow) => {
            rejected(Some(ErrorCode::REFRESH_MEDIA_FLOW))
        }
        _ => rejected(None),
    }
}

fn rejected(code: Option<ErrorCode>) -> SendFailure {
    SendFailure::Rejected {
        code: code.map_or(0, |code| code.0),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use line_api::{LogoutReason, RateLimit};
    use line_protocol::e2ee::{SealVersion, Secret32};
    use line_protocol::transport::TransportError;

    use super::*;
    use crate::e2ee::NotSealable;

    fn e2ee(code: i32) -> ApiError {
        ApiError::E2ee {
            code: ErrorCode(code),
        }
    }

    /// Every row of the retry table (`service.md`, "Send pipeline").
    #[test]
    fn failed_sends_follow_the_retry_table() {
        assert_eq!(recovery(&e2ee(82), true), Recovery::Retry(Fix::Reseal));
        for code in [83, 84, 86, 87, 88, 90] {
            assert_eq!(
                recovery(&e2ee(code), true),
                Recovery::Retry(Fix::Renegotiate),
                "{code}"
            );
        }
        for code in [89, 98, 100] {
            assert_eq!(
                recovery(&e2ee(code), true),
                Recovery::Retry(Fix::NotAllowed),
                "{code}"
            );
        }
        assert_eq!(
            recovery(&e2ee(99), true),
            Recovery::Retry(Fix::RecreateGroupKey)
        );
        assert_eq!(
            recovery(&ApiError::Retryable(Retry::RefreshMediaFlow), true),
            Recovery::Retry(Fix::RefreshMediaFlow)
        );
        assert_eq!(
            recovery(
                &ApiError::RateLimited(RateLimit::Http { status: 429 }),
                true
            ),
            Recovery::Fail(SendFailure::RateLimited)
        );
        for error in [
            ApiError::Transport(TransportError::Connection("refused".into())),
            ApiError::Retryable(Retry::Once),
            ApiError::Retryable(Retry::RefreshToken),
            ApiError::Retryable(Retry::BackOff),
            ApiError::Retryable(Retry::PollAgain),
        ] {
            assert_eq!(
                recovery(&error, true),
                Recovery::Fail(SendFailure::Network),
                "{error:?}"
            );
        }
        for (error, code) in [
            (
                ApiError::InvalidRequest {
                    code: Some(ErrorCode::NOT_A_MEMBER),
                },
                10,
            ),
            (ApiError::InvalidRequest { code: None }, 0),
            (
                ApiError::NotFound {
                    code: ErrorCode::NOT_FOUND,
                },
                5,
            ),
            (e2ee(81), 81),
            (ApiError::NotCapable, 0),
        ] {
            assert_eq!(
                recovery(&error, true),
                Recovery::Fail(SendFailure::Rejected { code }),
                "{error:?}"
            );
        }
        for error in [
            ApiError::LoggedOut {
                reason: LogoutReason::NotAuthorizedDevice,
            },
            ApiError::MustUpgrade,
        ] {
            assert_eq!(recovery(&error, true), Recovery::Stop, "{error:?}");
        }
    }

    /// Sealing cannot fix an E2EE error on a type that is never sealed (a sticker).
    #[test]
    fn e2ee_errors_reject_never_sealed_types() {
        for code in [82, 84, 98, 99] {
            assert_eq!(
                recovery(&e2ee(code), false),
                Recovery::Fail(SendFailure::Rejected { code }),
                "{code}"
            );
        }
    }

    /// A retry that ran out reports the code that asked for it, also for 122, which reaches the
    /// engine without one.
    #[test]
    fn exhausted_retries_reject_with_the_code() {
        assert_eq!(exhausted(&e2ee(82)), SendFailure::Rejected { code: 82 });
        assert_eq!(
            exhausted(&ApiError::Retryable(Retry::RefreshMediaFlow)),
            SendFailure::Rejected { code: 122 }
        );
    }

    fn key(allowed: &[i32]) -> SealKey {
        SealKey {
            version: SealVersion::V2,
            secret: Secret32::from_bytes([1; 32]),
            sender_key_id: 1,
            receiver_key_id: 2,
            allowed_types: allowed.iter().copied().collect::<BTreeSet<_>>(),
        }
    }

    /// Sealed only when the plan is, the peer accepts the type sealed, and media takes the
    /// E2EE flow; anything else goes the consent way.
    #[test]
    fn a_message_is_sealed_only_when_plan_type_and_flow_allow_it() {
        let sealed = |allowed: &[i32]| SealPlan::Sealed(key(allowed));
        assert!(seal_key(sealed(&[0, 1]), ContentType::Text, None).is_some());
        assert!(seal_key(sealed(&[1]), ContentType::Text, None).is_none());
        assert!(
            seal_key(
                SealPlan::NotSealable(NotSealable::PeerDisabled),
                ContentType::Text,
                None
            )
            .is_none()
        );
        assert!(seal_key(sealed(&[0, 1]), ContentType::Image, Some(MediaFlow::Sealed)).is_some());
        assert!(seal_key(sealed(&[0, 1]), ContentType::Image, Some(MediaFlow::Plain)).is_none());
        assert!(seal_key(sealed(&[0, 1]), ContentType::Image, None).is_none());
        assert!(plan_allows(&sealed(&[1]), ContentType::Image));
        assert!(!plan_allows(&sealed(&[0]), ContentType::Image));
    }
}
