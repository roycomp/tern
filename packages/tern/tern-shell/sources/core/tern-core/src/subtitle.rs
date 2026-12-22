// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Subtitles, the pure part: which stream shows (and whether only its forced pictures), the
//! cues in time, a bitmap's palette to premultiplied ARGB (mapped for an HDR output), where
//! a picture goes on the screen, and text ([`text`]).
//!
//! The choice ([`choose_subtitle`]), by the mode (`TERN_SUBTITLES`, the settings' "Subtitles"):
//! - **off** (the default, docs/decisions/0021-subtitles-found-online.md): nothing, forced
//!   subtitles included, until the user picks something;
//! - **forced only**: what is meant to show even to someone who understands the
//!   audio (signs, a foreign-language scene). A stream flagged forced in the audio's language,
//!   else a picture stream (PGS, VobSub) in that language with only its pictures marked forced;
//!   none: nothing;
//! - **on**: the best stream in the earliest preferred subtitle language that has one
//!   (`TERN_SUB_LANG`, none by default), else in the audio's language: not forced-only tracks,
//!   not for the hearing impaired, then text before pictures (pictures first when there is no
//!   text renderer), then a file beside the media before the media's own streams, then the
//!   default flag, then the lowest index. With no preference and no audio language,
//!   every stream matches.
//!
//! A subtitle got online ([`SubtitleStream::online`]) shows only when it is picked: neither
//! mode takes one.
//!
//! Placement ([`place`]), the rule disc authoring implies: a canvas with the video's own aspect
//! (or an SD canvas, 720×576 or 720×480, shown at the video's display aspect) is mapped onto
//! the video's rectangle on the screen; any other canvas (a 1920×1080 PGS over a 1920×800
//! encode) is fitted into the screen keeping its aspect, so the text stays where it was
//! authored, below a cropped picture. Pictures are scaled by the plane, never on the CPU.
//!
//! HDR ([`ColourMap`]): on a PQ or HLG output a palette meant for SDR is mapped so that its
//! white sits at the graphics reference white of ITU-R BT.2408 (203 cd/m², 58 % PQ; 75 % HLG),
//! with BT.709 primaries carried into BT.2020. A UHD PGS track over PQ video is authored in PQ
//! and kept so, capped at that white. On an SDR output an SDR palette passes unchanged. The
//! cap scales a colour's three channels together, and HLG's inverse OOTF works on the
//! colour's luminance (BT.2100), so neither moves a colour's hue or saturation.
//!
//! Text ([`text`]): the renderer's seam, layout, style, blending and schedule.

use crate::language;
use crate::mode::{Rect, fit_rect};
use crate::status::Dynamic;

mod text;
pub use text::*;

/// What subtitles show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SubtitleMode {
    /// Nothing, forced subtitles included.
    #[default]
    Off,
    /// Forced subtitles in the audio's language only.
    ForcedOnly,
    /// A full track: the preferred subtitle language, else the audio's.
    On,
}

impl SubtitleMode {
    /// As the store and `TERN_SUBTITLES` write it.
    pub fn name(self) -> &'static str {
        match self {
            SubtitleMode::Off => "off",
            SubtitleMode::ForcedOnly => "forced",
            SubtitleMode::On => "on",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SubtitleMode::Off => "Off",
            SubtitleMode::ForcedOnly => "Forced only",
            SubtitleMode::On => "On",
        }
    }

    pub fn parse(v: &str) -> Option<SubtitleMode> {
        match v.trim().to_ascii_lowercase().as_str() {
            "off" | "0" | "none" => Some(SubtitleMode::Off),
            "forced" | "forced only" | "forced_only" => Some(SubtitleMode::ForcedOnly),
            "on" | "1" | "always" => Some(SubtitleMode::On),
            _ => None,
        }
    }

    pub const ALL: [SubtitleMode; 3] = [
        SubtitleMode::Off,
        SubtitleMode::ForcedOnly,
        SubtitleMode::On,
    ];
}

/// The bitmap subtitle decoders FFmpeg has in the image (by codec name); every other subtitle
/// decoder gives text, as ASS events.
pub const BITMAP_CODECS: [&str; 4] = ["hdmv_pgs_subtitle", "dvd_subtitle", "dvb_subtitle", "xsub"];

/// A subtitle stream as the file declares it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SubtitleStream {
    pub index: usize,
    /// FFmpeg's codec name ("hdmv_pgs_subtitle", "subrip").
    pub name: String,
    /// FFmpeg has a decoder for it.
    pub decodable: bool,
    /// The language tag as the file has it; empty when none.
    pub language: String,
    pub title: String,
    pub default: bool,
    /// The whole track is forced subtitles (container disposition).
    pub forced: bool,
    pub hearing_impaired: bool,
    /// A file beside the media (`Movie.en.srt`), not a stream of the media file.
    pub external: bool,
    /// A file got online and kept on the box ([`crate::kept`]): `external` too.
    pub online: bool,
}

impl SubtitleStream {
    /// Pictures (PGS, VobSub, DVB, XSUB) rather than text.
    pub fn bitmap(&self) -> bool {
        BITMAP_CODECS.contains(&self.name.as_str())
    }

    /// Its pictures carry a forced flag each (PGS composition objects, VobSub's menu flag).
    pub fn has_forced_pictures(&self) -> bool {
        matches!(self.name.as_str(), "hdmv_pgs_subtitle" | "dvd_subtitle")
    }

    /// A short name for the overlay: "PGS", "VobSub", "SRT", or the codec's.
    pub fn kind(&self) -> &str {
        match self.name.as_str() {
            "hdmv_pgs_subtitle" => "PGS",
            "dvd_subtitle" => "VobSub",
            "dvb_subtitle" => "DVB",
            "xsub" => "XSUB",
            "subrip" | "srt" => "SRT",
            "ass" | "ssa" => "ASS",
            "webvtt" => "WebVTT",
            "mov_text" => "MP4 text",
            "eia_608" => "CC",
            other => other,
        }
    }

    /// `#3 eng PGS forced, "Signs"`, for the overlay and the log.
    pub fn describe(&self) -> String {
        let mut out = format!(
            "#{} {} {}",
            self.index,
            if self.language.is_empty() {
                "(no language)"
            } else {
                &self.language
            },
            self.kind()
        );
        for (on, what) in [
            (self.forced, "forced"),
            (self.default, "default"),
            (self.hearing_impaired, "SDH"),
            (self.external && !self.online, "external"),
            (self.online, "online"),
        ] {
            if on {
                out.push(' ');
                out.push_str(what);
            }
        }
        if !self.title.is_empty() {
            out.push_str(&format!(", {:?}", self.title));
        }
        out
    }
}

/// A stream to show, whole or only its pictures marked forced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubtitleTrack {
    pub index: usize,
    pub forced_only: bool,
}

/// What shows now: the mode's choice, or one the subtitle key stepped to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Selection {
    #[default]
    Off,
    /// Forced only: the forced track or pictures found, if any.
    Forced(Option<SubtitleTrack>),
    /// A whole stream.
    Stream(usize),
}

impl Selection {
    pub fn track(self) -> Option<SubtitleTrack> {
        match self {
            Selection::Off => None,
            Selection::Forced(t) => t,
            Selection::Stream(index) => Some(SubtitleTrack {
                index,
                forced_only: false,
            }),
        }
    }

    /// For the overlay: "Off", "Forced only: #3 eng PGS", "Forced only: none", "#4 eng SRT".
    pub fn label(self, streams: &[SubtitleStream]) -> String {
        let name = |i: usize| {
            streams
                .iter()
                .find(|s| s.index == i)
                .map_or(format!("#{i}"), |s| s.describe())
        };
        match self {
            Selection::Off => "Off".into(),
            Selection::Forced(None) => "Forced only: none".into(),
            Selection::Forced(Some(t)) => format!("Forced only: {}", name(t.index)),
            Selection::Stream(i) => name(i),
        }
    }
}

/// The choice and why, one line for the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubtitleChoice {
    pub selection: Selection,
    pub reason: String,
}

fn canonical(tag: &str) -> Option<String> {
    language::canonical(tag)
}

/// The forced-only choice for the audio's language `audio_language` (a tag as the file has
/// it; empty when unknown: then any language). `text_ready`: a text renderer exists; until
/// it does, a picture track's forced pictures come before a forced text track.
pub fn forced_track(
    streams: &[SubtitleStream],
    audio_language: &str,
    text_ready: bool,
) -> (Option<SubtitleTrack>, String) {
    let audio = canonical(audio_language);
    let in_lang = |s: &&SubtitleStream| match &audio {
        Some(a) => canonical(&s.language).as_ref() == Some(a),
        None => true,
    };
    let lang = audio.clone().unwrap_or_else(|| "any language".into());
    let usable: Vec<&SubtitleStream> = streams
        .iter()
        .filter(|s| s.decodable && !s.online)
        .filter(in_lang)
        .collect();
    let best = |v: Vec<&SubtitleStream>| {
        v.into_iter()
            .min_by_key(|s| (s.hearing_impaired, !s.default, !s.bitmap(), s.index))
            .map(|s| s.index)
    };
    let flagged = |drawn: bool| -> Vec<&SubtitleStream> {
        usable
            .iter()
            .copied()
            .filter(|s| s.forced && (s.bitmap() || text_ready) == drawn)
            .collect()
    };
    let forced = |index| {
        (
            Some(SubtitleTrack {
                index,
                forced_only: false,
            }),
            format!("#{index}: the forced track in {lang}"),
        )
    };
    if let Some(index) = best(flagged(true)) {
        return forced(index);
    }
    let pictures: Vec<&SubtitleStream> = usable
        .iter()
        .copied()
        .filter(|s| s.has_forced_pictures())
        .collect();
    if let Some(index) = best(pictures) {
        return (
            Some(SubtitleTrack {
                index,
                forced_only: true,
            }),
            format!("#{index}: its pictures marked forced, in {lang}"),
        );
    }
    // a forced text track, not drawn until the renderer exists
    if let Some(index) = best(flagged(false)) {
        return forced(index);
    }
    (None, format!("no forced subtitles in {lang}"))
}

/// Chooses what shows at the start of a file (module comment). `text_ready`: a text
/// renderer exists (until it does, pictures are preferred).
pub fn choose_subtitle(
    streams: &[SubtitleStream],
    mode: SubtitleMode,
    wanted: &[String],
    audio_language: &str,
    text_ready: bool,
) -> SubtitleChoice {
    match mode {
        SubtitleMode::Off => SubtitleChoice {
            selection: Selection::Off,
            reason: "subtitles off".into(),
        },
        SubtitleMode::ForcedOnly => {
            let (t, why) = forced_track(streams, audio_language, text_ready);
            SubtitleChoice {
                selection: Selection::Forced(t),
                reason: format!("forced only: {why}"),
            }
        }
        SubtitleMode::On => {
            let usable: Vec<&SubtitleStream> = streams
                .iter()
                .filter(|s| s.decodable && !s.online)
                .collect();
            let matches = |lang: &str| -> Vec<&SubtitleStream> {
                usable
                    .iter()
                    .copied()
                    .filter(|s| canonical(&s.language).as_deref() == Some(lang))
                    .collect()
            };
            let audio = canonical(audio_language);
            let mut pool = Vec::new();
            let mut lang = String::new();
            for w in wanted.iter().chain(audio.iter()) {
                pool = matches(w);
                if !pool.is_empty() {
                    lang = w.clone();
                    break;
                }
            }
            if pool.is_empty() && wanted.is_empty() && audio.is_none() {
                pool = usable.clone();
                lang = "any language".into();
            }
            let best = pool.into_iter().min_by_key(|s| {
                (
                    s.forced,
                    s.hearing_impaired,
                    if text_ready { s.bitmap() } else { !s.bitmap() },
                    // a file put beside the media is meant to be used
                    !s.external,
                    !s.default,
                    s.index,
                )
            });
            match best {
                Some(s) => SubtitleChoice {
                    selection: Selection::Stream(s.index),
                    reason: format!("on: {} in {lang}", s.describe()),
                },
                None => SubtitleChoice {
                    selection: Selection::Off,
                    reason: format!(
                        "on, but no subtitle stream in {}",
                        if wanted.is_empty() && audio.is_none() {
                            "the file".to_string()
                        } else {
                            wanted
                                .iter()
                                .chain(audio.iter())
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(", ")
                        }
                    ),
                },
            }
        }
    }
}

/// The subtitle key: off → forced only (`forced`, the forced-only choice) → each decodable
/// stream in file order → off.
pub fn cycle(
    streams: &[SubtitleStream],
    current: Selection,
    forced: Option<SubtitleTrack>,
) -> Selection {
    let order: Vec<usize> = streams
        .iter()
        .filter(|s| s.decodable)
        .map(|s| s.index)
        .collect();
    match current {
        Selection::Off => Selection::Forced(forced),
        Selection::Forced(_) => order
            .first()
            .map_or(Selection::Off, |&i| Selection::Stream(i)),
        Selection::Stream(i) => match order.iter().position(|&x| x == i) {
            Some(p) if p + 1 < order.len() => Selection::Stream(order[p + 1]),
            _ => Selection::Off,
        },
    }
}

// --- cues ---

/// A cue: from `start_us` to `end_us` (file time, µs), or, with no end, until the next cue
/// starts. A cue with no item clears the screen (a PGS display set with no objects).
#[derive(Clone, Debug, PartialEq)]
pub struct Cue<T> {
    pub id: u64,
    pub start_us: i64,
    pub end_us: Option<i64>,
    pub item: Option<T>,
    /// What its item holds, for the budget.
    pub bytes: usize,
}

/// The decoded cues of one generation, sorted by start; bounded in count (the oldest go
/// first) and in the bytes their items hold ([`CueList::room_for`]).
#[derive(Clone, Debug)]
pub struct CueList<T> {
    cues: Vec<Cue<T>>,
    next_id: u64,
    cap: usize,
    budget: usize,
}

impl<T> CueList<T> {
    pub fn new(cap: usize) -> Self {
        CueList::with_budget(cap, usize::MAX)
    }

    /// At most `cap` cues holding at most `budget` bytes.
    pub fn with_budget(cap: usize, budget: usize) -> Self {
        CueList {
            cues: Vec::new(),
            next_id: 1,
            cap: cap.max(2),
            budget,
        }
    }

    /// Adds a cue that shows together with the cues it overlaps (text: each event's own
    /// end); one with the same start replaces the one there. Returns its id.
    pub fn push(&mut self, start_us: i64, end_us: Option<i64>, item: Option<T>) -> u64 {
        self.push_sized(start_us, end_us, item, 0, false)
    }

    /// Adds a cue holding `bytes`. `replaces`: it ends the cues that started before it (a
    /// bitmap subtitle event is the whole screen's subtitles: PGS, DVB, VobSub), so an
    /// earlier one doesn't come back when it ends first.
    pub fn push_sized(
        &mut self,
        start_us: i64,
        end_us: Option<i64>,
        item: Option<T>,
        bytes: usize,
        replaces: bool,
    ) -> u64 {
        self.push_sized_with(start_us, end_us, item, bytes, replaces, drop)
    }

    /// As [`CueList::push_sized`], each item it puts out (replaced, or past the cap) handed
    /// to `gone` (to be freed outside a lock).
    pub fn push_sized_with(
        &mut self,
        start_us: i64,
        end_us: Option<i64>,
        item: Option<T>,
        bytes: usize,
        replaces: bool,
        mut gone: impl FnMut(T),
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let mut end_us = end_us.filter(|&e| e > start_us);
        let at = self.cues.partition_point(|c| c.start_us < start_us);
        if replaces {
            for c in &mut self.cues[..at] {
                c.end_us = c.end_us.map(|e| e.min(start_us));
            }
            // one read late, before a picture already held: it ends where that one starts
            let later = self.cues[at..].iter().find(|c| c.start_us > start_us);
            if let Some(next) = later.map(|c| c.start_us) {
                end_us = Some(end_us.map_or(next, |e| e.min(next)));
            }
        }
        let cue = Cue {
            id,
            start_us,
            end_us,
            item,
            bytes,
        };
        if self.cues.get(at).is_some_and(|c| c.start_us == start_us) {
            let old = std::mem::replace(&mut self.cues[at], cue);
            old.item.map(&mut gone);
        } else {
            self.cues.insert(at, cue);
        }
        while self.cues.len() > self.cap {
            self.cues.remove(0).item.map(&mut gone);
        }
        id
    }

    /// When cue `i` stops showing: its end, else the next cue's start.
    fn end_of(&self, i: usize) -> Option<i64> {
        self.cues[i]
            .end_us
            .or_else(|| self.cues.get(i + 1).map(|n| n.start_us))
    }

    /// The cue showing at `pts`: the latest-starting one whose span holds it. `None` when none
    /// does or that one clears the screen.
    pub fn at(&self, pts: i64) -> Option<(u64, &T)> {
        let upto = self.cues.partition_point(|c| c.start_us <= pts);
        (0..upto)
            .rev()
            .find(|&i| self.end_of(i).is_none_or(|e| pts < e))
            .and_then(|i| self.cues[i].item.as_ref().map(|t| (self.cues[i].id, t)))
    }

    /// Drops the cues over before `pts` (on the presenter's thread: no allocation).
    pub fn prune(&mut self, pts: i64) {
        self.prune_with(pts, drop);
    }

    /// As [`CueList::prune`], each dropped item handed to `gone` (to be freed elsewhere).
    pub fn prune_with(&mut self, pts: i64, mut gone: impl FnMut(T)) {
        let mut kept = 0;
        for i in 0..self.cues.len() {
            // cue `i + 1` is still where it was: only kept ones moved, to below `i`
            if self.end_of(i).is_none_or(|e| e > pts) {
                self.cues.swap(kept, i);
                kept += 1;
            }
        }
        for c in self.cues.drain(kept..) {
            if let Some(item) = c.item {
                gone(item);
            }
        }
    }

    /// The bytes the cues' items hold.
    pub fn bytes(&self) -> usize {
        self.cues.iter().map(|c| c.bytes).sum()
    }

    /// Whether an item of `bytes` fits the budget beside the cues held now.
    pub fn room_for(&self, bytes: usize) -> bool {
        self.bytes().saturating_add(bytes) <= self.budget
    }

    pub fn clear(&mut self) {
        self.cues.clear();
    }

    /// As [`CueList::clear`], each item handed to `gone`.
    pub fn clear_with(&mut self, gone: impl FnMut(T)) {
        self.cues.drain(..).filter_map(|c| c.item).for_each(gone);
    }

    /// Drops the cues starting at `start_us` or later (made again from there).
    pub fn truncate_from(&mut self, start_us: i64) {
        self.truncate_from_with(start_us, drop);
    }

    /// As [`CueList::truncate_from`], each item handed to `gone`.
    pub fn truncate_from_with(&mut self, start_us: i64, gone: impl FnMut(T)) {
        let at = self.cues.partition_point(|c| c.start_us < start_us);
        self.cues.drain(at..).filter_map(|c| c.item).for_each(gone);
    }

    /// The latest start held.
    pub fn last_start(&self) -> Option<i64> {
        self.cues.last().map(|c| c.start_us)
    }

    pub fn len(&self) -> usize {
        self.cues.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }
}

// --- pictures ---

/// Where a picture's coordinates are measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Canvas {
    /// A bitmap track's canvas (PGS presentation size, DVB's display definition or 720×576,
    /// VobSub's `size:`), mapped by [`place`]'s rule.
    Track { w: u32, h: u32 },
    /// The output's own pixels (rendered text): shown as is.
    Screen,
}

/// A premultiplied ARGB picture (`0xAARRGGBB` in native order, as the plane reads
/// `ARGB8888`), `rect.w × rect.h` pixels, and where it sits on its canvas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubImage {
    pub canvas: Canvas,
    pub rect: Rect,
    pub pixels: Vec<u32>,
}

/// One rectangle of a bitmap subtitle as the decoder gives it: 8-bit indices into a palette
/// of straight-alpha `0xAARRGGBB` colours.
#[derive(Clone, Copy, Debug)]
pub struct BitmapRect<'a> {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub indices: &'a [u8],
    pub linesize: usize,
    pub palette: &'a [u32],
    pub forced: bool,
}

/// The largest canvas side taken; a decoder claiming more is clipped to it.
pub const MAX_CANVAS: u32 = 4096;

/// The largest picture made (a 2160p screen, 33 MB): a larger bounding box is dropped.
pub const MAX_PICTURE: (u32, u32) = (3840, 2160);

/// How much smaller than its source a plane may draw a picture: vc4's TPZ scaler refuses a
/// ratio of 32 or more (vc4_plane.c, `SCALER_TPZ0_SCALE_MASK`: 21 bits of a 16.16 ratio).
pub const MAX_DOWNSCALE: u32 = 32;

/// A straight-alpha ARGB colour to premultiplied.
pub fn premultiply(argb: u32) -> u32 {
    let a = argb >> 24;
    let ch = |shift: u32| ((((argb >> shift) & 0xff) * a + 127) / 255) << shift;
    (a << 24) | ch(16) | ch(8) | ch(0)
}

/// A palette (up to 256 straight-alpha colours) mapped by `map` and premultiplied; indices
/// past its end are transparent.
pub fn palette_premultiplied(palette: &[u32], map: &ColourMap) -> [u32; 256] {
    let mut out = [0u32; 256];
    for (o, &c) in out.iter_mut().zip(palette.iter()) {
        *o = premultiply(map.map(c));
    }
    out
}

// a rectangle's part on the canvas: x0, y0, x1, y1
type Edges = (u32, u32, u32, u32);

/// The rectangles shown (forced ones only, when `forced_only`), clipped to the canvas
/// (`cw` × `ch`), with their bounding box.
fn shown<'r, 'a>(
    rects: &'r [BitmapRect<'a>],
    (cw, ch): (u32, u32),
    forced_only: bool,
) -> Option<(Vec<(&'r BitmapRect<'a>, Edges)>, Rect)> {
    let clip = |r: &BitmapRect| -> Option<Edges> {
        let x0 = r.x.max(0) as i64;
        let y0 = r.y.max(0) as i64;
        let x1 = (i64::from(r.x) + i64::from(r.w)).min(i64::from(cw));
        let y1 = (i64::from(r.y) + i64::from(r.h)).min(i64::from(ch));
        (x1 > x0 && y1 > y0).then_some((x0 as u32, y0 as u32, x1 as u32, y1 as u32))
    };
    let shown: Vec<(&BitmapRect, Edges)> = rects
        .iter()
        .filter(|r| !forced_only || r.forced)
        .filter_map(|r| clip(r).map(|c| (r, c)))
        .collect();
    let x0 = shown.iter().map(|(_, c)| c.0).min()?;
    let y0 = shown.iter().map(|(_, c)| c.1).min()?;
    let x1 = shown.iter().map(|(_, c)| c.2).max()?;
    let y1 = shown.iter().map(|(_, c)| c.3).max()?;
    let bounds = Rect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    };
    Some((shown, bounds))
}

/// The size [`compose`] would make of these rectangles; `None` when nothing shows.
pub fn picture_size(
    rects: &[BitmapRect],
    canvas: (u32, u32),
    forced_only: bool,
) -> Option<(u32, u32)> {
    let canvas = (canvas.0.min(MAX_CANVAS), canvas.1.min(MAX_CANVAS));
    shown(rects, canvas, forced_only).map(|(_, b)| (b.w, b.h))
}

/// The rectangles of one subtitle event (those marked forced only, when `forced_only`),
/// clipped to the canvas, expanded through their palettes (mapped by `map`) into one
/// premultiplied picture of their bounding box. `None` when nothing is left to show, or
/// when the box is larger than [`MAX_PICTURE`] (the caller checks with [`picture_size`] to
/// say so).
pub fn compose(
    rects: &[BitmapRect],
    canvas: (u32, u32),
    forced_only: bool,
    map: &ColourMap,
) -> Option<SubImage> {
    let (cw, ch) = (canvas.0.min(MAX_CANVAS), canvas.1.min(MAX_CANVAS));
    let (shown, Rect { x: x0, y: y0, w, h }) = shown(rects, (cw, ch), forced_only)?;
    if w > MAX_PICTURE.0 || h > MAX_PICTURE.1 {
        return None;
    }
    let mut pixels = vec![0u32; (w as usize) * (h as usize)];
    for (r, (cx0, cy0, cx1, cy1)) in shown {
        let pal = palette_premultiplied(r.palette, map);
        for y in cy0..cy1 {
            let sy = (i64::from(y) - i64::from(r.y)) as usize;
            let row = sy * r.linesize;
            let dst = ((y - y0) as usize) * (w as usize);
            for x in cx0..cx1 {
                let sx = (i64::from(x) - i64::from(r.x)) as usize;
                let Some(&idx) = r.indices.get(row + sx) else {
                    continue;
                };
                let px = pal[idx as usize];
                if px >> 24 != 0 {
                    pixels[dst + (x - x0) as usize] = px;
                }
            }
        }
    }
    Some(SubImage {
        canvas: Canvas::Track { w: cw, h: ch },
        rect: Rect { x: x0, y: y0, w, h },
        pixels,
    })
}

/// Several premultiplied pictures on one canvas (a text renderer's boxes) as one picture of
/// their bounding box, later ones drawn over earlier ones.
pub fn merge(images: &[SubImage]) -> Option<SubImage> {
    let first = images.iter().find(|i| i.rect.w > 0 && i.rect.h > 0)?;
    let x0 = images.iter().map(|i| i.rect.x).min()?;
    let y0 = images.iter().map(|i| i.rect.y).min()?;
    let x1 = images.iter().map(|i| i.rect.x + i.rect.w).max()?;
    let y1 = images.iter().map(|i| i.rect.y + i.rect.h).max()?;
    let (w, h) = (x1 - x0, y1 - y0);
    let mut pixels = vec![0u32; (w as usize) * (h as usize)];
    for img in images {
        for y in 0..img.rect.h {
            for x in 0..img.rect.w {
                let Some(&s) = img.pixels.get((y * img.rect.w + x) as usize) else {
                    continue;
                };
                let d = &mut pixels[((img.rect.y - y0 + y) * w + (img.rect.x - x0 + x)) as usize];
                *d = over(s, *d);
            }
        }
    }
    Some(SubImage {
        canvas: first.canvas,
        rect: Rect { x: x0, y: y0, w, h },
        pixels,
    })
}

/// Premultiplied `src` over `dst`.
fn over(src: u32, dst: u32) -> u32 {
    let ia = 255 - (src >> 24);
    let ch = |s: u32| {
        let a = (src >> s) & 0xff;
        let b = (dst >> s) & 0xff;
        ((a + (b * ia + 127) / 255).min(255)) << s
    };
    ch(24) | ch(16) | ch(8) | ch(0)
}

/// Where a picture of `rect` on `canvas` goes on a `screen` showing the video (`video`
/// pixels, sample aspect `sar`) letterboxed: the module comment's rule. `None` for an empty
/// picture, or one the plane would have to shrink [`MAX_DOWNSCALE`] times or more.
pub fn place(
    canvas: Canvas,
    rect: Rect,
    video: (u32, u32),
    sar: (u32, u32),
    screen: (u32, u32),
) -> Option<Rect> {
    if rect.w == 0 || rect.h == 0 || screen.0 == 0 || screen.1 == 0 {
        return None;
    }
    let (cw, ch, base) = match canvas {
        Canvas::Screen => (
            screen.0,
            screen.1,
            Rect {
                x: 0,
                y: 0,
                w: screen.0,
                h: screen.1,
            },
        ),
        Canvas::Track { w, h } if w > 0 && h > 0 => {
            let video_rect = fit_rect(video.0, video.1, sar, screen.0, screen.1);
            let sd = w == 720 && (h == 576 || h == 480);
            // the same aspect within 1 %
            let same = video.0 > 0
                && video.1 > 0
                && (u64::from(w) * u64::from(video.1) * 100)
                    .abs_diff(u64::from(video.0) * u64::from(h) * 100)
                    <= u64::from(video.0) * u64::from(h);
            let base = if sd || same {
                video_rect
            } else {
                fit_rect(w, h, (1, 1), screen.0, screen.1)
            };
            (w, h, base)
        }
        Canvas::Track { .. } => return None,
    };
    let map_x = |x: u32| {
        base.x + ((u64::from(x) * u64::from(base.w) + u64::from(cw) / 2) / u64::from(cw)) as u32
    };
    let map_y = |y: u32| {
        base.y + ((u64::from(y) * u64::from(base.h) + u64::from(ch) / 2) / u64::from(ch)) as u32
    };
    let (x0, y0) = (map_x(rect.x.min(cw)), map_y(rect.y.min(ch)));
    let (x1, y1) = (
        map_x((rect.x + rect.w).min(cw)),
        map_y((rect.y + rect.h).min(ch)),
    );
    let (x1, y1) = (x1.min(screen.0), y1.min(screen.1));
    let fits = |src: u32, dst: u32| u64::from(src) < u64::from(dst) * u64::from(MAX_DOWNSCALE);
    (x1 > x0 && y1 > y0 && fits(rect.w, x1 - x0) && fits(rect.h, y1 - y0)).then_some(Rect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    })
}

// --- colours on an HDR output ---

/// Reference white for graphics on HDR outputs (ITU-R BT.2408), cd/m².
pub const REFERENCE_WHITE: f64 = 203.0;
const PQ_PEAK: f64 = 10_000.0;
const HLG_PEAK: f64 = 1_000.0;
const HLG_GAMMA: f64 = 1.2;

/// What a palette's code values mean.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaletteSource {
    /// sRGB-like SDR (DVD, DVB, 1080p Blu-ray PGS).
    #[default]
    Sdr,
    /// PQ with BT.2020 primaries (UHD Blu-ray PGS over HDR10 video); FFmpeg's pgssub turned
    /// its YCbCr into RGB with the BT.709 matrix, which is undone first.
    Pq,
}

impl PaletteSource {
    /// The rule (module comment): a 3840×2160 PGS canvas over PQ video is PQ, anything else
    /// SDR.
    pub fn for_track(codec: &str, canvas: (u32, u32), video: Dynamic) -> PaletteSource {
        if codec == "hdmv_pgs_subtitle" && canvas == (3840, 2160) && video == Dynamic::Hdr10 {
            PaletteSource::Pq
        } else {
            PaletteSource::Sdr
        }
    }
}

/// Maps straight-alpha ARGB colours from a palette's meaning to an output's encoding.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColourMap {
    pub source: PaletteSource,
    pub output: Dynamic,
}

impl ColourMap {
    pub fn new(source: PaletteSource, output: Dynamic) -> ColourMap {
        ColourMap { source, output }
    }

    /// The identity (SDR palette, SDR output).
    pub fn identity() -> ColourMap {
        ColourMap::new(PaletteSource::Sdr, Dynamic::Sdr)
    }

    /// One straight-alpha `0xAARRGGBB` colour; alpha is kept.
    pub fn map(&self, argb: u32) -> u32 {
        if self.source == PaletteSource::Sdr && self.output == Dynamic::Sdr {
            return argb;
        }
        let ch = |s: u32| f64::from((argb >> s) & 0xff) / 255.0;
        let rgb = [ch(16), ch(8), ch(0)];
        // to linear light in cd/m², BT.2020 primaries for an HDR output, BT.709 for SDR
        let nits = match self.source {
            PaletteSource::Sdr => {
                let lin = rgb.map(|v| srgb_eotf(v) * REFERENCE_WHITE);
                if self.output == Dynamic::Sdr {
                    lin
                } else {
                    mat(&BT709_TO_BT2020, lin)
                }
            }
            PaletteSource::Pq => {
                let lin = rematrix_709_to_2020(rgb).map(|v| pq_eotf(v) * PQ_PEAK);
                if self.output == Dynamic::Sdr {
                    mat(&BT2020_TO_BT709, lin)
                } else {
                    lin
                }
            }
        };
        // the cap scales the three channels together (the hue and saturation stay)
        let peak = nits.iter().copied().fold(0.0, f64::max);
        let scale = if peak > REFERENCE_WHITE {
            REFERENCE_WHITE / peak
        } else {
            1.0
        };
        let capped = nits.map(|v| (v * scale).max(0.0));
        let out = match self.output {
            Dynamic::Sdr => capped.map(|v| srgb_oetf(v / REFERENCE_WHITE)),
            Dynamic::Hdr10 => capped.map(|v| pq_oetf(v / PQ_PEAK)),
            Dynamic::Hlg => {
                // BT.2100's inverse OOTF on the luminance: scene = display × Yd^((1-γ)/γ), one
                // factor for the three channels (per channel would desaturate colours)
                let d = capped.map(|v| v / HLG_PEAK);
                let y = BT2020_LUMA[0] * d[0] + BT2020_LUMA[1] * d[1] + BT2020_LUMA[2] * d[2];
                let k = if y > 0.0 {
                    y.powf((1.0 - HLG_GAMMA) / HLG_GAMMA)
                } else {
                    0.0
                };
                d.map(|v| hlg_oetf(v * k))
            }
        };
        let byte = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u32;
        (argb & 0xff00_0000) | (byte(out[0]) << 16) | (byte(out[1]) << 8) | byte(out[2])
    }
}

impl ColourMap {
    /// Premultiplied pixels mapped in place (a text renderer's output): each colour taken
    /// out of its alpha, mapped, and premultiplied again; repeated colours looked up.
    pub fn map_premultiplied(&self, pixels: &mut [u32]) {
        if self.source == PaletteSource::Sdr && self.output == Dynamic::Sdr {
            return;
        }
        // bounded: anti-aliased text has many colours
        const MAX_SEEN: usize = 4096;
        let mut seen: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
        for px in pixels.iter_mut() {
            let a = *px >> 24;
            if a == 0 {
                continue;
            }
            if seen.len() >= MAX_SEEN {
                seen.clear();
            }
            let p = *px;
            *px = *seen.entry(p).or_insert_with(|| {
                let un = |s: u32| (((p >> s) & 0xff) * 255 + a / 2) / a;
                let straight =
                    (a << 24) | (un(16).min(255) << 16) | (un(8).min(255) << 8) | un(0).min(255);
                premultiply(self.map(straight))
            });
        }
    }
}

/// BT.2020's luminance weights (R, G, B).
const BT2020_LUMA: [f64; 3] = [0.2627, 0.6780, 0.0593];

const BT709_TO_BT2020: [[f64; 3]; 3] = [
    [0.6274, 0.3293, 0.0433],
    [0.0691, 0.9195, 0.0114],
    [0.0164, 0.0880, 0.8956],
];
const BT2020_TO_BT709: [[f64; 3]; 3] = [
    [1.6605, -0.5876, -0.0728],
    [-0.1246, 1.1329, -0.0083],
    [-0.0182, -0.1006, 1.1187],
];

fn mat(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
}

/// FFmpeg's RGB of a PQ palette (YCbCr turned to RGB with BT.709's limited-range matrix)
/// back to YCbCr, then to RGB with BT.2020's, as the disc meant it.
fn rematrix_709_to_2020(rgb: [f64; 3]) -> [f64; 3] {
    let ycc = |kr: f64, kb: f64, [r, g, b]: [f64; 3]| {
        let y = kr * r + (1.0 - kr - kb) * g + kb * b;
        (
            y,
            (b - y) / (2.0 * (1.0 - kb)),
            (r - y) / (2.0 * (1.0 - kr)),
        )
    };
    let rgb_of = |kr: f64, kb: f64, (y, cb, cr): (f64, f64, f64)| {
        let r = y + 2.0 * (1.0 - kr) * cr;
        let b = y + 2.0 * (1.0 - kb) * cb;
        let g = (y - kr * r - kb * b) / (1.0 - kr - kb);
        [r, g, b].map(|v| v.clamp(0.0, 1.0))
    };
    rgb_of(0.2627, 0.0593, ycc(0.2126, 0.0722, rgb))
}

fn srgb_eotf(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb_oetf(l: f64) -> f64 {
    if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

const PQ_M1: f64 = 2610.0 / 16384.0;
const PQ_M2: f64 = 2523.0 / 4096.0 * 128.0;
const PQ_C1: f64 = 3424.0 / 4096.0;
const PQ_C2: f64 = 2413.0 / 4096.0 * 32.0;
const PQ_C3: f64 = 2392.0 / 4096.0 * 32.0;

/// SMPTE ST 2084: linear (1 = 10,000 cd/m²) to signal.
fn pq_oetf(y: f64) -> f64 {
    let p = y.clamp(0.0, 1.0).powf(PQ_M1);
    ((PQ_C1 + PQ_C2 * p) / (1.0 + PQ_C3 * p)).powf(PQ_M2)
}

/// Signal to linear (1 = 10,000 cd/m²).
fn pq_eotf(e: f64) -> f64 {
    let p = e.clamp(0.0, 1.0).powf(1.0 / PQ_M2);
    ((p - PQ_C1).max(0.0) / (PQ_C2 - PQ_C3 * p)).powf(1.0 / PQ_M1)
}

/// BT.2100 HLG OETF: scene linear (0 to 1) to signal.
fn hlg_oetf(e: f64) -> f64 {
    const A: f64 = 0.178_832_77;
    const B: f64 = 0.284_668_92;
    const C: f64 = 0.559_910_73;
    let e = e.clamp(0.0, 1.0);
    if e <= 1.0 / 12.0 {
        (3.0 * e).sqrt()
    } else {
        A * (12.0 * e - B).ln() + C
    }
}

#[cfg(test)]
mod tests;
