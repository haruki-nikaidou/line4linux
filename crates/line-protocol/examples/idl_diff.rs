//! Developer tool behind `scripts/idl-diff` (not shipped): compares the curated IDL in
//! `crates/line-protocol/idl/` with a (newer) linejs `packages/types/thrift.ts` and lists new
//! fields, new enum values and wire-type changes (docs/src/prepare/line-api.md §7.3 step 6).
//!
//! Usage: `cargo run -p line-protocol --example idl_diff -- [path/to/thrift.ts]`.
//! Exit status: 0 when nothing differs, 1 when differences were listed, 2 on errors.

#[allow(dead_code)]
#[path = "../build/idl.rs"]
mod idl;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use idl::{Field, Idl, Type};

const DEFAULT_THRIFT_TS: &str = "reference/evex-dev__linejs/packages/types/thrift.ts";

fn main() -> ExitCode {
    match run() {
        Ok(0) => {
            println!("no differences");
            ExitCode::SUCCESS
        }
        Ok(n) => {
            println!("{n} difference(s)");
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("idl-diff: {e}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<usize, String> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let idl_dir = manifest.join("idl");
    let thrift_ts = std::env::args().nth(1).map_or_else(
        || manifest.join("../..").join(DEFAULT_THRIFT_TS),
        PathBuf::from,
    );

    let mut ours = Idl::default();
    let mut files: Vec<_> = std::fs::read_dir(&idl_dir)
        .map_err(|e| format!("{}: {e}", idl_dir.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "thrift"))
        .collect();
    files.sort();
    for path in &files {
        let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        ours.parse(&path.display().to_string(), &src)?;
    }
    let renames_src = std::fs::read_to_string(idl_dir.join("renames.txt"))
        .map_err(|e| format!("renames.txt: {e}"))?;
    // our name → linejs name
    let upstream_name: BTreeMap<String, String> = idl::parse_lines(&renames_src)
        .into_iter()
        .filter_map(|(_, w)| match w.as_slice() {
            [from, to] => Some(((*to).to_owned(), (*from).to_owned())),
            _ => None,
        })
        .collect();

    let src = std::fs::read_to_string(&thrift_ts)
        .map_err(|e| format!("{}: {e} (pass the path to thrift.ts)", thrift_ts.display()))?;
    let upstream = parse_thrift_ts(&src)?;
    let find = |ours: &str| -> Option<(&str, &Js)> {
        if let Some((k, v)) = upstream.get_key_value(ours) {
            return Some((k.as_str(), v));
        }
        let alias = upstream_name.get(ours)?;
        upstream.get_key_value(alias).map(|(k, v)| (k.as_str(), v))
    };

    let mut diffs = 0;
    for (name, def) in &ours.structs {
        match find(name) {
            Some((up, Js::Arr(fields))) => {
                diffs += compare_fields(&ours, &upstream, name, up, &def.fields, fields);
            }
            Some((up, _)) => {
                println!("{name}: thrift.ts `{up}` is an enum, ours is a struct");
                diffs += 1;
            }
            None => println!("{name}: not in thrift.ts (provenance elsewhere; not compared)"),
        }
    }
    for (name, def) in &ours.enums {
        match find(name) {
            Some((up, Js::Obj(values))) => {
                for (value, value_name) in values {
                    let Ok(value) = value.parse::<i64>() else {
                        continue;
                    };
                    if !def.values.iter().any(|(_, v)| *v == value) {
                        let value_name = match value_name {
                            Js::Str(s) => s.as_str(),
                            _ => "?",
                        };
                        println!("{name} (`{up}`): new value {value_name} = {value}");
                        diffs += 1;
                    }
                }
            }
            Some((up, _)) => {
                println!("{name}: thrift.ts `{up}` is a struct, ours is an enum");
                diffs += 1;
            }
            None => println!("{name}: not in thrift.ts (provenance elsewhere; not compared)"),
        }
    }
    for (service, methods) in &ours.services {
        for (method, m) in methods {
            let args = format!("{method}_args");
            match upstream.get(&args) {
                Some(Js::Arr(fields)) => {
                    diffs += compare_fields(&ours, &upstream, &args, &args, &m.args, fields);
                }
                _ => println!("{service}.{method}: no `{args}` in thrift.ts (not compared)"),
            }
        }
    }
    Ok(diffs)
}

/// Wire type code of one of our types (enums are i32).
fn our_wire(idl: &Idl, ty: &Type) -> u8 {
    match idl.resolve(ty) {
        Type::Bool => 2,
        Type::Byte => 3,
        Type::Double => 4,
        Type::I16 => 6,
        Type::I32 => 8,
        Type::I64 => 10,
        Type::String | Type::Binary => 11,
        Type::Any => 0,
        Type::Named(name) if idl.enums.contains_key(&name) => 8,
        Type::Named(_) => 12,
        Type::Map(..) => 13,
        Type::Set(_) => 14,
        Type::List(_) => 15,
    }
}

/// Wire type code of a thrift.ts type reference (a type code or a type name).
fn upstream_ref_wire(upstream: &BTreeMap<String, Js>, r: &Js) -> u8 {
    match r {
        Js::Num(n) => u8::try_from(*n).unwrap_or(0),
        Js::Str(name) if name == "_any" => 0,
        Js::Str(name) => match upstream.get(name) {
            Some(Js::Obj(_)) => 8,
            Some(_) => 12,
            // A reference thrift.ts does not define (for example `UserStatus`): unknown.
            None => 0,
        },
        _ => 0,
    }
}

/// Wire type code of a thrift.ts field.
fn upstream_wire(upstream: &BTreeMap<String, Js>, field: &[(String, Js)]) -> u8 {
    let get = |k: &str| field.iter().find(|(key, _)| key == k).map(|(_, v)| v);
    if let Some(t) = get("type") {
        upstream_ref_wire(upstream, t)
    } else if let Some(s) = get("struct") {
        upstream_ref_wire(upstream, s)
    } else if get("map").is_some() {
        13
    } else if get("set").is_some() {
        14
    } else if get("list").is_some() {
        15
    } else {
        0
    }
}

fn compare_fields(
    idl: &Idl,
    upstream: &BTreeMap<String, Js>,
    ours_name: &str,
    up_name: &str,
    ours: &[Field],
    theirs: &[Js],
) -> usize {
    let mut diffs = 0;
    for f in theirs {
        let Js::Obj(field) = f else { continue };
        let get = |k: &str| field.iter().find(|(key, _)| key == k).map(|(_, v)| v);
        let Some(Js::Num(fid)) = get("fid") else {
            continue;
        };
        let name = match get("name") {
            Some(Js::Str(s)) => s.as_str(),
            _ => "?",
        };
        let wire = upstream_wire(upstream, field);
        match ours.iter().find(|o| i64::from(o.id) == *fid) {
            None => {
                println!("{ours_name} (`{up_name}`): new field {fid}: {name} (wire type {wire})");
                diffs += 1;
            }
            Some(o) => {
                let mine = our_wire(idl, &o.ty);
                if wire != 0 && mine != 0 && wire != mine {
                    println!(
                        "{ours_name} (`{up_name}`): field {fid} `{}` is `{}` (wire type {mine}), \
                         thrift.ts has `{name}` with wire type {wire}",
                        o.name,
                        o.ty.idl()
                    );
                    diffs += 1;
                }
            }
        }
    }
    diffs
}

/// A JavaScript literal value from thrift.ts.
#[derive(Debug)]
enum Js {
    Obj(Vec<(String, Js)>),
    Arr(Vec<Js>),
    Num(i64),
    Str(String),
    /// `true` / `false` (only the `binary: true` marker; its value is not needed).
    Bool,
}

/// Parses the `Thrift` object literal of linejs `packages/types/thrift.ts` into name → value.
fn parse_thrift_ts(src: &str) -> Result<BTreeMap<String, Js>, String> {
    let marker = "export const Thrift";
    let start = src
        .find(marker)
        .ok_or("no `export const Thrift` in thrift.ts")?;
    let open = src[start..]
        .find('{')
        .ok_or("no object after `export const Thrift`")?
        + start;
    let mut p = JsParser {
        chars: src[open..].chars().collect(),
        pos: 0,
    };
    match p.value()? {
        Js::Obj(entries) => Ok(entries.into_iter().collect()),
        _ => Err("`Thrift` is not an object".into()),
    }
}

struct JsParser {
    chars: Vec<char>,
    pos: usize,
}

impl JsParser {
    fn skip_ws(&mut self) {
        loop {
            while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
                self.pos += 1;
            }
            let rest = &self.chars[self.pos.min(self.chars.len())..];
            if rest.starts_with(&['/', '/']) {
                while self.pos < self.chars.len() && self.chars[self.pos] != '\n' {
                    self.pos += 1;
                }
            } else if rest.starts_with(&['/', '*']) {
                self.pos += 2;
                while self.pos + 1 < self.chars.len()
                    && !(self.chars[self.pos] == '*' && self.chars[self.pos + 1] == '/')
                {
                    self.pos += 1;
                }
                self.pos += 2;
            } else {
                return;
            }
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.chars.get(self.pos).copied()
    }

    fn expect(&mut self, c: char) -> Result<(), String> {
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("expected `{c}` at character {}", self.pos))
        }
    }

    fn string(&mut self) -> Result<String, String> {
        let quote = self.chars[self.pos];
        self.pos += 1;
        let mut out = String::new();
        while let Some(&c) = self.chars.get(self.pos) {
            self.pos += 1;
            match c {
                '\\' => {
                    if let Some(&escaped) = self.chars.get(self.pos) {
                        out.push(escaped);
                        self.pos += 1;
                    }
                }
                c if c == quote => return Ok(out),
                c => out.push(c),
            }
        }
        Err("unterminated string".into())
    }

    fn word(&mut self) -> String {
        let start = self.pos;
        while self.pos < self.chars.len()
            && (self.chars[self.pos].is_alphanumeric()
                || matches!(self.chars[self.pos], '_' | '$' | '-'))
        {
            self.pos += 1;
        }
        self.chars[start..self.pos].iter().collect()
    }

    fn key(&mut self) -> Result<String, String> {
        match self.peek() {
            Some('"' | '\'') => self.string(),
            Some(_) => Ok(self.word()),
            None => Err("unexpected end of thrift.ts".into()),
        }
    }

    fn value(&mut self) -> Result<Js, String> {
        match self.peek() {
            Some('{') => {
                self.pos += 1;
                let mut entries = Vec::new();
                while self.peek() != Some('}') {
                    let key = self.key()?;
                    self.expect(':')?;
                    entries.push((key, self.value()?));
                    if self.peek() == Some(',') {
                        self.pos += 1;
                    }
                }
                self.pos += 1;
                Ok(Js::Obj(entries))
            }
            Some('[') => {
                self.pos += 1;
                let mut items = Vec::new();
                while self.peek() != Some(']') {
                    items.push(self.value()?);
                    if self.peek() == Some(',') {
                        self.pos += 1;
                    }
                }
                self.pos += 1;
                Ok(Js::Arr(items))
            }
            Some('"' | '\'') => self.string().map(Js::Str),
            Some(_) => {
                let word = self.word();
                match word.as_str() {
                    "true" | "false" => Ok(Js::Bool),
                    "" => Err(format!("unexpected character at {}", self.pos)),
                    w => w
                        .parse::<i64>()
                        .map(Js::Num)
                        .map_err(|_| format!("unexpected `{w}` at character {}", self.pos)),
                }
            }
            None => Err("unexpected end of thrift.ts".into()),
        }
    }
}
