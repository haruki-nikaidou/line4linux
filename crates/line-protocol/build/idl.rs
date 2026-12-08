//! Lenient Thrift IDL parser, shared by `build.rs` (code generator) and the `idl_diff` example
//! (`scripts/idl-diff`). Contract: docs/src/architecture/thrift.md.
//!
//! Lenient in the ways LINE's IDLs need (docs/src/prepare/line-protocol.md §9.1): a later
//! definition of a name replaces an earlier one, `_any` is a dynamic value, `required` /
//! `optional` and annotations are ignored, separators `,` / `;` are optional, and
//! `include` / `namespace` / `const` are skipped.

use std::collections::BTreeMap;

/// A field or container element type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Bool,
    Byte,
    I16,
    I32,
    I64,
    Double,
    String,
    Binary,
    /// `_any`: a dynamic value.
    Any,
    /// A struct, exception, enum or typedef name.
    Named(String),
    List(Box<Type>),
    Set(Box<Type>),
    Map(Box<Type>, Box<Type>),
}

impl Type {
    /// IDL spelling, for docs and diagnostics.
    pub fn idl(&self) -> String {
        match self {
            Type::Bool => "bool".into(),
            Type::Byte => "byte".into(),
            Type::I16 => "i16".into(),
            Type::I32 => "i32".into(),
            Type::I64 => "i64".into(),
            Type::Double => "double".into(),
            Type::String => "string".into(),
            Type::Binary => "binary".into(),
            Type::Any => "_any".into(),
            Type::Named(name) => name.clone(),
            Type::List(t) => format!("list<{}>", t.idl()),
            Type::Set(t) => format!("set<{}>", t.idl()),
            Type::Map(k, v) => format!("map<{}, {}>", k.idl(), v.idl()),
        }
    }

    fn rename(&mut self, renames: &BTreeMap<String, String>) {
        match self {
            Type::Named(name) => {
                if let Some(new) = renames.get(name) {
                    name.clone_from(new);
                }
            }
            Type::List(t) | Type::Set(t) => t.rename(renames),
            Type::Map(k, v) => {
                k.rename(renames);
                v.rename(renames);
            }
            _ => {}
        }
    }
}

/// A struct field, method argument or `throws` entry.
#[derive(Debug, Clone)]
pub struct Field {
    pub id: i16,
    pub name: String,
    pub ty: Type,
}

/// `struct`, `union` or `exception`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructKind {
    Struct,
    Union,
    Exception,
}

impl StructKind {
    pub fn keyword(self) -> &'static str {
        match self {
            StructKind::Struct => "struct",
            StructKind::Union => "union",
            StructKind::Exception => "exception",
        }
    }
}

/// Where a definition was read.
#[derive(Debug, Clone)]
pub struct Origin {
    pub file: String,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub kind: StructKind,
    pub fields: Vec<Field>,
    pub origin: Origin,
}

#[derive(Debug, Clone)]
pub struct EnumDef {
    /// `(name, value)` in declaration order.
    pub values: Vec<(String, i64)>,
    pub origin: Origin,
}

#[derive(Debug, Clone)]
pub struct Method {
    /// `None` for `void`.
    pub ret: Option<Type>,
    pub args: Vec<Field>,
    pub throws: Vec<Field>,
    pub origin: Origin,
}

/// Everything read from one or more IDL files.
#[derive(Debug, Default)]
pub struct Idl {
    pub structs: BTreeMap<String, StructDef>,
    pub enums: BTreeMap<String, EnumDef>,
    pub typedefs: BTreeMap<String, Type>,
    /// Service name → method name → method.
    pub services: BTreeMap<String, BTreeMap<String, Method>>,
}

impl Idl {
    /// Parses `src` (named `file` in diagnostics) and merges it in; later definitions win.
    pub fn parse(&mut self, file: &str, src: &str) -> Result<(), String> {
        let tokens = tokenize(src).map_err(|(line, msg)| format!("{file}:{line}: {msg}"))?;
        let mut p = Parser {
            tokens,
            pos: 0,
            file: file.to_owned(),
        };
        p.document(self).map_err(|msg| {
            let line = p.tokens.get(p.pos).map_or(0, |t| t.line);
            format!("{file}:{line}: {msg}")
        })
    }

    /// Renames type names (`old → new`) in definitions and references.
    pub fn apply_renames(&mut self, renames: &BTreeMap<String, String>) {
        fn rekey<T>(map: &mut BTreeMap<String, T>, renames: &BTreeMap<String, String>) {
            for (old, new) in renames {
                if let Some(v) = map.remove(old) {
                    map.insert(new.clone(), v);
                }
            }
        }
        rekey(&mut self.structs, renames);
        rekey(&mut self.enums, renames);
        rekey(&mut self.typedefs, renames);
        for def in self.structs.values_mut() {
            for f in &mut def.fields {
                f.ty.rename(renames);
            }
        }
        for ty in self.typedefs.values_mut() {
            ty.rename(renames);
        }
        for methods in self.services.values_mut() {
            for m in methods.values_mut() {
                if let Some(ret) = &mut m.ret {
                    ret.rename(renames);
                }
                for f in m.args.iter_mut().chain(m.throws.iter_mut()) {
                    f.ty.rename(renames);
                }
            }
        }
    }

    /// Follows typedefs until a non-typedef type.
    pub fn resolve(&self, ty: &Type) -> Type {
        let mut ty = ty.clone();
        for _ in 0..32 {
            match &ty {
                Type::Named(name) => match self.typedefs.get(name) {
                    Some(target) => ty = target.clone(),
                    None => return ty,
                },
                _ => return ty,
            }
        }
        ty
    }

    fn define_struct(&mut self, name: String, def: StructDef) {
        self.enums.remove(&name);
        self.typedefs.remove(&name);
        self.structs.insert(name, def);
    }

    fn define_enum(&mut self, name: String, def: EnumDef) {
        self.structs.remove(&name);
        self.typedefs.remove(&name);
        self.enums.insert(name, def);
    }

    fn define_typedef(&mut self, name: String, ty: Type) {
        self.structs.remove(&name);
        self.enums.remove(&name);
        self.typedefs.insert(name, ty);
    }
}

/// Parses a `renames.txt` / `allowlist.txt` style file: non-empty, non-`#` lines split on
/// whitespace.
pub fn parse_lines(src: &str) -> Vec<(usize, Vec<&str>)> {
    src.lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let line = line.split('#').next().unwrap_or("").trim();
            (!line.is_empty()).then(|| (i + 1, line.split_whitespace().collect()))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Int(i64),
    Str(String),
    Punct(char),
}

#[derive(Debug, Clone)]
struct Token {
    tok: Tok,
    line: usize,
}

fn tokenize(src: &str) -> Result<Vec<Token>, (usize, String)> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\n' => {
                line += 1;
                i += 1;
            }
            c if c.is_whitespace() => i += 1,
            '#' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    if chars[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
                i += 2;
            }
            '"' | '\'' => {
                let quote = c;
                let start = i + 1;
                i += 1;
                while i < chars.len() && chars[i] != quote {
                    if chars[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
                if i >= chars.len() {
                    return Err((line, "unterminated string".into()));
                }
                out.push(Token {
                    tok: Tok::Str(chars[start..i].iter().collect()),
                    line,
                });
                i += 1;
            }
            c if c.is_ascii_digit()
                || ((c == '-' || c == '+')
                    && chars.get(i + 1).is_some_and(char::is_ascii_digit)) =>
            {
                let start = i;
                i += 1;
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '.') {
                    i += 1;
                }
                let text: String = chars[start..i].iter().collect();
                let value = if let Some(hex) = text.strip_prefix("0x") {
                    i64::from_str_radix(hex, 16).ok()
                } else {
                    text.parse::<i64>().ok()
                };
                match value {
                    Some(v) => out.push(Token {
                        tok: Tok::Int(v),
                        line,
                    }),
                    // A double constant: only appears in skipped `const` values.
                    None => out.push(Token {
                        tok: Tok::Str(text),
                        line,
                    }),
                }
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len()
                    && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.')
                {
                    i += 1;
                }
                out.push(Token {
                    tok: Tok::Ident(chars[start..i].iter().collect()),
                    line,
                });
            }
            '{' | '}' | '(' | ')' | '<' | '>' | ',' | ';' | ':' | '=' | '[' | ']' | '*' => {
                out.push(Token {
                    tok: Tok::Punct(c),
                    line,
                });
                i += 1;
            }
            other => return Err((line, format!("unexpected character {other:?}"))),
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    file: String,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos).map(|t| &t.tok)
    }

    fn line(&self) -> usize {
        self.tokens.get(self.pos).map_or(0, |t| t.line)
    }

    fn next(&mut self) -> Result<Tok, String> {
        let tok = self
            .tokens
            .get(self.pos)
            .map(|t| t.tok.clone())
            .ok_or_else(|| "unexpected end of file".to_owned())?;
        self.pos += 1;
        Ok(tok)
    }

    fn is_punct(&self, c: char) -> bool {
        self.peek() == Some(&Tok::Punct(c))
    }

    fn eat_punct(&mut self, c: char) -> bool {
        let hit = self.is_punct(c);
        if hit {
            self.pos += 1;
        }
        hit
    }

    fn expect_punct(&mut self, c: char) -> Result<(), String> {
        match self.next()? {
            Tok::Punct(p) if p == c => Ok(()),
            other => Err(format!("expected `{c}`, found {other:?}")),
        }
    }

    fn ident(&mut self) -> Result<String, String> {
        match self.next()? {
            Tok::Ident(s) => Ok(s),
            other => Err(format!("expected a name, found {other:?}")),
        }
    }

    fn eat_separator(&mut self) {
        while self.eat_punct(',') || self.eat_punct(';') {}
    }

    /// Skips a balanced `( … )` annotation list, if present.
    fn skip_annotations(&mut self) -> Result<(), String> {
        if !self.is_punct('(') {
            return Ok(());
        }
        let mut depth = 0usize;
        loop {
            match self.next()? {
                Tok::Punct('(') => depth += 1,
                Tok::Punct(')') => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
    }

    /// Skips one constant value (scalar, `[ … ]` or `{ … }`).
    fn skip_const_value(&mut self) -> Result<(), String> {
        let (open, close) = match self.peek() {
            Some(Tok::Punct('[')) => ('[', ']'),
            Some(Tok::Punct('{')) => ('{', '}'),
            _ => {
                self.next()?;
                return Ok(());
            }
        };
        let mut depth = 0usize;
        loop {
            match self.next()? {
                Tok::Punct(c) if c == open => depth += 1,
                Tok::Punct(c) if c == close => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
    }

    fn origin(&self, line: usize) -> Origin {
        Origin {
            file: self.file.clone(),
            line,
        }
    }

    fn document(&mut self, idl: &mut Idl) -> Result<(), String> {
        while self.peek().is_some() {
            let line = self.line();
            let keyword = self.ident()?;
            match keyword.as_str() {
                "include" | "cpp_include" => {
                    self.next()?;
                }
                "namespace" => {
                    self.ident()?;
                    self.next()?;
                }
                "const" => {
                    self.ty()?;
                    self.ident()?;
                    self.expect_punct('=')?;
                    self.skip_const_value()?;
                }
                "typedef" => {
                    let ty = self.ty()?;
                    self.skip_annotations()?;
                    let name = self.ident()?;
                    self.skip_annotations()?;
                    idl.define_typedef(name, ty);
                }
                "enum" => {
                    let name = self.ident()?;
                    let values = self.enum_body()?;
                    self.skip_annotations()?;
                    idl.define_enum(
                        name,
                        EnumDef {
                            values,
                            origin: self.origin(line),
                        },
                    );
                }
                "struct" | "union" | "exception" => {
                    let kind = match keyword.as_str() {
                        "struct" => StructKind::Struct,
                        "union" => StructKind::Union,
                        _ => StructKind::Exception,
                    };
                    let name = self.ident()?;
                    if self.peek() == Some(&Tok::Ident("xsd_all".into())) {
                        self.pos += 1;
                    }
                    self.expect_punct('{')?;
                    let fields = self.fields('}')?;
                    self.skip_annotations()?;
                    idl.define_struct(
                        name,
                        StructDef {
                            kind,
                            fields,
                            origin: self.origin(line),
                        },
                    );
                }
                "service" => {
                    let name = self.ident()?;
                    if self.peek() == Some(&Tok::Ident("extends".into())) {
                        self.pos += 1;
                        self.ident()?;
                    }
                    self.expect_punct('{')?;
                    let methods = idl.services.entry(name).or_default();
                    while !self.eat_punct('}') {
                        let line = self.line();
                        let (name, method) = self.method(line)?;
                        methods.insert(name, method);
                    }
                    self.skip_annotations()?;
                }
                other => return Err(format!("unexpected `{other}` at top level")),
            }
            self.eat_separator();
        }
        Ok(())
    }

    fn enum_body(&mut self) -> Result<Vec<(String, i64)>, String> {
        self.expect_punct('{')?;
        let mut values = Vec::new();
        let mut next = 0i64;
        while !self.eat_punct('}') {
            let name = self.ident()?;
            let value = if self.eat_punct('=') {
                match self.next()? {
                    Tok::Int(v) => v,
                    other => return Err(format!("expected an enum value, found {other:?}")),
                }
            } else {
                next
            };
            next = value + 1;
            self.skip_annotations()?;
            self.eat_separator();
            // Duplicate names: last wins.
            values.retain(|(n, _): &(String, i64)| *n != name);
            values.push((name, value));
        }
        Ok(values)
    }

    fn fields(&mut self, close: char) -> Result<Vec<Field>, String> {
        let mut fields: Vec<Field> = Vec::new();
        while !self.eat_punct(close) {
            let id = match self.peek() {
                Some(Tok::Int(v)) => {
                    let v = *v;
                    self.pos += 1;
                    self.expect_punct(':')?;
                    i16::try_from(v).map_err(|_| format!("field id {v} out of range"))?
                }
                _ => return Err("field without an id".into()),
            };
            if matches!(self.peek(), Some(Tok::Ident(q)) if q == "required" || q == "optional") {
                self.pos += 1;
            }
            let ty = self.ty()?;
            let name = self.ident()?;
            if self.eat_punct('=') {
                self.skip_const_value()?;
            }
            self.skip_annotations()?;
            self.eat_separator();
            // Duplicate ids: last wins.
            fields.retain(|f| f.id != id);
            fields.push(Field { id, name, ty });
        }
        Ok(fields)
    }

    fn method(&mut self, line: usize) -> Result<(String, Method), String> {
        if self.peek() == Some(&Tok::Ident("oneway".into())) {
            self.pos += 1;
        }
        let ret = if self.peek() == Some(&Tok::Ident("void".into())) {
            self.pos += 1;
            None
        } else {
            Some(self.ty()?)
        };
        let name = self.ident()?;
        self.expect_punct('(')?;
        let args = self.fields(')')?;
        let throws = if self.peek() == Some(&Tok::Ident("throws".into())) {
            self.pos += 1;
            self.expect_punct('(')?;
            self.fields(')')?
        } else {
            Vec::new()
        };
        self.skip_annotations()?;
        self.eat_separator();
        Ok((
            name,
            Method {
                ret,
                args,
                throws,
                origin: self.origin(line),
            },
        ))
    }

    fn ty(&mut self) -> Result<Type, String> {
        let name = self.ident()?;
        let ty = match name.as_str() {
            "bool" => Type::Bool,
            "byte" | "i8" => Type::Byte,
            "i16" => Type::I16,
            "i32" => Type::I32,
            "i64" => Type::I64,
            "double" => Type::Double,
            "string" => Type::String,
            "binary" => Type::Binary,
            "_any" => Type::Any,
            "list" | "set" => {
                self.expect_punct('<')?;
                let elem = self.ty()?;
                self.expect_punct('>')?;
                if name == "list" {
                    Type::List(Box::new(elem))
                } else {
                    Type::Set(Box::new(elem))
                }
            }
            "map" => {
                self.expect_punct('<')?;
                let key = self.ty()?;
                self.expect_punct(',')?;
                let value = self.ty()?;
                self.expect_punct('>')?;
                Type::Map(Box::new(key), Box::new(value))
            }
            // `Module.Name` from an include: keep the last segment.
            other => Type::Named(other.rsplit('.').next().unwrap_or(other).to_owned()),
        };
        self.skip_annotations()?;
        Ok(ty)
    }
}
