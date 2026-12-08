//! [`ThriftRead`] / [`ThriftWrite`] for the Rust types generated fields use:
//! scalars, `String` (`string`), [`Bytes`] (`binary`), `Vec` (`list`), `BTreeSet` (`set`),
//! `BTreeMap` (`map`) and `()` (the success type of `void` methods).
//!
//! Container readers charge `len` element slots against the reader's memory budget before
//! allocating, and reserve at most [`prealloc`] slots up front.

use std::collections::{BTreeMap, BTreeSet};
use std::mem::size_of;

use bytes::Bytes;

use super::{
    BTREE_ENTRY_OVERHEAD, DecodeError, ProtoReader, ProtoWriter, TType, ThriftRead, ThriftType,
    ThriftWrite, TypeMismatch, Value, charge_slots, prealloc,
};

fn mismatch(expected: TType, value: &Value) -> DecodeError {
    DecodeError::TypeMismatch(TypeMismatch {
        expected,
        found: value.ttype(),
    })
}

macro_rules! scalar {
    ($ty:ty, $ttype:ident, $read:ident, $write:ident, $variant:ident) => {
        impl ThriftType for $ty {
            const TTYPE: TType = TType::$ttype;
        }

        impl ThriftRead for $ty {
            fn accepts(ttype: TType) -> bool {
                ttype == TType::$ttype
            }

            fn read<R: ProtoReader>(reader: &mut R, _: TType) -> Result<Self, DecodeError> {
                reader.$read()
            }

            fn from_value(value: &Value) -> Result<Self, DecodeError> {
                match value {
                    Value::$variant(v) => Ok(*v),
                    other => Err(mismatch(TType::$ttype, other)),
                }
            }
        }

        impl ThriftWrite for $ty {
            fn ttype(&self) -> TType {
                TType::$ttype
            }

            fn write<W: ProtoWriter>(&self, writer: &mut W) {
                writer.$write(*self);
            }
        }
    };
}

scalar!(bool, Bool, read_bool, write_bool, Bool);
scalar!(i8, I8, read_i8, write_i8, I8);
scalar!(i16, I16, read_i16, write_i16, I16);
scalar!(i32, I32, read_i32, write_i32, I32);
scalar!(i64, I64, read_i64, write_i64, I64);
scalar!(f64, Double, read_double, write_double, Double);

impl ThriftType for String {
    const TTYPE: TType = TType::Binary;
}

impl ThriftRead for String {
    fn accepts(ttype: TType) -> bool {
        ttype == TType::Binary
    }

    fn read<R: ProtoReader>(reader: &mut R, _: TType) -> Result<Self, DecodeError> {
        reader.read_string()
    }

    fn from_value(value: &Value) -> Result<Self, DecodeError> {
        match value {
            Value::Binary(b) => String::from_utf8(b.to_vec()).map_err(|_| DecodeError::InvalidUtf8),
            other => Err(mismatch(TType::Binary, other)),
        }
    }
}

impl ThriftWrite for String {
    fn ttype(&self) -> TType {
        TType::Binary
    }

    fn write<W: ProtoWriter>(&self, writer: &mut W) {
        writer.write_string(self);
    }
}

impl ThriftType for Bytes {
    const TTYPE: TType = TType::Binary;
}

impl ThriftRead for Bytes {
    fn accepts(ttype: TType) -> bool {
        ttype == TType::Binary
    }

    fn read<R: ProtoReader>(reader: &mut R, _: TType) -> Result<Self, DecodeError> {
        reader.read_binary().map(Bytes::from)
    }

    fn from_value(value: &Value) -> Result<Self, DecodeError> {
        match value {
            Value::Binary(b) => Ok(b.clone()),
            other => Err(mismatch(TType::Binary, other)),
        }
    }
}

impl ThriftWrite for Bytes {
    fn ttype(&self) -> TType {
        TType::Binary
    }

    fn write<W: ProtoWriter>(&self, writer: &mut W) {
        writer.write_binary(self);
    }
}

/// Checks a container's element type against the Rust element type.
fn check_elem<T: ThriftType>(found: TType) -> Result<(), DecodeError> {
    if found == T::TTYPE {
        Ok(())
    } else {
        Err(DecodeError::TypeMismatch(TypeMismatch {
            expected: T::TTYPE,
            found,
        }))
    }
}

impl<T: ThriftType> ThriftType for Vec<T> {
    const TTYPE: TType = TType::List;
}

impl<T: ThriftType + ThriftRead> ThriftRead for Vec<T> {
    fn accepts(ttype: TType) -> bool {
        ttype == TType::List
    }

    fn read<R: ProtoReader>(reader: &mut R, _: TType) -> Result<Self, DecodeError> {
        let (elem, len) = reader.read_list_begin()?;
        if len > 0 {
            check_elem::<T>(elem)?;
        }
        charge_slots(reader, len, size_of::<T>())?;
        let mut out = Vec::with_capacity(prealloc(len));
        for _ in 0..len {
            out.push(T::read(reader, elem)?);
        }
        reader.read_list_end();
        Ok(out)
    }

    fn from_value(value: &Value) -> Result<Self, DecodeError> {
        match value {
            Value::List(list) => list.items().iter().map(T::from_value).collect(),
            other => Err(mismatch(TType::List, other)),
        }
    }
}

impl<T: ThriftType + ThriftWrite> ThriftWrite for Vec<T> {
    fn ttype(&self) -> TType {
        TType::List
    }

    fn write<W: ProtoWriter>(&self, writer: &mut W) {
        writer.write_list_begin(T::TTYPE, self.len());
        for item in self {
            item.write(writer);
        }
    }
}

impl<T: ThriftType> ThriftType for BTreeSet<T> {
    const TTYPE: TType = TType::Set;
}

impl<T: ThriftType + ThriftRead + Ord> ThriftRead for BTreeSet<T> {
    fn accepts(ttype: TType) -> bool {
        ttype == TType::Set
    }

    fn read<R: ProtoReader>(reader: &mut R, _: TType) -> Result<Self, DecodeError> {
        let (elem, len) = reader.read_set_begin()?;
        if len > 0 {
            check_elem::<T>(elem)?;
        }
        charge_slots(reader, len, size_of::<T>() + BTREE_ENTRY_OVERHEAD)?;
        let mut out = BTreeSet::new();
        for _ in 0..len {
            out.insert(T::read(reader, elem)?);
        }
        reader.read_set_end();
        Ok(out)
    }

    fn from_value(value: &Value) -> Result<Self, DecodeError> {
        match value {
            Value::Set(set) => set.items().iter().map(T::from_value).collect(),
            other => Err(mismatch(TType::Set, other)),
        }
    }
}

impl<T: ThriftType + ThriftWrite> ThriftWrite for BTreeSet<T> {
    fn ttype(&self) -> TType {
        TType::Set
    }

    fn write<W: ProtoWriter>(&self, writer: &mut W) {
        writer.write_set_begin(T::TTYPE, self.len());
        for item in self {
            item.write(writer);
        }
    }
}

impl<K: ThriftType, V: ThriftType> ThriftType for BTreeMap<K, V> {
    const TTYPE: TType = TType::Map;
}

impl<K, V> ThriftRead for BTreeMap<K, V>
where
    K: ThriftType + ThriftRead + Ord,
    V: ThriftType + ThriftRead,
{
    fn accepts(ttype: TType) -> bool {
        ttype == TType::Map
    }

    fn read<R: ProtoReader>(reader: &mut R, _: TType) -> Result<Self, DecodeError> {
        let (key, value, len) = reader.read_map_begin()?;
        if len > 0 {
            check_elem::<K>(key)?;
            check_elem::<V>(value)?;
        }
        charge_slots(
            reader,
            len,
            size_of::<K>() + size_of::<V>() + BTREE_ENTRY_OVERHEAD,
        )?;
        let mut out = BTreeMap::new();
        for _ in 0..len {
            let k = K::read(reader, key)?;
            let v = V::read(reader, value)?;
            out.insert(k, v);
        }
        reader.read_map_end();
        Ok(out)
    }

    fn from_value(value: &Value) -> Result<Self, DecodeError> {
        match value {
            Value::Map(map) => map
                .entries()
                .iter()
                .map(|(k, v)| Ok((K::from_value(k)?, V::from_value(v)?)))
                .collect(),
            other => Err(mismatch(TType::Map, other)),
        }
    }
}

impl<K, V> ThriftWrite for BTreeMap<K, V>
where
    K: ThriftType + ThriftWrite,
    V: ThriftType + ThriftWrite,
{
    fn ttype(&self) -> TType {
        TType::Map
    }

    fn write<W: ProtoWriter>(&self, writer: &mut W) {
        writer.write_map_begin(K::TTYPE, V::TTYPE, self.len());
        for (k, v) in self {
            k.write(writer);
            v.write(writer);
        }
    }
}

/// The success type of `void` methods. Reading accepts and skips any value; writing produces
/// an empty struct. Answer void methods with [`Reply::Void`](super::Reply::Void).
impl ThriftRead for () {
    fn accepts(_: TType) -> bool {
        true
    }

    fn read<R: ProtoReader>(reader: &mut R, ttype: TType) -> Result<Self, DecodeError> {
        reader.skip(ttype)
    }

    fn from_value(_: &Value) -> Result<Self, DecodeError> {
        Ok(())
    }
}

impl ThriftWrite for () {
    fn ttype(&self) -> TType {
        TType::Struct
    }

    fn write<W: ProtoWriter>(&self, writer: &mut W) {
        writer.write_struct_begin();
        writer.write_field_stop();
        writer.write_struct_end();
    }
}
