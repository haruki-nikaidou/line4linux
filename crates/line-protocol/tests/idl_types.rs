//! Generated-type tests: round trips of the core structs in both protocols, golden bytes of the
//! generated `sync` call and the `TalkException` 119 reply (docs/src/prepare/line-protocol.md
//! §1.2-§1.3), and the method table. Fixtures are synthetic.

use std::collections::{BTreeMap, BTreeSet};

use bytes::Bytes;
use line_protocol::endpoint::{DeclaredException, Endpoint};
use line_protocol::idl::{
    self, ContentType, E2EEKey, E2EEKeyChain, E2EEPublicKey, ErrorCode, FullSyncResponse,
    GlobalEvent, GlobalEventType, MIDType, Message, MessageReactionType, MessageRelationType,
    Method, OpStatus, OpType, Operation, OperationResponse, Reaction, ReactionType, ServiceCode,
    ServiceException, SyncRequest, SyncResponse, SyncTriggerReason, TGlobalEvents,
    TIndividualEvents, TalkException,
};
use line_protocol::thrift::{
    BinaryReader, CompactReader, Proto, Reply, TType, ThriftRead, ThriftType, ThriftWrite, Value,
    decode_reply, decode_value, encode_call, encode_value,
};

const ME: &str = "u0123456789abcdef0123456789abcdef";
const PEER: &str = "u89abcdef0123456789abcdef01234567";

/// `sync(SyncRequest{5, 100, 0, 0})` CALL, compact (§1.2).
const SYNC_CALL_COMPACT: &[u8] = &[
    0x82, 0x21, 0x00, 0x04, b's', b'y', b'n', b'c', 0x1c, 0x16, 0x0a, 0x15, 0xc8, 0x01, 0x16, 0x00,
    0x16, 0x00, 0x00, 0x00,
];

/// `sync` REPLY carrying `TalkException{code: 119, reason: "x", parameterMap: {}}` (§1.3).
const TALK_EXCEPTION_119_COMPACT: &[u8] = &[
    0x82, 0x41, 0x00, 0x04, b's', b'y', b'n', b'c', 0x1c, 0x15, 0xee, 0x01, 0x18, 0x01, b'x', 0x1b,
    0x00, 0x00, 0x00,
];

fn message() -> Message {
    Message {
        from: Some(ME.into()),
        to: Some(PEER.into()),
        to_type: Some(MIDType::USER),
        id: Some("618946633287860670".into()),
        created_time: Some(1_700_000_000_000),
        delivered_time: Some(1_700_000_000_123),
        text: Some("テスト message".into()),
        has_content: Some(false),
        content_type: Some(ContentType::NONE),
        content_metadata: Some(BTreeMap::from([("e2eeVersion".into(), "2".into())])),
        session_id: Some(0),
        chunks: Some(vec![Bytes::from_static(&[0xff, 0x00, 0x80]), Bytes::new()]),
        related_message_id: Some("1".into()),
        message_relation_type: Some(MessageRelationType::REPLY),
        read_count: Some(2),
        related_message_service_code: Some(ServiceCode::TALK),
        reactions: Some(vec![Reaction {
            from_user_mid: Some(PEER.into()),
            at_millis: Some(1_700_000_000_456),
            reaction_type: Some(ReactionType {
                predefined_reaction_type: Some(MessageReactionType::NICE),
            }),
        }]),
        updated_time: Some(1_700_000_000_789),
        ..Message::default()
    }
}

fn operation() -> Operation {
    Operation {
        revision: Some(42),
        created_time: Some(1_700_000_000_000),
        r#type: Some(OpType::RECEIVE_MESSAGE),
        req_seq: Some(-1),
        status: Some(OpStatus::NORMAL),
        param1: Some(PEER.into()),
        message: Some(message()),
        ..Operation::default()
    }
}

fn sync_response() -> SyncResponse {
    SyncResponse {
        operation_response: Some(OperationResponse {
            operations: Some(vec![operation(), Operation::default()]),
            has_more_ops: Some(true),
            global_events: Some(TGlobalEvents {
                events: Some(BTreeMap::from([(
                    GlobalEventType::NOTICE,
                    GlobalEvent {
                        r#type: Some(GlobalEventType::NOTICE),
                        min_delay_in_minutes: Some(1),
                        max_delay_hard_limit: Some(false),
                        ..GlobalEvent::default()
                    },
                )])),
                last_revision: Some(7),
            }),
            individual_events: Some(TIndividualEvents {
                events: Some(BTreeSet::new()),
                last_revision: Some(8),
            }),
        }),
        full_sync_response: Some(FullSyncResponse {
            reasons: Some(BTreeSet::from([SyncTriggerReason::REVISION_HOLE])),
            next_revision: Some(43),
        }),
        partial_full_sync_response: None,
    }
}

fn e2ee_public_key() -> E2EEPublicKey {
    E2EEPublicKey {
        version: Some(1),
        key_id: Some(1234),
        key_data: Some(Bytes::from(vec![7u8; 32])),
        created_time: Some(1_700_000_000_000),
    }
}

fn e2ee_key_chain() -> E2EEKeyChain {
    E2EEKeyChain {
        keychain: Some(vec![
            E2EEKey {
                version: Some(1),
                key_id: Some(1234),
                public_key: Some(Bytes::from(vec![1u8; 32])),
                private_key: Some(Bytes::from(vec![2u8; 32])),
                created_time: Some(1_700_000_000_000),
            },
            E2EEKey::default(),
        ]),
    }
}

/// Encodes `value` in both protocols and checks the typed and the `Value` decoding paths.
fn round_trip<T>(value: &T)
where
    T: ThriftRead + ThriftWrite + ThriftType + PartialEq + std::fmt::Debug,
{
    for proto in [Proto::Binary, Proto::Compact] {
        let bytes = encode_value(proto, value);
        let typed: T = decode_value(proto, &bytes).unwrap();
        assert_eq!(&typed, value, "{proto:?} typed");
        let generic = match proto {
            Proto::Binary => Value::read(&mut BinaryReader::new(&bytes), TType::Struct),
            Proto::Compact => Value::read(&mut CompactReader::new(&bytes), TType::Struct),
        }
        .unwrap();
        assert_eq!(
            &T::from_value(&generic).unwrap(),
            value,
            "{proto:?} from_value"
        );
        assert_eq!(encode_value(proto, &generic), bytes, "{proto:?} re-encoded");
    }
}

#[test]
fn core_structs_round_trip() {
    round_trip(&message());
    round_trip(&operation());
    round_trip(&SyncRequest {
        last_revision: Some(-1),
        count: Some(100),
        last_global_revision: Some(0),
        last_individual_revision: Some(i64::MAX),
        full_sync_request_reason: None,
        last_partial_full_syncs: Some(BTreeMap::from([(1, 2), (3, 4)])),
    });
    round_trip(&sync_response());
    round_trip(&e2ee_public_key());
    round_trip(&e2ee_key_chain());
    round_trip(&Message::default());
}

#[test]
fn generated_sync_call_equals_golden_bytes() {
    let args = idl::sync_service::SyncArgs {
        request: Some(SyncRequest {
            last_revision: Some(5),
            count: Some(100),
            last_global_revision: Some(0),
            last_individual_revision: Some(0),
            ..SyncRequest::default()
        }),
    };
    assert_eq!(&args.encode_call()[..], SYNC_CALL_COMPACT);
    assert_eq!(
        &encode_call(Proto::Compact, "sync", &args)[..],
        SYNC_CALL_COMPACT
    );

    let call = line_protocol::thrift::decode_call(Proto::Compact, SYNC_CALL_COMPACT).unwrap();
    assert_eq!(
        call.decode_args::<idl::sync_service::SyncArgs>().unwrap(),
        args
    );
}

#[test]
fn talk_exception_119_reply_typed() {
    let exception = TalkException {
        code: Some(ErrorCode::MUST_REFRESH_V3_TOKEN),
        reason: Some("x".into()),
        parameter_map: Some(BTreeMap::new()),
    };
    let reply = Reply::Exception(exception.clone());
    assert_eq!(
        &idl::sync_service::SyncArgs::encode_reply(0, &reply)[..],
        TALK_EXCEPTION_119_COMPACT
    );
    let decoded = idl::sync_service::SyncArgs::decode_reply(TALK_EXCEPTION_119_COMPACT).unwrap();
    assert_eq!(decoded, reply);
    assert_eq!(exception.code.map(|c| c.0), Some(119));

    let generic = decode_reply::<Value, Value>(Proto::Compact, TALK_EXCEPTION_119_COMPACT).unwrap();
    let Reply::Exception(value) = generic else {
        panic!("expected an exception");
    };
    assert_eq!(
        ServiceException::from_value(Endpoint::Sync.exception(), &value).unwrap(),
        ServiceException::Talk(exception)
    );
}

#[test]
fn void_method_round_trip() {
    let body = idl::talk_service::NoopArgs::default().encode_call();
    assert_eq!(
        &body[..],
        &[0x82, 0x21, 0x00, 0x04, b'n', b'o', b'o', b'p', 0x00]
    );
    let reply = idl::talk_service::NoopArgs::encode_reply(0, &Reply::Void);
    assert_eq!(
        idl::talk_service::NoopArgs::decode_reply(&reply).unwrap(),
        Reply::Void
    );
}

#[test]
fn unknown_enum_values_and_fields_survive() {
    // Unknown enum value: kept as is.
    let unknown = ErrorCode(9999);
    assert_eq!(format!("{unknown:?}"), "ErrorCode(9999)");
    assert_eq!(
        format!("{:?}", ErrorCode::NOT_FOUND),
        "ErrorCode::NOT_FOUND"
    );
    let exception = TalkException {
        code: Some(unknown),
        ..TalkException::default()
    };
    round_trip(&exception);

    // Unknown field 99 and a known field with an unexpected wire type are skipped.
    let value = Value::Struct(BTreeMap::from([
        (1, Value::Binary(Bytes::from_static(b"not an i32"))),
        (2, Value::Binary(Bytes::from_static(b"reason"))),
        (99, Value::I64(1)),
    ]));
    for proto in [Proto::Binary, Proto::Compact] {
        let bytes = encode_value(proto, &value);
        let typed: TalkException = decode_value(proto, &bytes).unwrap();
        assert_eq!(
            typed,
            TalkException {
                reason: Some("reason".into()),
                ..TalkException::default()
            }
        );
    }
}

#[test]
fn method_table_matches_endpoints() {
    for m in idl::METHODS {
        assert_eq!(
            m.exception,
            m.endpoint.exception(),
            "{}.{}",
            m.service,
            m.name
        );
        assert_eq!(idl::find_method(m.endpoint, m.name), Some(m));
    }
    let noop = idl::find_method(Endpoint::Talk, "noop").unwrap();
    assert_eq!(noop.service, "TalkService");
    assert_eq!(noop.exception, DeclaredException::TalkException);
    assert_eq!(
        idl::find_method(Endpoint::AuthRs, "logoutZ").map(|m| m.service),
        Some("AuthService")
    );
    assert_eq!(idl::find_method(Endpoint::Talk, "sync"), None);
    assert_eq!(
        <idl::sync_service::SyncArgs as Method>::ENDPOINT.exception(),
        DeclaredException::TalkException
    );
}

#[test]
fn dynamic_call_matches_typed_call() {
    let request = Value::Struct(BTreeMap::from([
        (1, Value::I64(5)),
        (2, Value::I32(100)),
        (3, Value::I64(0)),
        (4, Value::I64(0)),
    ]));
    let body = idl::call(Endpoint::Sync, "sync", &BTreeMap::from([(1, request)]));
    assert_eq!(&body[..], SYNC_CALL_COMPACT);
}

/// A compact REPLY whose field 0 is a list of `n` empty structs: one byte each on the wire.
fn reply_with_empty_structs(n: u32) -> Vec<u8> {
    let mut body = vec![0x82, 0x41, 0x00, 0x01, b'm'];
    // Field 0 (long form: LIST type, zigzag id 0), list header: size follows, STRUCT elements.
    body.extend_from_slice(&[0x09, 0x00, 0xfc]);
    let mut len = n;
    while len >= 0x80 {
        body.push((len as u8) | 0x80);
        len >>= 7;
    }
    body.push(len as u8);
    body.extend(std::iter::repeat_n(0x00, n as usize));
    body.push(0x00);
    body
}

#[test]
fn memory_per_input_byte_is_bounded() {
    use line_protocol::thrift::{DECODE_MEMORY_BASE, DECODE_MEMORY_PER_BYTE, DecodeError};

    // 300 kB of empty structs would be ~300k typed `Message`s, far over the budget.
    let body = reply_with_empty_structs(300_000);
    assert!(
        300_000 * std::mem::size_of::<Message>()
            > DECODE_MEMORY_BASE + body.len() * DECODE_MEMORY_PER_BYTE
    );
    assert_eq!(
        decode_reply::<Vec<Message>, TalkException>(Proto::Compact, &body).unwrap_err(),
        DecodeError::TooLarge
    );

    // The same input as dynamic values fits: each element costs one `Value`.
    let reply = decode_reply::<Value, Value>(Proto::Compact, &body).unwrap();
    let Reply::Success(Value::List(list)) = reply else {
        panic!("expected a list");
    };
    assert_eq!(list.items().len(), 300_000);

    // A small list of empty structs still decodes into typed messages.
    let body = reply_with_empty_structs(100);
    let Reply::Success(messages) =
        decode_reply::<Vec<Message>, TalkException>(Proto::Compact, &body).unwrap()
    else {
        panic!("expected messages");
    };
    assert_eq!(messages, vec![Message::default(); 100]);
}
