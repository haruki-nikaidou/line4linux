//! Thrift value model and the binary and compact codecs
//! (docs/src/prepare/line-protocol.md §1, §9.1).
//!
//! The wire substrate of every LEGY RPC: a dynamic [`Value`] tree, protocol readers and writers
//! ([`ProtoReader`], [`ProtoWriter`]) for TBinaryProtocol and TCompactProtocol, the
//! [`ThriftRead`] / [`ThriftWrite`] traits that typed (generated) structs implement, and message
//! helpers for both sides of a call: [`encode_call`] / [`decode_reply`] for the client and
//! [`decode_call`] / [`encode_reply`] / [`encode_application_exception`] for `mocked-server`.
//!
//! Decoders never panic on malformed input: truncated or garbage bytes return a
//! [`DecodeError`], nesting is limited to [`MAX_DEPTH`], and unknown fields are skipped.
//!
//! Contract: `docs/src/architecture/thrift.md`.

mod binary;
mod compact;
mod impls;
mod message;
mod value;

use std::fmt;

pub use binary::{BinaryReader, BinaryWriter};
pub use compact::{CompactReader, CompactWriter};
pub(crate) use message::encode_dynamic_call;
pub use message::{
    ApplicationException, ApplicationExceptionType, Call, MessageHeader, MessageType, Reply,
    decode_call, decode_reply, encode_application_exception, encode_call, encode_message,
    encode_reply,
};
pub use value::{ListValue, MapValue, TypeMismatch, Value};

/// Thrift protocol of a request or response body. LEGY selects it by path
/// (docs/src/prepare/line-protocol.md §0.1). TMoreCompact is decode-only and not part of M1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Proto {
    /// TBinaryProtocol, strict, version 1.
    Binary,
    /// TCompactProtocol.
    Compact,
}

/// Maximum nesting of structs and containers a reader accepts. Deeper input is rejected with
/// [`DecodeError::DepthLimit`] instead of recursing without bound.
pub const MAX_DEPTH: usize = 64;

/// Memory a reader lets one decode allocate for each input byte, on top of
/// [`DECODE_MEMORY_BASE`]. Readers charge every allocation (container slots, struct fields of a
/// [`Value`], string bytes) before making it; going over returns [`DecodeError::TooLarge`]. This
/// bounds memory per wire byte: an empty struct is one compact byte but hundreds in memory.
pub const DECODE_MEMORY_PER_BYTE: usize = 64;

/// Memory every decode may allocate regardless of input size (4 MiB).
pub const DECODE_MEMORY_BASE: usize = 4 << 20;

/// The allocation budget of a reader over `input_len` bytes.
const fn memory_budget(input_len: usize) -> usize {
    DECODE_MEMORY_BASE.saturating_add(input_len.saturating_mul(DECODE_MEMORY_PER_BYTE))
}

/// Most elements a container reader reserves up front; larger containers grow as they fill.
const PREALLOC_MAX: usize = 1024;

/// Up-front capacity for a container that declares `len` elements.
pub(crate) fn prealloc(len: usize) -> usize {
    len.min(PREALLOC_MAX)
}

/// Per-entry bookkeeping a B-tree set or map adds to its elements (node pointers and
/// lengths, amortised), charged on top of the element size.
pub(crate) const BTREE_ENTRY_OVERHEAD: usize = 16;

/// Charges `len` container slots of `slot` bytes each.
pub(crate) fn charge_slots<R: ProtoReader>(
    reader: &mut R,
    len: usize,
    slot: usize,
) -> Result<(), DecodeError> {
    reader.charge(len.saturating_mul(slot))
}

/// Thrift wire type of a value. The discriminants are the TBinaryProtocol type codes
/// (docs/src/prepare/line-protocol.md §1.1); the compact codec maps them to its own codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum TType {
    /// `bool`.
    Bool = 2,
    /// `byte` / `i8`.
    I8 = 3,
    /// `double` (IEEE 754 binary64).
    Double = 4,
    /// `i16`.
    I16 = 6,
    /// `i32` (also every enum).
    I32 = 8,
    /// `i64`.
    I64 = 10,
    /// `string` / `binary`: length-prefixed bytes.
    Binary = 11,
    /// `struct`, `union` or `exception`.
    Struct = 12,
    /// `map<K, V>`.
    Map = 13,
    /// `set<T>`.
    Set = 14,
    /// `list<T>`.
    List = 15,
}

impl TType {
    /// Every wire type.
    pub const ALL: [TType; 11] = [
        TType::Bool,
        TType::I8,
        TType::Double,
        TType::I16,
        TType::I32,
        TType::I64,
        TType::Binary,
        TType::Struct,
        TType::Map,
        TType::Set,
        TType::List,
    ];

    /// The TBinaryProtocol type code.
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// The wire type with TBinaryProtocol type code `code`, if it is one.
    pub const fn from_code(code: u8) -> Option<TType> {
        Some(match code {
            2 => TType::Bool,
            3 => TType::I8,
            4 => TType::Double,
            6 => TType::I16,
            8 => TType::I32,
            10 => TType::I64,
            11 => TType::Binary,
            12 => TType::Struct,
            13 => TType::Map,
            14 => TType::Set,
            15 => TType::List,
            _ => return None,
        })
    }
}

impl fmt::Display for TType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// Why bytes could not be decoded. Carries no payload data, so it is safe to log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// The input ended in the middle of a value.
    #[error("unexpected end of Thrift input")]
    Eof,
    /// A type code that is not a Thrift wire type (cannot be skipped).
    #[error("unknown Thrift type code {0}")]
    UnknownType(u8),
    /// The message header has a bad protocol id or version.
    #[error("bad Thrift message header")]
    BadHeader,
    /// A message type outside CALL, REPLY, EXCEPTION and ONEWAY.
    #[error("unknown Thrift message type {0}")]
    UnknownMessageType(u8),
    /// A valid message type, but not the one this decoder expects.
    #[error("unexpected Thrift message type {0:?}")]
    UnexpectedMessageType(MessageType),
    /// A negative string, binary or container length.
    #[error("negative Thrift length {0}")]
    NegativeLength(i64),
    /// A varint that is too long or out of range for its integer type.
    #[error("malformed Thrift varint")]
    BadVarint,
    /// A compact field id delta that overflows `i16`.
    #[error("Thrift field id out of range")]
    BadFieldId,
    /// Structs and containers nested deeper than [`MAX_DEPTH`].
    #[error("Thrift value nested deeper than {MAX_DEPTH}")]
    DepthLimit,
    /// Decoding would allocate more than the reader's budget
    /// ([`DECODE_MEMORY_BASE`] + [`DECODE_MEMORY_PER_BYTE`] per input byte).
    #[error("Thrift value too large for its input size")]
    TooLarge,
    /// A `string` that is not valid UTF-8.
    #[error("Thrift string is not valid UTF-8")]
    InvalidUtf8,
    /// A value has a different wire type than the typed target expects.
    #[error(transparent)]
    TypeMismatch(#[from] TypeMismatch),
    /// The server answered with a message of type EXCEPTION (a `TApplicationException`), a
    /// protocol-level failure rather than a declared service exception
    /// (docs/src/prepare/line-protocol.md §1.3). `Display` prints the kind and the length of the
    /// server's message, not its text; the text stays in the field.
    #[error("Thrift application exception: {0}")]
    Application(ApplicationException),
    /// The result struct has no usable field 0 or 1 but this field
    /// (docs/src/prepare/line-protocol.md §1.3: "field 0 missing but other fields present").
    #[error("Thrift result without success or declared exception (field {id}, type {ttype})")]
    UnexpectedResultField {
        /// Field id found in the result struct.
        id: i16,
        /// Its wire type.
        ttype: TType,
    },
    /// An empty result struct from a method that returns a value: [`decode_reply`] reads it
    /// as [`Reply::Void`], and a caller that knows the method is not `void` reports this
    /// (docs/src/prepare/line-protocol.md §1.3).
    #[error("Thrift result without the return value of a non-void method")]
    MissingResult,
    /// A field the caller needs is absent from a decoded struct (named by its IDL name).
    #[error("Thrift field {0} is missing")]
    MissingField(&'static str),
    /// A field the caller needs has a value it cannot use; the value is not printed.
    #[error("Thrift field {0} has an unusable value")]
    InvalidField(&'static str),
}

/// Reads one Thrift protocol from a byte slice.
///
/// Struct and container `*_begin` calls count nesting depth (limit [`MAX_DEPTH`]); every
/// `*_begin` that returned `Ok` must be paired with its `*_end`.
pub trait ProtoReader {
    /// Reads a message header.
    fn read_message_begin(&mut self) -> Result<MessageHeader, DecodeError>;
    /// Enters a struct.
    fn read_struct_begin(&mut self) -> Result<(), DecodeError>;
    /// Leaves a struct (after [`read_field_begin`](Self::read_field_begin) returned `None`).
    fn read_struct_end(&mut self);
    /// Reads a field header: `None` at the struct's STOP, else the wire type and field id.
    fn read_field_begin(&mut self) -> Result<Option<(TType, i16)>, DecodeError>;
    /// Reads a `bool` (a struct field or a container element).
    fn read_bool(&mut self) -> Result<bool, DecodeError>;
    /// Reads a `byte`.
    fn read_i8(&mut self) -> Result<i8, DecodeError>;
    /// Reads an `i16`.
    fn read_i16(&mut self) -> Result<i16, DecodeError>;
    /// Reads an `i32`.
    fn read_i32(&mut self) -> Result<i32, DecodeError>;
    /// Reads an `i64`.
    fn read_i64(&mut self) -> Result<i64, DecodeError>;
    /// Reads a `double`.
    fn read_double(&mut self) -> Result<f64, DecodeError>;
    /// Reads `string`/`binary` bytes.
    fn read_binary(&mut self) -> Result<Vec<u8>, DecodeError>;
    /// Skips `string`/`binary` bytes without copying them.
    fn skip_binary(&mut self) -> Result<(), DecodeError>;
    /// Charges `bytes` of memory against the reader's allocation budget before the caller
    /// allocates them; [`DecodeError::TooLarge`] when the budget is spent.
    fn charge(&mut self, bytes: usize) -> Result<(), DecodeError>;
    /// Enters a list: element type and length.
    fn read_list_begin(&mut self) -> Result<(TType, usize), DecodeError>;
    /// Leaves a list.
    fn read_list_end(&mut self);
    /// Enters a set: element type and length.
    fn read_set_begin(&mut self) -> Result<(TType, usize), DecodeError>;
    /// Leaves a set.
    fn read_set_end(&mut self);
    /// Enters a map: key type, value type and length. The compact protocol does not encode
    /// the types of an empty map; it reports them as [`TType::Binary`].
    fn read_map_begin(&mut self) -> Result<(TType, TType, usize), DecodeError>;
    /// Leaves a map.
    fn read_map_end(&mut self);

    /// Reads a `string`, validating UTF-8.
    fn read_string(&mut self) -> Result<String, DecodeError> {
        String::from_utf8(self.read_binary()?).map_err(|_| DecodeError::InvalidUtf8)
    }

    /// Skips one value of wire type `ttype`.
    fn skip(&mut self, ttype: TType) -> Result<(), DecodeError> {
        match ttype {
            TType::Bool => self.read_bool().map(drop),
            TType::I8 => self.read_i8().map(drop),
            TType::I16 => self.read_i16().map(drop),
            TType::I32 => self.read_i32().map(drop),
            TType::I64 => self.read_i64().map(drop),
            TType::Double => self.read_double().map(drop),
            TType::Binary => self.skip_binary(),
            TType::Struct => {
                self.read_struct_begin()?;
                while let Some((ty, _)) = self.read_field_begin()? {
                    self.skip(ty)?;
                }
                self.read_struct_end();
                Ok(())
            }
            TType::List => {
                let (elem, len) = self.read_list_begin()?;
                for _ in 0..len {
                    self.skip(elem)?;
                }
                self.read_list_end();
                Ok(())
            }
            TType::Set => {
                let (elem, len) = self.read_set_begin()?;
                for _ in 0..len {
                    self.skip(elem)?;
                }
                self.read_set_end();
                Ok(())
            }
            TType::Map => {
                let (key, value, len) = self.read_map_begin()?;
                for _ in 0..len {
                    self.skip(key)?;
                    self.skip(value)?;
                }
                self.read_map_end();
                Ok(())
            }
        }
    }
}

/// Writes one Thrift protocol into a growing buffer. Writing cannot fail.
pub trait ProtoWriter {
    /// Writes a message header.
    fn write_message_begin(&mut self, name: &str, kind: MessageType, seq_id: i32);
    /// Enters a struct.
    fn write_struct_begin(&mut self);
    /// Leaves a struct (after [`write_field_stop`](Self::write_field_stop)).
    fn write_struct_end(&mut self);
    /// Writes a field header; the field value follows.
    fn write_field_begin(&mut self, ttype: TType, id: i16);
    /// Writes the struct's single STOP marker.
    fn write_field_stop(&mut self);
    /// Writes a `bool`.
    fn write_bool(&mut self, value: bool);
    /// Writes a `byte`.
    fn write_i8(&mut self, value: i8);
    /// Writes an `i16`.
    fn write_i16(&mut self, value: i16);
    /// Writes an `i32`.
    fn write_i32(&mut self, value: i32);
    /// Writes an `i64`.
    fn write_i64(&mut self, value: i64);
    /// Writes a `double`.
    fn write_double(&mut self, value: f64);
    /// Writes `string`/`binary` bytes.
    fn write_binary(&mut self, value: &[u8]);
    /// Writes a list header; `len` elements follow.
    fn write_list_begin(&mut self, elem: TType, len: usize);
    /// Writes a set header; `len` elements follow.
    fn write_set_begin(&mut self, elem: TType, len: usize);
    /// Writes a map header; `len` key/value pairs follow.
    fn write_map_begin(&mut self, key: TType, value: TType, len: usize);
    /// Consumes the writer, returning the encoded bytes.
    fn into_bytes(self) -> bytes::Bytes
    where
        Self: Sized;

    /// Writes a `string`.
    fn write_string(&mut self, value: &str) {
        self.write_binary(value.as_bytes());
    }
}

/// A Rust type with one fixed Thrift wire type (every type except [`Value`]).
pub trait ThriftType {
    /// The wire type values of this type are encoded as.
    const TTYPE: TType;
}

/// A type that can be decoded from Thrift.
pub trait ThriftRead: Sized {
    /// Whether a value of wire type `ttype` can be decoded into this type. Struct readers skip
    /// fields whose wire type is not accepted.
    fn accepts(ttype: TType) -> bool;

    /// Reads one value whose wire type is `ttype` (already checked with
    /// [`accepts`](Self::accepts)).
    fn read<R: ProtoReader>(reader: &mut R, ttype: TType) -> Result<Self, DecodeError>;

    /// Converts a decoded [`Value`] (for example from the TMoreCompact path or field 1 of a
    /// result, which is decoded generically first).
    fn from_value(value: &Value) -> Result<Self, DecodeError>;
}

/// A type that can be encoded as Thrift.
pub trait ThriftWrite {
    /// Wire type of this value.
    fn ttype(&self) -> TType;

    /// Writes the value (no field header).
    fn write<W: ProtoWriter>(&self, writer: &mut W);
}

/// Encodes `value` alone with `proto`, without a message header. Useful for structs that travel
/// outside an RPC, such as the decrypted E2EE key chain.
pub fn encode_value<T: ThriftWrite + ?Sized>(proto: Proto, value: &T) -> bytes::Bytes {
    match proto {
        Proto::Binary => {
            let mut w = BinaryWriter::new();
            value.write(&mut w);
            w.into_bytes()
        }
        Proto::Compact => {
            let mut w = CompactWriter::new();
            value.write(&mut w);
            w.into_bytes()
        }
    }
}

/// Decodes one `T` from `bytes` encoded with `proto`, without a message header. Trailing bytes
/// are ignored.
pub fn decode_value<T: ThriftRead + ThriftType>(
    proto: Proto,
    bytes: &[u8],
) -> Result<T, DecodeError> {
    match proto {
        Proto::Binary => T::read(&mut BinaryReader::new(bytes), T::TTYPE),
        Proto::Compact => T::read(&mut CompactReader::new(bytes), T::TTYPE),
    }
}

/// Converts a container length to the `i32` the wire carries.
///
/// # Panics
///
/// If `len` exceeds `i32::MAX`, which no Thrift peer can represent.
fn wire_len(len: usize) -> i32 {
    i32::try_from(len).expect("Thrift length exceeds i32::MAX")
}
