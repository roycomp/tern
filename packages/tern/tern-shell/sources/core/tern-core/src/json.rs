// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A JSON reader of Tern's own (docs/decisions/0013-the-library.md, section 6): the services'
//! answers parsed into a small tree of [`Value`]s, for the library to pick its fields from.
//!
//! RFC 8259, strictly: one value with optional white space around it; objects, arrays,
//! strings (every escape, `\u` with surrogate pairs joined; a lone surrogate, a control
//! character or invalid UTF-8 is an error), numbers in JSON's grammar (kept as `f64`; whole
//! numbers up to 2^53 read back exactly with [`Value::as_i64`]), `true`, `false`, `null`.
//! Duplicate keys are kept as they come; [`Value::get`] gives the first.
//!
//! Limits, so no input makes it run long, recurse deeply or allocate much: the input's size
//! ([`Limits::max_bytes`]), the nesting ([`Limits::max_depth`], counted without recursion
//! past it) and the values in all ([`Limits::max_values`]). Every error is a [`Error`] with
//! the byte offset; nothing panics, whatever the input (tests below feed it truncated,
//! hostile and random bytes).

use std::fmt;

/// A JSON value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Value>),
    /// The members in their order, duplicates kept.
    Object(Vec<(String, Value)>),
}

/// The largest whole number an `f64` holds exactly.
const EXACT: f64 = 9_007_199_254_740_992.0;

impl Value {
    /// The member `key` of an object (the first of that name); none for anything else.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_) => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_) => None,
        }
    }

    /// A string that isn't empty once trimmed, trimmed.
    pub fn as_text(&self) -> Option<&str> {
        self.as_str().map(str::trim).filter(|s| !s.is_empty())
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            Value::Null
            | Value::Bool(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_) => None,
        }
    }

    /// A whole number held exactly (within ±2^53).
    pub fn as_i64(&self) -> Option<i64> {
        let n = self.as_f64()?;
        (n.fract() == 0.0 && n.abs() <= EXACT).then_some(n as i64)
    }

    /// A whole number from 0 to `u32::MAX`.
    pub fn as_u32(&self) -> Option<u32> {
        self.as_i64().and_then(|n| u32::try_from(n).ok())
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            Value::Null
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_) => None,
        }
    }

    /// An array's items; empty for anything else.
    pub fn items(&self) -> &[Value] {
        match self {
            Value::Array(a) => a,
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_) => &[],
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// The value as JSON text, compact (no white space), for a request's body: strings
    /// escaped as RFC 8259 asks (the quote, the backslash and the control characters; the
    /// rest as UTF-8), a whole number within ±2^53 without a fraction, any other number as
    /// Rust writes an `f64` (never an exponent; a value the reader made is never NaN nor
    /// infinite: `null` if one is).
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) if !n.is_finite() => out.push_str("null"),
            Value::Number(n) => match self.as_i64() {
                Some(i) => out.push_str(&i.to_string()),
                None => out.push_str(&n.to_string()),
            },
            Value::String(s) => write_string(s, out),
            Value::Array(items) => {
                out.push('[');
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write(out);
                }
                out.push(']');
            }
            Value::Object(members) => {
                out.push('{');
                for (i, (k, v)) in members.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_string(k, out);
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }

    /// An object's member `key` set to `value`: the first of that name replaced (the others
    /// of it taken out), else added at the end. Nothing for anything but an object.
    pub fn set(&mut self, key: &str, value: Value) {
        if let Value::Object(members) = self {
            match members.iter().position(|(k, _)| k == key) {
                Some(i) => {
                    members[i].1 = value;
                    let mut seen = 0;
                    members.retain(|(k, _)| {
                        if k != key {
                            return true;
                        }
                        seen += 1;
                        seen == 1
                    });
                }
                None => members.push((key.to_string(), value)),
            }
        }
    }

    /// An object's members named `key` taken out. Nothing for anything but an object.
    pub fn remove(&mut self, key: &str) {
        if let Value::Object(members) = self {
            members.retain(|(k, _)| k != key);
        }
    }
}

/// How much a parse takes at most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The input's length, in bytes.
    pub max_bytes: usize,
    /// Arrays and objects inside one another.
    pub max_depth: usize,
    /// Values in all (every array, object, string, number, literal).
    pub max_values: usize,
}

impl Default for Limits {
    /// 8 MiB, 64 deep, a million values: well above the services' answers.
    fn default() -> Limits {
        Limits {
            max_bytes: 8 << 20,
            max_depth: 64,
            max_values: 1_000_000,
        }
    }
}

/// Why the input isn't JSON this reader takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// Where, in bytes from the start.
    pub at: usize,
    pub kind: ErrorKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The input ended inside a value.
    Truncated,
    /// A byte that can't come here.
    Unexpected,
    /// A string's escape that isn't one, or a `\u` that isn't 4 hex digits.
    BadEscape,
    /// A lone or reversed UTF-16 surrogate in a `\u` escape.
    BadSurrogate,
    /// A control character in a string (it must be escaped).
    ControlCharacter,
    /// Bytes that aren't UTF-8.
    BadUtf8,
    /// A number outside JSON's grammar, or one `f64` can't hold (infinite).
    BadNumber,
    /// More after the value.
    TrailingData,
    TooLarge,
    TooDeep,
    TooManyValues,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.kind {
            ErrorKind::Truncated => "the input ends inside a value",
            ErrorKind::Unexpected => "an unexpected byte",
            ErrorKind::BadEscape => "a bad escape",
            ErrorKind::BadSurrogate => "a lone surrogate",
            ErrorKind::ControlCharacter => "a control character in a string",
            ErrorKind::BadUtf8 => "bytes that aren't UTF-8",
            ErrorKind::BadNumber => "a bad number",
            ErrorKind::TrailingData => "more after the value",
            ErrorKind::TooLarge => "too large",
            ErrorKind::TooDeep => "nested too deeply",
            ErrorKind::TooManyValues => "too many values",
        };
        write!(f, "JSON: {what} at byte {}", self.at)
    }
}

impl std::error::Error for Error {}

/// Parses `input` as one JSON value, within [`Limits::default`].
pub fn parse(input: &[u8]) -> Result<Value, Error> {
    parse_with(input, Limits::default())
}

/// Parses `input` as one JSON value, within `limits`.
pub fn parse_with(input: &[u8], limits: Limits) -> Result<Value, Error> {
    if input.len() > limits.max_bytes {
        return Err(Error {
            at: limits.max_bytes,
            kind: ErrorKind::TooLarge,
        });
    }
    let mut p = Parser {
        s: input,
        i: 0,
        values: 0,
        limits,
    };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i != p.s.len() {
        return Err(p.err(ErrorKind::TrailingData));
    }
    Ok(v)
}

/// An array or object being read: what it holds so far.
enum Open {
    Array(Vec<Value>),
    /// The members so far, and the key of the one being read.
    Object(Vec<(String, Value)>, String),
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    values: usize,
    limits: Limits,
}

impl Parser<'_> {
    fn err(&self, kind: ErrorKind) -> Error {
        Error { at: self.i, kind }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn ws(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.peek() {
            self.i += 1;
        }
    }

    fn count(&mut self) -> Result<(), Error> {
        self.values += 1;
        if self.values > self.limits.max_values {
            return Err(self.err(ErrorKind::TooManyValues));
        }
        Ok(())
    }

    /// One value, its nesting kept on a stack of its own (no recursion).
    fn value(&mut self) -> Result<Value, Error> {
        let mut stack: Vec<Open> = Vec::new();
        loop {
            // a value starts: a scalar, or an array or object opened
            self.ws();
            self.count()?;
            let mut done = match self.peek() {
                None => return Err(self.err(ErrorKind::Truncated)),
                Some(b'[') | Some(b'{') => {
                    if stack.len() >= self.limits.max_depth {
                        return Err(self.err(ErrorKind::TooDeep));
                    }
                    let array = self.peek() == Some(b'[');
                    self.i += 1;
                    self.ws();
                    let close = if array { b']' } else { b'}' };
                    if self.peek() == Some(close) {
                        self.i += 1;
                        if array {
                            Value::Array(Vec::new())
                        } else {
                            Value::Object(Vec::new())
                        }
                    } else if array {
                        stack.push(Open::Array(Vec::new()));
                        continue;
                    } else {
                        let key = self.key()?;
                        stack.push(Open::Object(Vec::new(), key));
                        continue;
                    }
                }
                Some(b'"') => Value::String(self.string()?),
                Some(b't') => self.literal(b"true", Value::Bool(true))?,
                Some(b'f') => self.literal(b"false", Value::Bool(false))?,
                Some(b'n') => self.literal(b"null", Value::Null)?,
                Some(b'-' | b'0'..=b'9') => Value::Number(self.number()?),
                Some(_) => return Err(self.err(ErrorKind::Unexpected)),
            };
            // the value is done: into what holds it, closing what it ends
            loop {
                let Some(top) = stack.last_mut() else {
                    return Ok(done);
                };
                self.ws();
                match top {
                    Open::Array(items) => {
                        items.push(done);
                        match self.peek() {
                            Some(b',') => {
                                self.i += 1;
                                break;
                            }
                            Some(b']') => self.i += 1,
                            None => return Err(self.err(ErrorKind::Truncated)),
                            Some(_) => return Err(self.err(ErrorKind::Unexpected)),
                        }
                    }
                    Open::Object(members, key) => {
                        members.push((std::mem::take(key), done));
                        match self.peek() {
                            Some(b',') => {
                                self.i += 1;
                                self.ws();
                                *key = self.key()?;
                                break;
                            }
                            Some(b'}') => self.i += 1,
                            None => return Err(self.err(ErrorKind::Truncated)),
                            Some(_) => return Err(self.err(ErrorKind::Unexpected)),
                        }
                    }
                }
                // closed
                done = match stack.pop() {
                    Some(Open::Array(items)) => Value::Array(items),
                    Some(Open::Object(members, _)) => Value::Object(members),
                    None => return Err(self.err(ErrorKind::Unexpected)),
                };
            }
        }
    }

    /// An object's key and its colon.
    fn key(&mut self) -> Result<String, Error> {
        match self.peek() {
            Some(b'"') => {}
            None => return Err(self.err(ErrorKind::Truncated)),
            Some(_) => return Err(self.err(ErrorKind::Unexpected)),
        }
        let key = self.string()?;
        self.ws();
        match self.peek() {
            Some(b':') => {
                self.i += 1;
                Ok(key)
            }
            None => Err(self.err(ErrorKind::Truncated)),
            Some(_) => Err(self.err(ErrorKind::Unexpected)),
        }
    }

    fn literal(&mut self, word: &[u8], v: Value) -> Result<Value, Error> {
        for &b in word {
            match self.peek() {
                Some(c) if c == b => self.i += 1,
                None => return Err(self.err(ErrorKind::Truncated)),
                Some(_) => return Err(self.err(ErrorKind::Unexpected)),
            }
        }
        Ok(v)
    }

    fn digits(&mut self) -> usize {
        let start = self.i;
        while let Some(b'0'..=b'9') = self.peek() {
            self.i += 1;
        }
        self.i - start
    }

    fn number(&mut self) -> Result<f64, Error> {
        let start = self.i;
        let bad = |p: &Parser<'_>| {
            if p.i >= p.s.len() {
                p.err(ErrorKind::Truncated)
            } else {
                p.err(ErrorKind::BadNumber)
            }
        };
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.i += 1;
                if let Some(b'0'..=b'9') = self.peek() {
                    return Err(self.err(ErrorKind::BadNumber));
                }
            }
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(bad(self)),
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            if self.digits() == 0 {
                return Err(bad(self));
            }
        }
        if let Some(b'e' | b'E') = self.peek() {
            self.i += 1;
            if let Some(b'+' | b'-') = self.peek() {
                self.i += 1;
            }
            if self.digits() == 0 {
                return Err(bad(self));
            }
        }
        // the bytes are JSON's number grammar: ASCII, which Rust's float parser takes
        let text = std::str::from_utf8(&self.s[start..self.i]).map_err(|_| Error {
            at: start,
            kind: ErrorKind::BadNumber,
        })?;
        match text.parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(n),
            _ => Err(Error {
                at: start,
                kind: ErrorKind::BadNumber,
            }),
        }
    }

    fn hex4(&mut self) -> Result<u32, Error> {
        let mut n = 0u32;
        for _ in 0..4 {
            let d = match self.peek() {
                None => return Err(self.err(ErrorKind::Truncated)),
                Some(c @ b'0'..=b'9') => c - b'0',
                Some(c @ b'a'..=b'f') => c - b'a' + 10,
                Some(c @ b'A'..=b'F') => c - b'A' + 10,
                Some(_) => return Err(self.err(ErrorKind::BadEscape)),
            };
            n = n * 16 + u32::from(d);
            self.i += 1;
        }
        Ok(n)
    }

    /// A string, from its opening quote past its closing one.
    fn string(&mut self) -> Result<String, Error> {
        let opened = self.i;
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            // the run of plain bytes up to a quote, a backslash or a control character
            let start = self.i;
            while let Some(b) = self.peek() {
                if b == b'"' || b == b'\\' || b < 0x20 {
                    break;
                }
                self.i += 1;
            }
            out.extend_from_slice(&self.s[start..self.i]);
            match self.peek() {
                None => return Err(self.err(ErrorKind::Truncated)),
                Some(b'"') => {
                    self.i += 1;
                    return String::from_utf8(out).map_err(|_| Error {
                        at: opened,
                        kind: ErrorKind::BadUtf8,
                    });
                }
                Some(b'\\') => {
                    self.i += 1;
                    let c = match self.peek() {
                        None => return Err(self.err(ErrorKind::Truncated)),
                        Some(b'"') => '"',
                        Some(b'\\') => '\\',
                        Some(b'/') => '/',
                        Some(b'b') => '\u{8}',
                        Some(b'f') => '\u{c}',
                        Some(b'n') => '\n',
                        Some(b'r') => '\r',
                        Some(b't') => '\t',
                        Some(b'u') => {
                            self.i += 1;
                            let at = self.i;
                            let hi = self.hex4()?;
                            let code = match hi {
                                0xD800..=0xDBFF => {
                                    // a high surrogate: its low one must follow
                                    let rest = &self.s[self.i..];
                                    if !rest.starts_with(b"\\u") {
                                        if rest.is_empty() || rest == b"\\" {
                                            return Err(self.err(ErrorKind::Truncated));
                                        }
                                        return Err(Error {
                                            at,
                                            kind: ErrorKind::BadSurrogate,
                                        });
                                    }
                                    self.i += 2;
                                    let lo = self.hex4()?;
                                    if !(0xDC00..=0xDFFF).contains(&lo) {
                                        return Err(Error {
                                            at,
                                            kind: ErrorKind::BadSurrogate,
                                        });
                                    }
                                    0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                                }
                                0xDC00..=0xDFFF => {
                                    return Err(Error {
                                        at,
                                        kind: ErrorKind::BadSurrogate,
                                    });
                                }
                                n => n,
                            };
                            let c = char::from_u32(code).ok_or(Error {
                                at,
                                kind: ErrorKind::BadSurrogate,
                            })?;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                            continue;
                        }
                        Some(_) => return Err(self.err(ErrorKind::BadEscape)),
                    };
                    self.i += 1;
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
                Some(_) => return Err(self.err(ErrorKind::ControlCharacter)),
            }
        }
    }
}

/// `s` as a JSON string, quoted and escaped.
fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests;
