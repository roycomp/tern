// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Tern's library (docs/decisions/0013-the-library.md), step 1: the library from names alone.
//!
//! - [`recognise`]: what a file is from its path in a place (a film, an episode, or unknown),
//!   by rules, pure functions;
//! - [`store`]: the box's SQLite database of places, files, what each was recognised as, and
//!   the user's state per file (resume point, watched, last played, play count), with the
//!   queries the UI's rows need;
//! - [`scan`]: a place walked through the core's read-only listing, compared with the store,
//!   and the differences written in batches;
//! - [`tmdb`]: matching to TMDB, its details and pictures (step 2), and [`pictures`]: the
//!   box's picture cache and decoding for a UI;
//! - [`mdblist`]: MDBList's ratings and its catalogue (step 3), and [`explore`]: Explore's
//!   lists (TMDB's popular films, the best rated in a window), fetched in the same rounds;
//! - [`introdb`]: IntroDB's open data, where episodes' title sequences and credits are
//!   (ADR-0022), kept on the box and looked up there;
//! - [`search`]: the library's half of a search, from an index in memory of the store's
//!   titles;
//! - [`versions`]: a film's versions told apart and ordered by their names (ADR-0018);
//! - [`arr`]: a title not in the library asked of the user's Radarr or Sonarr, over HTTP to
//!   the configured host only;
//! - `sqlite`: the binding to the system's SQLite, and `ff` (the Pi's build only): FFmpeg's
//!   TLS for HTTPS and its decoders for pictures; the crate's only `unsafe` (its binding
//!   modules).
//!
//! Nothing here writes to a share: media folders are only listed and `stat`ed through
//! `tern_core::readonly`, and the database's path is refused under the shares
//! (docs/tern-shell/architecture.md, "Read-only media" and "The library").

pub mod arr;
pub mod explore;
#[cfg(tern_hw)]
pub mod ff;
pub mod introdb;
pub mod mdblist;
pub mod pictures;
pub mod recognise;
pub mod scan;
pub mod search;
pub mod sqlite;
pub mod store;
pub mod subtitles;
pub mod tmdb;
pub mod versions;

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::PathBuf;

    /// A scratch database file under the system's temp folder, removed (with its WAL and
    /// shared-memory files) on drop.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(tag: &str) -> Scratch {
            let p = std::env::temp_dir()
                .join(format!("tern-library-{tag}-{}.sqlite", std::process::id()));
            let s = Scratch(p);
            s.remove();
            s
        }

        fn remove(&self) {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let mut p = self.0.clone().into_os_string();
                p.push(suffix);
                let _ = std::fs::remove_file(PathBuf::from(p));
            }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            self.remove();
        }
    }

    /// Whether SQLite is missing here, said once per test that needs it.
    pub fn no_sqlite() -> bool {
        if !crate::sqlite::available() {
            eprintln!("SQLite isn't linked on this machine: test skipped");
            return true;
        }
        false
    }
}
