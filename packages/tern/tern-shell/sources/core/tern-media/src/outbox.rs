// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What an audio sink has made and written, as units that each start on a boundary the
//! stream may be cut at: an IEC 61937 burst (whole), a run of pause bursts (each period), a
//! silence or decoded LPCM (any frame). Units wait in order, the front one perhaps partly
//! written; written ones are kept for as long as the PCM may still hold them, so a rewind can
//! take the PCM back to a boundary and put the real audio taken back in front again (a pause
//! with the audio kept alive), or drop it (a seek). Pure: the Pi's sink and the fake share it.

use std::collections::VecDeque;

/// The most a sink's write gives the PCM at once: 10 ms. A write reaches the PCM only when
/// alsa-lib's iec958 plugin has converted all of it (a buffer of HBR, 160 ms of 8 channels at
/// 192 kHz, takes about 6 ms on the Pi: a parity loop per subframe), so a large write leaves
/// the hardware on what was queued before it for that long: after a rewind that kept 10 ms,
/// too long. In 10 ms pieces each is on the PCM within a fraction of a millisecond.
pub const WRITE_MAX_US: u64 = 10_000;

/// [`WRITE_MAX_US`] in frames at `rate`, in whole runs of `align` (at least one run). A unit
/// that can't be cut (an IEC 61937 burst) goes out whole even when it is longer
/// ([`Outbox::write_frames`]).
pub fn write_cap(rate: u32, align: u64) -> u64 {
    let align = align.max(1);
    (u64::from(rate) * WRITE_MAX_US / 1_000_000 / align * align).max(align)
}

/// The silent frames a sink queues for `asked` frames of silence (a lead-in, a gap's fill):
/// whole runs of `align`, rounded up; or, where the silence is empty MAT bursts of `burst`
/// frames, whole bursts: rounded up for a `lead_in` (the clock's base moves back by what is
/// added, so the stream's first frame still lands where its time says and the picture's
/// first frame stays due), to the nearest for a gap's fill inside a stream (the sound after
/// it then comes at most half a burst, 10 ms, early or late).
pub fn silence_frames(asked: u64, align: u64, burst: u64, lead_in: bool) -> u64 {
    if burst > 0 && asked > 0 {
        let n = if lead_in {
            asked.div_ceil(burst)
        } else {
            (asked + burst / 2) / burst
        };
        return n * burst;
    }
    let align = align.max(1);
    asked.div_ceil(align) * align
}

/// Frames that start on a boundary.
#[derive(Debug)]
struct Unit {
    bytes: Vec<u8>,
    /// Audio of the stream (not idle fill).
    real: bool,
    /// A boundary every this many frames inside the unit (its whole length for a burst).
    step: usize,
}

#[derive(Debug)]
pub struct Outbox {
    frame_bytes: usize,
    pending: VecDeque<Unit>,
    /// Bytes of the front pending unit already written.
    front_off: usize,
    sent: VecDeque<Unit>,
    sent_frames: u64,
    /// How much written audio to remember: the PCM's buffer and a burst.
    keep_frames: u64,
}

impl Outbox {
    pub fn new(frame_bytes: usize, keep_frames: u64) -> Self {
        Outbox {
            frame_bytes: frame_bytes.max(1),
            pending: VecDeque::new(),
            front_off: 0,
            sent: VecDeque::new(),
            sent_frames: 0,
            keep_frames,
        }
    }

    fn frames(&self, u: &Unit) -> u64 {
        (u.bytes.len() / self.frame_bytes) as u64
    }

    /// Appends a unit: `step` frames between its boundaries (0: the whole unit is one).
    pub fn push(&mut self, mut bytes: Vec<u8>, real: bool, step: usize) {
        bytes.truncate(bytes.len() / self.frame_bytes * self.frame_bytes);
        if bytes.is_empty() {
            return;
        }
        let len = bytes.len() / self.frame_bytes;
        let step = if step == 0 { len } else { step };
        self.pending.push_back(Unit { bytes, real, step });
    }

    /// Idle fill to go out before the real audio that waits (a pause's, taken back), after
    /// the front unit if it is partly written.
    pub fn push_idle_front(&mut self, bytes: Vec<u8>, step: usize) {
        let at = usize::from(self.front_off > 0).min(self.pending.len());
        let len = bytes.len() / self.frame_bytes;
        if len == 0 {
            return;
        }
        self.pending.insert(
            at,
            Unit {
                bytes,
                real: false,
                step: step.max(1),
            },
        );
    }

    pub fn pending_frames(&self) -> u64 {
        let all: u64 = self.pending.iter().map(|u| self.frames(u)).sum();
        all - (self.front_off / self.frame_bytes) as u64
    }

    /// Pending frames of the stream's own audio.
    pub fn real_pending_frames(&self) -> u64 {
        let mut n = 0;
        for (i, u) in self.pending.iter().enumerate() {
            if u.real {
                n += self.frames(u);
                if i == 0 {
                    n -= (self.front_off / self.frame_bytes) as u64;
                }
            }
        }
        n
    }

    /// Whether idle fill waits before anything else.
    pub fn idle_first(&self) -> bool {
        self.pending.front().is_some_and(|u| !u.real)
    }

    /// Whether the front unit is partly written (it goes out whole before anything else).
    pub fn front_started(&self) -> bool {
        self.front_off > 0
    }

    /// The rest of the front unit, to write.
    pub fn front_bytes(&self) -> &[u8] {
        match self.pending.front() {
            Some(u) => &u.bytes[self.front_off..],
            None => &[],
        }
    }

    /// The frames of [`Outbox::front_bytes`] one write gives the PCM, with `room` frames free
    /// in it: at most `cap` ([`write_cap`]), ending on one of the front unit's boundaries,
    /// its end or every `step` frames, and else in whole runs of `align`. One write is what
    /// an underrun can separate from the next (a write that lands on a PCM already dry is
    /// lost whole), so a unit that can't be cut (a burst: its step is its length; empty MAT
    /// frames: every burst) goes out to its next boundary in one write even when that is
    /// more than `cap`, and waits (0) while the PCM has room for less: never half a burst on
    /// the wire with its other half lost. A unit cut every few frames (silence, pause bursts
    /// within a run, LPCM) goes out in pieces of at most `cap`, as much as there is room for.
    pub fn write_frames(&self, cap: u64, room: u64, align: u64) -> u64 {
        let Some(u) = self.pending.front() else {
            return 0;
        };
        let fb = self.frame_bytes;
        let (len, off) = ((u.bytes.len() / fb) as u64, (self.front_off / fb) as u64);
        let rest = len.saturating_sub(off);
        let (align, step) = (align.max(1), (u.step as u64).max(1));
        let most = rest.min(room);
        if step <= align {
            let n = most.min(cap.max(align));
            return if n == rest { n } else { n / align * align };
        }
        let to_next = (step - off % step).min(rest);
        if most < to_next {
            return 0;
        }
        let n = most.min(cap.max(to_next));
        if n == rest {
            n
        } else {
            to_next + (n - to_next) / step * step
        }
    }

    /// `frames` of [`Outbox::front_bytes`] were written.
    pub fn written(&mut self, frames: u64) {
        self.front_off += frames as usize * self.frame_bytes;
        let done = self
            .pending
            .front()
            .is_some_and(|u| self.front_off >= u.bytes.len());
        if done && let Some(u) = self.pending.pop_front() {
            self.front_off = 0;
            self.sent_frames += self.frames(&u);
            self.sent.push_back(u);
            while self.sent.len() > 1
                && let Some(old) = self.sent.front()
                && self.sent_frames - self.frames(old) >= self.keep_frames
            {
                self.sent_frames -= self.frames(old);
                self.sent.pop_front();
            }
        }
    }

    /// Forgets the idle fill that waits and all that was written (the PCM was dropped); the
    /// stream's audio waits on, a unit partly written to go whole.
    pub fn drop_idle(&mut self) {
        self.pending.retain(|u| u.real);
        self.front_off = 0;
        self.sent.clear();
        self.sent_frames = 0;
    }

    /// Drops what waits (a seek: the old position's audio), but the rest of a unit already
    /// partly written, which goes out whole first (no longer counted as the stream's).
    pub fn clear_pending(&mut self) {
        let started = self.front_off > 0;
        let front = self.pending.pop_front();
        self.pending.clear();
        if let (true, Some(mut u)) = (started, front) {
            u.real = false;
            self.pending.push_back(u);
        } else {
            self.front_off = 0;
        }
    }

    /// Forgets what was written (the PCM ran dry and was prepared again: none of it can be
    /// taken back). A unit partly written goes on from where it was: its head played.
    pub fn forget_written(&mut self) {
        self.sent.clear();
        self.sent_frames = 0;
    }

    /// The most frames, at most `can`, that taking back from the end of what was written
    /// lands on a boundary.
    pub fn rewind_to(&self, can: u64) -> u64 {
        let mut acc = 0u64;
        let mut parts: Vec<(u64, u64)> = Vec::new();
        if self.front_off > 0
            && let Some(u) = self.pending.front()
        {
            parts.push(((self.front_off / self.frame_bytes) as u64, u.step as u64));
        }
        parts.extend(
            self.sent
                .iter()
                .rev()
                .map(|u| (self.frames(u), u.step as u64)),
        );
        for (len, step) in parts {
            if acc + len <= can {
                acc += len;
                continue;
            }
            // the boundary inside nearest the unit's end that is still within `can`
            let room = can - acc;
            let b = (len - room).div_ceil(step.max(1)) * step.max(1);
            if b < len {
                acc += len - b;
            }
            return acc;
        }
        acc
    }

    /// Drops the idle fill that waits; of an idle unit partly written only the rest of its
    /// current period stays (a pause burst is never cut).
    pub fn drop_pending_idle(&mut self) {
        let fb = self.frame_bytes;
        let started = self.front_off > 0;
        let mut first = true;
        self.pending.retain_mut(|u| {
            let keep = if first && started {
                if !u.real {
                    let period = u.step.max(1) * fb;
                    let end = self.front_off.div_ceil(period) * period;
                    u.bytes.truncate(end.min(u.bytes.len()));
                }
                true
            } else {
                u.real
            };
            first = false;
            keep
        });
    }

    /// Takes `frames` back off the end of what was written (what the PCM took back: from
    /// [`Outbox::rewind_to`], or less when the PCM took less). The stream's own audio taken
    /// back waits again in front of what is pending when `replay`, else is dropped; idle fill
    /// is dropped. A unit cut off its boundaries (the PCM took back less than asked) stays at
    /// the front, partly written, and goes out whole before anything else: a burst is never
    /// torn (after a seek its rest is no longer counted as the stream's; an idle unit only
    /// finishes its period). Returns the frames of the stream's own audio taken back.
    pub fn take_back(&mut self, mut frames: u64, replay: bool) -> u64 {
        let fb = self.frame_bytes;
        let mut real = 0;
        // the front unit's written part is the newest
        if self.front_off > 0 {
            let written = (self.front_off / fb) as u64;
            let n = frames.min(written);
            frames -= n;
            let head = written - n;
            if let Some(u) = self.pending.front_mut() {
                if u.real {
                    real += n;
                }
                let step = u.step.max(1) as u64;
                if head > 0 && !head.is_multiple_of(step) {
                    // torn: it finishes from where the PCM now ends
                    self.front_off = head as usize * fb;
                    if !replay {
                        u.real = false;
                    }
                    return real;
                }
                if head > 0 {
                    // on a boundary: the head stays written, the rest waits or goes
                    let tail = u.bytes.split_off(head as usize * fb);
                    let done = Unit {
                        bytes: std::mem::replace(&mut u.bytes, tail),
                        real: u.real,
                        step: u.step,
                    };
                    self.sent_frames += (done.bytes.len() / fb) as u64;
                    self.sent.push_back(done);
                }
                self.front_off = 0;
                let keep = u.real && replay;
                if !keep {
                    self.pending.pop_front();
                }
            }
            if head > 0 {
                return real;
            }
        }
        while frames > 0 {
            let Some(mut u) = self.sent.pop_back() else {
                break;
            };
            let len = self.frames(&u);
            self.sent_frames -= len;
            let n = frames.min(len);
            frames -= n;
            let head = len - n;
            if u.real {
                real += n;
            }
            let step = u.step.max(1) as u64;
            if head > 0 && !head.is_multiple_of(step) {
                // torn: back to the front, partly written, to finish before anything else
                if !replay {
                    u.real = false;
                }
                if !u.real {
                    let end = (head.div_ceil(step) * step) as usize * fb;
                    u.bytes.truncate(end.min(u.bytes.len()));
                }
                self.front_off = head as usize * fb;
                self.pending.push_front(u);
                return real;
            }
            if head > 0 {
                let tail = u.bytes.split_off(head as usize * fb);
                let done = Unit {
                    bytes: std::mem::replace(&mut u.bytes, tail),
                    real: u.real,
                    step: u.step,
                };
                self.sent_frames += self.frames(&done);
                self.sent.push_back(done);
            }
            if u.real && replay {
                self.pending.push_front(u);
            }
        }
        real
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Units whose bytes are their own index, frames of 4 bytes.
    fn unit(i: u8, frames: usize) -> Vec<u8> {
        vec![i; frames * 4]
    }

    fn write_all(o: &mut Outbox, out: &mut Vec<u8>) {
        loop {
            let b = o.front_bytes().to_vec();
            if b.is_empty() {
                return;
            }
            out.extend_from_slice(&b);
            o.written((b.len() / 4) as u64);
        }
    }

    /// Writes as a sink makes them, `room` free each time, until nothing more goes: the
    /// sizes of the writes.
    fn writes(o: &mut Outbox, cap: u64, room: u64, align: u64) -> Vec<u64> {
        let mut sizes = Vec::new();
        loop {
            let n = o.write_frames(cap, room, align);
            if n == 0 {
                return sizes;
            }
            o.written(n);
            sizes.push(n);
        }
    }

    /// A burst is one write whatever the cap (a TrueHD burst of 3,840 frames against the
    /// 10 ms cap of 1,920 at 192 kHz), and waits while the PCM has room for less; runs of
    /// silence and LPCM go out in pieces of the cap, as much as there is room for, in whole
    /// runs of 64 on HBR; a run of pause bursts is cut only between bursts.
    #[test]
    fn a_write_never_ends_inside_a_burst() {
        let mut o = Outbox::new(4, 100_000);
        o.push(unit(1, 3840), true, 0);
        o.push(unit(2, 3840), true, 0);
        assert_eq!(
            o.write_frames(1920, 3839, 64),
            0,
            "no room for a whole burst: none"
        );
        assert_eq!(writes(&mut o, 1920, 30_720, 64), [3840, 3840]);
        // silence in runs of 64: the cap's pieces, the last as long as the rest
        o.push(unit(3, 5000), false, 64);
        assert_eq!(
            o.write_frames(1920, 1000, 64),
            960,
            "room for 1,000: 15 runs"
        );
        assert_eq!(writes(&mut o, 1920, 30_720, 64), [1920, 1920, 1160]);
        // empty MAT frames: one unit of three bursts, a boundary every 3,840
        o.push(unit(4, 3 * 3840), false, 3840);
        assert_eq!(o.write_frames(1920, 30_720, 64), 3840);
        assert_eq!(
            o.write_frames(9000, 30_720, 64),
            7680,
            "a larger cap: whole bursts"
        );
        assert_eq!(o.write_frames(1920, 5000, 64), 3840, "room for one");
        assert_eq!(writes(&mut o, 1920, 30_720, 64), [3840, 3840, 3840]);
        // AC3 at 48 kHz: pause bursts every 3 frames, bursts of 1,536; the cap 480
        o.push(unit(5, 300), false, 3);
        o.push(unit(6, 1536), true, 0);
        assert_eq!(o.write_frames(480, 100, 1), 99, "pause bursts whole");
        assert_eq!(writes(&mut o, 480, 7680, 1), [300, 1536]);
        // decoded LPCM: anywhere
        o.push(unit(7, 1000), true, 1);
        assert_eq!(writes(&mut o, 480, 7680, 1), [480, 480, 40]);
    }

    /// A burst a rewind tore (the PCM took back less than asked) finishes to its end in one
    /// write.
    #[test]
    fn a_torn_burst_finishes_in_one_write() {
        let mut o = Outbox::new(4, 100_000);
        o.push(unit(1, 3840), true, 0);
        o.written(1000);
        assert_eq!(o.write_frames(1920, 30_720, 64), 2840);
        assert_eq!(o.write_frames(1920, 2000, 64), 0);
    }

    #[test]
    fn a_rewind_lands_on_a_burst_boundary_and_puts_the_audio_back() {
        let mut o = Outbox::new(4, 10_000);
        for i in 0..4 {
            o.push(unit(i, 1536), true, 0);
        }
        let mut out = Vec::new();
        write_all(&mut o, &mut out);
        // 2000 frames may go back: one burst (1536) does, not part of the next
        assert_eq!(o.rewind_to(2000), 1536);
        assert_eq!(o.rewind_to(1535), 0);
        assert_eq!(o.rewind_to(1536 * 3 + 10), 1536 * 3);
        assert_eq!(o.take_back(1536 * 2, true), 1536 * 2);
        assert_eq!(o.real_pending_frames(), 1536 * 2);
        // written again in order
        let mut again = Vec::new();
        write_all(&mut o, &mut again);
        assert_eq!(again, [unit(2, 1536), unit(3, 1536)].concat());
    }

    #[test]
    fn idle_goes_before_the_audio_taken_back_and_is_dropped_by_a_rewind() {
        let mut o = Outbox::new(4, 10_000);
        o.push(unit(1, 1536), true, 0);
        o.push(unit(2, 1536), true, 0);
        let mut out = Vec::new();
        write_all(&mut o, &mut out);
        o.take_back(1536, true);
        // paused: idle in periods of 3 frames goes out first
        o.push_idle_front(unit(9, 300), 3);
        assert!(o.idle_first());
        let b = o.front_bytes().len();
        assert_eq!(b, 1200);
        o.written(300);
        assert!(!o.idle_first());
        // resumed: the idle comes back off to a period boundary (100 frames may: 99)
        assert_eq!(o.rewind_to(100), 99);
        assert_eq!(o.take_back(99, true), 0);
        let mut rest = Vec::new();
        write_all(&mut o, &mut rest);
        assert_eq!(rest, unit(2, 1536));
    }

    #[test]
    fn a_partly_written_unit_counts_back_to_its_start() {
        let mut o = Outbox::new(4, 10_000);
        o.push(unit(1, 1536), true, 0);
        o.push(unit(2, 1536), true, 0);
        o.written(1536);
        o.written(100);
        // inside the second burst: only its start is a boundary
        assert_eq!(o.rewind_to(99), 0);
        assert_eq!(o.rewind_to(100), 100);
        assert_eq!(o.take_back(100, true), 100);
        assert_eq!(o.front_bytes().len(), 1536 * 4);
        // LPCM: any frame
        let mut p = Outbox::new(8, 10_000);
        p.push(vec![0; 8 * 480], true, 1);
        p.written(300);
        assert_eq!(p.rewind_to(17), 17);
    }

    /// A PCM that took back less than asked, at every remainder: the wire still carries
    /// whole bursts only, idle after them, and (pausing) each burst of the stream once.
    #[test]
    fn a_short_rewind_never_tears_a_burst() {
        const B: usize = 48;
        for replay in [true, false] {
            for done in 0..=(3 * B as u64) {
                let mut o = Outbox::new(4, 10_000);
                let mut wire = Vec::new();
                for i in 1..=4u8 {
                    o.push(unit(i, B), true, 0);
                }
                write_all(&mut o, &mut wire);
                // asked for three bursts, the PCM took `done` frames back
                assert_eq!(o.rewind_to(3 * B as u64), 3 * B as u64);
                wire.truncate(wire.len() - done as usize * 4);
                o.take_back(done, replay);
                o.drop_pending_idle();
                if !replay {
                    o.clear_pending();
                }
                o.push_idle_front(unit(9, 6), 3);
                write_all(&mut o, &mut wire);
                // the wire: whole bursts of 48 frames (1..4), then idle (9), then (pausing)
                // the bursts taken back
                let frames: Vec<u8> = wire.chunks(4).map(|f| f[0]).collect();
                let mut seen = Vec::new();
                let mut i = 0;
                while i < frames.len() {
                    let v = frames[i];
                    let len = if v == 9 { 6 } else { B };
                    assert!(
                        frames[i..].len() >= len && frames[i..i + len].iter().all(|&f| f == v),
                        "replay {replay}, {done} back: torn at frame {i}: {:?}",
                        &frames[i..(i + len).min(frames.len())]
                    );
                    seen.push(v);
                    i += len;
                }
                let bursts: Vec<u8> = seen.iter().copied().filter(|&v| v != 9).collect();
                if replay {
                    assert_eq!(bursts, [1, 2, 3, 4], "{done}");
                } else {
                    assert!(
                        bursts.windows(2).all(|w| w[1] == w[0] + 1),
                        "{done}: {bursts:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn written_audio_is_kept_only_as_long_as_the_pcm_may_hold_it() {
        let mut o = Outbox::new(4, 3000);
        for i in 0..10 {
            o.push(unit(i, 1536), true, 0);
        }
        let mut out = Vec::new();
        write_all(&mut o, &mut out);
        assert!(o.sent_frames <= 3000 + 1536, "{}", o.sent_frames);
        assert_eq!(o.rewind_to(100_000), o.sent_frames);
    }
}
