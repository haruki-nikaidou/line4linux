//! Codec tests: golden vectors from docs/src/prepare/line-protocol.md §1, reference quirks
//! (§1.2-§1.4), round trips of random values and robustness against malformed input (§10.1).

use std::collections::BTreeMap;

use line_protocol::thrift::{
    ApplicationException, ApplicationExceptionType, BinaryReader, CompactReader, DecodeError,
    ListValue, MAX_DEPTH, MapValue, MessageType, Proto, Reply, TType, ThriftRead, Value,
    decode_call, decode_reply, encode_application_exception, encode_call, encode_reply,
    encode_value,
};
use proptest::prelude::*;

/// `noop()` CALL, binary (§1.1).
const NOOP_CALL_BINARY: &[u8] = &[
    0x80, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x04, b'n', b'o', b'o', b'p', 0x00, 0x00, 0x00, 0x00,
    0x00,
];

/// `noop()` void REPLY, binary (§1.1).
const NOOP_REPLY_BINARY: &[u8] = &[
    0x80, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x04, b'n', b'o', b'o', b'p', 0x00, 0x00, 0x00, 0x00,
    0x00,
];

/// `sync(SyncRequest{5, 100, 0, 0})` CALL, compact (§1.2).
const SYNC_CALL_COMPACT: &[u8] = &[
    0x82, 0x21, 0x00, 0x04, b's', b'y', b'n', b'c', 0x1c, 0x16, 0x0a, 0x15, 0xc8, 0x01, 0x16, 0x00,
    0x16, 0x00, 0x00, 0x00,
];

/// `sync` REPLY carrying `TalkException{code: 119, reason: "x", parameterMap: {}}`, compact (§1.3).
const TALK_EXCEPTION_119_COMPACT: &[u8] = &[
    0x82, 0x41, 0x00, 0x04, b's', b'y', b'n', b'c', 0x1c, 0x15, 0xee, 0x01, 0x18, 0x01, b'x', 0x1b,
    0x00, 0x00, 0x00,
];

fn fields(entries: impl IntoIterator<Item = (i16, Value)>) -> BTreeMap<i16, Value> {
    entries.into_iter().collect()
}

fn read_value(proto: Proto, ttype: TType, bytes: &[u8]) -> Result<Value, DecodeError> {
    match proto {
        Proto::Binary => Value::read(&mut BinaryReader::new(bytes), ttype),
        Proto::Compact => Value::read(&mut CompactReader::new(bytes), ttype),
    }
}

#[test]
fn noop_binary_golden_vectors() {
    let call = encode_call(Proto::Binary, "noop", &Value::Struct(BTreeMap::new()));
    assert_eq!(&call[..], NOOP_CALL_BINARY);

    let reply = encode_reply::<(), Value>(Proto::Binary, "noop", 0, &Reply::Void);
    assert_eq!(&reply[..], NOOP_REPLY_BINARY);

    let decoded = decode_reply::<(), Value>(Proto::Binary, NOOP_REPLY_BINARY).unwrap();
    assert_eq!(decoded, Reply::Void);

    let call = decode_call(Proto::Binary, NOOP_CALL_BINARY).unwrap();
    assert_eq!(call.name, "noop");
    assert_eq!(call.kind, MessageType::Call);
    assert_eq!(call.seq_id, 0);
    assert_eq!(call.args, Value::Struct(BTreeMap::new()));
}

fn sync_args_value() -> BTreeMap<i16, Value> {
    let request = fields([
        (1, Value::I64(5)),
        (2, Value::I32(100)),
        (3, Value::I64(0)),
        (4, Value::I64(0)),
    ]);
    fields([(1, Value::Struct(request))])
}

#[test]
fn sync_compact_golden_vector() {
    let args = Value::Struct(sync_args_value());
    let call = encode_call(Proto::Compact, "sync", &args);
    assert_eq!(&call[..], SYNC_CALL_COMPACT);

    let decoded = decode_call(Proto::Compact, SYNC_CALL_COMPACT).unwrap();
    assert_eq!(decoded.name, "sync");
    assert_eq!(decoded.args, args);
}

#[test]
fn talk_exception_119_reply_decodes_generically() {
    let reply = decode_reply::<Value, Value>(Proto::Compact, TALK_EXCEPTION_119_COMPACT).unwrap();
    let Reply::Exception(exception) = reply else {
        panic!("expected the declared exception, got {reply:?}");
    };
    assert_eq!(exception.field(1), Some(&Value::I32(119)));
    assert_eq!(exception.field(2).and_then(Value::as_str), Some("x"));
    assert_eq!(
        exception.field(3),
        Some(&Value::Map(MapValue::empty(TType::Binary, TType::Binary)))
    );

    let encoded = encode_reply::<Value, Value>(
        Proto::Compact,
        "sync",
        0,
        &Reply::Exception(exception.clone()),
    );
    assert_eq!(&encoded[..], TALK_EXCEPTION_119_COMPACT);
}

#[test]
fn i64_above_2_pow_53_binary() {
    // linejs write.test.ts: I64 field 1 = 0a 00 01 + 8 big-endian bytes, then STOP (§1.4).
    let value = Value::Struct(fields([(1, Value::I64(618_946_633_287_860_670))]));
    let bytes = encode_value(Proto::Binary, &value);
    assert_eq!(
        &bytes[..],
        &[
            0x0a, 0x00, 0x01, 0x08, 0x96, 0xf0, 0xaf, 0x04, 0x0c, 0x01, 0xbe, 0x00
        ]
    );
    assert_eq!(
        read_value(Proto::Binary, TType::Struct, &bytes).unwrap(),
        value
    );
}

#[test]
fn exception_message_is_a_protocol_error() {
    for proto in [Proto::Binary, Proto::Compact] {
        let body = encode_application_exception(
            proto,
            "noSuchMethod",
            7,
            &ApplicationException::unknown_method("noSuchMethod"),
        );
        let err = decode_reply::<Value, Value>(proto, &body).unwrap_err();
        // Display names the kind and the message length, never the server's text.
        assert_eq!(
            err.to_string(),
            "Thrift application exception: ApplicationExceptionType::UNKNOWN_METHOD (27 byte message)"
        );
        let DecodeError::Application(exception) = err else {
            panic!("expected an application exception, got {err:?}");
        };
        assert_eq!(exception.kind, ApplicationExceptionType::UNKNOWN_METHOD);
        assert_eq!(
            exception.message.as_deref(),
            Some("unknown method noSuchMethod")
        );
    }
}

fn reply_with(proto: Proto, result: BTreeMap<i16, Value>) -> bytes::Bytes {
    line_protocol::thrift::encode_message(proto, "m", MessageType::Reply, 0, &Value::Struct(result))
}

#[test]
fn result_field_rules() {
    for proto in [Proto::Binary, Proto::Compact] {
        // `false`, `0` and `""` in field 0 are valid results.
        let body = reply_with(proto, fields([(0, Value::Bool(false))]));
        assert_eq!(
            decode_reply::<bool, Value>(proto, &body).unwrap(),
            Reply::Success(false)
        );
        // Field 0 missing but another field present: error.
        let body = reply_with(proto, fields([(2, Value::I32(1))]));
        assert_eq!(
            decode_reply::<bool, Value>(proto, &body).unwrap_err(),
            DecodeError::UnexpectedResultField {
                id: 2,
                ttype: TType::I32
            }
        );
        // A bare scalar in field 1 is decoded generically, then rejected for a struct exception.
        let body = reply_with(proto, fields([(1, Value::I32(5))]));
        assert_eq!(
            decode_reply::<bool, BTreeMapStruct>(proto, &body).unwrap_err(),
            DecodeError::UnexpectedResultField {
                id: 1,
                ttype: TType::I32
            }
        );
        // ...and kept when the caller asks for a generic exception.
        assert_eq!(
            decode_reply::<bool, Value>(proto, &body).unwrap(),
            Reply::Exception(Value::I32(5))
        );
        // A REPLY is not a CALL.
        assert_eq!(
            decode_call(proto, &body).unwrap_err(),
            DecodeError::UnexpectedMessageType(MessageType::Reply)
        );
    }
}

/// A struct-typed stand-in for a declared exception.
#[derive(Debug, PartialEq)]
struct BTreeMapStruct;

impl ThriftRead for BTreeMapStruct {
    fn accepts(ttype: TType) -> bool {
        ttype == TType::Struct
    }

    fn read<R: line_protocol::thrift::ProtoReader>(
        reader: &mut R,
        ttype: TType,
    ) -> Result<Self, DecodeError> {
        reader.skip(ttype).map(|()| BTreeMapStruct)
    }

    fn from_value(_: &Value) -> Result<Self, DecodeError> {
        Ok(BTreeMapStruct)
    }
}

#[test]
fn compact_collection_booleans_accept_0_1_2() {
    // list<bool> of 3: header (3 << 4) | BOOL, elements 01 00 02.
    let bytes = [0x31, 0x01, 0x00, 0x02];
    let value = read_value(Proto::Compact, TType::List, &bytes).unwrap();
    let expected = ListValue::new(
        TType::Bool,
        vec![Value::Bool(true), Value::Bool(false), Value::Bool(false)],
    )
    .unwrap();
    assert_eq!(value, Value::List(expected));
    // We write 1 = true, 2 = false, like the Apache and CHRLINE encoders.
    assert_eq!(
        &encode_value(Proto::Compact, &value)[..],
        &[0x31, 0x01, 0x02, 0x02]
    );
}

#[test]
fn compact_message_name_length_is_a_varint() {
    let name = "m".repeat(200);
    let body = encode_call(Proto::Compact, &name, &Value::Struct(BTreeMap::new()));
    assert_eq!(&body[..5], &[0x82, 0x21, 0x00, 0xc8, 0x01]);
    assert_eq!(decode_call(Proto::Compact, &body).unwrap().name, name);
}

#[test]
fn trailing_byte_after_args_is_tolerated() {
    // linejs appends one extra 0x00 after the args STOP (§1.4).
    let mut body = SYNC_CALL_COMPACT.to_vec();
    body.push(0x00);
    assert_eq!(decode_call(Proto::Compact, &body).unwrap().name, "sync");
}

#[test]
fn duplicate_field_id_last_wins() {
    // Compact struct: field 1 i32 = 1, field 1 again (long form) i32 = 2, STOP.
    let bytes = [0x15, 0x02, 0x05, 0x02, 0x04, 0x00];
    let value = read_value(Proto::Compact, TType::Struct, &bytes).unwrap();
    assert_eq!(value, Value::Struct(fields([(1, Value::I32(2))])));
}

#[test]
fn depth_limit_rejects_deep_nesting() {
    for proto in [Proto::Binary, Proto::Compact] {
        // MAX_DEPTH + 1 lists, each holding one list.
        let one = match proto {
            Proto::Binary => vec![0x0f, 0x00, 0x00, 0x00, 0x01],
            Proto::Compact => vec![0x19],
        };
        let mut bytes = one.repeat(MAX_DEPTH + 1);
        bytes.extend_from_slice(&[0; 8]);
        assert_eq!(
            read_value(proto, TType::List, &bytes).unwrap_err(),
            DecodeError::DepthLimit
        );
    }
}

#[test]
fn huge_length_prefix_fails_without_allocating() {
    // Binary string claiming i32::MAX bytes.
    let bytes = [0x7f, 0xff, 0xff, 0xff, b'a'];
    assert_eq!(
        read_value(Proto::Binary, TType::Binary, &bytes).unwrap_err(),
        DecodeError::Eof
    );
    // Compact list claiming 2^32 - 1 elements.
    let bytes = [0xf5, 0xff, 0xff, 0xff, 0xff, 0x0f];
    assert_eq!(
        read_value(Proto::Compact, TType::List, &bytes).unwrap_err(),
        DecodeError::Eof
    );
}

#[test]
fn every_truncation_of_the_golden_vectors_is_an_error() {
    let cases: [(Proto, &[u8]); 4] = [
        (Proto::Binary, NOOP_CALL_BINARY),
        (Proto::Binary, NOOP_REPLY_BINARY),
        (Proto::Compact, SYNC_CALL_COMPACT),
        (Proto::Compact, TALK_EXCEPTION_119_COMPACT),
    ];
    for (proto, bytes) in cases {
        for len in 0..bytes.len() {
            let prefix = &bytes[..len];
            assert!(decode_reply::<Value, Value>(proto, prefix).is_err());
            assert!(decode_call(proto, prefix).is_err());
        }
    }
}

/// Random types for generated values.
fn ttype_strategy(depth: u32) -> BoxedStrategy<TType> {
    if depth == 0 {
        prop::sample::select(vec![
            TType::Bool,
            TType::I8,
            TType::I16,
            TType::I32,
            TType::I64,
            TType::Double,
            TType::Binary,
        ])
        .boxed()
    } else {
        prop::sample::select(TType::ALL.to_vec()).boxed()
    }
}

fn value_of(ttype: TType, depth: u32) -> BoxedStrategy<Value> {
    let inner = depth.saturating_sub(1);
    match ttype {
        TType::Bool => any::<bool>().prop_map(Value::Bool).boxed(),
        TType::I8 => any::<i8>().prop_map(Value::I8).boxed(),
        TType::I16 => any::<i16>().prop_map(Value::I16).boxed(),
        TType::I32 => any::<i32>().prop_map(Value::I32).boxed(),
        TType::I64 => any::<i64>().prop_map(Value::I64).boxed(),
        TType::Double => any::<f64>()
            .prop_filter("NaN is not equal to itself", |d| !d.is_nan())
            .prop_map(Value::Double)
            .boxed(),
        TType::Binary => prop::collection::vec(any::<u8>(), 0..24)
            .prop_map(|b| Value::Binary(b.into()))
            .boxed(),
        TType::Struct => prop::collection::btree_map(
            any::<i16>(),
            ttype_strategy(inner).prop_flat_map(move |t| value_of(t, inner)),
            0..5,
        )
        .prop_map(Value::Struct)
        .boxed(),
        TType::List | TType::Set => {
            let set = ttype == TType::Set;
            ttype_strategy(inner)
                .prop_flat_map(move |elem| {
                    prop::collection::vec(value_of(elem, inner), 0..20).prop_map(move |items| {
                        let list = ListValue::new(elem, items).expect("consistent elements");
                        if set {
                            Value::Set(list)
                        } else {
                            Value::List(list)
                        }
                    })
                })
                .boxed()
        }
        TType::Map => (ttype_strategy(inner), ttype_strategy(inner))
            .prop_flat_map(move |(k, v)| {
                prop::collection::vec((value_of(k, inner), value_of(v, inner)), 0..6).prop_map(
                    move |entries| {
                        Value::Map(MapValue::new(k, v, entries).expect("consistent entries"))
                    },
                )
            })
            .boxed(),
    }
}

fn struct_strategy() -> BoxedStrategy<Value> {
    value_of(TType::Struct, 3)
}

proptest! {
    #[test]
    fn random_values_round_trip_binary(value in struct_strategy()) {
        let bytes = encode_value(Proto::Binary, &value);
        prop_assert_eq!(read_value(Proto::Binary, TType::Struct, &bytes).unwrap(), value);
    }

    #[test]
    fn random_values_round_trip_compact(value in struct_strategy()) {
        let bytes = encode_value(Proto::Compact, &value);
        prop_assert_eq!(read_value(Proto::Compact, TType::Struct, &bytes).unwrap(), value);
    }

    #[test]
    fn random_calls_round_trip(value in struct_strategy(), compact in any::<bool>(), name in "[a-zA-Z]{1,40}") {
        let proto = if compact { Proto::Compact } else { Proto::Binary };
        let body = encode_call(proto, &name, &value);
        let call = decode_call(proto, &body).unwrap();
        prop_assert_eq!(call.name, name);
        prop_assert_eq!(call.args, value);
    }

    #[test]
    fn random_replies_round_trip(value in struct_strategy(), exception in struct_strategy(), compact in any::<bool>()) {
        let proto = if compact { Proto::Compact } else { Proto::Binary };
        let body = encode_reply::<Value, Value>(proto, "m", 3, &Reply::Success(value.clone()));
        prop_assert_eq!(decode_reply::<Value, Value>(proto, &body).unwrap(), Reply::Success(value));
        let body = encode_reply::<Value, Value>(proto, "m", 3, &Reply::Exception(exception.clone()));
        prop_assert_eq!(decode_reply::<Value, Value>(proto, &body).unwrap(), Reply::Exception(exception));
    }

    #[test]
    fn garbage_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..256)) {
        for proto in [Proto::Binary, Proto::Compact] {
            let _ = decode_reply::<Value, Value>(proto, &bytes);
            let _ = decode_call(proto, &bytes);
            for ttype in TType::ALL {
                let _ = read_value(proto, ttype, &bytes);
            }
        }
    }

    #[test]
    fn corrupted_messages_never_panic(value in struct_strategy(), compact in any::<bool>(), flips in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4)) {
        let proto = if compact { Proto::Compact } else { Proto::Binary };
        let mut body = encode_call(proto, "m", &value).to_vec();
        for (index, byte) in flips {
            let i = index.index(body.len());
            body[i] = byte;
        }
        let _ = decode_call(proto, &body);
        let _ = decode_reply::<Value, Value>(proto, &body);
    }
}
