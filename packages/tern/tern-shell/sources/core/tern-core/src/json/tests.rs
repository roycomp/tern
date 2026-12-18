// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;

fn ok(s: &str) -> Value {
    match parse(s.as_bytes()) {
        Ok(v) => v,
        Err(e) => panic!("{s:?}: {e}"),
    }
}

fn kind(s: &[u8]) -> ErrorKind {
    match parse(s) {
        Ok(v) => panic!("{:?} parsed as {v:?}", String::from_utf8_lossy(s)),
        Err(e) => e.kind,
    }
}

#[test]
fn values_of_every_kind() {
    assert_eq!(ok("null"), Value::Null);
    assert_eq!(ok(" true "), Value::Bool(true));
    assert_eq!(ok("false"), Value::Bool(false));
    assert_eq!(ok("0"), Value::Number(0.0));
    assert_eq!(ok("-12.5e2"), Value::Number(-1250.0));
    assert_eq!(ok("1E+2"), Value::Number(100.0));
    assert_eq!(ok("\"\""), Value::String(String::new()));
    assert_eq!(ok("[]"), Value::Array(Vec::new()));
    assert_eq!(ok("{}"), Value::Object(Vec::new()));
    let v = ok(
        r#" { "id": 680, "title" : "Paper Boat", "genres": [ {"id": 18, "name": "Drama"} ],
        "adult": false, "poster_path": null, "vote": 7.25, "nested": [[[]], {}] } "#,
    );
    assert_eq!(v.get("id").and_then(Value::as_i64), Some(680));
    assert_eq!(v.get("title").and_then(Value::as_str), Some("Paper Boat"));
    assert_eq!(v.get("adult").and_then(Value::as_bool), Some(false));
    assert!(v.get("poster_path").is_some_and(Value::is_null));
    assert_eq!(v.get("vote").and_then(Value::as_f64), Some(7.25));
    assert_eq!(v.get("vote").and_then(Value::as_i64), None);
    let g = v.get("genres").map(Value::items).unwrap_or_default();
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].get("name").and_then(Value::as_str), Some("Drama"));
    assert_eq!(v.get("missing"), None);
    assert_eq!(Value::Null.get("x"), None);
    assert!(Value::Null.items().is_empty());
    // duplicates kept, the first found
    let d = ok(r#"{"a":1,"a":2}"#);
    assert_eq!(d.get("a").and_then(Value::as_i64), Some(1));
    assert_eq!(ok("\"  x \"").as_text(), Some("x"));
    assert_eq!(ok("\"   \"").as_text(), None);
    assert_eq!(ok("4294967295").as_u32(), Some(u32::MAX));
    assert_eq!(ok("4294967296").as_u32(), None);
    assert_eq!(ok("9007199254740992").as_i64(), Some(9_007_199_254_740_992));
    assert_eq!(ok("9007199254740994").as_i64(), None);
    assert_eq!(ok("-1").as_u32(), None);
}

#[test]
fn strings_with_every_escape_and_surrogates() {
    assert_eq!(
        ok(r#""a\"b\\c\/d\b\f\n\r\t""#),
        Value::String("a\"b\\c/d\u{8}\u{c}\n\r\t".into())
    );
    assert_eq!(ok(r#""\u00e9\u00C9""#), Value::String("éÉ".into()));
    // a pair joined: U+1F600
    assert_eq!(ok(r#""\ud83d\ude00""#), Value::String("\u{1F600}".into()));
    // UTF-8 as it is
    assert_eq!(ok("\"Pâté 東京\""), Value::String("Pâté 東京".into()));
    assert_eq!(kind(br#""\ud83d""#), ErrorKind::BadSurrogate);
    assert_eq!(kind(br#""\ud83dx""#), ErrorKind::BadSurrogate);
    assert_eq!(kind(br#""\ude00""#), ErrorKind::BadSurrogate);
    assert_eq!(kind(br#""\ud83dA""#), ErrorKind::BadSurrogate);
    assert_eq!(kind(br#""\x""#), ErrorKind::BadEscape);
    assert_eq!(kind(br#""\u12g4""#), ErrorKind::BadEscape);
    assert_eq!(kind(b"\"a\nb\""), ErrorKind::ControlCharacter);
    assert_eq!(kind(b"\"\xff\""), ErrorKind::BadUtf8);
    assert_eq!(kind(b"\"\xc3\""), ErrorKind::BadUtf8);
    assert_eq!(kind(br#""\u00"#), ErrorKind::Truncated);
    assert_eq!(kind(br#""\ud83d\"#), ErrorKind::Truncated);
}

#[test]
fn numbers_in_json_grammar_only() {
    for bad in [
        "01", "-", "1.", ".5", "1e", "1e+", "+1", "0x10", "NaN", "Infinity", "-0.e1", "1.e3",
    ] {
        assert!(parse(bad.as_bytes()).is_err(), "{bad}");
    }
    assert_eq!(kind(b"1e400"), ErrorKind::BadNumber);
    assert_eq!(ok("-0"), Value::Number(-0.0));
    assert_eq!(ok("1e-400"), Value::Number(0.0));
}

#[test]
fn errors_with_their_place() {
    assert_eq!(kind(b""), ErrorKind::Truncated);
    assert_eq!(kind(b"   "), ErrorKind::Truncated);
    assert_eq!(kind(b"[1,]"), ErrorKind::Unexpected);
    assert_eq!(kind(b"[1 2]"), ErrorKind::Unexpected);
    assert_eq!(kind(b"{\"a\" 1}"), ErrorKind::Unexpected);
    assert_eq!(kind(b"{a:1}"), ErrorKind::Unexpected);
    assert_eq!(kind(b"{\"a\":1,}"), ErrorKind::Unexpected);
    assert_eq!(kind(b"tru"), ErrorKind::Truncated);
    assert_eq!(kind(b"trUe"), ErrorKind::Unexpected);
    assert_eq!(kind(b"1 2"), ErrorKind::TrailingData);
    assert_eq!(kind(b"{} x"), ErrorKind::TrailingData);
    let e = parse(b"[1, @]").err();
    assert_eq!(
        e,
        Some(Error {
            at: 4,
            kind: ErrorKind::Unexpected
        })
    );
    assert!(e.is_some_and(|e| e.to_string().contains("byte 4")));
}

#[test]
fn limits_hold() {
    let deep = "[".repeat(100_000);
    assert_eq!(kind(deep.as_bytes()), ErrorKind::TooDeep);
    let objs = "{\"a\":".repeat(100_000);
    assert_eq!(kind(objs.as_bytes()), ErrorKind::TooDeep);
    let ok64 = format!("{}{}", "[".repeat(64), "]".repeat(64));
    assert!(parse(ok64.as_bytes()).is_ok());
    let deep65 = format!("{}{}", "[".repeat(65), "]".repeat(65));
    assert_eq!(kind(deep65.as_bytes()), ErrorKind::TooDeep);
    let small = Limits {
        max_bytes: 10,
        max_depth: 4,
        max_values: 3,
    };
    assert_eq!(
        parse_with(b"[1,2,3,4,5,6]", small).map_err(|e| e.kind),
        Err(ErrorKind::TooLarge)
    );
    assert_eq!(
        parse_with(b"[1,2,3]", small).map_err(|e| e.kind),
        Err(ErrorKind::TooManyValues)
    );
    assert!(parse_with(b"[1,2]", small).is_ok());
}

/// Every prefix of a valid document fails (truncated) without a panic, and so does every
/// one-byte change of it, whatever it gives.
#[test]
fn truncated_and_mangled_inputs_never_panic() {
    let doc = br#"{"results":[{"id":12,"title":"Ten Lanterns","release_date":"1999-04-02","x":[1.5e3,-0,true,false,null,"\u00e9\ud83d\ude00\n"]}],"total":1}"#;
    assert!(parse(doc).is_ok());
    for n in 0..doc.len() {
        assert!(parse(&doc[..n]).is_err(), "prefix of {n}");
    }
    let hostile = [
        0u8, b'"', b'\\', b'[', b']', b'{', b'}', b',', b':', 0xff, 0x80, b'u', b'-',
    ];
    for i in 0..doc.len() {
        for &b in &hostile {
            let mut m = doc.to_vec();
            m[i] = b;
            let _ = parse(&m);
        }
    }
}

/// Random bytes and random JSON-ish soup: never a panic.
#[test]
fn random_inputs_never_panic() {
    let mut seed: u64 = 0x5eed_1234_abcd_0001;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let alphabet = b"{}[]\",:\\u0123456789abcdefABCDEF-+.eEtrufalsn \n\t\xc3\xa9\xff";
    for _ in 0..20_000 {
        let len = (next() % 64) as usize;
        let soup: Vec<u8> = (0..len)
            .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
            .collect();
        let _ = parse(&soup);
        let raw: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        let _ = parse(&raw);
    }
}

#[test]
fn written_text_reads_back_as_the_same_value() {
    let cases = [
        r#"{"a":1,"b":[true,false,null],"c":"x\"y\\z\n\t\u0001é","d":-2.5,"e":{}}"#,
        r#"[9007199254740992,-9007199254740992,0.1,1e300,-0,"",[]]"#,
        r#"{"title":"Ça va","year":1999,"images":[{"url":"/a.jpg"}]}"#,
    ];
    for c in cases {
        let v = ok(c);
        let text = v.to_text();
        assert_eq!(ok(&text), v, "{c} -> {text}");
    }
    assert_eq!(
        ok(r#"{ "a" : 1 , "b" : "c" }"#).to_text(),
        r#"{"a":1,"b":"c"}"#
    );
    assert_eq!(
        Value::String("\u{1f}".into()).to_text(),
        "\"\\u001f\"",
        "a control character as \\u"
    );
    assert_eq!(Value::Number(f64::NAN).to_text(), "null");
}

#[test]
fn set_replaces_the_first_member_and_drops_its_twins_and_remove_takes_all() {
    let mut v = ok(r#"{"id":0,"a":1,"id":5}"#);
    v.set("id", Value::Number(7.0));
    assert_eq!(v.to_text(), r#"{"id":7,"a":1}"#);
    v.set("new", Value::Bool(true));
    assert_eq!(v.to_text(), r#"{"id":7,"a":1,"new":true}"#);
    v.remove("id");
    assert_eq!(v.to_text(), r#"{"a":1,"new":true}"#);
    let mut a = ok("[1]");
    a.set("x", Value::Null);
    a.remove("x");
    assert_eq!(a.to_text(), "[1]", "not an object: nothing");
}
