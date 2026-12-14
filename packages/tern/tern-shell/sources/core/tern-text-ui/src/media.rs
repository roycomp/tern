// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The file list's words for browsing: the places' names, and what the list says when a
//! folder can't be listed. The places, the listings and their failures are the core's
//! (`tern_api::browse`, listed on tern-host's lister threads), as data: the words are here.

use tern_api::browse::{ListError, ListErrorKind, RootKind};
use tern_api::playback::{Failure, FailureKind, Refusal};

/// A place's name, in the top list and at the head of a folder's title ("Network share ›
/// Films").
pub fn place_label(kind: RootKind) -> &'static str {
    match kind {
        RootKind::Shares => "Network share",
        RootKind::Videos => "Videos",
        RootKind::Usb => "USB drives",
    }
}

/// What the list shows instead of rows when a folder can't be listed; `own_folder`: the
/// folder is a place's own. A place whose folder isn't there (no share set up, no USB drive
/// plugged in), or the shares' folder with no share in it, is "Not set up"; anything else is
/// "Not available", with why.
pub fn failure_notice(e: &ListError, own_folder: bool) -> String {
    let why = match e.kind {
        ListErrorKind::NoShares => return "Not set up".to_string(),
        ListErrorKind::NotFound if own_folder => return "Not set up".to_string(),
        ListErrorKind::NotFound => ": the folder doesn't exist".to_string(),
        ListErrorKind::NotMounted => " (the share isn't mounted)".to_string(),
        ListErrorKind::TimedOut { after } => format!(" (no answer within {} s)", after.as_secs()),
        ListErrorKind::StillWaiting => " (its last listing still has no answer)".to_string(),
        ListErrorKind::Busy { waiting } => {
            format!(" ({waiting} listings still wait for an answer)")
        }
        ListErrorKind::NoThread { errno } => {
            format!(" (no thread to list it: {})", system_words(errno))
        }
        ListErrorKind::Backlog => " (too much asked at once; try again)".to_string(),
        // as the system words its number
        ListErrorKind::Unreachable { .. }
        | ListErrorKind::Permission { .. }
        | ListErrorKind::NotADirectory
        | ListErrorKind::Other { .. } => match e.kind.errno() {
            Some(errno) => format!(": {}", system_words(errno)),
            None => String::new(),
        },
    };
    format!("Not available{why}")
}

/// Why the core didn't open a file, in words (the overlay says "Could not play <name>:
/// <this>").
pub fn playback_refusal(r: Refusal) -> &'static str {
    match r {
        Refusal::Busy => "the player is busy; try again",
        Refusal::Backlog => "too much asked at once; try again",
        Refusal::NoPlayer => "no player",
        Refusal::InUse => "it is open already",
        Refusal::NotCurrent => "it was asked for too late",
        // track refusals: an open is never refused so
        Refusal::NoSuchTrack => "no such track",
        Refusal::NotPlayable => "it can't play here",
    }
}

/// Why a file couldn't be played, in words, for a failure the player's status doesn't word
/// (the overlay says "Could not play <name>: <this>").
pub fn playback_failure(f: Failure) -> String {
    let what = match f.kind {
        FailureKind::NotFound => "the file isn't there",
        FailureKind::Unreadable => "the file can't be read",
        FailureKind::NotMedia => "not a video file Tern can read",
        FailureKind::NoVideo => "the file has no video",
        FailureKind::VideoUnsupported => "its video format isn't one Tern can play",
        FailureKind::ModeRefused => "the TV refused its mode",
        FailureKind::AudioSink => "the audio output failed",
        FailureKind::Decoder => "the video decoder failed",
        FailureKind::Display => "the display failed",
        FailureKind::Stalled => "no picture came",
        FailureKind::LeftBehind => "the player got stuck (Tern needs a restart)",
        FailureKind::NoDisplay => "no display yet (is the TV on and connected to HDMI0?)",
        FailureKind::NoPlayer => "no player",
        FailureKind::Internal => "Tern failed",
    };
    match f.errno {
        Some(errno) => format!("{what} ({})", std::io::Error::from_raw_os_error(errno)),
        None => what.to_string(),
    }
}

/// What the list says, after its keys, of a folder the core cut at its cap, `shown` being
/// the entries it holds (no "first": a cut listing is whatever the file system gave first).
pub fn truncated_note(shown: usize) -> String {
    format!("only {shown} shown")
}

/// The system's words for an error number, as Rust gives them ("Permission denied (os error
/// 13)").
fn system_words(errno: i32) -> String {
    std::io::Error::from_raw_os_error(errno).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tern_api::browse::Place;

    /// Linux's errno values (asm-generic/errno*.h; tern-text-ui has no libc).
    const EPERM: i32 = 1;
    const EIO: i32 = 5;
    const EAGAIN: i32 = 11;
    const EACCES: i32 = 13;
    const ETIMEDOUT: i32 = 110;
    const EHOSTUNREACH: i32 = 113;

    #[test]
    fn every_failure_is_worded_as_the_list_said_it() {
        let at = |kind| ListError {
            place: Place::Share,
            kind,
        };
        let said = |kind| failure_notice(&at(kind), false);
        let k = ListErrorKind::NotFound;
        assert_eq!(failure_notice(&at(k), true), "Not set up");
        assert_eq!(said(k), "Not available: the folder doesn't exist");
        for own in [false, true] {
            assert_eq!(
                failure_notice(&at(ListErrorKind::NoShares), own),
                "Not set up"
            );
        }
        let cases = [
            (
                ListErrorKind::NotMounted,
                "Not available (the share isn't mounted)",
            ),
            (
                ListErrorKind::TimedOut {
                    after: Duration::from_secs(10),
                },
                "Not available (no answer within 10 s)",
            ),
            (
                ListErrorKind::StillWaiting,
                "Not available (its last listing still has no answer)",
            ),
            (
                ListErrorKind::Busy { waiting: 4 },
                "Not available (4 listings still wait for an answer)",
            ),
            (
                ListErrorKind::Backlog,
                "Not available (too much asked at once; try again)",
            ),
            (
                ListErrorKind::NoThread { errno: EAGAIN },
                "Not available (no thread to list it: Resource temporarily unavailable (os error \
                 11))",
            ),
            (
                ListErrorKind::Permission { errno: EACCES },
                "Not available: Permission denied (os error 13)",
            ),
            (
                ListErrorKind::Permission { errno: EPERM },
                "Not available: Operation not permitted (os error 1)",
            ),
            (
                ListErrorKind::NotADirectory,
                "Not available: Not a directory (os error 20)",
            ),
            (
                ListErrorKind::Unreachable { errno: ETIMEDOUT },
                "Not available: Connection timed out (os error 110)",
            ),
            (
                ListErrorKind::Unreachable {
                    errno: EHOSTUNREACH,
                },
                "Not available: No route to host (os error 113)",
            ),
            (
                ListErrorKind::Other { errno: EIO },
                "Not available: Input/output error (os error 5)",
            ),
        ];
        for (kind, words) in cases {
            assert_eq!(said(kind), words, "{kind:?}");
            // the same at a place's own folder: only a missing one is "Not set up"
            assert_eq!(failure_notice(&at(kind), true), words, "{kind:?}");
        }
    }

    #[test]
    fn the_places_names() {
        assert_eq!(place_label(RootKind::Shares), "Network share");
        assert_eq!(place_label(RootKind::Videos), "Videos");
        assert_eq!(place_label(RootKind::Usb), "USB drives");
    }

    #[test]
    fn a_playback_failure_is_worded_with_the_system_s_number() {
        let f = |kind, errno| playback_failure(Failure { kind, errno });
        assert_eq!(
            f(FailureKind::NotMedia, None),
            "not a video file Tern can read"
        );
        assert!(f(FailureKind::NotFound, Some(2)).starts_with("the file isn't there ("));
    }

    /// The player's queue full and the link's are two things, each in its own words.
    #[test]
    fn a_busy_player_and_a_refused_request_read_apart() {
        assert_eq!(
            playback_refusal(Refusal::Busy),
            "the player is busy; try again"
        );
        assert_eq!(
            playback_refusal(Refusal::Backlog),
            "too much asked at once; try again"
        );
    }
}
