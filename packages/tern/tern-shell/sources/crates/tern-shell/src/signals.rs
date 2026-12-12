// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The stop signals: SIGTERM (systemd stopping the service) and SIGINT (Ctrl-C in a
//! terminal). They are blocked and then taken with sigwait(3), in normal code, instead of in a
//! signal handler, where almost nothing is allowed.

use std::io;
use std::mem::MaybeUninit;
use std::ptr;

const STOP: [libc::c_int; 2] = [libc::SIGTERM, libc::SIGINT];

pub struct StopSignals {
    set: libc::sigset_t,
}

impl StopSignals {
    /// Blocks the stop signals in the calling thread. Call it before any other thread starts:
    /// new threads inherit the mask, so a stop signal stays pending until `wait` takes it.
    pub fn block() -> io::Result<Self> {
        let mut set = MaybeUninit::<libc::sigset_t>::uninit();
        // SAFETY: sigemptyset only writes the set behind the pointer, which points to space
        // for a sigset_t; after it returns the set is initialised (it cannot fail on a valid
        // pointer).
        let mut set = unsafe {
            libc::sigemptyset(set.as_mut_ptr());
            set.assume_init()
        };
        for signal in STOP {
            // SAFETY: `set` is an initialised sigset_t and `signal` a valid signal number.
            unsafe { libc::sigaddset(&mut set, signal) };
        }
        // SAFETY: `set` is initialised and outlives the call; a null old-mask pointer is
        // allowed and means the old mask is not returned.
        let err = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &set, ptr::null_mut()) };
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err));
        }
        Ok(Self { set })
    }

    /// Waits until a stop signal arrives and returns its name.
    pub fn wait(&self) -> io::Result<&'static str> {
        let mut signal: libc::c_int = 0;
        // SAFETY: `self.set` is an initialised sigset_t and `signal` a c_int sigwait may
        // write; both outlive the call.
        let err = unsafe { libc::sigwait(&self.set, &mut signal) };
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err));
        }
        Ok(match signal {
            libc::SIGTERM => "SIGTERM",
            libc::SIGINT => "SIGINT",
            _ => "a stop signal",
        })
    }
}
