// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a decoded picture needs before it goes to the GPU, worked out off the UI's thread:
//! whether it is opaque (a look at every pixel, 8 MB for a 1080p backdrop) and, for one
//! that is not (a logo), its shadow (`crate::silhouette`, six passes of a box blur). Both
//! are plain CPU work on the picture's pixels: no GL, no core, no file.
//!
//! [`Preparer::threaded`] owns one thread, `home-pictures`. Pictures go to it and come back
//! through two bounded queues, neither of which the UI's thread ever waits on: a picture
//! that finds the queue full is prepared where it stands (as all are with
//! [`Preparer::inline`], which the tests use so that a picture is ready in the turn it came
//! in, and which a failed spawn falls back to). The thread runs at the priority it is
//! given: lowering it takes a system call that Rust's library does not offer without
//! `unsafe`, so that is left as it is. It ends with the [`Preparer`]: dropping it closes
//! both queues, the thread leaves its loop (after the picture it is on, a few milliseconds
//! at most) and is joined.
//!
//! The picture and what was worked out go to the GPU together, in one upload
//! (`Painter::upload`): a logo never shows without its shadow.

use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;

use tern_api::library::Image;

use crate::silhouette::{self, Shadow};

/// What was worked out of a picture's pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    /// Every pixel's alpha is full: it can cover what is behind it.
    pub opaque: bool,
    /// Its shadow, where it is not opaque and has one.
    pub shadow: Option<Shadow>,
}

/// A picture's [`Prepared`]: the same wherever it is called.
pub fn prepare(image: &Image) -> Prepared {
    let opaque = image.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    let shadow = if opaque {
        None
    } else {
        silhouette::shadow(image.width, image.height, &image.rgba)
    };
    Prepared { opaque, shadow }
}

/// A picture on its way: the ticket it was sent under, and the picture.
type Job<T> = (T, Image);
/// A picture come back: its ticket, the picture, what was worked out.
type Done<T> = (T, Image, Prepared);

struct Worker<T> {
    jobs: SyncSender<Job<T>>,
    done: Receiver<Done<T>>,
    thread: JoinHandle<()>,
}

/// Prepares pictures, each under a ticket `T` of the sender's (what it will know the
/// picture by when it comes back).
pub struct Preparer<T> {
    /// None: every picture is prepared by the caller.
    worker: Option<Worker<T>>,
}

impl<T> std::fmt::Debug for Preparer<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Preparer")
            .field("threaded", &self.worker.is_some())
            .finish()
    }
}

impl<T: Send + 'static> Preparer<T> {
    /// Every picture prepared by the caller, at once.
    pub fn inline() -> Preparer<T> {
        Preparer { worker: None }
    }

    /// A thread of its own, at most `queue` pictures waiting for it and as many waiting to
    /// be taken back. Where the thread can't be started: as [`Preparer::inline`], and why.
    pub fn threaded(queue: usize) -> (Preparer<T>, Option<String>) {
        let (jobs, todo) = sync_channel::<Job<T>>(queue.max(1));
        let (back, done) = sync_channel::<Done<T>>(queue.max(1));
        let spawned = std::thread::Builder::new()
            .name("home-pictures".to_string())
            .spawn(move || {
                // until the UI closes either queue
                while let Ok((ticket, image)) = todo.recv() {
                    let prepared = prepare(&image);
                    if back.send((ticket, image, prepared)).is_err() {
                        break;
                    }
                }
            });
        match spawned {
            Ok(thread) => (
                Preparer {
                    worker: Some(Worker { jobs, done, thread }),
                },
                None,
            ),
            Err(e) => (
                Preparer::inline(),
                Some(format!("the pictures' thread couldn't be started ({e})")),
            ),
        }
    }

    /// `image` to be prepared under `ticket`. Taken by the thread: none now, it comes back
    /// through [`Preparer::take`]. No thread, or its queue full: prepared here and now.
    pub fn give(&mut self, ticket: T, image: Image) -> Option<Done<T>> {
        let Some(w) = &self.worker else {
            let prepared = prepare(&image);
            return Some((ticket, image, prepared));
        };
        match w.jobs.try_send((ticket, image)) {
            Ok(()) => None,
            Err(
                TrySendError::Full((ticket, image)) | TrySendError::Disconnected((ticket, image)),
            ) => {
                let prepared = prepare(&image);
                Some((ticket, image, prepared))
            }
        }
    }

    /// The next picture the thread has finished; none when there is none yet. Never waits.
    pub fn take(&mut self) -> Option<Done<T>> {
        self.worker.as_ref().and_then(|w| w.done.try_recv().ok())
    }

    /// The next picture the thread has finished, waiting up to `timeout` for it (the
    /// tests').
    #[cfg(test)]
    pub fn wait(&mut self, timeout: std::time::Duration) -> Option<Done<T>> {
        self.worker
            .as_ref()
            .and_then(|w| w.done.recv_timeout(timeout).ok())
    }
}

impl<T> Drop for Preparer<T> {
    fn drop(&mut self) {
        if let Some(Worker { jobs, done, thread }) = self.worker.take() {
            // both queues closed: the thread's receive fails, or its send does
            drop(jobs);
            drop(done);
            // a thread that panicked has nothing more to give; there is no one to tell here
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    fn image(width: u32, height: u32, alpha: impl Fn(u32, u32) -> u8) -> Image {
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let a = alpha(x, y);
                rgba.extend_from_slice(&[a, a, a, a]);
            }
        }
        Image {
            width,
            height,
            rgba: Arc::new(rgba),
        }
    }

    #[test]
    fn an_opaque_picture_has_no_shadow_and_one_clear_pixel_makes_a_logo() {
        let poster = image(40, 60, |_, _| 255);
        assert_eq!(
            prepare(&poster),
            Prepared {
                opaque: true,
                shadow: None
            }
        );
        // one pixel short of opaque, the last one
        let nearly = image(40, 60, |x, y| if (x, y) == (39, 59) { 254 } else { 255 });
        let p = prepare(&nearly);
        assert!(!p.opaque);
        // a logo: as the renderer made it on the UI's thread before
        let logo = image(64, 24, |x, _| if x % 8 < 4 { 255 } else { 0 });
        let p = prepare(&logo);
        assert!(!p.opaque);
        let made = silhouette::shadow(64, 24, &logo.rgba);
        assert!(made.is_some());
        assert_eq!(p.shadow, made);
    }

    #[test]
    fn the_thread_gives_back_what_the_caller_would_have_made_and_ends_with_its_owner() {
        let (mut threaded, why) = Preparer::<u32>::threaded(4);
        assert_eq!(why, None);
        let mut inline = Preparer::<u32>::inline();
        let pictures = [
            image(40, 60, |_, _| 255),
            image(64, 24, |x, _| if x % 8 < 4 { 255 } else { 0 }),
            image(8, 8, |x, y| (x * 30 + y) as u8),
        ];
        let mut back = Vec::new();
        for (n, p) in pictures.iter().enumerate() {
            let here = inline.give(n as u32, p.clone()).expect("prepared at once");
            assert_eq!(inline.take(), None);
            assert_eq!(here.0, n as u32);
            match threaded.give(n as u32, p.clone()) {
                None => {}
                Some(done) => back.push(done),
            }
            back.push(here);
        }
        // each comes back once, under its ticket, the same as made here
        let mut came = Vec::new();
        while came.len() < pictures.len() {
            let done = threaded
                .wait(Duration::from_secs(20))
                .expect("the thread's");
            came.push(done);
        }
        assert_eq!(threaded.take(), None);
        for (ticket, image, prepared) in &came {
            let here = back.iter().find(|b| b.0 == *ticket).expect("its ticket");
            assert_eq!(image, &here.1);
            assert_eq!(prepared, &here.2);
        }
        // dropped with a picture still on its way: the thread is joined, nothing hangs
        assert_eq!(threaded.give(9, pictures[1].clone()), None);
        drop(threaded);
    }

    #[test]
    fn a_full_queue_never_holds_the_caller_up() {
        let (mut p, _) = Preparer::<u32>::threaded(1);
        let logo = image(256, 96, |x, _| if x % 8 < 4 { 255 } else { 0 });
        // more than the queue and the thread's hands hold: the rest is prepared here
        let mut here = 0;
        for n in 0..12 {
            if p.give(n, logo.clone()).is_some() {
                here += 1;
            }
        }
        let mut there = 0;
        while there + here < 12 {
            assert!(p.wait(Duration::from_secs(20)).is_some());
            there += 1;
        }
        assert!(there >= 1, "the thread took none");
        assert_eq!(p.take(), None);
    }
}
