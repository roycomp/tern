// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The UI's plane: the one handle a front end gets beside its link to the core (ADR-0011,
//! points 1 and 3). The core owns the display, its modes and the one atomic commit that
//! carries the video, the subtitles and the UI; the UI's plane is the top one (the video
//! below, the subtitles above the video, the UI above both), ARGB with premultiplied alpha,
//! transparent where the video shows. The core refits it to every mode it sets, in that
//! mode's own commit, so a UI never draws for a mode and never waits for a modeset: it draws
//! into a buffer the plane lends it and hands it back to go out with the next commit.
//!
//! The plane lends CPU frames ([`Plane::present`], ADR-0011's step 8): buffers of the
//! plane's size in ordinary mappable memory, lent for the drawing only, so a UI never draws
//! into one the display is scanning out. The buffers are the plane's size ([`PlaneInfo`]),
//! which the plane scales to the mode on screen (a 1920×1080 UI fills a 2160p screen). Beside
//! it, the GPU path ([`gpu`], ADR-0012): the buffers lent as dma-bufs to render into with the
//! GPU, handed back with a fence, and the display's flips told; a plane that offers it says so
//! ([`Plane::gpu`]). The tap on the video frame is a later step's.
//!
//! Pacing is the plane's, not the link's: what came of a frame ([`Presented`]) is the
//! answer to its own call, on the UI's thread, and grows there (when it flipped onto the
//! screen, a fence for its buffer's release); the link to the core carries only what changes
//! rarely ([`PlaneEvent`]), so a UI drawing at the screen's rate never wakes the core.
//!
//! A plane is driven from the UI's thread only. Its calls may wait on the display (its lock
//! is held through a modeset, a few hundred milliseconds; a frame given while no video plays
//! goes out in a commit of its own, up to a refresh): the UI's thread may wait, the core's
//! loop never does.

pub mod gpu;
pub mod tap;

/// The GPU plane's fake, for a UI's tests: behind the `fake` feature (`crate::fake`).
#[cfg(any(test, feature = "fake"))]
pub mod fake;

/// The curve a UI draws its colours through, for the output as it is now: on a PQ or HLG
/// output an sRGB UI would glare (the text UI puts its white at the 203 cd/m² of ITU-R
/// BT.2408).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Transfer {
    /// SDR (BT.709 / sRGB).
    Sdr,
    /// SMPTE ST 2084, an HDR10 video playing.
    Pq,
    /// ARIB STD-B67 / BT.2100 HLG, an HLG video playing.
    Hlg,
}

/// The plane as it is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PlaneInfo {
    /// Its buffers' size in pixels: every frame is this size, which the plane scales to the
    /// mode on screen.
    pub width: u32,
    pub height: u32,
    /// The output's curve.
    pub transfer: Transfer,
}

/// What happened to the plane, told on the UI's link ([`crate::ui::Next::Plane`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaneEvent {
    /// The plane can be drawn on: the display opened (soon after the start, or once a TV
    /// came). Until then [`Plane::present`] is refused [`PlaneError::NotReady`]; draw what
    /// should show now.
    Ready,
    /// What the plane shows may be stale: the output changed (its mode, the plane refitted to
    /// it, or its curve: [`Plane::info`]), or the player's state changed, and a frame given
    /// while it drove the commits may not have gone out; or the box slept, and the time and the
    /// day moved on with the program standing still ([`crate::power`], "Sleep"). Draw what
    /// should show again, an unchanged frame too.
    Redraw,
}

/// What came of a frame given to [`Plane::present`]. The plane makes it, a UI reads it; it
/// gains fields as the display tells more of a frame (when it flipped onto the screen, its
/// place in the flips, a fence for its buffer), so a UI's own plane in its tests makes it
/// with [`Presented::new`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Presented {
    /// Whether the frame was given to the display (`false`: `draw` gave it back unshown); a
    /// newer one given before the next commit takes its place.
    pub shown: bool,
    /// When the plane was done with it, on the link's clock ([`crate::ui::Core::now`]): by
    /// then a frame shown went out in a commit of its own (no video playing), or waits for
    /// the video's next frame.
    pub at: std::time::Duration,
}

impl Presented {
    pub fn new(shown: bool, at: std::time::Duration) -> Presented {
        Presented { shown, at }
    }
}

/// Why a frame wasn't shown, or the plane not taken off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaneError {
    /// No display yet: [`PlaneEvent::Ready`] says when there is one.
    NotReady,
    /// No buffer is free now (one on screen and one waiting for its flip), or none could be
    /// made (the display has no plane for the UI): try again shortly.
    Busy,
    /// The display refused the commit, with the system's number where there is one (the
    /// core's journal has its words): try again later.
    Failed { errno: Option<i32> },
}

/// A buffer lent to draw one frame into: ARGB8888, premultiplied alpha, linear: each pixel
/// four bytes in memory, blue, green, red, alpha (a little-endian `0xAARRGGBB`), all zero where
/// the video shows; `stride` bytes a row, `height` rows. What was in it before is not known:
/// a frame is drawn whole.
pub struct Frame<'a> {
    pixels: &'a mut [u8],
    width: u32,
    height: u32,
    stride: u32,
    transfer: Transfer,
}

impl<'a> Frame<'a> {
    /// A frame of `width` × `height` over `pixels`, `stride` bytes a row, for an output of
    /// `transfer`; none when the bytes don't hold that (a row shorter than its pixels, or
    /// fewer bytes than the rows).
    pub fn new(
        pixels: &'a mut [u8],
        width: u32,
        height: u32,
        stride: u32,
        transfer: Transfer,
    ) -> Option<Frame<'a>> {
        let row = (width as usize).checked_mul(4)?;
        let needed = (stride as usize).checked_mul(height as usize)?;
        if (stride as usize) < row || pixels.len() < needed {
            return None;
        }
        Some(Frame {
            pixels,
            width,
            height,
            stride,
            transfer,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Bytes per row (at least four times the width).
    pub fn stride(&self) -> u32 {
        self.stride
    }

    /// The output's curve when the buffer was lent.
    pub fn transfer(&self) -> Transfer {
        self.transfer
    }

    /// The bytes to draw into: at least `stride` × `height`.
    pub fn pixels(&mut self) -> &mut [u8] {
        self.pixels
    }
}

/// The UI's plane, as the core lends it to its front end ([`crate::ui::Ui::run`]).
pub trait Plane: Send {
    /// Its size and the output's curve now; none until the display is open
    /// ([`PlaneEvent::Ready`]).
    fn info(&self) -> Option<PlaneInfo>;

    /// Lends a free buffer to `draw`, which draws the whole frame into it and says whether to
    /// show it (`false`: it goes back unshown), then shows it on the plane with the next
    /// commit: the video's next frame while a file plays, else a commit of its own now (the
    /// call then waits for it, a refresh at most). `draw` isn't called when no buffer could
    /// be lent. What came of it is the answer ([`Presented`]): a UI that paces its frames
    /// paces on it, here on its own thread.
    fn present(
        &mut self,
        draw: &mut dyn FnMut(&mut Frame<'_>) -> bool,
    ) -> Result<Presented, PlaneError>;

    /// Takes the plane off (the video shows alone), with the next commit as for
    /// [`Plane::present`].
    fn hide(&mut self) -> Result<(), PlaneError>;

    /// The GPU path of the same plane ([`gpu`]), for a front end that renders with the GPU;
    /// none where the core offers only CPU frames (the default).
    fn gpu(&mut self) -> Option<&mut dyn gpu::GpuPlane> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_holds_its_rows() {
        let mut bytes = vec![0u8; 16 * 4];
        assert!(Frame::new(&mut bytes, 4, 4, 16, Transfer::Sdr).is_some());
        assert!(Frame::new(&mut bytes, 4, 3, 20, Transfer::Sdr).is_some());
        assert!(
            Frame::new(&mut bytes, 4, 4, 12, Transfer::Sdr).is_none(),
            "a short row"
        );
        assert!(
            Frame::new(&mut bytes, 4, 5, 16, Transfer::Sdr).is_none(),
            "too few bytes"
        );
        assert!(Frame::new(&mut bytes, u32::MAX, 1, u32::MAX, Transfer::Sdr).is_none());
        let mut f = Frame::new(&mut bytes, 4, 4, 16, Transfer::Pq).expect("a frame");
        assert_eq!(
            (f.width(), f.height(), f.stride(), f.transfer()),
            (4, 4, 16, Transfer::Pq)
        );
        f.pixels()[0] = 0xff;
        assert_eq!(bytes[0], 0xff);
    }

    /// A plane that doesn't say otherwise offers no GPU path (the core's today, a text UI's
    /// own in its tests): the text UI's path is unchanged by it.
    #[test]
    fn a_plane_offers_no_gpu_path_unless_it_says_so() {
        struct CpuOnly;
        impl Plane for CpuOnly {
            fn info(&self) -> Option<PlaneInfo> {
                None
            }
            fn present(
                &mut self,
                _draw: &mut dyn FnMut(&mut Frame<'_>) -> bool,
            ) -> Result<Presented, PlaneError> {
                Err(PlaneError::NotReady)
            }
            fn hide(&mut self) -> Result<(), PlaneError> {
                Ok(())
            }
        }
        let mut plane: Box<dyn Plane> = Box::new(CpuOnly);
        assert!(plane.gpu().is_none());
    }

    #[test]
    fn a_presented_frame_says_what_came_of_it() {
        let p = Presented::new(true, std::time::Duration::from_millis(16));
        assert!(p.shown);
        assert_eq!(p.at, std::time::Duration::from_millis(16));
        assert!(!Presented::new(false, std::time::Duration::ZERO).shown);
    }
}
