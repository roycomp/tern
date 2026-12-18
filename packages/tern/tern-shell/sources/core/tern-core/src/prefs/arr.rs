// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The settings of the user's Radarr and Sonarr (docs/decisions/0015-requests-to-radarr-and-
//! sonarr.md): where each answers ([`ArrUrl`], [`super::TextRule::ArrUrl`]), its API key (a
//! secret, as the library's keys), the quality profile and root folder a title is added with
//! (by name, [`super::TextRule::Plain`]; empty: the instance's first), and whether it starts
//! searching at once. [`ArrPrefs`] is what the library's requests take; its `Debug` never
//! shows a key nor a URL past its host and port.

use std::net::{Ipv4Addr, Ipv6Addr};

/// An instance's URL is at most this long (as typed, trimmed).
pub const MAX_ARR_URL: usize = 200;
/// A quality profile's name or a root folder's path is at most this many characters.
pub const MAX_PLAIN: usize = 200;

/// Where a Radarr or a Sonarr answers: `http://` or `https://`, a host (a DNS name, an IPv4
/// address or an IPv6 one in brackets), a port (80 or 443 when none is typed), and a base
/// path (`/radarr`, or empty) its API is under.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ArrUrl {
    pub tls: bool,
    /// The host as typed (an IPv6 address without its brackets).
    pub host: String,
    pub port: u16,
    /// From `/`, with no trailing `/`; empty for none.
    pub base: String,
    /// Whether the port was typed.
    explicit_port: bool,
}

impl ArrUrl {
    /// The URL from a setting's text (trimmed); none for an empty one or one the rule doesn't
    /// take ([`arr_url_text`]).
    pub fn parse(v: &str) -> Option<ArrUrl> {
        let v = v.trim();
        if v.is_empty() || v.len() > MAX_ARR_URL || !v.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let lower = v.to_ascii_lowercase();
        let (tls, rest) = if lower.starts_with("https://") {
            (true, &v["https://".len()..])
        } else if lower.starts_with("http://") {
            (false, &v["http://".len()..])
        } else {
            return None;
        };
        if rest.contains(['?', '#', '@', '\\']) {
            return None;
        }
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
            let (addr, after) = inner.split_once(']')?;
            addr.parse::<Ipv6Addr>().ok()?;
            let port = match after {
                "" => None,
                p => Some(p.strip_prefix(':')?),
            };
            (addr, port)
        } else {
            let (h, p) = match authority.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (authority, None),
            };
            if !valid_host(h) {
                return None;
            }
            (h, p)
        };
        let port_number = match port {
            None => {
                if tls {
                    443
                } else {
                    80
                }
            }
            Some(p) => {
                if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                p.parse::<u16>().ok().filter(|n| *n > 0)?
            }
        };
        let base = path.strip_suffix('/').unwrap_or(path);
        if !base.is_empty() && !valid_base(base) {
            return None;
        }
        Some(ArrUrl {
            tls,
            host: host.to_string(),
            port: port_number,
            base: base.to_string(),
            explicit_port: port.is_some(),
        })
    }

    /// `host:port` as a `Host` header and a log name it (an IPv6 address in brackets; the
    /// port left out when it is the scheme's and wasn't typed).
    pub fn authority(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.explicit_port {
            format!("{host}:{}", self.port)
        } else {
            host
        }
    }

    /// Whether `other` is the same server: the same scheme, host (case aside) and port. A
    /// kept API key belongs to its server: one whose address leaves it is cleared
    /// ([`super::Prefs::set`]), never sent to the new one.
    pub fn same_server(&self, other: &ArrUrl) -> bool {
        self.tls == other.tls
            && self.port == other.port
            && self.host.eq_ignore_ascii_case(&other.host)
    }

    /// The URL as the setting keeps it: as typed less a trailing `/` (the scheme in lower
    /// case).
    pub fn text(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://{}{}", self.authority(), self.base)
    }
}

impl std::fmt::Debug for ArrUrl {
    /// The host and port only: never the base path (a URL is the user's).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ArrUrl({})", self.authority())
    }
}

/// Whether `h` is a DNS name (labels of `A-Z a-z 0-9 -`, 1 to 63 long, not starting or
/// ending with `-`; 253 at most in all) or an IPv4 address; a name of digits and dots only
/// must be an address.
fn valid_host(h: &str) -> bool {
    if h.is_empty() || h.len() > 253 {
        return false;
    }
    if h.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return h.parse::<Ipv4Addr>().is_ok();
    }
    h.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}

/// Whether `base` is a path of safe characters: from `/`, segments of `A-Z a-z 0-9 - . _ ~`,
/// none empty, `.` or `..`.
fn valid_base(base: &str) -> bool {
    let Some(rest) = base.strip_prefix('/') else {
        return false;
    };
    rest.split('/').all(|seg| {
        !seg.is_empty()
            && seg != "."
            && seg != ".."
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
    })
}

/// A URL setting's text as kept: empty (off), or the URL as typed less a trailing `/`
/// ([`ArrUrl::text`]); none for one the rule doesn't take.
pub fn arr_url_text(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() {
        return Some(String::new());
    }
    ArrUrl::parse(v).map(|u| u.text())
}

/// Whether `v` is plain text a setting takes (a quality profile's name, a root folder's
/// path): at most [`MAX_PLAIN`] characters, no control or format character (Unicode's `Cc`
/// and the format characters that hide text: `U+00AD`, `U+061C`, `U+180E`, `U+200B`-`U+200F`,
/// `U+202A`-`U+202E`, `U+2060`-`U+206F`, `U+FEFF`, `U+FFF9`-`U+FFFB`); empty for the
/// instance's first.
pub fn valid_plain(v: &str) -> bool {
    v.chars().count() <= MAX_PLAIN && !v.chars().any(|c| c.is_control() || format_char(c))
}

fn format_char(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}')
}

/// One instance's settings.
#[derive(Clone, PartialEq, Eq)]
pub struct ArrInstance {
    pub url: Option<ArrUrl>,
    pub api_key: Option<String>,
    /// The quality profile's name; empty: the instance's first.
    pub quality_profile: String,
    /// The root folder's path as the instance has it; empty: the instance's first.
    pub root_folder: String,
    /// Search for the title at once when it is added.
    pub search_on_add: bool,
}

impl ArrInstance {
    /// Its URL and key, when both are set.
    pub fn endpoint(&self) -> Option<(&ArrUrl, &str)> {
        Some((self.url.as_ref()?, self.api_key.as_deref()?))
    }
}

impl Default for ArrInstance {
    fn default() -> ArrInstance {
        ArrInstance {
            url: None,
            api_key: None,
            quality_profile: String::new(),
            root_folder: String::new(),
            search_on_add: true,
        }
    }
}

impl std::fmt::Debug for ArrInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArrInstance")
            .field("url", &self.url)
            .field(
                "api_key",
                &if self.api_key.is_some() {
                    "set"
                } else {
                    "not set"
                },
            )
            .field("quality_profile", &self.quality_profile.chars().count())
            .field("root_folder", &self.root_folder.chars().count())
            .field("search_on_add", &self.search_on_add)
            .finish()
    }
}

/// What the library's requests to Radarr (films) and Sonarr (shows) take.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArrPrefs {
    pub radarr: ArrInstance,
    pub sonarr: ArrInstance,
}
