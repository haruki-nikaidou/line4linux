//! Typed Thrift structs generated from the curated IDL subset in `crates/line-protocol/idl/`
//! (owner decision 2026-12-08, docs/src/prepare/line-api.md §7.3; generator choice:
//! docs/src/prepare/line-protocol.md §9.1).
//!
//! `build.rs` generates, for the reachable closure of the MVP allow-list
//! (`idl/allowlist.txt`):
//!
//! - one struct per IDL struct or exception, every field `Option<T>` (`string` → `String`,
//!   `binary` → [`Bytes`](bytes::Bytes), `list` → `Vec`, `set` → `BTreeSet`, `map` →
//!   `BTreeMap`, `_any` → [`Value`]), implementing [`ThriftRead`](crate::thrift::ThriftRead) and
//!   [`ThriftWrite`](crate::thrift::ThriftWrite); unknown fields are skipped when decoding;
//! - one `#[repr(transparent)]` `i32` newtype per enum with associated consts, so unknown values
//!   decode unchanged;
//! - one module per service (for example [`talk_service`]) with `<Method>Args` and
//!   `<Method>Result` structs; every `<Method>Args` implements [`Method`];
//! - [`METHODS`], the method → endpoint → declared exception table.
//!
//! Methods outside the allow-list go through [`call`] with a dynamic [`Value`] struct.
//!
//! Generated types print their contents with `Debug`: never log one that may hold tokens or
//! message bodies (AGENTS.md hard rule 4).

use std::collections::BTreeMap;

use bytes::Bytes;

use crate::endpoint::{DeclaredException, Endpoint};
use crate::thrift::{
    DecodeError, Proto, Reply, ThriftRead, ThriftWrite, Value, decode_reply, encode_call,
    encode_dynamic_call, encode_reply,
};

mod generated {
    include!(concat!(env!("OUT_DIR"), "/idl.rs"));
}

pub use generated::*;

/// A generated RPC, implemented by its `<Method>Args` struct.
pub trait Method: ThriftRead + ThriftWrite + Default {
    /// IDL service name, for example `"TalkService"`.
    const SERVICE: &'static str;
    /// Wire method name, for example `"sendMessage"`.
    const NAME: &'static str;
    /// Where the method is served; also gives its protocol and declared exception.
    const ENDPOINT: Endpoint;
    /// Return type; `()` for `void` methods.
    type Success: ThriftRead + ThriftWrite;
    /// Declared exception (result field 1).
    type Exception: ThriftRead + ThriftWrite;

    /// Encodes these arguments as a CALL in the endpoint's protocol.
    fn encode_call(&self) -> Bytes {
        encode_call(Self::ENDPOINT.proto(), Self::NAME, self)
    }

    /// Decodes a response body of this method (client side).
    fn decode_reply(body: &[u8]) -> Result<Reply<Self::Success, Self::Exception>, DecodeError> {
        decode_reply(Self::ENDPOINT.proto(), body)
    }

    /// Encodes a response of this method with sequence id `seq_id` (server side).
    fn encode_reply(seq_id: i32, reply: &Reply<Self::Success, Self::Exception>) -> Bytes {
        encode_reply(Self::ENDPOINT.proto(), Self::NAME, seq_id, reply)
    }
}

/// A row of [`METHODS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MethodInfo {
    /// IDL service name.
    pub service: &'static str,
    /// Wire method name.
    pub name: &'static str,
    /// Endpoint serving the method (path and protocol).
    pub endpoint: Endpoint,
    /// Declared exception of the method; equals `endpoint.exception()`.
    pub exception: DeclaredException,
}

impl MethodInfo {
    /// Protocol of request and response bodies.
    pub fn proto(&self) -> Proto {
        self.endpoint.proto()
    }
}

/// The generated method `name` served on `endpoint`, for request dispatch.
pub fn find_method(endpoint: Endpoint, name: &str) -> Option<&'static MethodInfo> {
    METHODS
        .iter()
        .find(|m| m.endpoint == endpoint && m.name == name)
}

/// Dynamic escape hatch: encodes a CALL of any `method` on `endpoint` with argument fields
/// `args` (field id → value), in the endpoint's protocol. Decode the response with
/// `decode_reply::<Value, Value>` and [`ServiceException::from_value`].
pub fn call(endpoint: Endpoint, method: &str, args: &BTreeMap<i16, Value>) -> Bytes {
    encode_dynamic_call(endpoint.proto(), method, args)
}

/// A declared service exception of any MVP endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceException {
    /// TalkService, SyncService and AuthService.
    Talk(TalkException),
    /// The QR login services.
    SecondaryQrCode(SecondaryQrCodeException),
    /// AccessTokenRefreshService.
    AccessTokenRefresh(AccessTokenRefreshException),
    /// ShopService.
    Shop(ShopException),
}

impl ServiceException {
    /// Converts result field 1, decoded generically, into the exception `kind` declares.
    pub fn from_value(kind: DeclaredException, value: &Value) -> Result<Self, DecodeError> {
        Ok(match kind {
            DeclaredException::TalkException => Self::Talk(TalkException::from_value(value)?),
            DeclaredException::SecondaryQrCodeException => {
                Self::SecondaryQrCode(SecondaryQrCodeException::from_value(value)?)
            }
            DeclaredException::AccessTokenRefreshException => {
                Self::AccessTokenRefresh(AccessTokenRefreshException::from_value(value)?)
            }
            DeclaredException::ShopException => Self::Shop(ShopException::from_value(value)?),
        })
    }
}
