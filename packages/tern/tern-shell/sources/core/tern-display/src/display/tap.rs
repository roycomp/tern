// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The video tap (ADR-0012, point 4): the decoder's frame on screen lent to a GPU front end
//! with a lent set, to sample under glass.
//!
//! - **Off by default** ([`Display::tap_set`]): until a front end with a set lent asks, the
//!   frames are held as before (`Held::Own`), no event is made, the decoder opens with no
//!   buffer more ([`Display::tap_wanted`]). The commit path only counts the pictures and notes
//!   each one's flip. Giving the set back turns the tap off.
//! - **A tap** ([`Display::tap`]): the frame on screen (the newest flipped, `Inner::on_screen`),
//!   shared between the screen and the tap (`Held::Shared`, made so on the first tap of it):
//!   its dma-bufs duplicated for the caller, its layout as its framebuffer was made, its colour.
//!   Only a frame whose decoder has buffers to spare for it ([`Holdable::Yes`]); software
//!   frames (the scanout pool's few buffers, which their decoder waits on) are never lent.
//! - **The bound:** [`TAP_HOLD`] taps at most, given-back ones whose fence hasn't signalled
//!   counted; the decoder opened while the tap is on has as many buffers more, so the frames
//!   a UI holds never take one the decoder needs.
//! - **Given back** ([`Display::untap`]): held until the UI's fence has signalled, looked at
//!   with a zero-timeout poll at each refresh's commit and each tap call, never waited on.
//! - **Revoked** ([`TapNews::Revoked`]): when the decoder's frames go (the decoder closing or
//!   reopened, the video plane off, the display closing) and when the tap turns off: the hold
//!   is let go at once and the frame goes back to the decoder. What the UI samples after is
//!   some later picture, never freed memory: its import holds the dma-buf.

use std::os::fd::AsRawFd;

use tern_core::colour::{ColourTags, Matrix, Range};
use tern_core::hdr::HdrMetadata;

use super::gpu::{GpuEvent, GpuFlip};
use super::*;
use crate::device::Holdable;

/// Frames a UI may hold at once; the decoder opened while the tap is on has as many more.
pub const TAP_HOLD: u32 = 2;

/// A hardware decoder's frames beyond its reordering and threads: `settings`' (the
/// `extra_hw_frames` setting), and [`TAP_HOLD`] more for a decoder opened while the tap is on
/// (`tap_room`), so the frames a UI holds never take one decoding needs. A setting of 0
/// stays 0: it leaves the pool's size to the decoder, which keeps its own spares and may
/// grow, and adding to it would fix the pool at too few.
pub fn tap_extra_frames(settings: u32, tap_room: bool) -> u32 {
    if settings == 0 {
        return 0;
    }
    settings.saturating_add(if tap_room { TAP_HOLD } else { 0 })
}

/// A frame as the screen holds it: its own until the first tap of it, then shared with the
/// taps; dropping the last holder gives the buffer back to the decoder.
pub(crate) enum Held {
    Own(Box<dyn PrimeFrame>),
    Shared(Arc<Mutex<Box<dyn PrimeFrame>>>),
    /// Never seen outside [`Held::share`].
    Moving,
}

impl Held {
    fn with<T>(&self, f: impl FnOnce(&dyn PrimeFrame) -> T) -> Option<T> {
        match self {
            Held::Own(frame) => Some(f(frame.as_ref())),
            Held::Shared(frame) => {
                Some(f(frame.lock().unwrap_or_else(|p| p.into_inner()).as_ref()))
            }
            Held::Moving => None,
        }
    }

    fn holdable(&self) -> Holdable {
        self.with(|f| f.holdable()).unwrap_or(Holdable::NoRoom)
    }

    /// The frame shared, for a tap to hold.
    fn share(&mut self) -> Option<Arc<Mutex<Box<dyn PrimeFrame>>>> {
        if let Held::Own(_) = self
            && let Held::Own(frame) = std::mem::replace(self, Held::Moving)
        {
            *self = Held::Shared(Arc::new(Mutex::new(frame)));
        }
        match self {
            Held::Shared(frame) => Some(frame.clone()),
            Held::Own(_) | Held::Moving => None,
        }
    }
}

/// Why the frame on screen can't be tapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapUnavailable {
    /// Decoded in software (a scanout pool's buffer).
    Software,
    /// Its decoder was opened before the tap was asked for.
    NoRoom,
}

/// The stream's colour, as the player gives it ([`Display::set_video_colour`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoColour {
    /// The tags the file gives, each unspecified one filled with what the core takes it to be.
    pub tags: ColourTags,
    /// The stream's static HDR metadata, for HDR video (whatever the output went out as).
    pub hdr: Option<HdrMetadata>,
}

/// One dma-buf of a tapped frame, the caller's own, and its size.
#[derive(Debug)]
pub struct TapObject {
    pub fd: OwnedFd,
    pub size: u64,
}

/// A frame lent by [`Display::tap`].
#[derive(Debug)]
pub struct TapFrame {
    pub tap: u64,
    /// The display's count of the video frames it has shown: the same picture, the same id.
    pub picture: u64,
    pub format: u32,
    pub modifier: u64,
    /// The buffer's size (its framebuffer's), and the visible part in it.
    pub width: u32,
    pub height: u32,
    pub crop_left: u32,
    pub crop_top: u32,
    pub crop_width: u32,
    pub crop_height: u32,
    pub sar: (u32, u32),
    pub objects: Vec<TapObject>,
    pub planes: Vec<PrimePlane>,
    /// The matrix and range as the video plane converts the frame, the rest the stream's.
    pub colour: ColourTags,
    pub hdr: Option<HdrMetadata>,
    /// The flip the frame went on screen at.
    pub shown: GpuFlip,
}

/// Why no frame was lent.
#[derive(Debug)]
pub enum TapRefused {
    /// The tap is off.
    Off,
    /// No video frame on screen.
    NoPicture,
    Unavailable(TapUnavailable),
    /// [`TAP_HOLD`] held.
    Limit,
    /// A descriptor couldn't be duplicated.
    Failed(io::Error),
}

/// The tap's news, in the GPU path's events ([`super::gpu::GpuEvent::Video`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapNews {
    /// A new frame went on screen at `flip`.
    Picture { picture: u64, flip: GpuFlip },
    /// No video frame on screen.
    Stopped,
    /// The frame on screen can't be tapped.
    Unavailable(TapUnavailable),
    /// The tap is no longer held.
    Revoked { tap: u64 },
}

/// A frame a UI holds, or gave back with a fence not yet signalled.
struct Hold {
    tap: u64,
    /// Held, never read: the last holder's drop gives the buffer back to the decoder.
    #[allow(dead_code)]
    frame: Arc<Mutex<Box<dyn PrimeFrame>>>,
    /// Given back: held until this fence has signalled.
    returning: Option<OwnedFd>,
}

/// What the UI was told last, so a state is told once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Told {
    Nothing,
    Picture,
    Stopped,
    Unavailable(TapUnavailable),
}

/// The tap while it is on.
pub(crate) struct Tap {
    holds: Vec<Hold>,
    told: Told,
}

/// The tap's state kept on both paths: the picture count and the tap ids.
#[derive(Default)]
pub(crate) struct TapCounts {
    pub(crate) pictures: u64,
    pub(crate) taps: u64,
}

impl TapCounts {
    pub(crate) fn next_picture(&mut self) -> u64 {
        self.pictures += 1;
        self.pictures
    }
}

impl Inner {
    fn tap_tell(&mut self, news: TapNews) {
        let told = match news {
            TapNews::Picture { .. } => Told::Picture,
            TapNews::Stopped => Told::Stopped,
            TapNews::Unavailable(why) => Told::Unavailable(why),
            TapNews::Revoked { .. } => {
                self.gpu_push(GpuEvent::Video(news));
                return;
            }
        };
        let Some(tap) = self.tap.as_mut() else {
            return;
        };
        // a state once; each new picture
        if told != Told::Picture && tap.told == told {
            return;
        }
        tap.told = told;
        self.gpu_push(GpuEvent::Video(news));
    }

    /// Tells what is on screen now (the tap turned on, a frame flipped on).
    fn tap_tell_screen(&mut self) {
        let news = match self.on_screen.as_ref() {
            None => TapNews::Stopped,
            Some(s) => match s.frame.holdable() {
                Holdable::Yes => TapNews::Picture {
                    picture: s.picture,
                    flip: s.at.unwrap_or(GpuFlip {
                        sequence: 0,
                        time_us: 0,
                        period_ns: 0,
                    }),
                },
                Holdable::Software => TapNews::Unavailable(TapUnavailable::Software),
                Holdable::NoRoom => TapNews::Unavailable(TapUnavailable::NoRoom),
            },
        };
        self.tap_tell(news);
    }

    /// A new frame went on screen (the flip that put it there completed).
    pub(super) fn tap_flipped(&mut self) {
        if self.tap.is_some() {
            self.tap_tell_screen();
        }
    }

    /// The video plane shows nothing any more.
    pub(super) fn tap_stopped(&mut self) {
        if self.tap.is_some() {
            self.tap_tell(TapNews::Stopped);
        }
    }

    /// Lets every hold go: told for each one the UI still holds.
    pub(super) fn tap_revoke_all(&mut self, why: &str) {
        let Some(tap) = self.tap.as_mut() else {
            return;
        };
        let holds = std::mem::take(&mut tap.holds);
        if holds.is_empty() {
            return;
        }
        log!("video tap: {} frames let go ({why})", holds.len());
        for h in holds {
            if h.returning.is_none() {
                self.tap_tell(TapNews::Revoked { tap: h.tap });
            }
            // the frame goes back to its decoder here, unless the screen still shows it
            drop(h);
        }
    }

    /// Lets the holds given back whose fence has signalled go (a zero-timeout poll each).
    pub(super) fn tap_collect(&mut self) {
        let Some(tap) = self.tap.as_mut() else {
            return;
        };
        tap.holds
            .retain(|h| !h.returning.as_ref().is_some_and(fence_done));
    }

    /// The tap off (asked, or the set given back): every hold let go.
    pub(super) fn tap_off(&mut self, tell: bool) {
        if self.tap.is_none() {
            return;
        }
        if tell {
            self.tap_revoke_all("the tap is off");
        } else if let Some(tap) = self.tap.as_mut() {
            tap.holds.clear();
        }
        self.tap = None;
        log!("video tap: off");
    }
}

/// Whether a fence given with a tap has signalled (a zero-timeout poll); an error or a
/// hang-up counts as signalled, so no hold is kept for good.
fn fence_done(fd: &OwnedFd) -> bool {
    sys::poll_any_ready(&[fd.as_raw_fd()], Duration::ZERO).unwrap_or(true)
}

/// The colour a tapped frame is described with: the plane's matrix and range, the rest the
/// stream's.
fn tap_colour(desc: &PrimeDesc, video: Option<&VideoColour>) -> ColourTags {
    let mut tags = video.map(|v| v.tags).unwrap_or_default();
    tags.matrix = match desc.encoding {
        ColorEncoding::Bt601 => Matrix::Smpte170M,
        ColorEncoding::Bt709 => Matrix::Bt709,
        ColorEncoding::Bt2020 => Matrix::Bt2020Ncl,
    };
    tags.range = match desc.range {
        ColorRange::Limited => Range::Limited,
        ColorRange::Full => Range::Full,
    };
    tags
}

impl Display {
    /// Turns the video tap on or off; whether it is on now. It turns on only while a GPU
    /// front end has the set ([`Display::gpu_lend`]), and tells at once what is on screen.
    /// Off, the frames held are let go and told as revoked.
    pub fn tap_set(&self, on: bool) -> bool {
        let mut g = self.lock();
        if !on {
            g.tap_off(true);
            return false;
        }
        if g.tap.is_some() {
            return true;
        }
        if g.gpu.is_none() {
            return false;
        }
        g.tap = Some(Tap {
            holds: Vec::new(),
            told: Told::Nothing,
        });
        log!("video tap: on (decoders opened from now on keep {TAP_HOLD} frames more)");
        g.tap_tell_screen();
        true
    }

    /// Whether the tap is on: a decoder opened now keeps [`TAP_HOLD`] frames more for it.
    pub fn tap_wanted(&self) -> bool {
        self.lock().tap.is_some()
    }

    /// The stream's colour for the taps of its frames (the player, when a file's output is
    /// set); forgotten with the decoder's frames.
    pub fn set_video_colour(&self, colour: Option<VideoColour>) {
        self.lock().video_colour = colour;
    }

    /// Lends the frame on screen (the module's comment). Never waits.
    pub fn tap(&self) -> Result<TapFrame, TapRefused> {
        let mut g = self.lock();
        if g.tap.is_none() {
            return Err(TapRefused::Off);
        }
        g.tap_collect();
        let held = g.tap.as_ref().map_or(0, |t| t.holds.len());
        let Some(on_screen) = g.on_screen.as_ref() else {
            return Err(TapRefused::NoPicture);
        };
        match on_screen.frame.holdable() {
            Holdable::Yes => {}
            Holdable::Software => return Err(TapRefused::Unavailable(TapUnavailable::Software)),
            Holdable::NoRoom => return Err(TapRefused::Unavailable(TapUnavailable::NoRoom)),
        }
        if held >= TAP_HOLD as usize {
            return Err(TapRefused::Limit);
        }
        let video = g.video_colour;
        let picture = on_screen.picture;
        let shown = on_screen.at.unwrap_or(GpuFlip {
            sequence: 0,
            time_us: 0,
            period_ns: 0,
        });
        let described = on_screen.frame.with(|f| {
            let d = f.desc();
            let objects = d
                .objects
                .iter()
                .map(|o| sys::dup_fd(o.fd).map(|fd| TapObject { fd, size: o.size }))
                .collect::<io::Result<Vec<_>>>();
            (
                objects,
                TapFrame {
                    tap: 0,
                    picture,
                    format: d.format,
                    modifier: d.objects.first().map_or(0, |o| o.modifier),
                    width: d.width + d.crop_left,
                    height: d.height + d.crop_top,
                    crop_left: d.crop_left,
                    crop_top: d.crop_top,
                    crop_width: d.width,
                    crop_height: d.height,
                    sar: if d.sar.0 == 0 || d.sar.1 == 0 {
                        (1, 1)
                    } else {
                        d.sar
                    },
                    objects: Vec::new(),
                    planes: d.planes.clone(),
                    colour: tap_colour(d, video.as_ref()),
                    hdr: video.and_then(|v| v.hdr),
                    shown,
                },
            )
        });
        let Some((objects, mut frame)) = described else {
            return Err(TapRefused::NoPicture);
        };
        frame.objects = objects.map_err(TapRefused::Failed)?;
        let Some(shared) = g.on_screen.as_mut().and_then(|s| s.frame.share()) else {
            return Err(TapRefused::NoPicture);
        };
        g.tap_counts.taps += 1;
        frame.tap = g.tap_counts.taps;
        if let Some(t) = g.tap.as_mut() {
            t.holds.push(Hold {
                tap: frame.tap,
                frame: shared,
                returning: None,
            });
        }
        Ok(frame)
    }

    /// Gives a tap back: let go once `fence` (none: at once) has signalled. An unknown or
    /// revoked tap is ignored. Never waits.
    pub fn untap(&self, tap: u64, fence: Option<OwnedFd>) {
        let mut g = self.lock();
        let Some(t) = g.tap.as_mut() else {
            return;
        };
        if let Some(i) = t
            .holds
            .iter()
            .position(|h| h.tap == tap && h.returning.is_none())
        {
            match fence {
                Some(f) if !fence_done(&f) => t.holds[i].returning = Some(f),
                Some(_) | None => {
                    t.holds.remove(i);
                }
            }
        }
        g.tap_collect();
    }

    /// The frames held for taps now (given back ones waiting on their fence counted).
    pub fn tap_held(&self) -> usize {
        self.lock().tap.as_ref().map_or(0, |t| t.holds.len())
    }
}
