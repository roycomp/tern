// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The threads' priorities: what runs beside the front end's `ui` thread and playback takes
//! only the CPU time they leave. One table ([`tier`]) has every thread tern-host starts by
//! name; [`crate::threads::spawn`] lowers a thread by it before its work begins.
//!
//! - **Never lowered:** `ui`, the main loop, `screen` (it makes the player, whose threads
//!   start with its priority), `player-events`.
//! - **Inherited:** Linux starts a thread, and a child process, with the priority of the
//!   thread that starts it. `library-arr` starts `library-hook`, `library-search` starts
//!   `library-search-tmdb`; `time-zone` runs `tern-timezone`, `ssh-helper`,
//!   `wireguard-helper`, `backups` and `setup-page` run `tern-ssh` and `tern-wireguard`: short
//!   work of
//!   the same kind, rightly at its starter's priority (the services these start are
//!   systemd's children, not ours). Nothing of playback or the
//!   display starts from a lowered thread but the panic hook's `panic-sdr`, when a lowered
//!   thread is the one that panics.
//! - **Never raised:** a thread that inherited a lower priority than its own keeps it
//!   ([`lower_this_thread`]); lowering needs no privilege.
//!
//! tern-host's binding module for setpriority(2), beside `signals` (their `unsafe` blocks are
//! the crate's only).

use std::io;

/// The screen has a gap until its answer: rows, pictures, a folder's list. A little below
/// the `ui`, which goes on drawing meanwhile (about a third of its share of a busy CPU).
pub(crate) const ANSWERS: libc::c_int = 5;
/// The user asked and is told when it is done, after the network or a helper more than the
/// CPU; or work in rounds nobody waits for on the same thread (about a tenth).
pub(crate) const ASKED: libc::c_int = 10;
/// Nobody waits for it.
pub(crate) const UNSEEN: libc::c_int = 15;
/// The lowest priority: long work through many files (scans, FFmpeg's probe), and work beside a
/// film playing.
pub(crate) const LOWEST: libc::c_int = 19;

/// The priority of the thread `name`, as tern-host starts it; none: the program's own, left
/// alone. A new thread gets a line here (a debug build stops at one without).
pub(crate) fn tier(name: &str) -> Option<libc::c_int> {
    match name {
        "ui" | "screen" | "player-events" => None,
        // the rows and details; the pictures; a folder's list
        "library" | "library-pictures" | "lister" => Some(ANSWERS),
        // searches; Explore's lists and the rounds of matching, the versions' lengths asked
        // among them; the requests to Radarr and Sonarr; a file's information (the probe
        // itself is library-ffprobe); the phone's page, SSH, WireGuard and the
        // time zone; the backups' list and restores (and the week's backup)
        "library-search"
        | "library-search-tmdb"
        | "library-tmdb"
        | "library-arr"
        | "library-probe"
        | "setup-page"
        | "ssh-helper"
        | "wireguard-helper"
        | "backups"
        | "time-zone" => Some(ASKED),
        // an instance's calls; the settings' file
        "library-hook" | "settings-saver" => Some(UNSEEN),
        "library-scan" | "library-told" | "library-ffprobe" => Some(LOWEST),
        // the pictures read ahead into memory
        "library-warm" => Some(LOWEST),
        // a search the user waits for, but always while a film plays: behind all of it
        "subtitles-online" => Some(LOWEST),
        _ => {
            debug_assert!(false, "the thread {name} has no priority in nice::tier");
            None
        }
    }
}

/// The calling thread's id in the kernel.
pub(crate) fn this_thread() -> libc::pid_t {
    // SAFETY: gettid has no arguments and can't fail.
    unsafe { libc::gettid() }
}

/// Lowers the calling thread to the nice value `nice` (Linux gives each thread its own); one
/// as low or lower already is left as it is, never raised.
pub(crate) fn lower_this_thread(nice: libc::c_int) -> io::Result<()> {
    if of_this_thread()? >= nice {
        return Ok(());
    }
    // SAFETY: setpriority only reads its arguments; PRIO_PROCESS with a thread id names that
    // thread alone on Linux; a lower priority needs no privilege.
    let r = unsafe { libc::setpriority(libc::PRIO_PROCESS, this_thread() as libc::id_t, nice) };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The calling thread's nice value.
pub(crate) fn of_this_thread() -> io::Result<libc::c_int> {
    // getpriority may return -1 as a value: errno set to 0 first tells it from an error
    // SAFETY: errno is the calling thread's own.
    unsafe { *libc::__errno_location() = 0 };
    // SAFETY: getpriority only reads its arguments.
    let v = unsafe { libc::getpriority(libc::PRIO_PROCESS, this_thread() as libc::id_t) };
    let e = io::Error::last_os_error();
    if v == -1 && e.raw_os_error() != Some(0) {
        Err(e)
    } else {
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    use crate::threads;

    /// Every thread's priority, as the module's comment gives it.
    const THREADS: [(&str, libc::c_int); 23] = [
        ("ui", 0),
        ("screen", 0),
        ("player-events", 0),
        ("library", 5),
        ("library-pictures", 5),
        ("lister", 5),
        ("library-search", 10),
        ("library-search-tmdb", 10),
        ("library-tmdb", 10),
        ("library-arr", 10),
        ("library-probe", 10),
        ("setup-page", 10),
        ("ssh-helper", 10),
        ("wireguard-helper", 10),
        ("time-zone", 10),
        ("backups", 10),
        ("library-hook", 15),
        ("settings-saver", 15),
        ("library-scan", 19),
        ("library-told", 19),
        ("library-ffprobe", 19),
        ("library-warm", 19),
        ("subtitles-online", 19),
    ];

    /// The nice value the thread `name` runs at, started from this thread.
    fn started(name: &'static str) -> libc::c_int {
        let (tx, rx) = mpsc::channel();
        let t = threads::spawn(name, move || {
            tx.send(of_this_thread().expect("its own")).expect("heard");
        })
        .expect("started");
        t.join().expect("the thread");
        rx.recv().expect("its priority")
    }

    /// Each named thread starts at its tier; the thread that started them stays as it was.
    #[test]
    fn each_named_thread_runs_at_its_tier_and_lowers_no_other() {
        let before = of_this_thread().expect("this thread's");
        for (name, nice) in THREADS {
            assert_eq!(started(name), nice.max(before), "{name}");
        }
        assert_eq!(of_this_thread().expect("this thread's"), before);
    }

    /// A thread started by a lowered one starts as low, goes down to its own tier, and is
    /// never raised to one above its starter's.
    #[test]
    fn a_lowered_thread_s_own_threads_are_never_raised() {
        let before = of_this_thread().expect("this thread's");
        let (tx, rx) = mpsc::channel();
        threads::spawn("library-arr", move || {
            for name in ["library-hook", "library-pictures", "ui"] {
                tx.send(started(name)).expect("heard");
            }
        })
        .expect("started")
        .join()
        .expect("the thread");
        let got: Vec<_> = rx.iter().collect();
        assert_eq!(got, [15, 10, 10].map(|n: libc::c_int| n.max(before)));
    }

    /// No thread that another starts sits above its starter (it would start lower than its
    /// tier says).
    #[test]
    fn a_thread_s_starter_is_never_below_it() {
        for (starter, thread) in [
            ("library-arr", "library-hook"),
            ("library-search", "library-search-tmdb"),
        ] {
            assert!(tier(starter) <= tier(thread), "{starter}, {thread}");
        }
    }
}
