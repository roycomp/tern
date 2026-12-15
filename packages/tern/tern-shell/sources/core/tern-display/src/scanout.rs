// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Scanout buffers for software-decoded frames: a small pool of linear YCbCr buffers of one
//! layout ([`crate::formats::layout`]), each a dma-buf the display imports once (its
//! framebuffer is cached by inode, as the hardware decoder's are) and the decoder thread
//! copies each frame into. A buffer goes back to the pool when the frame made of it is
//! dropped, which the display does once the flip that replaced it on screen has completed.
//!
//! The memory comes from a DMA heap (`/dev/dma_heap/<name>`, [`DmaHeap`]): cached for the
//! CPU, so each copy is bracketed by `DMA_BUF_IOCTL_SYNC` (start before, end after: the heap
//! cleans the CPU's caches for the display). On the Pi 5 the HVS sits behind an IOMMU, so
//! the `system` heap's scattered pages should scan out as well as the CMA heap's contiguous
//! ones (docs/logs/2026-12-12-playback-gaps-recipe.md, 1.5: a Pi test). [`MemoryAllocator`]
//! is the test double: plain memory under made-up descriptor numbers.
//!
//! Safe code over `sys`.

use std::fs::File;
use std::io;
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::device::{
    ColorEncoding, ColorRange, Holdable, PrimeDesc, PrimeFrame, PrimeObject, PrimePlane,
};
use crate::formats::{Layout, MOD_LINEAR};
use crate::sys::{self, Mapping};

/// One buffer's memory: a dma-buf the display imports, and the CPU's view of it.
pub trait Memory: Send {
    /// The dma-buf (owned by the memory).
    fn fd(&self) -> RawFd;
    fn bytes(&mut self) -> &mut [u8];
    /// Before the CPU writes (`DMA_BUF_SYNC_START`).
    fn begin_write(&mut self) -> io::Result<()>;
    /// After it wrote (`DMA_BUF_SYNC_END`): the display sees what was written.
    fn end_write(&mut self) -> io::Result<()>;
}

/// Where buffers come from.
pub trait Allocator: Send + Sync {
    fn allocate(&self, size: u64) -> io::Result<Box<dyn Memory>>;
    /// For the log ("dma heap system").
    fn name(&self) -> String;
}

/// A DMA heap, opened read-only (allocating needs no more).
pub struct DmaHeap {
    name: String,
    dev: File,
}

impl DmaHeap {
    /// `/dev/dma_heap/<name>`; a name with a path separator is refused.
    pub fn open(name: &str) -> io::Result<DmaHeap> {
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a heap name",
            ));
        }
        let dev = File::open(format!("/dev/dma_heap/{name}"))?;
        Ok(DmaHeap {
            name: name.to_string(),
            dev,
        })
    }
}

impl Allocator for DmaHeap {
    fn allocate(&self, size: u64) -> io::Result<Box<dyn Memory>> {
        let len = usize::try_from(size)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "buffer too large"))?;
        let fd = sys::dma_heap_alloc(self.dev.as_fd(), size)?;
        let map = Mapping::new(fd.as_raw_fd(), len, 0)?;
        Ok(Box::new(DmaBuffer { map, fd }))
    }

    fn name(&self) -> String {
        format!("DMA heap {}", self.name)
    }
}

/// A heap's buffer: the mapping goes first (fields drop in order), then the descriptor.
struct DmaBuffer {
    map: Mapping,
    fd: OwnedFd,
}

impl Memory for DmaBuffer {
    fn fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    fn bytes(&mut self) -> &mut [u8] {
        self.map.as_mut_slice()
    }

    fn begin_write(&mut self) -> io::Result<()> {
        sys::dma_buf_sync(
            self.fd.as_fd(),
            sys::DMA_BUF_SYNC_START | sys::DMA_BUF_SYNC_WRITE,
        )
    }

    fn end_write(&mut self) -> io::Result<()> {
        sys::dma_buf_sync(
            self.fd.as_fd(),
            sys::DMA_BUF_SYNC_END | sys::DMA_BUF_SYNC_WRITE,
        )
    }
}

/// Plain memory under made-up descriptor numbers (never real ones: the fake display keys
/// buffers by the number), for tests on any machine. Counts what it was asked.
pub struct MemoryAllocator {
    next_fd: AtomicI32,
    /// Buffers made so far.
    pub allocated: AtomicU64,
    /// `begin_write` and `end_write` calls, which must pair up.
    pub begins: Arc<AtomicU64>,
    pub ends: Arc<AtomicU64>,
    /// Buffers alive now (made and not yet freed).
    pub live: Arc<AtomicI64>,
    /// Refuse allocations past this many (a heap out of memory).
    pub limit: Option<u64>,
}

impl MemoryAllocator {
    pub fn new() -> MemoryAllocator {
        MemoryAllocator {
            next_fd: AtomicI32::new(10_000),
            allocated: AtomicU64::new(0),
            begins: Arc::new(AtomicU64::new(0)),
            ends: Arc::new(AtomicU64::new(0)),
            live: Arc::new(AtomicI64::new(0)),
            limit: None,
        }
    }
}

impl Default for MemoryAllocator {
    fn default() -> Self {
        MemoryAllocator::new()
    }
}

impl Allocator for MemoryAllocator {
    fn allocate(&self, size: u64) -> io::Result<Box<dyn Memory>> {
        let n = self.allocated.fetch_add(1, Ordering::Relaxed);
        if self.limit.is_some_and(|l| n >= l) {
            self.allocated.fetch_sub(1, Ordering::Relaxed);
            return Err(io::Error::from_raw_os_error(libc::ENOMEM));
        }
        let len = usize::try_from(size)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "buffer too large"))?;
        self.live.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(PlainMemory {
            fd: self.next_fd.fetch_add(1, Ordering::Relaxed),
            mem: vec![0; len],
            begins: self.begins.clone(),
            ends: self.ends.clone(),
            live: self.live.clone(),
        }))
    }

    fn name(&self) -> String {
        "memory (test)".into()
    }
}

struct PlainMemory {
    fd: RawFd,
    mem: Vec<u8>,
    begins: Arc<AtomicU64>,
    ends: Arc<AtomicU64>,
    live: Arc<AtomicI64>,
}

impl Drop for PlainMemory {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Memory for PlainMemory {
    fn fd(&self) -> RawFd {
        self.fd
    }

    fn bytes(&mut self) -> &mut [u8] {
        &mut self.mem
    }

    fn begin_write(&mut self) -> io::Result<()> {
        self.begins.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn end_write(&mut self) -> io::Result<()> {
        self.ends.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

struct State {
    free: Vec<Box<dyn Memory>>,
    /// Buffers in existence (free, being written, or in a frame).
    made: usize,
}

struct Shared {
    layout: Layout,
    capacity: usize,
    alloc: Arc<dyn Allocator>,
    state: Mutex<State>,
    back: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn give_back(&self, mem: Box<dyn Memory>) {
        self.lock().free.push(mem);
        self.back.notify_one();
    }
}

/// Up to `capacity` buffers of one layout, made as they are first needed.
pub struct Pool {
    shared: Arc<Shared>,
}

impl Pool {
    pub fn new(alloc: Arc<dyn Allocator>, layout: Layout, capacity: usize) -> Pool {
        Pool {
            shared: Arc::new(Shared {
                layout,
                capacity: capacity.max(1),
                alloc,
                state: Mutex::new(State {
                    free: Vec::new(),
                    made: 0,
                }),
                back: Condvar::new(),
            }),
        }
    }

    pub fn layout(&self) -> &Layout {
        &self.shared.layout
    }

    pub fn capacity(&self) -> usize {
        self.shared.capacity
    }

    /// Buffers made so far, and how many of them are free now.
    pub fn counts(&self) -> (usize, usize) {
        let st = self.shared.lock();
        (st.made, st.free.len())
    }

    pub fn allocator(&self) -> String {
        self.shared.alloc.name()
    }

    /// A buffer for the next frame, ready to write: a free one, else a new one while the
    /// pool is below its capacity, else the first to come back within `timeout`
    /// (`Ok(None)` when none does).
    pub fn take(&self, timeout: Duration) -> io::Result<Option<Writer>> {
        let end = Instant::now() + timeout;
        let found = {
            let mut st = self.shared.lock();
            loop {
                if let Some(m) = st.free.pop() {
                    break Some(m);
                }
                if st.made < self.shared.capacity {
                    st.made += 1;
                    break None;
                }
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(None);
                }
                st = self
                    .shared
                    .back
                    .wait_timeout(st, left)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        };
        let mut mem = match found {
            Some(m) => m,
            None => match self.shared.alloc.allocate(self.shared.layout.size) {
                Ok(m) => m,
                Err(e) => {
                    self.shared.lock().made -= 1;
                    return Err(e);
                }
            },
        };
        if (mem.bytes().len() as u64) < self.shared.layout.size {
            // never usable: freed, not put back (the next take makes another)
            drop(mem);
            self.shared.lock().made -= 1;
            return Err(io::Error::other("the buffer is smaller than its layout"));
        }
        if let Err(e) = mem.begin_write() {
            self.shared.give_back(mem);
            return Err(e);
        }
        Ok(Some(Writer {
            mem: Some(mem),
            shared: self.shared.clone(),
        }))
    }
}

/// What a frame says about its picture beside its layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameMeta {
    /// Sample aspect ratio; (1, 1) for square pixels.
    pub sar: (u32, u32),
    pub encoding: ColorEncoding,
    pub range: ColorRange,
}

/// A buffer being written. Dropped unfinished, it goes back to the pool.
pub struct Writer {
    mem: Option<Box<dyn Memory>>,
    shared: Arc<Shared>,
}

impl Writer {
    pub fn layout(&self) -> &Layout {
        &self.shared.layout
    }

    /// The buffer's bytes, exactly the layout's size.
    pub fn bytes(&mut self) -> &mut [u8] {
        let size = self.shared.layout.size as usize;
        match self.mem.as_mut() {
            Some(m) => &mut m.bytes()[..size],
            None => &mut [],
        }
    }

    /// Ends the CPU's writes and makes the frame the display takes.
    pub fn finish(mut self, meta: FrameMeta) -> io::Result<Frame> {
        let Some(mut mem) = self.mem.take() else {
            return Err(io::Error::other("the buffer is gone"));
        };
        if let Err(e) = mem.end_write() {
            self.shared.give_back(mem);
            return Err(e);
        }
        let l = &self.shared.layout;
        let desc = PrimeDesc {
            objects: vec![PrimeObject {
                fd: mem.fd(),
                size: l.size,
                modifier: MOD_LINEAR,
            }],
            format: l.format.fourcc,
            planes: (0..l.planes)
                .map(|i| PrimePlane {
                    object: 0,
                    offset: l.offset[i],
                    pitch: l.pitch[i],
                })
                .collect(),
            width: l.width,
            height: l.height,
            crop_left: 0,
            crop_top: 0,
            sar: meta.sar,
            encoding: meta.encoding,
            range: meta.range,
        };
        Ok(Frame {
            mem: Some(mem),
            desc,
            shared: self.shared.clone(),
        })
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if let Some(mut m) = self.mem.take() {
            // the bracket closes even for a buffer given up on
            let _ = m.end_write();
            self.shared.give_back(m);
        }
    }
}

/// A finished frame in a pool buffer; dropping it gives the buffer back.
pub struct Frame {
    mem: Option<Box<dyn Memory>>,
    desc: PrimeDesc,
    shared: Arc<Shared>,
}

impl PrimeFrame for Frame {
    fn desc(&self) -> &PrimeDesc {
        &self.desc
    }
    fn holdable(&self) -> Holdable {
        Holdable::Software
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        if let Some(m) = self.mem.take() {
            self.shared.give_back(m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::{self, YUV420};

    fn meta() -> FrameMeta {
        FrameMeta {
            sar: (1, 1),
            encoding: ColorEncoding::Bt709,
            range: ColorRange::Limited,
        }
    }

    #[test]
    fn buffers_are_made_as_needed_and_come_back_when_the_frame_goes() {
        let alloc = Arc::new(MemoryAllocator::new());
        let layout = formats::layout(YUV420, 1920, 1080).unwrap();
        let pool = Pool::new(alloc.clone(), layout, 3);
        let mut frames = Vec::new();
        for _ in 0..3 {
            let mut w = pool.take(Duration::ZERO).unwrap().unwrap();
            assert_eq!(w.bytes().len() as u64, layout.size);
            w.bytes()[0] = 1;
            frames.push(w.finish(meta()).unwrap());
        }
        assert_eq!(pool.counts(), (3, 0));
        // full: nothing within the wait
        assert!(pool.take(Duration::from_millis(5)).unwrap().is_none());
        let fds: Vec<RawFd> = frames.iter().map(|f| f.desc().objects[0].fd).collect();
        assert_eq!(fds.len(), 3);
        assert!(fds[0] != fds[1] && fds[1] != fds[2]);
        // the descriptor is the layout's
        let d = frames[0].desc();
        assert_eq!(d.format, YUV420);
        assert_eq!(d.planes.len(), 3);
        assert_eq!(d.planes[1].offset, layout.offset[1]);
        assert_eq!(d.planes[2].pitch, layout.pitch[2]);
        assert_eq!((d.width, d.height), (1920, 1080));
        assert_eq!(d.objects[0].modifier, MOD_LINEAR);
        // a frame released (the display flipped away from it) is the next one written
        let released = frames.remove(1).desc().objects[0].fd;
        let w = pool.take(Duration::ZERO).unwrap().unwrap();
        assert_eq!(w.finish(meta()).unwrap().desc().objects[0].fd, released);
        assert_eq!(alloc.allocated.load(Ordering::Relaxed), 3);
        // every write was bracketed
        assert_eq!(
            alloc.begins.load(Ordering::Relaxed),
            alloc.ends.load(Ordering::Relaxed)
        );
    }

    #[test]
    fn a_waiting_take_gets_the_buffer_another_thread_releases() {
        let alloc = Arc::new(MemoryAllocator::new());
        let layout = formats::layout(YUV420, 64, 64).unwrap();
        let pool = Pool::new(alloc, layout, 1);
        let f = pool
            .take(Duration::ZERO)
            .unwrap()
            .unwrap()
            .finish(meta())
            .unwrap();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            drop(f);
        });
        let w = pool.take(Duration::from_secs(5)).unwrap();
        assert!(w.is_some());
        t.join().unwrap();
    }

    #[test]
    fn an_unfinished_buffer_goes_back_and_a_failed_allocation_is_an_error() {
        let mut alloc = MemoryAllocator::new();
        alloc.limit = Some(1);
        let alloc = Arc::new(alloc);
        let layout = formats::layout(YUV420, 64, 64).unwrap();
        let pool = Pool::new(alloc.clone(), layout, 2);
        drop(pool.take(Duration::ZERO).unwrap().unwrap());
        assert_eq!(pool.counts(), (1, 1));
        // the free one first, then the heap is asked and refuses
        let a = pool.take(Duration::ZERO).unwrap().unwrap();
        assert!(pool.take(Duration::ZERO).is_err());
        assert_eq!(pool.counts(), (1, 0));
        drop(a);
        assert_eq!(
            alloc.begins.load(Ordering::Relaxed),
            alloc.ends.load(Ordering::Relaxed)
        );
    }

    #[test]
    fn the_pool_outlives_itself_while_frames_are_out() {
        let alloc = Arc::new(MemoryAllocator::new());
        let layout = formats::layout(YUV420, 64, 64).unwrap();
        let pool = Pool::new(alloc, layout, 2);
        let f = pool
            .take(Duration::ZERO)
            .unwrap()
            .unwrap()
            .finish(meta())
            .unwrap();
        drop(pool);
        // the frame still holds its buffer, then gives it back to nobody: all freed
        assert_eq!(f.desc().width, 64);
        drop(f);
        // (the allocator was moved into the pool: count through a second one)
        let alloc = Arc::new(MemoryAllocator::new());
        let pool = Pool::new(alloc.clone(), layout, 2);
        let f = pool
            .take(Duration::ZERO)
            .unwrap()
            .unwrap()
            .finish(meta())
            .unwrap();
        drop(pool);
        assert_eq!(alloc.live.load(Ordering::Relaxed), 1);
        drop(f);
        assert_eq!(alloc.live.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_heap_name_is_a_name_not_a_path() {
        for bad in ["", "..", "../x", "a/b"] {
            assert_eq!(
                DmaHeap::open(bad).err().map(|e| e.kind()),
                Some(io::ErrorKind::InvalidInput)
            );
        }
        // whatever this machine has, a missing heap is an error, not a panic
        assert!(DmaHeap::open("tern-no-such-heap").is_err());
    }
}
