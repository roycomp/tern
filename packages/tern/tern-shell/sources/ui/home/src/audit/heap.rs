// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Heap allocations counted per thread, for the audit's tables (`crate::audit`): the test
//! binary's allocator, the system's own with two counters in front of it. NOT part of the
//! program: this module is compiled under `cfg(test)` only, and it is the only place of the
//! audit with `unsafe` (the allocator's trait is an unsafe one).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
    static BYTES: Cell<u64> = const { Cell::new(0) };
}

struct Counting;

// SAFETY: every call is passed on to the system's allocator with the arguments it was given,
// so `GlobalAlloc`'s contract is kept exactly as `System` keeps it. The counters are
// thread-local cells with constant initialisers: reading or setting one allocates nothing
// and runs no destructor, so the allocator never re-enters itself, and `try_with` gives up
// quietly on a thread that is being torn down.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|a| a.set(a.get() + 1));
        let _ = BYTES.try_with(|b| b.set(b.get() + l.size() as u64));
        // SAFETY: `l` is the caller's layout, non-zero in size by `alloc`'s own contract,
        // which the caller upholds; System's `alloc` asks for nothing more.
        unsafe { System.alloc(l) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: by `dealloc`'s contract `p` was returned by this allocator for layout `l`,
        // and every block this allocator returns is System's, made with that same layout.
        unsafe { System.dealloc(p, l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|a| a.set(a.get() + 1));
        let _ = BYTES.try_with(|b| b.set(b.get() + n as u64));
        // SAFETY: by `realloc`'s contract `p` is a live block of this allocator (so of
        // System) with layout `l`, and `n` is a valid non-zero size for `l`'s alignment.
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// This thread's allocations so far: how many, and their bytes.
pub fn heap() -> (u64, u64) {
    (ALLOCS.with(Cell::get), BYTES.with(Cell::get))
}
