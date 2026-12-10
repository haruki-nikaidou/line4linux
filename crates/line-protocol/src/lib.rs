//! Wire level of line4linux: Thrift codecs and generated types, the LEGY HTTPS
//! transport contract, client identity headers, OBS media transport and the pure
//! Letter Sealing crypto.
//!
//! Contract: `docs/src/architecture/thrift.md`, `docs/src/architecture/transport.md` and
//! `docs/src/architecture/e2ee.md`.

pub mod e2ee;
pub mod endpoint;
pub mod identity;
pub mod idl;
pub mod obs;
pub mod thrift;
pub mod transport;
