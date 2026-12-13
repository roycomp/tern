// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Saving the settings store off the main loop: a flush to the SD card can take a while,
//! and the loop answers the TV over CEC. The loop hands the store's text over; a thread
//! writes it (`tern_core::store::save` on the Pi). Only the latest text waits: a newer one
//! replaces one not yet written, so the queue is one deep and the loop never waits on it.
//! Dropping the saver writes what is waiting, then joins the thread.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// Writes the store's text somewhere: the store's file on the Pi, a list in tests.
pub(crate) type SaveFn = Box<dyn FnMut(&str) -> std::io::Result<()> + Send>;

#[derive(Default)]
struct Slot {
    text: Option<String>,
    quit: bool,
}

#[derive(Default)]
struct Shared {
    slot: Mutex<Slot>,
    ready: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|p| p.into_inner())
    }
}

pub(crate) struct Saver {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Saver {
    pub(crate) fn start(mut save: SaveFn) -> std::io::Result<Saver> {
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        let thread = thread::Builder::new()
            .name("settings-saver".into())
            .spawn(move || {
                loop {
                    let (text, quit) = {
                        let mut slot = theirs.lock();
                        while slot.text.is_none() && !slot.quit {
                            slot = theirs.ready.wait(slot).unwrap_or_else(|p| p.into_inner());
                        }
                        (slot.text.take(), slot.quit)
                    };
                    if let Some(text) = text {
                        match save(&text) {
                            Ok(()) => log!("settings saved"),
                            Err(e) => log!("saving the settings failed: {e}; they apply until the program stops"),
                        }
                    }
                    if quit {
                        return;
                    }
                }
            })?;
        Ok(Saver {
            shared,
            thread: Some(thread),
        })
    }

    /// The store's new text, to write; replaces one not yet written.
    pub(crate) fn save(&self, text: String) {
        self.shared.lock().text = Some(text);
        self.shared.ready.notify_one();
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.shared.lock().quit = true;
        self.shared.ready.notify_one();
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            log!("the settings saver panicked");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_text_is_written_and_drop_writes_what_waits() {
        let written = Arc::new(Mutex::new(Vec::<String>::new()));
        let w = written.clone();
        let saver = Saver::start(Box::new(move |t| {
            w.lock().expect("list").push(t.to_string());
            Ok(())
        }))
        .expect("the thread starts");
        saver.save("a=1\n".into());
        saver.save("a=2\n".into());
        saver.save("a=3\n".into());
        drop(saver);
        let written = written.lock().expect("list").clone();
        assert_eq!(written.last().map(String::as_str), Some("a=3\n"));
        assert!(written.len() <= 3);
        // a failing writer is logged, not fatal
        let saver = Saver::start(Box::new(|_| Err(std::io::Error::other("read-only"))))
            .expect("the thread starts");
        saver.save("a=1\n".into());
        drop(saver);
    }
}
