// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A bounded queue between two threads: pushes and pops wait at most a timeout, so a thread
//! never blocks on another for longer than it chooses, and `close` wakes both sides at once.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub struct Queue<T> {
    inner: Mutex<Inner<T>>,
    changed: Condvar,
    cap: usize,
}

struct Inner<T> {
    items: VecDeque<T>,
    closed: bool,
}

/// What a pop gave.
#[derive(Debug, PartialEq, Eq)]
pub enum Pop<T> {
    Item(T),
    /// Nothing came within the timeout.
    Empty,
    Closed,
}

impl<T> Queue<T> {
    pub fn new(cap: usize) -> Self {
        Queue {
            inner: Mutex::new(Inner {
                items: VecDeque::with_capacity(cap.max(1)),
                closed: false,
            }),
            changed: Condvar::new(),
            cap: cap.max(1),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<T>> {
        // a panicking thread aborts the process (panic = "abort"), so poison is never seen in
        // the binary; in tests the data is still consistent (every change is one call)
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds `item` at the back, waiting up to `timeout` for room. Gives the item back when
    /// there was none or the queue is closed.
    pub fn push(&self, item: T, timeout: Duration) -> Result<(), T> {
        self.push_while(item, timeout, || true)
    }

    /// [`Queue::push`], but the item is dropped (and `Ok` returned) when `wanted` says no,
    /// asked under the queue's lock right before it goes in: a producer whose item a
    /// [`Queue::clear`] made stale while it waited for room (it changes what `wanted` reads
    /// before it clears) can't put it back after the clear.
    pub fn push_while(
        &self,
        item: T,
        timeout: Duration,
        wanted: impl Fn() -> bool,
    ) -> Result<(), T> {
        let deadline = Instant::now() + timeout;
        let mut g = self.lock();
        loop {
            if g.closed {
                return Err(item);
            }
            if g.items.len() < self.cap {
                if !wanted() {
                    return Ok(());
                }
                g.items.push_back(item);
                drop(g);
                self.changed.notify_all();
                return Ok(());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(item);
            }
            g = self
                .changed
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Takes the front item, waiting up to `timeout` for one.
    pub fn pop(&self, timeout: Duration) -> Pop<T> {
        self.pop_unless(timeout, |_| false)
    }

    /// [`Queue::pop`], except that a front item `leave` picks stays where it is (it is for
    /// another taker) and the call says `Empty` at once.
    pub fn pop_unless(&self, timeout: Duration, leave: impl Fn(&T) -> bool) -> Pop<T> {
        let deadline = Instant::now() + timeout;
        let mut g = self.lock();
        loop {
            if g.items.front().is_some_and(&leave) {
                return Pop::Empty;
            }
            if let Some(item) = g.items.pop_front() {
                drop(g);
                self.changed.notify_all();
                return Pop::Item(item);
            }
            if g.closed {
                return Pop::Closed;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Pop::Empty;
            }
            g = self
                .changed
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Looks at or changes the items in place (the presenter reads the queued timestamps and
    /// takes what it shows; a seek drops stale items).
    pub fn with<R>(&self, f: impl FnOnce(&mut VecDeque<T>) -> R) -> R {
        let r = f(&mut self.lock().items);
        self.changed.notify_all();
        r
    }

    /// Whether [`Queue::close`] was called.
    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Drops every item.
    pub fn clear(&self) {
        let dropped: VecDeque<T> = std::mem::take(&mut self.lock().items);
        self.changed.notify_all();
        drop(dropped);
    }

    /// Wakes every waiter; pushes fail from now on, pops drain what is left and then say
    /// `Closed`.
    pub fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn bounded_and_in_order() {
        let q = Queue::new(2);
        assert!(q.push(1, Duration::ZERO).is_ok());
        assert!(q.push(2, Duration::ZERO).is_ok());
        assert_eq!(q.push(3, Duration::from_millis(5)), Err(3));
        assert_eq!(q.pop(Duration::ZERO), Pop::Item(1));
        assert!(q.push(3, Duration::ZERO).is_ok());
        assert_eq!(q.pop(Duration::ZERO), Pop::Item(2));
        assert_eq!(q.pop(Duration::ZERO), Pop::Item(3));
        assert_eq!(q.pop(Duration::from_millis(5)), Pop::Empty);
    }

    #[test]
    fn pop_unless_leaves_the_front_it_picks() {
        let q = Queue::new(2);
        assert!(q.push(5, Duration::ZERO).is_ok());
        assert!(q.push(1, Duration::ZERO).is_ok());
        assert_eq!(q.pop_unless(Duration::from_secs(5), |&i| i > 3), Pop::Empty);
        assert_eq!(q.push(9, Duration::ZERO), Err(9), "still full");
        assert_eq!(q.pop_unless(Duration::ZERO, |&i| i > 6), Pop::Item(5));
        assert_eq!(q.pop_unless(Duration::ZERO, |&i| i > 6), Pop::Item(1));
        assert_eq!(q.pop_unless(Duration::from_millis(5), |_| true), Pop::Empty);
    }

    #[test]
    fn close_wakes_a_waiting_pop_and_drains_first() {
        let q = Arc::new(Queue::new(4));
        q.push(7, Duration::ZERO).ok();
        let q2 = q.clone();
        let t = thread::spawn(move || {
            let first = q2.pop(Duration::from_secs(5));
            let second = q2.pop(Duration::from_secs(5));
            (first, second)
        });
        thread::sleep(Duration::from_millis(20));
        q.close();
        let (first, second) = t.join().unwrap_or((Pop::Empty, Pop::Empty));
        assert_eq!(first, Pop::Item(7));
        assert_eq!(second, Pop::Closed);
        assert_eq!(q.push(8, Duration::ZERO), Err(8));
    }

    #[test]
    fn a_full_push_waits_for_room() {
        let q = Arc::new(Queue::new(1));
        q.push(1, Duration::ZERO).ok();
        let q2 = q.clone();
        let t = thread::spawn(move || q2.push(2, Duration::from_secs(5)));
        thread::sleep(Duration::from_millis(20));
        assert_eq!(q.pop(Duration::ZERO), Pop::Item(1));
        assert_eq!(t.join().ok(), Some(Ok(())));
        assert_eq!(
            q.with(|items| items.iter().copied().collect::<Vec<_>>()),
            vec![2]
        );
    }
}
