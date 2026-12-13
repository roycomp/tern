// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The threads the normal mode starts (the player events' forwarder, the screen, the settings'
//! saver, the front end's `ui`) are started here, by name, so a test can make one of them fail
//! to start as the system would (`EAGAIN`: no thread to be had) and see that what started
//! before it is stopped again ([`probe`]).

use std::io;
use std::thread::{self, JoinHandle};

/// Starts the thread `name` running `f`, as `thread::Builder` does.
pub(crate) fn spawn<F>(name: &'static str, f: F) -> io::Result<JoinHandle<()>>
where
    F: FnOnce() + Send + 'static,
{
    #[cfg(test)]
    let f = match probe::starting(name) {
        Some(err) => return Err(err),
        None => probe::counted(f),
    };
    thread::Builder::new().name(name.into()).spawn(f)
}

/// What the tests see of the threads started on their own thread: a start made to fail, and
/// how many of those started are still running.
#[cfg(test)]
pub(crate) mod probe {
    use std::cell::RefCell;
    use std::io;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Probe {
        fail: &'static str,
        /// Run just before the start fails (the test waits there for what should have
        /// happened first).
        before: Option<Box<dyn FnOnce()>>,
        live: Arc<AtomicUsize>,
        started: Arc<AtomicUsize>,
    }

    thread_local! {
        static PROBE: RefCell<Option<Probe>> = const { RefCell::new(None) };
    }

    /// The threads started on this thread from now on: the one named `fail` fails to start
    /// (after `before`), the others are counted.
    pub(crate) fn install(fail: &'static str, before: impl FnOnce() + 'static) -> Counts {
        let counts = Counts {
            live: Arc::new(AtomicUsize::new(0)),
            started: Arc::new(AtomicUsize::new(0)),
        };
        PROBE.with(|p| {
            *p.borrow_mut() = Some(Probe {
                fail,
                before: Some(Box::new(before)),
                live: counts.live.clone(),
                started: counts.started.clone(),
            })
        });
        counts
    }

    /// No more failures or counts on this thread.
    pub(crate) fn remove() {
        PROBE.with(|p| p.borrow_mut().take());
    }

    pub(crate) struct Counts {
        live: Arc<AtomicUsize>,
        started: Arc<AtomicUsize>,
    }

    impl Counts {
        /// Threads started and not yet ended.
        pub(crate) fn live(&self) -> usize {
            self.live.load(Ordering::SeqCst)
        }

        /// Threads started.
        pub(crate) fn started(&self) -> usize {
            self.started.load(Ordering::SeqCst)
        }
    }

    /// The error the start of `name` meets, if it is the one to fail.
    pub(super) fn starting(name: &str) -> Option<io::Error> {
        let before = PROBE.with(|p| match p.borrow_mut().as_mut() {
            Some(probe) if probe.fail == name => Some(probe.before.take()),
            Some(_) | None => None,
        })?;
        if let Some(before) = before {
            before();
        }
        Some(io::Error::from_raw_os_error(libc::EAGAIN))
    }

    /// `f`, counted while it runs.
    pub(super) fn counted<F>(f: F) -> Box<dyn FnOnce() + Send>
    where
        F: FnOnce() + Send + 'static,
    {
        let Some(live) = PROBE.with(|p| {
            p.borrow().as_ref().map(|probe| {
                probe.started.fetch_add(1, Ordering::SeqCst);
                probe.live.clone()
            })
        }) else {
            return Box::new(f);
        };
        live.fetch_add(1, Ordering::SeqCst);
        struct Ends(Arc<AtomicUsize>);
        impl Drop for Ends {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let ends = Ends(live);
        Box::new(move || {
            let _ends = ends;
            f()
        })
    }
}
