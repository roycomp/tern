// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The one form of the setup page that carries a file (a WireGuard config a phone has as a
//! `.conf`): `multipart/form-data` (RFC 7578), read as a browser writes it and no wider. The
//! body is in memory whole already (`super::MAX_BODY` at most); what isn't exactly such a
//! form is refused whole: no text before the first part or after the last, at most
//! [`MAX_PARTS`] parts, each with one `Content-Disposition: form-data` with a name no other
//! part has, no other header but `Content-Type` (not looked at), a head of [`MAX_PART_HEAD`]
//! bytes at most. A file's name is dropped as it is read: it is never kept, shown or logged.

use crate::ssh::Wiped;

/// Parts at most (the page's form has four).
const MAX_PARTS: usize = 8;
/// A part's head at most (a file's name is the long one).
const MAX_PART_HEAD: usize = 1024;
/// A boundary at most (RFC 2046).
const MAX_BOUNDARY: usize = 70;

/// The boundary of a `Content-Type` header's value, when it is `multipart/form-data` with one
/// this takes.
pub(crate) fn boundary(content_type: &str) -> Option<String> {
    let mut params = content_type.split(';').map(str::trim);
    if !params.next()?.eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    let mut found = None;
    for (name, value) in params.filter_map(|p| p.split_once('=')) {
        if name.eq_ignore_ascii_case("boundary") && found.replace(value).is_some() {
            return None;
        }
    }
    let b = found?;
    let b = b
        .strip_prefix('"')
        .and_then(|b| b.strip_suffix('"'))
        .unwrap_or(b);
    let fits = (1..=MAX_BOUNDARY).contains(&b.len())
        && b.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"'()+_,-./:=?".contains(&c));
    fits.then(|| b.to_string())
}

/// The form's parts by name, zeroed when dropped.
pub(crate) struct Parts(Vec<(String, Wiped)>);

impl Parts {
    pub(crate) fn parse(body: &[u8], boundary: &str) -> Option<Parts> {
        let delimiter = format!("\r\n--{boundary}");
        let delimiter = delimiter.as_bytes();
        // the first has no line's end before it
        let mut rest = body.strip_prefix(&delimiter[2..])?.strip_prefix(b"\r\n")?;
        let mut parts = Parts(Vec::new());
        loop {
            if parts.0.len() == MAX_PARTS {
                return None;
            }
            let window = &rest[..rest.len().min(MAX_PART_HEAD)];
            let head = find(window, b"\r\n\r\n")?;
            let name = part_name(std::str::from_utf8(&rest[..head]).ok()?)?;
            if parts.get(name).is_some() {
                return None;
            }
            let content = &rest[head + 4..];
            let end = find(content, delimiter)?;
            parts
                .0
                .push((name.to_string(), Wiped(content[..end].to_vec())));
            let after = &content[end + delimiter.len()..];
            match after.strip_prefix(b"\r\n") {
                Some(next) => rest = next,
                None => return matches!(after, b"--" | b"--\r\n").then_some(parts),
            }
        }
    }

    pub(crate) fn get(&self, name: &str) -> Option<&[u8]> {
        self.0
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.0.as_slice())
    }

    /// The part `name` as text, when it is.
    pub(crate) fn text(&self, name: &str) -> Option<&str> {
        std::str::from_utf8(self.get(name)?).ok()
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The name in a part's head.
fn part_name(head: &str) -> Option<&str> {
    let mut found = None;
    for line in head.split("\r\n") {
        let (header, value) = line.split_once(':')?;
        if header.eq_ignore_ascii_case("content-disposition") {
            if found.replace(form_data_name(value)?).is_some() {
                return None;
            }
        } else if !header.eq_ignore_ascii_case("content-type") {
            return None;
        }
    }
    found
}

/// `form-data; name="…"`, with or without `; filename="…"` (a `"` in either is `%22` as
/// browsers write it, so a quote always ends one).
fn form_data_name(value: &str) -> Option<&str> {
    let mut rest = value.trim().strip_prefix("form-data")?;
    let mut name = None;
    let mut file = false;
    while !rest.is_empty() {
        let (key, after) = rest.strip_prefix(';')?.trim_start().split_once("=\"")?;
        let (text, after) = after.split_once('"')?;
        match key {
            "name" if name.is_none() && !text.is_empty() => name = Some(text),
            "filename" if !file => file = true,
            _ => return None,
        }
        rest = after;
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORM: &str = "--XyZ\r\nContent-Disposition: form-data; name=\"code\"\r\n\r\n482916\r\n\
--XyZ\r\nContent-Disposition: form-data; name=\"config\"\r\n\r\na\r\nb\r\n--Xy\r\n\r\n\
--XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"wg; caf\u{e9} %22.conf\"\r\n\
Content-Type: application/octet-stream\r\n\r\n\r\n--XyZ--\r\n";

    #[test]
    fn a_browser_s_form_is_read_as_it_is() {
        let p = Parts::parse(FORM.as_bytes(), "XyZ").expect("form");
        assert_eq!(p.text("code"), Some("482916"));
        // lines' ends and what only looks like the boundary are the text's own
        assert_eq!(p.text("config"), Some("a\r\nb\r\n--Xy\r\n"));
        assert_eq!(p.get("file"), Some(&b""[..]), "no file picked");
        assert_eq!(p.get("filename"), None);
        // a file of any bytes is one, though not text
        let raw =
            b"--b\r\nContent-Disposition: form-data; name=\"file\"\r\n\r\n\xff\0\xfe\r\n--b--";
        let p = Parts::parse(raw, "b").expect("form");
        assert_eq!(p.get("file"), Some(&b"\xff\0\xfe"[..]));
        assert_eq!(p.text("file"), None);
    }

    #[test]
    fn a_boundary_is_taken_from_its_header_only_when_it_is_one() {
        for (value, want) in [
            (
                "multipart/form-data; boundary=----WebKitFormBoundaryAb12",
                Some("----WebKitFormBoundaryAb12"),
            ),
            ("Multipart/Form-Data; Boundary=\"a b\"", None),
            ("multipart/form-data;boundary=\"ab\"", Some("ab")),
            (
                "multipart/form-data; charset=utf-8; boundary=ab",
                Some("ab"),
            ),
            ("multipart/form-data", None),
            ("multipart/form-data; boundary=", None),
            ("multipart/form-data; boundary=\"\"", None),
            ("multipart/form-data; boundary=a; boundary=b", None),
            ("multipart/form-data; boundary=a\u{e9}", None),
            ("multipart/mixed; boundary=ab", None),
            ("application/x-www-form-urlencoded; boundary=ab", None),
            ("", None),
        ] {
            assert_eq!(boundary(value).as_deref(), want, "{value}");
        }
        let long = |n| format!("multipart/form-data; boundary={}", "b".repeat(n));
        assert!(boundary(&long(MAX_BOUNDARY)).is_some());
        assert!(boundary(&long(MAX_BOUNDARY + 1)).is_none());
    }

    #[test]
    fn what_isn_t_exactly_a_form_is_refused_whole() {
        let part = |head: &str| format!("--b\r\n{head}\r\n\r\nx\r\n--b--\r\n");
        let named = |n: &str| format!("Content-Disposition: form-data; name=\"{n}\"");
        assert!(Parts::parse(part(&named("a")).as_bytes(), "b").is_some());
        let many = |n: usize| {
            let mut s = String::new();
            for i in 0..n {
                s.push_str(&format!("--b\r\n{}\r\n\r\nx\r\n", named(&format!("p{i}"))));
            }
            s + "--b--"
        };
        assert!(Parts::parse(many(MAX_PARTS).as_bytes(), "b").is_some());
        let long_name = format!("{}; filename=\"{}\"", named("a"), "n".repeat(MAX_PART_HEAD));
        for bad in [
            String::new(),
            "--b".into(),
            "--b--".into(),
            "--b\r\n".into(),
            "--b\r\n\r\n".into(),
            // text before the first, after the last, no end, another boundary's
            format!("hello\r\n{}", part(&named("a"))),
            format!("{}more", part(&named("a"))),
            format!("--b\r\n{}\r\n\r\nx", named("a")),
            format!("--b\r\n{}\r\n\r\nx\r\n--b", named("a")),
            format!("--b\r\n{}\r\n\r\nx\r\n--bc--", named("a")),
            // a head cut short, or bare line feeds
            format!("--b\r\n{}\r\nx\r\n--b--", named("a")),
            format!("--b\n{}\n\nx\n--b--\n", named("a")),
            // names: none, empty, twice, unquoted, of another kind
            part("Content-Type: text/plain"),
            part("Content-Disposition: form-data"),
            part(&named("")),
            part("Content-Disposition: form-data; name=a"),
            part("Content-Disposition: form-data; name=\"a"),
            part("Content-Disposition: form-data; name=\"a\"; name=\"b\""),
            part("Content-Disposition: form-data; name=\"a\"; filename*=\"x\""),
            part("Content-Disposition: attachment; name=\"a\""),
            part(&format!("{}\r\n{}", named("a"), named("b"))),
            part(&format!(
                "{}\r\nContent-Transfer-Encoding: base64",
                named("a")
            )),
            part(&format!("{}\r\nno header", named("a"))),
            format!(
                "--b\r\n{n}\r\n\r\nx\r\n--b\r\n{n}\r\n\r\ny\r\n--b--",
                n = named("a")
            ),
            many(MAX_PARTS + 1),
            part(&long_name),
        ] {
            assert!(Parts::parse(bad.as_bytes(), "b").is_none(), "{bad:?}");
        }
        let mut bytes = part(&named("a")).into_bytes();
        bytes[45] = 0xff;
        assert!(
            Parts::parse(&bytes, "b").is_none(),
            "a head that isn't text"
        );
    }

    /// Cut or changed anywhere, a form gives a form or none, never a panic.
    #[test]
    fn a_damaged_form_never_panics() {
        let whole = FORM.as_bytes();
        for n in 0..whole.len() {
            let _ = Parts::parse(&whole[..n], "XyZ");
            for b in [0u8, b'\r', b'"', b'-', 0xff] {
                let mut m = whole.to_vec();
                m[n] = b;
                let _ = Parts::parse(&m, "XyZ");
            }
        }
    }
}
