//! Wire level of line4linux: Thrift codecs and generated types, the LEGY HTTPS
//! transport contract, client identity headers and OBS media transport.
//!
//! Contract: `docs/src/architecture/thrift.md` and `docs/src/architecture/transport.md`.

pub mod endpoint;
pub mod identity;
pub mod idl;
pub mod obs;
pub mod thrift;
pub mod transport;
