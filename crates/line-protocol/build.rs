//! Generates the typed Thrift structs of `line_protocol::idl` from the curated IDL in `idl/`
//! (docs/src/prepare/line-api.md §7.3, docs/src/prepare/line-protocol.md §9.1).
//!
//! Input: `idl/*.thrift` (parsed leniently by `build/idl.rs`), `idl/renames.txt` (linejs name →
//! our name) and `idl/allowlist.txt` (MVP methods with their endpoint, plus extra types).
//! Output: `$OUT_DIR/idl.rs`, included by `src/idl.rs`. Only the reachable closure of the
//! allow-list is generated. Every field is `Option<T>`; enums are `#[repr(transparent)]` i32
//! newtypes with associated consts; each method gets `<Method>Args` (implementing `Method`) and
//! `<Method>Result` structs in a per-service module, and a row in `METHODS`.

#[path = "build/idl.rs"]
mod idl;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use idl::{Field, Idl, Method, Type};

/// One allow-listed method.
struct Allowed {
    service: String,
    method: String,
    endpoint: String,
}

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let idl_dir = Path::new(&manifest).join("idl");
    println!("cargo::rerun-if-changed=idl");
    println!("cargo::rerun-if-changed=build");

    let mut idl = Idl::default();
    let mut files: Vec<_> = std::fs::read_dir(&idl_dir)
        .expect("read idl/")
        .map(|e| e.expect("read idl/ entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "thrift"))
        .collect();
    files.sort();
    for path in &files {
        let src = std::fs::read_to_string(path).expect("read IDL file");
        let name = format!(
            "idl/{}",
            path.file_name().expect("file name").to_string_lossy()
        );
        if let Err(e) = idl.parse(&name, &src) {
            panic!("IDL parse error: {e}");
        }
    }

    let renames_src = std::fs::read_to_string(idl_dir.join("renames.txt")).expect("renames.txt");
    let renames: BTreeMap<String, String> = idl::parse_lines(&renames_src)
        .into_iter()
        .map(|(line, words)| match words.as_slice() {
            [from, to] => ((*from).to_owned(), (*to).to_owned()),
            _ => panic!("idl/renames.txt:{line}: expected `<linejs name> <our name>`"),
        })
        .collect();
    idl.apply_renames(&renames);

    let allow_src = std::fs::read_to_string(idl_dir.join("allowlist.txt")).expect("allowlist.txt");
    let mut allowed = Vec::new();
    let mut extra_types = Vec::new();
    for (line, words) in idl::parse_lines(&allow_src) {
        match words.as_slice() {
            ["method", qualified, endpoint] => {
                let (service, method) = qualified
                    .split_once('.')
                    .unwrap_or_else(|| panic!("idl/allowlist.txt:{line}: expected Service.method"));
                allowed.push(Allowed {
                    service: service.to_owned(),
                    method: method.to_owned(),
                    endpoint: (*endpoint).to_owned(),
                });
            }
            ["type", name] => extra_types.push((*name).to_owned()),
            _ => panic!("idl/allowlist.txt:{line}: expected `method S.m Endpoint` or `type Name`"),
        }
    }

    let code = Generator::new(&idl).generate(&allowed, &extra_types);
    let out = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("idl.rs");
    std::fs::write(out, code).expect("write generated idl.rs");
}

struct Generator<'a> {
    idl: &'a Idl,
    out: String,
}

/// Rust keywords that cannot be field names as written.
const KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "do", "dyn",
    "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl", "in", "let",
    "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref", "return",
    "static", "struct", "trait", "true", "try", "type", "typeof", "unsafe", "unsized", "use",
    "virtual", "where", "while", "yield",
];

fn snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_uppercase() {
            let prev = i.checked_sub(1).map(|j| chars[j]);
            let next = chars.get(i + 1);
            let boundary = match prev {
                Some(p) => {
                    p.is_lowercase()
                        || p.is_ascii_digit()
                        || (p.is_uppercase() && next.is_some_and(|n| n.is_lowercase()))
                }
                None => false,
            };
            if boundary && !out.ends_with('_') {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn field_ident(name: &str) -> String {
    let s = snake(name.trim_start_matches('_'));
    match s.as_str() {
        "self" | "super" | "crate" | "Self" => format!("{s}_"),
        _ if KEYWORDS.contains(&s.as_str()) => format!("r#{s}"),
        _ => s,
    }
}

fn pascal(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

impl<'a> Generator<'a> {
    fn new(idl: &'a Idl) -> Self {
        Self {
            idl,
            out: String::new(),
        }
    }

    fn method(&self, a: &Allowed) -> &'a Method {
        self.idl
            .services
            .get(&a.service)
            .and_then(|m| m.get(&a.method))
            .unwrap_or_else(|| panic!("allow-listed {}.{} is not in the IDL", a.service, a.method))
    }

    /// Adds every named type reachable from `ty` to `set`.
    fn reach(&self, ty: &Type, set: &mut BTreeSet<String>) {
        match self.idl.resolve(ty) {
            Type::Named(name) => {
                if !set.insert(name.clone()) {
                    return;
                }
                if let Some(def) = self.idl.structs.get(&name) {
                    for f in &def.fields {
                        self.reach(&f.ty, set);
                    }
                } else if !self.idl.enums.contains_key(&name) {
                    panic!("unknown IDL type `{name}`");
                }
            }
            Type::List(t) | Type::Set(t) => self.reach(&t, set),
            Type::Map(k, v) => {
                self.reach(&k, set);
                self.reach(&v, set);
            }
            _ => {}
        }
    }

    /// Rust type of an IDL type.
    fn rust(&self, ty: &Type) -> String {
        match self.idl.resolve(ty) {
            Type::Bool => "bool".into(),
            Type::Byte => "i8".into(),
            Type::I16 => "i16".into(),
            Type::I32 => "i32".into(),
            Type::I64 => "i64".into(),
            Type::Double => "f64".into(),
            Type::String => "String".into(),
            Type::Binary => "Bytes".into(),
            Type::Any => "Value".into(),
            Type::Named(name) => name,
            Type::List(t) => format!("Vec<{}>", self.elem(&t)),
            Type::Set(t) => format!("BTreeSet<{}>", self.ordered(&t)),
            Type::Map(k, v) => format!("BTreeMap<{}, {}>", self.ordered(&k), self.elem(&v)),
        }
    }

    /// Rust type of a container element (must have a fixed wire type).
    fn elem(&self, ty: &Type) -> String {
        if self.idl.resolve(ty) == Type::Any {
            panic!("`_any` inside a container is not supported");
        }
        self.rust(ty)
    }

    /// Rust type of a set element or map key (must be `Ord`).
    fn ordered(&self, ty: &Type) -> String {
        match self.idl.resolve(ty) {
            Type::Double | Type::Any | Type::List(_) | Type::Set(_) | Type::Map(..) => {
                panic!("`{}` cannot be a set element or map key", ty.idl())
            }
            Type::Named(name) if self.idl.structs.contains_key(&name) => {
                panic!("struct `{name}` cannot be a set element or map key")
            }
            _ => self.rust(ty),
        }
    }

    fn has_double(&self, ty: &Type, seen: &mut BTreeSet<String>) -> bool {
        match self.idl.resolve(ty) {
            Type::Double | Type::Any => true,
            Type::Named(name) => {
                if !seen.insert(name.clone()) {
                    return false;
                }
                self.idl
                    .structs
                    .get(&name)
                    .is_some_and(|d| d.fields.iter().any(|f| self.has_double(&f.ty, seen)))
            }
            Type::List(t) | Type::Set(t) => self.has_double(&t, seen),
            Type::Map(k, v) => self.has_double(&k, seen) || self.has_double(&v, seen),
            _ => false,
        }
    }

    fn generate(mut self, allowed: &[Allowed], extra_types: &[String]) -> String {
        let mut types = BTreeSet::new();
        for a in allowed {
            let m = self.method(a);
            for f in m.args.iter().chain(&m.throws) {
                self.reach(&f.ty, &mut types);
            }
            if let Some(ret) = &m.ret {
                self.reach(ret, &mut types);
            }
            if m.throws.is_empty() {
                panic!("{}.{} declares no exception", a.service, a.method);
            }
        }
        for name in extra_types {
            self.reach(&Type::Named(name.clone()), &mut types);
        }

        self.out.push_str(
            "// @generated by crates/line-protocol/build.rs from idl/*.thrift. Do not edit.\n\n\
             use std::collections::{BTreeMap, BTreeSet};\n\n\
             use bytes::Bytes;\n\n\
             use crate::endpoint::{DeclaredException, Endpoint};\n\
             use crate::thrift::{\n    DecodeError, ProtoReader, ProtoWriter, TType, ThriftRead, \
             ThriftType, ThriftWrite, TypeMismatch,\n    Value,\n};\n\n",
        );

        for name in &types {
            if let Some(def) = self.idl.enums.get(name) {
                self.enum_def(name, def);
            }
        }
        for name in &types {
            if let Some(def) = self.idl.structs.get(name) {
                let what = format!(
                    "Thrift {} `{name}` (`{}` line {}).",
                    def.kind.keyword(),
                    def.origin.file,
                    def.origin.line
                );
                let fields = def.fields.clone();
                self.struct_def(name, &what, &fields);
            }
        }

        // Per-service modules with args/result structs.
        let mut by_service: BTreeMap<&str, Vec<&Allowed>> = BTreeMap::new();
        for a in allowed {
            by_service.entry(&a.service).or_default().push(a);
        }
        for (service, methods) in &by_service {
            let module = snake(service);
            let _ = writeln!(
                self.out,
                "/// Args and result structs of `{service}`.\npub mod {module} {{\n    use super::*;\n"
            );
            for a in methods {
                self.method_defs(a);
            }
            self.out.push_str("}\n\n");
        }

        // Method table.
        self.out.push_str(
            "/// Every generated method with its endpoint and declared exception, in allow-list order.\n\
             pub const METHODS: &[super::MethodInfo] = &[\n",
        );
        for a in allowed {
            let m = self.method(a);
            let exception = self.exception_name(m);
            let _ = writeln!(
                self.out,
                "    super::MethodInfo {{\n        service: {:?},\n        name: {:?},\n        \
                 endpoint: Endpoint::{},\n        exception: DeclaredException::{exception},\n    }},",
                a.service, a.method, a.endpoint
            );
        }
        self.out.push_str("];\n");
        self.out
    }

    fn exception_name(&self, m: &Method) -> String {
        match self.idl.resolve(&m.throws[0].ty) {
            Type::Named(name) => name,
            other => panic!("exception type `{}` is not a struct", other.idl()),
        }
    }

    fn enum_def(&mut self, name: &str, def: &idl::EnumDef) {
        let o = &mut self.out;
        let _ = writeln!(
            o,
            "/// Thrift enum `{name}` (`{}` line {}): an `i32` on the wire. Unknown values decode \
             as is.\n#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]\n\
             #[repr(transparent)]\npub struct {name}(pub i32);\n\nimpl {name} {{",
            def.origin.file, def.origin.line
        );
        for (value_name, value) in &def.values {
            let value = i32::try_from(*value)
                .unwrap_or_else(|_| panic!("{name}::{value_name} = {value} is not an i32"));
            let _ = writeln!(
                o,
                "    /// `{value_name}` = {value}.\n    pub const {value_name}: Self = Self({value});"
            );
        }
        let _ = writeln!(
            o,
            "\n    /// Name of the constant with this value, if the value is known.\n    \
             pub const fn name(self) -> Option<&'static str> {{\n        match self.0 {{"
        );
        let mut done = BTreeSet::new();
        for (value_name, value) in &def.values {
            if done.insert(*value) {
                let _ = writeln!(o, "            {value} => Some({value_name:?}),");
            }
        }
        let _ = writeln!(
            o,
            "            _ => None,\n        }}\n    }}\n}}\n\n\
             impl std::fmt::Debug for {name} {{\n    \
             fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {{\n        \
             match self.name() {{\n            Some(n) => write!(f, \"{name}::{{n}}\"),\n            \
             None => write!(f, \"{name}({{}})\", self.0),\n        }}\n    }}\n}}\n\n\
             impl ThriftType for {name} {{\n    const TTYPE: TType = TType::I32;\n}}\n\n\
             impl ThriftRead for {name} {{\n    fn accepts(ttype: TType) -> bool {{\n        \
             ttype == TType::I32\n    }}\n\n    \
             fn read<R: ProtoReader>(reader: &mut R, _: TType) -> Result<Self, DecodeError> {{\n        \
             reader.read_i32().map(Self)\n    }}\n\n    \
             fn from_value(value: &Value) -> Result<Self, DecodeError> {{\n        \
             i32::from_value(value).map(Self)\n    }}\n}}\n\n\
             impl ThriftWrite for {name} {{\n    fn ttype(&self) -> TType {{\n        TType::I32\n    }}\n\n    \
             fn write<W: ProtoWriter>(&self, writer: &mut W) {{\n        writer.write_i32(self.0);\n    }}\n}}\n"
        );
    }

    /// A struct with every field optional, plus its codec impls. `indent` is applied by the
    /// caller's module nesting only in spirit: generated code is not formatted.
    fn struct_def(&mut self, name: &str, doc: &str, fields: &[Field]) {
        let mut seen = BTreeSet::new();
        let eq = if fields.iter().any(|f| self.has_double(&f.ty, &mut seen)) {
            ""
        } else {
            ", Eq"
        };
        let mut s = String::new();
        let _ = writeln!(
            s,
            "/// {doc}\n#[derive(Debug, Clone, PartialEq{eq}, Default)]\npub struct {name} {{"
        );
        let typed: Vec<(i16, String, String, String)> = fields
            .iter()
            .map(|f| (f.id, f.name.clone(), field_ident(&f.name), self.rust(&f.ty)))
            .collect();
        for (f, (id, idl_name, ident, rust)) in fields.iter().zip(&typed) {
            let _ = writeln!(
                s,
                "    /// Field {id}: `{idl_name}` (`{}`).\n    pub {ident}: Option<{rust}>,",
                f.ty.idl()
            );
        }
        s.push_str("}\n\n");

        let _ = writeln!(
            s,
            "impl ThriftType for {name} {{\n    const TTYPE: TType = TType::Struct;\n}}\n\n\
             impl ThriftRead for {name} {{\n    fn accepts(ttype: TType) -> bool {{\n        \
             ttype == TType::Struct\n    }}\n\n    \
             fn read<R: ProtoReader>(reader: &mut R, _: TType) -> Result<Self, DecodeError> {{"
        );
        if typed.is_empty() {
            s.push_str(
                "        reader.read_struct_begin()?;\n        \
                 while let Some((ttype, _)) = reader.read_field_begin()? {\n            \
                 reader.skip(ttype)?;\n        }\n        reader.read_struct_end();\n        \
                 Ok(Self::default())\n    }\n\n",
            );
        } else {
            s.push_str(
                "        let mut out = Self::default();\n        reader.read_struct_begin()?;\n        \
                 while let Some((ttype, id)) = reader.read_field_begin()? {\n            match id {\n",
            );
            for (id, _, ident, rust) in &typed {
                let _ = writeln!(
                    s,
                    "                {id} if <{rust} as ThriftRead>::accepts(ttype) => {{\n                    \
                     out.{ident} = Some(<{rust} as ThriftRead>::read(reader, ttype)?);\n                }}"
                );
            }
            s.push_str(
                "                _ => reader.skip(ttype)?,\n            }\n        }\n        \
                 reader.read_struct_end();\n        Ok(out)\n    }\n\n",
            );
        }
        let binding = if typed.is_empty() { "_" } else { "fields" };
        let _ = writeln!(
            s,
            "    fn from_value(value: &Value) -> Result<Self, DecodeError> {{\n        \
             let Some({binding}) = value.as_struct() else {{\n            \
             return Err(DecodeError::TypeMismatch(TypeMismatch {{\n                \
             expected: TType::Struct,\n                found: value.ttype(),\n            }}));\n        }};"
        );
        if typed.is_empty() {
            s.push_str("        Ok(Self::default())\n    }\n}\n\n");
        } else {
            s.push_str("        let mut out = Self::default();\n");
            for (id, _, ident, rust) in &typed {
                let _ = writeln!(
                    s,
                    "        if let Some(v) = fields.get(&{id})\n            \
                     && <{rust} as ThriftRead>::accepts(v.ttype())\n        {{\n            \
                     out.{ident} = Some(<{rust} as ThriftRead>::from_value(v)?);\n        }}"
                );
            }
            s.push_str("        Ok(out)\n    }\n}\n\n");
        }

        let _ = writeln!(
            s,
            "impl ThriftWrite for {name} {{\n    fn ttype(&self) -> TType {{\n        TType::Struct\n    }}\n\n    \
             fn write<W: ProtoWriter>(&self, writer: &mut W) {{\n        writer.write_struct_begin();"
        );
        for (id, _, ident, _) in &typed {
            let _ = writeln!(
                s,
                "        if let Some(v) = &self.{ident} {{\n            \
                 writer.write_field_begin(ThriftWrite::ttype(v), {id});\n            \
                 v.write(writer);\n        }}"
            );
        }
        s.push_str(
            "        writer.write_field_stop();\n        writer.write_struct_end();\n    }\n}\n\n",
        );
        self.out.push_str(&s);
    }

    fn method_defs(&mut self, a: &Allowed) {
        let m = self.method(a);
        let base = pascal(&a.method);
        let args = format!("{base}Args");
        let result = format!("{base}Result");
        let what = format!(
            "Arguments of `{}.{}` (`{}` line {}), sent on `Endpoint::{}`.",
            a.service, a.method, m.origin.file, m.origin.line, a.endpoint
        );
        self.struct_def(&args, &what, &m.args);

        let mut result_fields = Vec::new();
        if let Some(ret) = &m.ret {
            result_fields.push(Field {
                id: 0,
                name: "success".into(),
                ty: ret.clone(),
            });
        }
        result_fields.extend(m.throws.iter().cloned());
        let what = format!(
            "Result struct of `{}.{}`: `success` (field 0) or the declared exception.",
            a.service, a.method
        );
        self.struct_def(&result, &what, &result_fields);

        let success = m
            .ret
            .as_ref()
            .map_or_else(|| "()".to_owned(), |t| self.rust(t));
        let exception = self.exception_name(m);
        let _ = writeln!(
            self.out,
            "impl super::super::Method for {args} {{\n    const SERVICE: &'static str = {:?};\n    \
             const NAME: &'static str = {:?};\n    const ENDPOINT: Endpoint = Endpoint::{};\n    \
             type Success = {success};\n    type Exception = {exception};\n}}\n",
            a.service, a.method, a.endpoint
        );
    }
}
