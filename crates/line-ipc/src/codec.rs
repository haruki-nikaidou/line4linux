//! Framing: a big-endian `u32` length, then `postcard(Frame)`, at most [`MAX_FRAME_LEN`]
//! bytes of payload (`linux-platform.md` §6.2). Decoding uses tokio-util's
//! `LengthDelimitedCodec`; encoding writes the same layout directly into the output buffer.

use std::io;

use bytes::{BufMut, Bytes, BytesMut};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::{Decoder, Encoder, Framed, LengthDelimitedCodec};

use crate::protocol::Frame;

/// The one maximum payload length of a frame, on both ends: 16 MiB. Media never travels
/// inline (it crosses as file paths), so only large chat lists or history pages get near it.
pub const MAX_FRAME_LEN: usize = 16 * 1024 * 1024;

const HEADER_LEN: usize = 4;

/// Framing or (de)serialization failure.
#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    /// Socket error, or an incoming length header above [`MAX_FRAME_LEN`].
    #[error("I/O: {0}")]
    Io(#[from] io::Error),
    /// The payload is not a valid postcard `Frame` (or could not be encoded).
    #[error("postcard: {0}")]
    Postcard(#[from] postcard::Error),
    /// An outgoing frame would exceed [`MAX_FRAME_LEN`].
    #[error("frame of {len} bytes exceeds the {MAX_FRAME_LEN}-byte limit")]
    TooLarge {
        /// Payload length.
        len: usize,
    },
}

/// A frame already encoded with its length header, so one event can be written to many
/// clients without re-encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedFrame(Bytes);

impl EncodedFrame {
    /// Encodes `frame` once.
    pub fn new(frame: &Frame) -> Result<Self, CodecError> {
        let mut buf = BytesMut::new();
        encode_into(frame, &mut buf)?;
        Ok(EncodedFrame(buf.freeze()))
    }

    /// The wire bytes, header included.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// `Frame` ⇄ bytes codec for [`Framed`].
#[derive(Debug)]
pub struct FrameCodec {
    inner: LengthDelimitedCodec,
}

impl FrameCodec {
    /// A codec with the [`MAX_FRAME_LEN`] cap.
    pub fn new() -> Self {
        FrameCodec {
            inner: LengthDelimitedCodec::builder()
                .length_field_type::<u32>()
                .max_frame_length(MAX_FRAME_LEN)
                .new_codec(),
        }
    }
}

impl Default for FrameCodec {
    fn default() -> Self {
        FrameCodec::new()
    }
}

impl Decoder for FrameCodec {
    type Item = Frame;
    type Error = CodecError;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Frame>, CodecError> {
        match self.inner.decode(src)? {
            Some(payload) => Ok(Some(postcard::from_bytes(&payload)?)),
            None => Ok(None),
        }
    }
}

impl Encoder<&Frame> for FrameCodec {
    type Error = CodecError;

    fn encode(&mut self, frame: &Frame, dst: &mut BytesMut) -> Result<(), CodecError> {
        encode_into(frame, dst)
    }
}

impl Encoder<Frame> for FrameCodec {
    type Error = CodecError;

    fn encode(&mut self, frame: Frame, dst: &mut BytesMut) -> Result<(), CodecError> {
        encode_into(&frame, dst)
    }
}

impl Encoder<EncodedFrame> for FrameCodec {
    type Error = CodecError;

    fn encode(&mut self, frame: EncodedFrame, dst: &mut BytesMut) -> Result<(), CodecError> {
        dst.extend_from_slice(&frame.0);
        Ok(())
    }
}

/// Appends header + payload to `dst`; leaves `dst` unchanged on error.
fn encode_into(frame: &Frame, dst: &mut BytesMut) -> Result<(), CodecError> {
    let start = dst.len();
    dst.put_u32(0);
    let result = postcard::to_io(frame, (&mut *dst).writer()).map(drop);
    let len = dst.len() - start - HEADER_LEN;
    if let Err(err) = result {
        dst.truncate(start);
        return Err(err.into());
    }
    if len > MAX_FRAME_LEN {
        dst.truncate(start);
        return Err(CodecError::TooLarge { len });
    }
    let header = u32::try_from(len).expect("MAX_FRAME_LEN fits in u32");
    dst[start..start + HEADER_LEN].copy_from_slice(&header.to_be_bytes());
    Ok(())
}

/// Wraps a socket (or any byte stream) in the frame codec.
pub fn framed<T: AsyncRead + AsyncWrite>(io: T) -> Framed<T, FrameCodec> {
    Framed::new(io, FrameCodec::new())
}

#[cfg(test)]
mod tests {
    use futures::{SinkExt, StreamExt};
    use line_core::{
        AppError, AppEvent, ChatEncryption, ChatId, ChatListEntry, ClientMsgId, ContentType,
        E2eeState, HistoryCursor, HistoryRequest, LoginStep, Mention, MentionTarget, MessageId,
        MessagePreview, Outgoing, OutgoingContent, Redacted, Snapshot, Timestamp,
    };
    use tokio::io::AsyncWriteExt;
    use tokio::net::UnixStream;

    use super::*;
    use crate::protocol::{Event, Request, Response};

    const PEER: &str = "u0123456789abcdef0123456789abcdef";

    fn sample_frames() -> Vec<Frame> {
        let chat = ChatId::parse(PEER).unwrap();
        let id = MessageId::new(1001).unwrap();
        let entry = ChatListEntry {
            chat: chat.clone(),
            name: "テスト".into(),
            has_picture: false,
            last_message: Some(MessagePreview {
                id,
                from: chat.mid().clone(),
                at: Timestamp::from_millis(1_700_000_000_000),
                content_type: ContentType::Text,
                text: Some(Redacted::new("こんにちは 😀".into())),
                e2ee: E2eeState::Plain,
                unsent: false,
            }),
            unread: 2,
            encryption: ChatEncryption::Unknown,
            muted: false,
            favorite: true,
            last_activity: Timestamp::from_millis(1_700_000_000_000),
        };
        vec![
            Frame::Hello {
                proto: crate::PROTO_VERSION,
                build: "test".into(),
            },
            Frame::Welcome {
                proto: crate::PROTO_VERSION,
                build: "test".into(),
                error: None,
            },
            Frame::Req {
                id: 7,
                body: Request::Send(Outgoing {
                    client_msg_id: ClientMsgId::new_random(),
                    chat: chat.clone(),
                    content: OutgoingContent::Text {
                        text: Redacted::new("@All 😀".into()),
                        mentions: vec![Mention {
                            start: 0,
                            end: 4,
                            target: MentionTarget::All,
                        }],
                        sticons: Vec::new(),
                    },
                    reply_to: Some(id),
                }),
            },
            Frame::Req {
                id: 8,
                body: Request::LoadHistory(HistoryRequest {
                    chat: chat.clone(),
                    before: Some(HistoryCursor {
                        created_at: Timestamp::from_millis(5),
                        id,
                    }),
                    limit: 50,
                }),
            },
            Frame::Resp {
                id: 7,
                body: Ok(Response::Chats(vec![entry.clone()])),
            },
            Frame::Resp {
                id: 8,
                body: Err(AppError::Server { code: 82 }),
            },
            Frame::Event {
                seq: 3,
                body: Event::Snapshot(Box::new(Snapshot {
                    chats: vec![entry.clone()],
                    ..Snapshot::default()
                })),
            },
            Frame::Event {
                seq: 4,
                body: Event::App(AppEvent::LoginStep(LoginStep::Pin {
                    pin: Redacted::new("123456".into()),
                })),
            },
            Frame::Event {
                seq: 4,
                body: Event::ResyncRequired,
            },
        ]
    }

    #[tokio::test]
    async fn codec_round_trip_over_a_socket_pair() {
        let (a, b) = UnixStream::pair().unwrap();
        let (mut tx, mut rx) = (framed(a), framed(b));
        let frames = sample_frames();
        for frame in &frames {
            tx.send(frame).await.unwrap();
        }
        // The pre-encoded path produces the same bytes.
        tx.send(EncodedFrame::new(&frames[2]).unwrap())
            .await
            .unwrap();
        for frame in frames.iter().chain(std::iter::once(&frames[2])) {
            assert_eq!(&rx.next().await.unwrap().unwrap(), frame);
        }
    }

    #[test]
    fn oversized_frames_are_refused_on_encode() {
        let frame = Frame::Hello {
            proto: 1,
            build: "x".repeat(MAX_FRAME_LEN),
        };
        let mut buf = BytesMut::from(&b"keep"[..]);
        let err = FrameCodec::new().encode(&frame, &mut buf).unwrap_err();
        assert!(matches!(err, CodecError::TooLarge { .. }));
        assert_eq!(&buf[..], b"keep");
    }

    #[tokio::test]
    async fn oversized_length_headers_are_refused_on_decode() {
        let (mut a, b) = UnixStream::pair().unwrap();
        let mut rx = framed(b);
        let len = u32::try_from(MAX_FRAME_LEN + 1).unwrap();
        a.write_all(&len.to_be_bytes()).await.unwrap();
        assert!(matches!(rx.next().await, Some(Err(CodecError::Io(_)))));
    }
}
