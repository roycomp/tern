// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The video tap (ADR-0012, point 4): the video picture on screen, lent to a GPU front end to
//! sample under glass. Part of the GPU path ([`crate::plane::gpu`]): asked for with
//! [`crate::plane::gpu::GpuPlane::set_tap`], taken with `tap`, given back with `untap`, and
//! its news ([`TapEvent`]) told in the plane's events ([`crate::plane::gpu::GpuEvent::Video`]),
//! in order with the flips.
//!
//! # Off by default
//!
//! Nothing changes in playback until a UI asks for the tap: no event, no frame held, no
//! buffer more. The tap goes with the lent set: asked for while one is lent, it ends with it
//! (given back or revoked: its pictures are revoked first). Asked for, the core makes room for the frames a UI may hold
//! ([`MAX_TAPS`] more decoder buffers) from the next decoder it opens (the next file, or the
//! next seek that opens one): a picture decoded before that is [`Unavailable::NoRoom`].
//!
//! # What a tap is
//!
//! A [`TapFrame`]: the decoder's buffer of the picture on screen as the display scans it out
//! (a DRM PRIME frame): its dma-bufs ([`TapObject`]), its format and modifier as DRM numbers
//! (`fourcc`, `modifier`, as `EGL_EXT_image_dma_buf_import(_modifiers)` takes them), its
//! planes ([`TapPlane`]), the part that shows ([`TapFrame::crop`]) and its pixel aspect, its
//! colour ([`TapColour`]: matrix and range as the video plane converts it, primaries,
//! transfer and HDR metadata as the stream's), which picture it is ([`PictureId`]) and the
//! flip it went on screen at. On the box, hardware-decoded HEVC is `P030` (10 bits) or `NV12`
//! (8 bits) in Broadcom's 128-byte column layout (`DRM_FORMAT_MOD_BROADCOM_SAND128` with its
//! column height): two planes in one dma-buf. Software-decoded video is
//! [`Unavailable::Software`].
//!
//! # Who owns what, and for how long
//!
//! - The [`TapObject::fd`]s are the UI's own (duplicates the core made): it closes them when it
//!   likes, usually right after importing them.
//! - The picture is held for the UI from [`crate::plane::gpu::GpuPlane::tap`] until it gives it
//!   back (`untap`, with the fence of its last GPU work that reads it: the core keeps holding
//!   it until that fence has signalled), or until the core revokes it
//!   ([`TapEvent::Revoked`]). While held, the decoder doesn't reuse its buffer, so what the
//!   UI samples is that picture.
//! - At most [`MAX_TAPS`] pictures are held at once (given back but with a fence not yet
//!   signalled counts); one more is refused [`TapError::Limit`]. The decoder has that many
//!   buffers more, so a UI holding its taps never starves decoding. A UI takes a picture,
//!   draws it once into a backdrop of its own and gives it back: holding one is the rule, two
//!   the most.
//! - [`TapEvent::Revoked`]: the core no longer holds the picture (the file stopped, the decoder
//!   closed, the tap turned off, the display closed). The UI drops its imports of it and
//!   forgets it (`untap` of it is no longer needed, and harmless); what it would sample after
//!   is undefined content, never unsafe memory (the dma-buf lives as long as an import holds
//!   it).
//!
//! # Events
//!
//! While the tap is on, each new picture on screen is a [`TapEvent::Picture`] (at the video's
//! rate, with the flip it went up at); [`TapEvent::Stopped`] when no video shows;
//! [`TapEvent::Unavailable`] when the video shown can't be tapped (told once until that
//! changes). Turning the tap on tells the state at once.

use std::os::fd::OwnedFd;

use crate::plane::gpu::Flip;
use crate::playback::status::{ColourTags, HdrMetadata};

/// Pictures a UI may hold at once (the core reserves as many more decoder buffers).
pub const MAX_TAPS: u32 = 2;

/// A tap: one picture lent once. Ids rise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TapId(pub u64);

/// A picture on screen, by the display's count of the video pictures it has shown: the same
/// id is the same picture (a UI tapping again needn't draw its backdrop again).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PictureId(pub u64);

/// One dma-buf of a tapped picture, and its size in bytes.
#[derive(Debug)]
pub struct TapObject {
    pub fd: OwnedFd,
    pub size: u64,
}

/// One plane of a tapped picture: in which object ([`TapFrame::objects`]), from where, how
/// many bytes a row (for a column layout, the column height in its own unit, as DRM's
/// framebuffer takes it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TapPlane {
    pub object: u32,
    pub offset: u32,
    pub pitch: u32,
}

/// The visible part of a picture, in its buffer's pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TapCrop {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

/// A picture's colour, to convert it as the video plane does and to map its range for the
/// UI's layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TapColour {
    /// The matrix and range: as the video plane converts this picture (its `COLOR_ENCODING`
    /// and `COLOR_RANGE`: BT.601 as `Smpte170M`, BT.709, BT.2020 non-constant); the primaries
    /// and transfer: the stream's, where it tags them, else what the core takes it to be
    /// (`playback::status::VideoColour::assumed`). The stream's, not the output's: HDR video
    /// on an output that fell back to SDR is still PQ here.
    pub tags: ColourTags,
    /// The stream's static HDR metadata (mastering display, MaxCLL, MaxFALL), for an HDR
    /// stream; none for SDR.
    pub hdr: Option<HdrMetadata>,
}

/// A picture lent ([`crate::plane::gpu::GpuPlane::tap`]); the module's comment has the rules.
#[derive(Debug)]
pub struct TapFrame {
    pub tap: TapId,
    pub picture: PictureId,
    /// DRM's fourcc (`drm_fourcc.h`) and modifier.
    pub fourcc: u32,
    pub modifier: u64,
    /// The buffer's size in pixels, to import it with (the visible part is `crop`).
    pub width: u32,
    pub height: u32,
    pub crop: TapCrop,
    /// The pixels' aspect, (1, 1) for square.
    pub pixel_aspect: (u32, u32),
    pub objects: Vec<TapObject>,
    pub planes: Vec<TapPlane>,
    pub colour: TapColour,
    /// The flip it went on screen at.
    pub shown: Flip,
}

/// Why the video on screen can't be tapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unavailable {
    /// Decoded in software: its buffers come from a small pool the decoder waits on.
    Software,
    /// Its decoder was opened before the tap was asked for, with no buffer to spare: from the
    /// next decoder on.
    NoRoom,
}

/// Why no picture was lent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TapError {
    /// The tap is off ([`crate::plane::gpu::GpuPlane::set_tap`]), or not offered.
    Off,
    /// No video picture on screen.
    NoPicture,
    Unavailable(Unavailable),
    /// [`MAX_TAPS`] held already: give one back.
    Limit,
    /// No display.
    NotReady,
    /// The picture's descriptors couldn't be made (the system's number).
    Failed {
        errno: Option<i32>,
    },
}

/// The tap's news, while it is on ([`crate::plane::gpu::GpuEvent::Video`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TapEvent {
    /// A new picture went on screen at `flip`.
    Picture { picture: PictureId, flip: Flip },
    /// No video shows (none yet, or the file stopped).
    Stopped,
    /// The video shown can't be tapped.
    Unavailable(Unavailable),
    /// `tap` is no longer held: drop every import of it.
    Revoked { tap: TapId },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_order() {
        assert!(TapId(1) < TapId(2));
        assert!(PictureId(7) < PictureId(8));
        assert_eq!(MAX_TAPS, 2);
    }
}
