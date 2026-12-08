//! Thrift messages: calls, replies and application exceptions on both sides of an RPC
//! (docs/src/prepare/line-protocol.md §1, §1.3).

use std::collections::BTreeMap;
use std::fmt;

use bytes::Bytes;

use super::value::{FieldsRef, read_fields};
use super::{
    BinaryReader, BinaryWriter, CompactReader, CompactWriter, DecodeError, Proto, ProtoReader,
    ProtoWriter, TType, ThriftRead, ThriftWrite, TypeMismatch, Value,
};

/// Thrift message type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageType {
    /// A request.
    Call = 1,
    /// A response carrying a result struct.
    Reply = 2,
    /// A response carrying a `TApplicationException`.
    Exception = 3,
    /// A request without a response.
    Oneway = 4,
}

impl MessageType {
    /// The wire code.
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// The message type with wire code `code`.
    pub fn from_code(code: u8) -> Result<Self, DecodeError> {
        Ok(match code {
            1 => MessageType::Call,
            2 => MessageType::Reply,
            3 => MessageType::Exception,
            4 => MessageType::Oneway,
            _ => return Err(DecodeError::UnknownMessageType(code)),
        })
    }
}

/// A message header. LINE clients always send `seq_id` 0
/// (docs/src/prepare/line-protocol.md §1.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageHeader {
    /// Method name.
    pub name: String,
    /// Message type.
    pub kind: MessageType,
    /// Sequence id, echoed by the server.
    pub seq_id: i32,
}

/// The outcome of an RPC: the `<method>_result` struct, interpreted
/// (docs/src/prepare/line-protocol.md §1.3).
#[derive(Debug, Clone, PartialEq)]
pub enum Reply<R, E> {
    /// An empty result struct: success of a `void` method.
    Void,
    /// Field 0: the return value.
    Success(R),
    /// Field 1: the declared service exception (for example `TalkException`).
    Exception(E),
}

/// A decoded request, as `mocked-server` sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// Method name.
    pub name: String,
    /// [`MessageType::Call`] or [`MessageType::Oneway`].
    pub kind: MessageType,
    /// Sequence id, to echo in the reply.
    pub seq_id: i32,
    /// The `<method>_args` struct, decoded generically: always [`Value::Struct`].
    pub args: Value,
}

impl Call {
    /// Converts the arguments into a typed `<method>_args` struct.
    pub fn decode_args<A: ThriftRead>(&self) -> Result<A, DecodeError> {
        A::from_value(&self.args)
    }
}

/// `TApplicationException`'s `type` field: why the server could not process a message.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(transparent)]
pub struct ApplicationExceptionType(pub i32);

impl ApplicationExceptionType {
    /// Unspecified.
    pub const UNKNOWN: Self = Self(0);
    /// The server does not know the method.
    pub const UNKNOWN_METHOD: Self = Self(1);
    /// The message type was not CALL or ONEWAY.
    pub const INVALID_MESSAGE_TYPE: Self = Self(2);
    /// The reply names another method.
    pub const WRONG_METHOD_NAME: Self = Self(3);
    /// The reply has another sequence id.
    pub const BAD_SEQUENCE_ID: Self = Self(4);
    /// The result struct has no success field.
    pub const MISSING_RESULT: Self = Self(5);
    /// The handler failed.
    pub const INTERNAL_ERROR: Self = Self(6);
    /// The message could not be decoded.
    pub const PROTOCOL_ERROR: Self = Self(7);

    /// The constant's name, if the value is known.
    pub const fn name(self) -> Option<&'static str> {
        Some(match self.0 {
            0 => "UNKNOWN",
            1 => "UNKNOWN_METHOD",
            2 => "INVALID_MESSAGE_TYPE",
            3 => "WRONG_METHOD_NAME",
            4 => "BAD_SEQUENCE_ID",
            5 => "MISSING_RESULT",
            6 => "INTERNAL_ERROR",
            7 => "PROTOCOL_ERROR",
            _ => return None,
        })
    }
}

impl fmt::Debug for ApplicationExceptionType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => write!(f, "ApplicationExceptionType::{name}"),
            None => write!(f, "ApplicationExceptionType({})", self.0),
        }
    }
}

/// `TApplicationException {1: string message, 2: i32 type}`, the body of an EXCEPTION message.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApplicationException {
    /// Human-readable reason from the server.
    pub message: Option<String>,
    /// Kind of failure.
    pub kind: ApplicationExceptionType,
}

impl ApplicationException {
    /// The exception a server sends for a method it does not implement.
    pub fn unknown_method(method: &str) -> Self {
        Self {
            message: Some(format!("unknown method {method}")),
            kind: ApplicationExceptionType::UNKNOWN_METHOD,
        }
    }
}

/// Prints the kind and the length of the server's message, never its text (the text is free
/// server output; read it from [`ApplicationException::message`] when it must be shown).
impl fmt::Display for ApplicationException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.kind)?;
        if let Some(message) = &self.message {
            write!(f, " ({} byte message)", message.len())?;
        }
        Ok(())
    }
}

impl ThriftRead for ApplicationException {
    fn accepts(ttype: TType) -> bool {
        ttype == TType::Struct
    }

    fn read<R: ProtoReader>(reader: &mut R, _: TType) -> Result<Self, DecodeError> {
        let mut out = Self::default();
        reader.read_struct_begin()?;
        while let Some((ttype, id)) = reader.read_field_begin()? {
            match (id, ttype) {
                (1, TType::Binary) => out.message = Some(reader.read_string()?),
                (2, TType::I32) => out.kind = ApplicationExceptionType(reader.read_i32()?),
                _ => reader.skip(ttype)?,
            }
        }
        reader.read_struct_end();
        Ok(out)
    }

    fn from_value(value: &Value) -> Result<Self, DecodeError> {
        let fields = value.as_struct().ok_or(TypeMismatch {
            expected: TType::Struct,
            found: value.ttype(),
        })?;
        Ok(Self {
            message: match fields.get(&1) {
                Some(Value::Binary(b)) => {
                    Some(String::from_utf8(b.to_vec()).map_err(|_| DecodeError::InvalidUtf8)?)
                }
                _ => None,
            },
            kind: ApplicationExceptionType(fields.get(&2).and_then(Value::as_i32).unwrap_or(0)),
        })
    }
}

impl ThriftWrite for ApplicationException {
    fn ttype(&self) -> TType {
        TType::Struct
    }

    fn write<W: ProtoWriter>(&self, writer: &mut W) {
        writer.write_struct_begin();
        if let Some(message) = &self.message {
            writer.write_field_begin(TType::Binary, 1);
            writer.write_string(message);
        }
        writer.write_field_begin(TType::I32, 2);
        writer.write_i32(self.kind.0);
        writer.write_field_stop();
        writer.write_struct_end();
    }
}

/// Encodes a message whose body is `body` (a struct).
pub fn encode_message<B: ThriftWrite + ?Sized>(
    proto: Proto,
    name: &str,
    kind: MessageType,
    seq_id: i32,
    body: &B,
) -> Bytes {
    fn run<W: ProtoWriter, B: ThriftWrite + ?Sized>(
        mut w: W,
        name: &str,
        kind: MessageType,
        seq_id: i32,
        body: &B,
    ) -> Bytes {
        w.write_message_begin(name, kind, seq_id);
        body.write(&mut w);
        w.into_bytes()
    }
    match proto {
        Proto::Binary => run(BinaryWriter::new(), name, kind, seq_id, body),
        Proto::Compact => run(CompactWriter::new(), name, kind, seq_id, body),
    }
}

/// Encodes a request: a CALL message with `seq_id` 0 and the `<method>_args` struct `args`.
/// Emits exactly one STOP after the arguments (docs/src/prepare/line-protocol.md §1.4).
pub fn encode_call<A: ThriftWrite + ?Sized>(proto: Proto, method: &str, args: &A) -> Bytes {
    encode_message(proto, method, MessageType::Call, 0, args)
}

/// Decodes a response body.
///
/// - REPLY with field 0 → [`Reply::Success`]; with field 1 → [`Reply::Exception`] (field 1 is
///   decoded as a [`Value`] first, then converted to `E`); with no fields → [`Reply::Void`].
/// - REPLY with only other fields, or a field 1 that is not an `E`, → an error.
/// - EXCEPTION → [`DecodeError::Application`]: a protocol error, not a service exception.
pub fn decode_reply<R: ThriftRead, E: ThriftRead>(
    proto: Proto,
    body: &[u8],
) -> Result<Reply<R, E>, DecodeError> {
    match proto {
        Proto::Binary => read_reply(&mut BinaryReader::new(body)),
        Proto::Compact => read_reply(&mut CompactReader::new(body)),
    }
}

fn read_reply<P: ProtoReader, R: ThriftRead, E: ThriftRead>(
    reader: &mut P,
) -> Result<Reply<R, E>, DecodeError> {
    let header = reader.read_message_begin()?;
    match header.kind {
        MessageType::Reply => {}
        MessageType::Exception => {
            let exception = ApplicationException::read(reader, TType::Struct)?;
            return Err(DecodeError::Application(exception));
        }
        other => return Err(DecodeError::UnexpectedMessageType(other)),
    }
    let mut success = None;
    let mut exception = None;
    let mut other = None;
    reader.read_struct_begin()?;
    while let Some((ttype, id)) = reader.read_field_begin()? {
        match id {
            0 if R::accepts(ttype) => success = Some(R::read(reader, ttype)?),
            1 => exception = Some(Value::read(reader, ttype)?),
            _ => {
                reader.skip(ttype)?;
                other.get_or_insert((id, ttype));
            }
        }
    }
    reader.read_struct_end();
    if let Some(success) = success {
        return Ok(Reply::Success(success));
    }
    if let Some(value) = exception {
        let ttype = value.ttype();
        if !E::accepts(ttype) {
            return Err(DecodeError::UnexpectedResultField { id: 1, ttype });
        }
        return Ok(Reply::Exception(E::from_value(&value)?));
    }
    match other {
        Some((id, ttype)) => Err(DecodeError::UnexpectedResultField { id, ttype }),
        None => Ok(Reply::Void),
    }
}

/// Decodes a request body (server side): CALL or ONEWAY, arguments decoded generically.
/// Bytes after the argument struct are ignored (linejs appends one, §1.4).
pub fn decode_call(proto: Proto, body: &[u8]) -> Result<Call, DecodeError> {
    fn run<P: ProtoReader>(reader: &mut P) -> Result<Call, DecodeError> {
        let header = reader.read_message_begin()?;
        if !matches!(header.kind, MessageType::Call | MessageType::Oneway) {
            return Err(DecodeError::UnexpectedMessageType(header.kind));
        }
        let args = Value::Struct(read_fields(reader)?);
        Ok(Call {
            name: header.name,
            kind: header.kind,
            seq_id: header.seq_id,
            args,
        })
    }
    match proto {
        Proto::Binary => run(&mut BinaryReader::new(body)),
        Proto::Compact => run(&mut CompactReader::new(body)),
    }
}

/// The `<method>_result` struct of a [`Reply`].
struct ResultStruct<'a, R, E>(&'a Reply<R, E>);

impl<R: ThriftWrite, E: ThriftWrite> ThriftWrite for ResultStruct<'_, R, E> {
    fn ttype(&self) -> TType {
        TType::Struct
    }

    fn write<W: ProtoWriter>(&self, writer: &mut W) {
        writer.write_struct_begin();
        match self.0 {
            Reply::Void => {}
            Reply::Success(value) => {
                writer.write_field_begin(value.ttype(), 0);
                value.write(writer);
            }
            Reply::Exception(exception) => {
                writer.write_field_begin(exception.ttype(), 1);
                exception.write(writer);
            }
        }
        writer.write_field_stop();
        writer.write_struct_end();
    }
}

/// Encodes a response (server side): a REPLY message whose result struct holds nothing
/// ([`Reply::Void`]), field 0 ([`Reply::Success`]) or field 1 ([`Reply::Exception`]).
/// Void methods use `()` as the success type: `Reply::<(), TalkException>::Void`.
pub fn encode_reply<R: ThriftWrite, E: ThriftWrite>(
    proto: Proto,
    method: &str,
    seq_id: i32,
    reply: &Reply<R, E>,
) -> Bytes {
    encode_message(
        proto,
        method,
        MessageType::Reply,
        seq_id,
        &ResultStruct(reply),
    )
}

/// Encodes an EXCEPTION message (server side), for example
/// [`ApplicationException::unknown_method`].
pub fn encode_application_exception(
    proto: Proto,
    method: &str,
    seq_id: i32,
    exception: &ApplicationException,
) -> Bytes {
    encode_message(proto, method, MessageType::Exception, seq_id, exception)
}

/// Encodes a dynamic CALL from struct fields (escape hatch for methods without generated
/// types).
pub(crate) fn encode_dynamic_call(
    proto: Proto,
    method: &str,
    args: &BTreeMap<i16, Value>,
) -> Bytes {
    encode_call(proto, method, &FieldsRef(args))
}
