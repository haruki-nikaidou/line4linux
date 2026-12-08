//! The dynamic Thrift value tree (docs/src/prepare/line-protocol.md §9.1).

use std::collections::BTreeMap;
use std::mem::size_of;

use bytes::Bytes;

use super::{
    BTREE_ENTRY_OVERHEAD, DecodeError, ProtoReader, ProtoWriter, TType, ThriftRead, ThriftWrite,
    charge_slots, prealloc,
};

/// A decoded Thrift value of any wire type.
///
/// Struct fields are keyed by field id; containers carry their element types, so every `Value`
/// encodes back to the same wire types. `Debug` prints contents: never log a `Value` that may
/// hold tokens or message bodies (AGENTS.md hard rule 4).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `bool`.
    Bool(bool),
    /// `byte`.
    I8(i8),
    /// `i16`.
    I16(i16),
    /// `i32` or an enum.
    I32(i32),
    /// `i64`.
    I64(i64),
    /// `double`.
    Double(f64),
    /// `string` or `binary`: raw bytes, UTF-8 checked only when asked ([`Value::as_str`]).
    /// E2EE chunks travel as binary inside `list<string>` fields
    /// (docs/src/prepare/line-protocol.md §1.4).
    Binary(Bytes),
    /// A struct, union or exception: fields by id. On the wire a later duplicate id wins.
    Struct(BTreeMap<i16, Value>),
    /// `list<T>`.
    List(ListValue),
    /// `set<T>` (kept in wire order, duplicates included).
    Set(ListValue),
    /// `map<K, V>`.
    Map(MapValue),
}

impl Value {
    /// Wire type of this value.
    pub fn ttype(&self) -> TType {
        match self {
            Value::Bool(_) => TType::Bool,
            Value::I8(_) => TType::I8,
            Value::I16(_) => TType::I16,
            Value::I32(_) => TType::I32,
            Value::I64(_) => TType::I64,
            Value::Double(_) => TType::Double,
            Value::Binary(_) => TType::Binary,
            Value::Struct(_) => TType::Struct,
            Value::List(_) => TType::List,
            Value::Set(_) => TType::Set,
            Value::Map(_) => TType::Map,
        }
    }

    /// The bytes as UTF-8 text, if this is binary holding valid UTF-8.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Binary(b) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }

    /// The raw bytes, if this is binary.
    pub fn as_bytes(&self) -> Option<&Bytes> {
        match self {
            Value::Binary(b) => Some(b),
            _ => None,
        }
    }

    /// The boolean, if this is a `bool`.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The number, if this is an `i32`.
    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Value::I32(n) => Some(*n),
            _ => None,
        }
    }

    /// The number, if this is an `i64`.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::I64(n) => Some(*n),
            _ => None,
        }
    }

    /// The fields, if this is a struct.
    pub fn as_struct(&self) -> Option<&BTreeMap<i16, Value>> {
        match self {
            Value::Struct(fields) => Some(fields),
            _ => None,
        }
    }

    /// Field `id`, if this is a struct that has it.
    pub fn field(&self, id: i16) -> Option<&Value> {
        self.as_struct().and_then(|fields| fields.get(&id))
    }
}

/// A list or set whose elements all have the declared element type.
#[derive(Debug, Clone, PartialEq)]
pub struct ListValue {
    elem: TType,
    items: Vec<Value>,
}

impl ListValue {
    /// A list of `items`, all of wire type `elem`.
    pub fn new(elem: TType, items: Vec<Value>) -> Result<Self, TypeMismatch> {
        check_all(elem, items.iter())?;
        Ok(Self { elem, items })
    }

    /// An empty list with element type `elem`.
    pub const fn empty(elem: TType) -> Self {
        Self {
            elem,
            items: Vec::new(),
        }
    }

    /// Element wire type.
    pub fn elem(&self) -> TType {
        self.elem
    }

    /// The elements.
    pub fn items(&self) -> &[Value] {
        &self.items
    }

    /// The elements, by value.
    pub fn into_items(self) -> Vec<Value> {
        self.items
    }
}

/// A map whose keys and values all have the declared types.
///
/// Equality ignores the declared types of empty maps: TCompactProtocol does not encode them,
/// so an empty map can only round-trip as "empty".
#[derive(Debug, Clone)]
pub struct MapValue {
    key: TType,
    value: TType,
    entries: Vec<(Value, Value)>,
}

impl MapValue {
    /// A map of `entries` (in wire order) with key type `key` and value type `value`.
    pub fn new(
        key: TType,
        value: TType,
        entries: Vec<(Value, Value)>,
    ) -> Result<Self, TypeMismatch> {
        check_all(key, entries.iter().map(|(k, _)| k))?;
        check_all(value, entries.iter().map(|(_, v)| v))?;
        Ok(Self {
            key,
            value,
            entries,
        })
    }

    /// An empty map with the given key and value types.
    pub const fn empty(key: TType, value: TType) -> Self {
        Self {
            key,
            value,
            entries: Vec::new(),
        }
    }

    /// Key wire type.
    pub fn key_type(&self) -> TType {
        self.key
    }

    /// Value wire type.
    pub fn value_type(&self) -> TType {
        self.value
    }

    /// The entries in wire order.
    pub fn entries(&self) -> &[(Value, Value)] {
        &self.entries
    }

    /// The entries, by value.
    pub fn into_entries(self) -> Vec<(Value, Value)> {
        self.entries
    }
}

impl PartialEq for MapValue {
    fn eq(&self, other: &Self) -> bool {
        if self.entries.is_empty() && other.entries.is_empty() {
            return true;
        }
        self.key == other.key && self.value == other.value && self.entries == other.entries
    }
}

/// A value had a different wire type than expected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("expected Thrift type {expected}, found {found}")]
pub struct TypeMismatch {
    /// The wire type that was required.
    pub expected: TType,
    /// The wire type that was found.
    pub found: TType,
}

fn check_all<'a>(
    expected: TType,
    values: impl Iterator<Item = &'a Value>,
) -> Result<(), TypeMismatch> {
    for v in values {
        let found = v.ttype();
        if found != expected {
            return Err(TypeMismatch { expected, found });
        }
    }
    Ok(())
}

fn read_items<R: ProtoReader>(
    reader: &mut R,
    elem: TType,
    len: usize,
) -> Result<Vec<Value>, DecodeError> {
    charge_slots(reader, len, size_of::<Value>())?;
    let mut items = Vec::with_capacity(prealloc(len));
    for _ in 0..len {
        items.push(Value::read(reader, elem)?);
    }
    Ok(items)
}

/// Reads a struct body into fields by id (later duplicates win).
pub(crate) fn read_fields<R: ProtoReader>(
    reader: &mut R,
) -> Result<BTreeMap<i16, Value>, DecodeError> {
    reader.read_struct_begin()?;
    let mut fields = BTreeMap::new();
    while let Some((ttype, id)) = reader.read_field_begin()? {
        reader.charge(size_of::<(i16, Value)>() + BTREE_ENTRY_OVERHEAD)?;
        fields.insert(id, Value::read(reader, ttype)?);
    }
    reader.read_struct_end();
    Ok(fields)
}

/// Writes fields as a struct body, in ascending id order, with exactly one STOP.
pub(crate) fn write_fields<W: ProtoWriter>(writer: &mut W, fields: &BTreeMap<i16, Value>) {
    writer.write_struct_begin();
    for (id, value) in fields {
        writer.write_field_begin(value.ttype(), *id);
        value.write(writer);
    }
    writer.write_field_stop();
    writer.write_struct_end();
}

/// Borrowed struct fields that encode as a struct (for dynamic calls).
pub(crate) struct FieldsRef<'a>(pub(crate) &'a BTreeMap<i16, Value>);

impl ThriftWrite for FieldsRef<'_> {
    fn ttype(&self) -> TType {
        TType::Struct
    }

    fn write<W: ProtoWriter>(&self, writer: &mut W) {
        write_fields(writer, self.0);
    }
}

impl ThriftRead for Value {
    fn accepts(_: TType) -> bool {
        true
    }

    fn read<R: ProtoReader>(reader: &mut R, ttype: TType) -> Result<Self, DecodeError> {
        Ok(match ttype {
            TType::Bool => Value::Bool(reader.read_bool()?),
            TType::I8 => Value::I8(reader.read_i8()?),
            TType::I16 => Value::I16(reader.read_i16()?),
            TType::I32 => Value::I32(reader.read_i32()?),
            TType::I64 => Value::I64(reader.read_i64()?),
            TType::Double => Value::Double(reader.read_double()?),
            TType::Binary => Value::Binary(Bytes::from(reader.read_binary()?)),
            TType::Struct => Value::Struct(read_fields(reader)?),
            TType::List => {
                let (elem, len) = reader.read_list_begin()?;
                let items = read_items(reader, elem, len)?;
                reader.read_list_end();
                Value::List(ListValue { elem, items })
            }
            TType::Set => {
                let (elem, len) = reader.read_set_begin()?;
                let items = read_items(reader, elem, len)?;
                reader.read_set_end();
                Value::Set(ListValue { elem, items })
            }
            TType::Map => {
                let (key, value, len) = reader.read_map_begin()?;
                charge_slots(reader, len, size_of::<(Value, Value)>())?;
                let mut entries = Vec::with_capacity(prealloc(len));
                for _ in 0..len {
                    let k = Value::read(reader, key)?;
                    let v = Value::read(reader, value)?;
                    entries.push((k, v));
                }
                reader.read_map_end();
                Value::Map(MapValue {
                    key,
                    value,
                    entries,
                })
            }
        })
    }

    fn from_value(value: &Value) -> Result<Self, DecodeError> {
        Ok(value.clone())
    }
}

impl ThriftWrite for Value {
    fn ttype(&self) -> TType {
        Value::ttype(self)
    }

    fn write<W: ProtoWriter>(&self, writer: &mut W) {
        match self {
            Value::Bool(b) => writer.write_bool(*b),
            Value::I8(n) => writer.write_i8(*n),
            Value::I16(n) => writer.write_i16(*n),
            Value::I32(n) => writer.write_i32(*n),
            Value::I64(n) => writer.write_i64(*n),
            Value::Double(n) => writer.write_double(*n),
            Value::Binary(b) => writer.write_binary(b),
            Value::Struct(fields) => write_fields(writer, fields),
            Value::List(list) => {
                writer.write_list_begin(list.elem, list.items.len());
                for item in &list.items {
                    item.write(writer);
                }
            }
            Value::Set(set) => {
                writer.write_set_begin(set.elem, set.items.len());
                for item in &set.items {
                    item.write(writer);
                }
            }
            Value::Map(map) => {
                writer.write_map_begin(map.key, map.value, map.entries.len());
                for (k, v) in &map.entries {
                    k.write(writer);
                    v.write(writer);
                }
            }
        }
    }
}
