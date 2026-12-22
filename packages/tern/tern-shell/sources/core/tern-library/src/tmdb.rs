// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! TMDB (docs/decisions/0013-the-library.md, step 2): matching what was recognised to TMDB's
//! titles, their details and pictures.
//!
//! - [`http`]: HTTPS to TMDB's, MDBList's and OpenSubtitles.com's hosts only, behind a [`http::Transport`] (a fake in
//!   tests; never a real request there);
//! - [`api`]: the requests (the key by its shape) and their answers read into the store's
//!   records, through `tern_core::json`;
//! - [`matcher`]: which search result a name is, never a guess;
//! - [`fetch`]: a round of matching and fetching, paced, stepping back while a file plays.

pub mod api;
pub mod fetch;
pub mod http;
pub mod matcher;

/// The image's CA bundle (LibreELEC's `ca-certificates`, linked into /run at boot).
pub const CA_FILE: &str = "/run/libreelec/cacert.pem";

/// The box's HTTPS to TMDB: FFmpeg's TLS, the certificates checked against `ca_file`; none
/// in a build without FFmpeg (this machine's), whose library asks nothing of TMDB.
pub fn box_transport(ca_file: &std::path::Path) -> Option<Box<dyn http::Transport>> {
    box_transport_within(ca_file, http::Limits::default())
}

/// [`box_transport`] within other limits.
pub fn box_transport_within(
    ca_file: &std::path::Path,
    limits: http::Limits,
) -> Option<Box<dyn http::Transport>> {
    #[cfg(tern_hw)]
    {
        let ca = ca_file.to_str()?;
        match crate::ff::Tls::new(ca) {
            Ok(tls) => Some(Box::new(http::Https::new(tls, limits))),
            Err(_) => None,
        }
    }
    #[cfg(not(tern_hw))]
    {
        let _ = (ca_file, limits);
        None
    }
}
