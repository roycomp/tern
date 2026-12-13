// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Waking the main loop from another thread: a pipe whose read end the loop polls with its
//! other descriptors. A thread with news puts it on a bounded channel first, then writes a
//! byte; the loop, woken, empties the pipe and then the channel. Safe code only (std's pipe).

use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::Arc;
use std::time::Duration;

/// The loop's end: readable once something woke it.
pub(crate) struct WakeReader {
    reader: PipeReader,
}

/// The other threads' end; cheap to clone.
#[derive(Clone)]
pub(crate) struct Waker {
    writer: Arc<PipeWriter>,
}

pub(crate) fn pipe() -> io::Result<(WakeReader, Waker)> {
    let (reader, writer) = io::pipe()?;
    Ok((
        WakeReader { reader },
        Waker {
            writer: Arc::new(writer),
        },
    ))
}

impl Waker {
    /// Wakes the loop. The pipe holds 64 KiB of wake-ups; the loop empties it on every pass,
    /// so a write never waits unless the loop has stopped running altogether.
    pub(crate) fn wake(&self) {
        let _ = (&*self.writer).write(&[1]);
    }
}

impl WakeReader {
    /// Empties the pipe if something is in it (one read, after a zero-timeout poll, so it
    /// never blocks). Returns whether anything was.
    pub(crate) fn drain(&mut self) -> bool {
        let ready = tern_input::wait_readable(&[self.reader.as_fd()], Some(Duration::ZERO))
            .ok()
            .and_then(|r| r.first().copied())
            .unwrap_or(false);
        if ready {
            let mut buf = [0u8; 4096];
            let _ = self.reader.read(&mut buf);
        }
        ready
    }
}

impl AsFd for WakeReader {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.reader.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wake_makes_the_reader_readable_until_drained() {
        let (mut reader, waker) = pipe().expect("pipe");
        assert!(!reader.drain(), "nothing yet, and no wait");
        let other = waker.clone();
        std::thread::spawn(move || other.wake())
            .join()
            .expect("the waking thread");
        waker.wake();
        let ready = tern_input::wait_readable(&[reader.as_fd()], Some(Duration::from_secs(1)))
            .expect("poll");
        assert_eq!(ready, vec![true]);
        assert!(reader.drain());
        assert!(!reader.drain(), "both wake-ups taken by one read");
    }
}
