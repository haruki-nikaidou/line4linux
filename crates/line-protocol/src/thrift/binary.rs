//! TBinaryProtocol, strict version 1, big-endian (docs/src/prepare/line-protocol.md §1.1).

use bytes::Bytes;

use super::{
    DecodeError, MAX_DEPTH, MessageHeader, MessageType, ProtoReader, ProtoWriter, TType,
    memory_budget, wire_len,
};

const VERSION_1: u32 = 0x8001_0000;
const VERSION_MASK: u32 = 0xffff_0000;

/// Reads TBinaryProtocol from a byte slice, with the allocation budget of
/// [`DECODE_MEMORY_PER_BYTE`](super::DECODE_MEMORY_PER_BYTE).
#[derive(Debug)]
pub struct BinaryReader<'a> {
    buf: &'a [u8],
    pos: usize,
    depth: usize,
    budget: usize,
}

impl<'a> BinaryReader<'a> {
    /// A reader at the start of `buf`.
    pub fn new(buf: &'a [u8]) -> Self {
        Self {
            buf,
            pos: 0,
            depth: 0,
            budget: memory_budget(buf.len()),
        }
    }

    /// Bytes consumed so far.
    pub fn position(&self) -> usize {
        self.pos
    }

    fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if n > self.remaining() {
            return Err(DecodeError::Eof);
        }
        let out = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.array::<1>()?[0])
    }

    fn ttype(&mut self) -> Result<TType, DecodeError> {
        let code = self.u8()?;
        TType::from_code(code).ok_or(DecodeError::UnknownType(code))
    }

    /// A length prefix, checked against the bytes left (every element takes at least one byte).
    fn len(&mut self) -> Result<usize, DecodeError> {
        let len = self.read_i32()?;
        let len = usize::try_from(len).map_err(|_| DecodeError::NegativeLength(len.into()))?;
        if len > self.remaining() {
            return Err(DecodeError::Eof);
        }
        Ok(len)
    }

    fn enter(&mut self) -> Result<(), DecodeError> {
        if self.depth >= MAX_DEPTH {
            return Err(DecodeError::DepthLimit);
        }
        self.depth += 1;
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

impl ProtoReader for BinaryReader<'_> {
    fn read_message_begin(&mut self) -> Result<MessageHeader, DecodeError> {
        let first = self.read_i32()?;
        if first < 0 {
            // Strict header: version | type, name, seq id.
            let word = first as u32;
            if word & VERSION_MASK != VERSION_1 {
                return Err(DecodeError::BadHeader);
            }
            let kind = MessageType::from_code((word & 0xff) as u8)?;
            let name = self.read_string()?;
            let seq_id = self.read_i32()?;
            Ok(MessageHeader { name, kind, seq_id })
        } else {
            // Old non-strict header: name, type, seq id.
            let len = usize::try_from(first).map_err(|_| DecodeError::BadHeader)?;
            let name = String::from_utf8(self.take(len)?.to_vec())
                .map_err(|_| DecodeError::InvalidUtf8)?;
            let kind = MessageType::from_code(self.u8()?)?;
            let seq_id = self.read_i32()?;
            Ok(MessageHeader { name, kind, seq_id })
        }
    }

    fn read_struct_begin(&mut self) -> Result<(), DecodeError> {
        self.enter()
    }

    fn read_struct_end(&mut self) {
        self.leave();
    }

    fn read_field_begin(&mut self) -> Result<Option<(TType, i16)>, DecodeError> {
        let code = self.u8()?;
        if code == 0 {
            return Ok(None);
        }
        let ttype = TType::from_code(code).ok_or(DecodeError::UnknownType(code))?;
        let id = self.read_i16()?;
        Ok(Some((ttype, id)))
    }

    fn read_bool(&mut self) -> Result<bool, DecodeError> {
        Ok(self.u8()? == 1)
    }

    fn read_i8(&mut self) -> Result<i8, DecodeError> {
        Ok(i8::from_be_bytes(self.array()?))
    }

    fn read_i16(&mut self) -> Result<i16, DecodeError> {
        Ok(i16::from_be_bytes(self.array()?))
    }

    fn read_i32(&mut self) -> Result<i32, DecodeError> {
        Ok(i32::from_be_bytes(self.array()?))
    }

    fn read_i64(&mut self) -> Result<i64, DecodeError> {
        Ok(i64::from_be_bytes(self.array()?))
    }

    fn read_double(&mut self) -> Result<f64, DecodeError> {
        Ok(f64::from_be_bytes(self.array()?))
    }

    fn read_binary(&mut self) -> Result<Vec<u8>, DecodeError> {
        let len = self.len()?;
        self.charge(len)?;
        Ok(self.take(len)?.to_vec())
    }

    fn skip_binary(&mut self) -> Result<(), DecodeError> {
        let len = self.len()?;
        self.take(len).map(drop)
    }

    fn charge(&mut self, bytes: usize) -> Result<(), DecodeError> {
        self.budget = self
            .budget
            .checked_sub(bytes)
            .ok_or(DecodeError::TooLarge)?;
        Ok(())
    }

    fn read_list_begin(&mut self) -> Result<(TType, usize), DecodeError> {
        let elem = self.ttype()?;
        let len = self.len()?;
        self.enter()?;
        Ok((elem, len))
    }

    fn read_list_end(&mut self) {
        self.leave();
    }

    fn read_set_begin(&mut self) -> Result<(TType, usize), DecodeError> {
        self.read_list_begin()
    }

    fn read_set_end(&mut self) {
        self.leave();
    }

    fn read_map_begin(&mut self) -> Result<(TType, TType, usize), DecodeError> {
        let key = self.ttype()?;
        let value = self.ttype()?;
        let len = self.len()?;
        self.enter()?;
        Ok((key, value, len))
    }

    fn read_map_end(&mut self) {
        self.leave();
    }
}

/// Writes TBinaryProtocol (strict headers, `seq_id` as given).
#[derive(Debug, Default)]
pub struct BinaryWriter {
    buf: Vec<u8>,
}

impl BinaryWriter {
    /// An empty writer.
    pub fn new() -> Self {
        Self::default()
    }
}

impl ProtoWriter for BinaryWriter {
    fn write_message_begin(&mut self, name: &str, kind: MessageType, seq_id: i32) {
        self.buf
            .extend_from_slice(&(VERSION_1 | u32::from(kind.code())).to_be_bytes());
        self.write_string(name);
        self.write_i32(seq_id);
    }

    fn write_struct_begin(&mut self) {}

    fn write_struct_end(&mut self) {}

    fn write_field_begin(&mut self, ttype: TType, id: i16) {
        self.buf.push(ttype.code());
        self.write_i16(id);
    }

    fn write_field_stop(&mut self) {
        self.buf.push(0);
    }

    fn write_bool(&mut self, value: bool) {
        self.buf.push(u8::from(value));
    }

    fn write_i8(&mut self, value: i8) {
        self.buf.extend_from_slice(&value.to_be_bytes());
    }

    fn write_i16(&mut self, value: i16) {
        self.buf.extend_from_slice(&value.to_be_bytes());
    }

    fn write_i32(&mut self, value: i32) {
        self.buf.extend_from_slice(&value.to_be_bytes());
    }

    fn write_i64(&mut self, value: i64) {
        self.buf.extend_from_slice(&value.to_be_bytes());
    }

    fn write_double(&mut self, value: f64) {
        self.buf.extend_from_slice(&value.to_be_bytes());
    }

    fn write_binary(&mut self, value: &[u8]) {
        self.write_i32(wire_len(value.len()));
        self.buf.extend_from_slice(value);
    }

    fn write_list_begin(&mut self, elem: TType, len: usize) {
        self.buf.push(elem.code());
        self.write_i32(wire_len(len));
    }

    fn write_set_begin(&mut self, elem: TType, len: usize) {
        self.write_list_begin(elem, len);
    }

    fn write_map_begin(&mut self, key: TType, value: TType, len: usize) {
        self.buf.push(key.code());
        self.buf.push(value.code());
        self.write_i32(wire_len(len));
    }

    fn into_bytes(self) -> Bytes {
        Bytes::from(self.buf)
    }
}
