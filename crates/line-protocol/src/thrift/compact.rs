//! TCompactProtocol (docs/src/prepare/line-protocol.md §1.2).
//!
//! Quirks from the references: booleans inside containers are read as `1` = true and anything
//! else (`0` or `2`) = false and written as `1`/`2`; the message name length is a varint (linejs
//! writes one raw byte, which is only valid below 128); an empty map carries no type byte.

use bytes::Bytes;

use super::{
    DecodeError, MAX_DEPTH, MessageHeader, MessageType, ProtoReader, ProtoWriter, TType,
    memory_budget, wire_len,
};

const PROTOCOL_ID: u8 = 0x82;
const VERSION: u8 = 1;
const VERSION_MASK: u8 = 0x1f;
const TYPE_SHIFT: u8 = 5;

const CT_BOOL_TRUE: u8 = 1;
const CT_BOOL_FALSE: u8 = 2;

/// Compact type code of a wire type (booleans use [`CT_BOOL_TRUE`] outside field headers).
const fn compact_code(ttype: TType) -> u8 {
    match ttype {
        TType::Bool => CT_BOOL_TRUE,
        TType::I8 => 3,
        TType::I16 => 4,
        TType::I32 => 5,
        TType::I64 => 6,
        TType::Double => 7,
        TType::Binary => 8,
        TType::List => 9,
        TType::Set => 10,
        TType::Map => 11,
        TType::Struct => 12,
    }
}

fn from_compact_code(code: u8) -> Result<TType, DecodeError> {
    Ok(match code {
        CT_BOOL_TRUE | CT_BOOL_FALSE => TType::Bool,
        3 => TType::I8,
        4 => TType::I16,
        5 => TType::I32,
        6 => TType::I64,
        7 => TType::Double,
        8 => TType::Binary,
        9 => TType::List,
        10 => TType::Set,
        11 => TType::Map,
        12 => TType::Struct,
        _ => return Err(DecodeError::UnknownType(code)),
    })
}

const fn zigzag32(n: i32) -> u32 {
    ((n << 1) ^ (n >> 31)) as u32
}

const fn zigzag64(n: i64) -> u64 {
    ((n << 1) ^ (n >> 63)) as u64
}

const fn unzigzag(n: u64) -> i64 {
    ((n >> 1) as i64) ^ -((n & 1) as i64)
}

/// Reads TCompactProtocol from a byte slice, with the allocation budget of
/// [`DECODE_MEMORY_PER_BYTE`](super::DECODE_MEMORY_PER_BYTE).
#[derive(Debug)]
pub struct CompactReader<'a> {
    buf: &'a [u8],
    pos: usize,
    depth: usize,
    budget: usize,
    last_fid: i16,
    fid_stack: Vec<i16>,
    pending_bool: Option<bool>,
}

impl<'a> CompactReader<'a> {
    /// A reader at the start of `buf`.
    pub fn new(buf: &'a [u8]) -> Self {
        Self {
            buf,
            pos: 0,
            depth: 0,
            budget: memory_budget(buf.len()),
            last_fid: 0,
            fid_stack: Vec::new(),
            pending_bool: None,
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

    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    /// ULEB128, at most 10 bytes, no bits beyond 64.
    fn varint(&mut self) -> Result<u64, DecodeError> {
        let mut out = 0u64;
        for i in 0..10 {
            let byte = self.u8()?;
            let bits = u64::from(byte & 0x7f);
            if i == 9 && bits > 1 {
                return Err(DecodeError::BadVarint);
            }
            out |= bits << (7 * i);
            if byte & 0x80 == 0 {
                return Ok(out);
            }
        }
        Err(DecodeError::BadVarint)
    }

    fn varint32(&mut self) -> Result<u32, DecodeError> {
        u32::try_from(self.varint()?).map_err(|_| DecodeError::BadVarint)
    }

    /// A varint length, checked against the bytes left (every element takes at least one byte).
    fn len(&mut self) -> Result<usize, DecodeError> {
        let len = usize::try_from(self.varint32()?).map_err(|_| DecodeError::BadVarint)?;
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

impl ProtoReader for CompactReader<'_> {
    fn read_message_begin(&mut self) -> Result<MessageHeader, DecodeError> {
        if self.u8()? != PROTOCOL_ID {
            return Err(DecodeError::BadHeader);
        }
        let byte = self.u8()?;
        if byte & VERSION_MASK != VERSION {
            return Err(DecodeError::BadHeader);
        }
        let kind = MessageType::from_code(byte >> TYPE_SHIFT)?;
        // Apache writes the sequence id as an unsigned varint32.
        let seq_id = self.varint32()? as i32;
        let name = self.read_string()?;
        Ok(MessageHeader { name, kind, seq_id })
    }

    fn read_struct_begin(&mut self) -> Result<(), DecodeError> {
        self.enter()?;
        self.fid_stack.push(self.last_fid);
        self.last_fid = 0;
        Ok(())
    }

    fn read_struct_end(&mut self) {
        self.last_fid = self.fid_stack.pop().unwrap_or(0);
        self.leave();
    }

    fn read_field_begin(&mut self) -> Result<Option<(TType, i16)>, DecodeError> {
        let byte = self.u8()?;
        if byte == 0 {
            return Ok(None);
        }
        let code = byte & 0x0f;
        let ttype = from_compact_code(code)?;
        let delta = byte >> 4;
        let id = if delta == 0 {
            i16::try_from(unzigzag(self.varint()?)).map_err(|_| DecodeError::BadFieldId)?
        } else {
            self.last_fid
                .checked_add(i16::from(delta))
                .ok_or(DecodeError::BadFieldId)?
        };
        self.last_fid = id;
        if ttype == TType::Bool {
            self.pending_bool = Some(code == CT_BOOL_TRUE);
        }
        Ok(Some((ttype, id)))
    }

    fn read_bool(&mut self) -> Result<bool, DecodeError> {
        if let Some(value) = self.pending_bool.take() {
            return Ok(value);
        }
        Ok(self.u8()? == CT_BOOL_TRUE)
    }

    fn read_i8(&mut self) -> Result<i8, DecodeError> {
        Ok(i8::from_le_bytes([self.u8()?]))
    }

    fn read_i16(&mut self) -> Result<i16, DecodeError> {
        i16::try_from(unzigzag(self.varint()?)).map_err(|_| DecodeError::BadVarint)
    }

    fn read_i32(&mut self) -> Result<i32, DecodeError> {
        i32::try_from(unzigzag(self.varint()?)).map_err(|_| DecodeError::BadVarint)
    }

    fn read_i64(&mut self) -> Result<i64, DecodeError> {
        Ok(unzigzag(self.varint()?))
    }

    fn read_double(&mut self) -> Result<f64, DecodeError> {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(self.take(8)?);
        Ok(f64::from_le_bytes(bytes))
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
        let byte = self.u8()?;
        let elem = from_compact_code(byte & 0x0f)?;
        let len = match byte >> 4 {
            15 => self.len()?,
            n => {
                let n = usize::from(n);
                if n > self.remaining() {
                    return Err(DecodeError::Eof);
                }
                n
            }
        };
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
        let len = self.len()?;
        let (key, value) = if len == 0 {
            (TType::Binary, TType::Binary)
        } else {
            let byte = self.u8()?;
            (
                from_compact_code(byte >> 4)?,
                from_compact_code(byte & 0x0f)?,
            )
        };
        self.enter()?;
        Ok((key, value, len))
    }

    fn read_map_end(&mut self) {
        self.leave();
    }
}

/// Writes TCompactProtocol.
#[derive(Debug, Default)]
pub struct CompactWriter {
    buf: Vec<u8>,
    last_fid: i16,
    fid_stack: Vec<i16>,
    pending_bool_field: Option<i16>,
}

impl CompactWriter {
    /// An empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    fn varint(&mut self, mut n: u64) {
        while n >= 0x80 {
            self.buf.push((n as u8) | 0x80);
            n >>= 7;
        }
        self.buf.push(n as u8);
    }

    fn field_header(&mut self, code: u8, id: i16) {
        match id.checked_sub(self.last_fid) {
            Some(delta @ 1..=15) => self.buf.push(((delta as u8) << 4) | code),
            _ => {
                self.buf.push(code);
                self.varint(u64::from(zigzag32(i32::from(id))));
            }
        }
        self.last_fid = id;
    }
}

impl ProtoWriter for CompactWriter {
    fn write_message_begin(&mut self, name: &str, kind: MessageType, seq_id: i32) {
        self.buf.push(PROTOCOL_ID);
        self.buf.push((kind.code() << TYPE_SHIFT) | VERSION);
        self.varint(u64::from(seq_id as u32));
        self.write_string(name);
    }

    fn write_struct_begin(&mut self) {
        self.fid_stack.push(self.last_fid);
        self.last_fid = 0;
    }

    fn write_struct_end(&mut self) {
        self.last_fid = self.fid_stack.pop().unwrap_or(0);
    }

    fn write_field_begin(&mut self, ttype: TType, id: i16) {
        if ttype == TType::Bool {
            // The value goes into the header; written by `write_bool`.
            self.pending_bool_field = Some(id);
        } else {
            self.field_header(compact_code(ttype), id);
        }
    }

    fn write_field_stop(&mut self) {
        self.buf.push(0);
    }

    fn write_bool(&mut self, value: bool) {
        let code = if value { CT_BOOL_TRUE } else { CT_BOOL_FALSE };
        match self.pending_bool_field.take() {
            Some(id) => self.field_header(code, id),
            None => self.buf.push(code),
        }
    }

    fn write_i8(&mut self, value: i8) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    fn write_i16(&mut self, value: i16) {
        self.varint(u64::from(zigzag32(i32::from(value))));
    }

    fn write_i32(&mut self, value: i32) {
        self.varint(u64::from(zigzag32(value)));
    }

    fn write_i64(&mut self, value: i64) {
        self.varint(zigzag64(value));
    }

    fn write_double(&mut self, value: f64) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    fn write_binary(&mut self, value: &[u8]) {
        self.varint(u64::from(wire_len(value.len()) as u32));
        self.buf.extend_from_slice(value);
    }

    fn write_list_begin(&mut self, elem: TType, len: usize) {
        let code = compact_code(elem);
        if len < 15 {
            self.buf.push(((len as u8) << 4) | code);
        } else {
            self.buf.push(0xf0 | code);
            self.varint(u64::from(wire_len(len) as u32));
        }
    }

    fn write_set_begin(&mut self, elem: TType, len: usize) {
        self.write_list_begin(elem, len);
    }

    fn write_map_begin(&mut self, key: TType, value: TType, len: usize) {
        self.varint(u64::from(wire_len(len) as u32));
        if len > 0 {
            self.buf
                .push((compact_code(key) << 4) | compact_code(value));
        }
    }

    fn into_bytes(self) -> Bytes {
        Bytes::from(self.buf)
    }
}
