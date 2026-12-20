// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The threads the normal mode starts (the player events' forwarder, the screen, the settings'
//! saver, the front end's `ui`, the library's and the helpers') are started here, by name: each
//! at its priority ([`nice::tier`]: background work below the `ui` and playback), and so that a
//! test can make one of them fail to start as the system would (`EAGAIN`: no thread to be had)
//! and see that what started before it is stopped again ([`probe`]).

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use crate::nice;

/// Starts the thread `name` running `f`, as `thread::Builder` does, at the priority
/// [`nice::tier`] has for it. One that can't be lowered runs all the same.
pub(crate) fn spawn<F>(name: &'static str, f: F) -> io::Result<JoinHandle<()>>
where
    F: FnOnce() + Send + 'static,
{
    #[cfg(test)]
    let f = match probe::starting(name) {
        Some(err) => return Err(err),
        None => probe::counted(f),
    };
    #[cfg(test)]
    let id = probe::noted(name);
    let tier = nice::tier(name);
    thread::Builder::new().name(name.into()).spawn(move || {
        if let Some(Err(e)) = tier.map(nice::lower_this_thread) {
            kept(name, &e);
        }
        #[cfg(test)]
        id.store(nice::this_thread(), Ordering::SeqCst);
        f()
    })
}

/// `name` couldn't be lowered: said for the first thread only (the others' reason is the
/// same, and some threads start again and again).
fn kept(name: &str, e: &io::Error) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        eprintln!("tern-shell: the thread {name} keeps its priority ({e}); others may too");
    }
}

/// What the tests see of the threads started on their own thread: a start made to fail,
/// how many of those started are still running, and each one's priority and how often it
/// slept, as the kernel has them.
#[cfg(test)]
pub(crate) mod probe {
    use std::cell::RefCell;
    use std::io;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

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
        static IDS: RefCell<Vec<(&'static str, Arc<AtomicI32>)>> =
            const { RefCell::new(Vec::new()) };
    }

    /// Where the thread `name`, about to start, puts its id (0 until it runs at its
    /// priority).
    pub(super) fn noted(name: &'static str) -> Arc<AtomicI32> {
        let id = Arc::new(AtomicI32::new(0));
        IDS.with(|i| i.borrow_mut().push((name, id.clone())));
        id
    }

    /// The threads started on this thread, in order, with the kernel's ids, once each runs.
    pub(crate) fn ids() -> Vec<(&'static str, i32)> {
        let noted = IDS.with(|i| i.borrow().clone());
        let end = Instant::now() + Duration::from_secs(10);
        noted
            .into_iter()
            .map(|(name, id)| {
                while id.load(Ordering::SeqCst) == 0 {
                    assert!(Instant::now() < end, "{name} never ran");
                    std::thread::sleep(Duration::from_millis(1));
                }
                (name, id.load(Ordering::SeqCst))
            })
            .collect()
    }

    /// The last thread `name` started on this thread.
    pub(crate) fn id_of(name: &str) -> i32 {
        let found = ids().into_iter().rfind(|(n, _)| *n == name);
        found.expect("started on this thread").1
    }

    /// The nice value of the thread `id` (proc(5): `stat`'s 19th field; the 2nd, its name,
    /// ends at the last parenthesis); none once it has ended.
    pub(crate) fn nice_of(id: i32) -> Option<i32> {
        let stat = std::fs::read_to_string(format!("/proc/self/task/{id}/stat")).ok()?;
        let (_, fields) = stat.rsplit_once(") ").expect("its name");
        let nice = fields.split(' ').nth(16).and_then(|n| n.parse().ok());
        Some(nice.expect("its nice value"))
    }

    /// How often the thread `id` has gone to sleep by itself, so far.
    pub(crate) fn sleeps(id: i32) -> u64 {
        let status =
            std::fs::read_to_string(format!("/proc/self/task/{id}/status")).expect("its status");
        status
            .lines()
            .find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"))
            .and_then(|n| n.trim().parse().ok())
            .expect("its count")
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
