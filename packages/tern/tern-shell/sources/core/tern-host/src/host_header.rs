// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The `Host` check of the box's two small HTTP servers, the setup page's (`setup`) and
//! Radarr's and Sonarr's listener (`library::hook`): a request must name the address and
//! port its connection came to, as an IP literal (an IPv6 one in brackets), or, in HTTP/1.0
//! only, name none. A name in `Host` is refused, which keeps a web page that rebinds its
//! own DNS name to the box's address (DNS rebinding) from reading or posting to either: its
//! requests carry its name. Nothing is shared between the two servers but this function.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// Whether a request whose `Host` header is `host` (none: absent; more than one is the
/// caller's to refuse), of HTTP/1.0 (`http10`) or not, may be served on a connection that
/// came to `local`.
pub(crate) fn host_ok(host: Option<&str>, http10: bool, local: SocketAddr) -> bool {
    match host {
        None => http10,
        Some(h) => names(h.trim(), local),
    }
}

/// Whether `host` (`address[:port]`) is `local`'s address and port (80 when none is given).
fn names(host: &str, local: SocketAddr) -> bool {
    let (ip, port) = if let Some(rest) = host.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        (addr.parse::<Ipv6Addr>().ok().map(IpAddr::V6), after)
    } else {
        match host.find(':') {
            Some(i) => (
                host[..i].parse::<Ipv4Addr>().ok().map(IpAddr::V4),
                &host[i..],
            ),
            None => (host.parse::<Ipv4Addr>().ok().map(IpAddr::V4), ""),
        }
    };
    let port = match port {
        "" => Some(80),
        p => p
            .strip_prefix(':')
            .filter(|d| !d.is_empty() && d.len() <= 5 && d.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|d| d.parse::<u16>().ok()),
    };
    ip.is_some_and(|ip| ip.to_canonical() == local.ip().to_canonical())
        && port == Some(local.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_connection_s_own_address_and_port_pass() {
        let v4 = SocketAddr::from(([10, 20, 30, 40], 8377));
        let mapped: SocketAddr = "[::ffff:10.20.30.40]:8377".parse().expect("mapped");
        let v6: SocketAddr = "[fd00::20]:8376".parse().expect("v6");
        let port80 = SocketAddr::from(([10, 0, 0, 2], 80));
        for (host, http10, local, want) in [
            (Some("10.20.30.40:8377"), false, v4, true),
            (Some(" 10.20.30.40:8377 "), false, v4, true),
            (Some("10.20.30.40:8377"), false, mapped, true),
            (Some("[fd00::20]:8376"), false, v6, true),
            (Some("[FD00:0::20]:8376"), false, v6, true),
            (Some("10.0.0.2"), false, port80, true),
            (None, true, v4, true),
            (None, false, v4, false),
            (Some(""), true, v4, false),
            (Some("10.20.30.40"), false, v4, false),
            (Some("10.20.30.40:8376"), false, v4, false),
            (Some("10.20.30.41:8377"), false, v4, false),
            (Some("10.20.30.40:"), false, v4, false),
            (Some("10.20.30.40:+8377"), false, v4, false),
            (Some("10.20.30.40:08377"), false, v4, true),
            (Some("10.20.30.40:8377:1"), false, v4, false),
            (Some("evil.example.test:8377"), false, v4, false),
            (Some("tern.local:8377"), true, v4, false),
            (Some("[fd00::20]"), false, v6, false),
            (Some("[fd00::20:8376"), false, v6, false),
            (Some("fd00::20:8376"), false, v6, false),
            (Some("[fd00::20]8376"), false, v6, false),
        ] {
            assert_eq!(host_ok(host, http10, local), want, "{host:?} {local}");
        }
    }
}
