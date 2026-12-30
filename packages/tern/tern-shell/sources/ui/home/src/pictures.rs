// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's pictures on the GPU (posters, backdrops, logos, stills), as data: which are
//! wanted, asked of the core, decoded, prepared, uploaded, shown and let go. No GL here: the front
//! hands what is to be uploaded to the painter ([`Pictures::upload`]) and frees what is let
//! go ([`Pictures::evict`]); the textures are named by numbers of the store's own.
//!
//! - **Wanted** by what a frame draws: the layout puts a picture shape where one goes
//!   (`scene::Shape::picture`, at the largest size it is drawn at), and [`Pictures::resolve`]
//!   marks each wanted, fills in the texture of those on the GPU and the part of the picture
//!   shown (cut to cover the shape, or the shape made the picture's own size for a logo), and
//!   takes out those not there yet, so the generated pattern drawn beneath stays as their
//!   placeholder. A picture is asked at the size it is drawn at times the buffers' scale
//!   (2 on a 4K plane), never more: the core never enlarges one.
//! - **Asked** at most [`ASKED_AT_ONCE`] at a time, those wanted last first; an answer
//!   `NotYet` (being fetched) waits for the core's `PictureReady` and is asked again;
//!   `NoPicture` is not asked again until the item's pictures change (`ItemChanged`); a busy
//!   core is asked again [`RETRY_AFTER`] later.
//! - **Prepared** off the loop (`crate::prepare`): what an upload needs besides the core's
//!   pixels (a backdrop's levels of detail) is made by the pictures' own thread, one picture
//!   at a time, and collected at the loop's next turn ([`Pictures::collect`]); the tests'
//!   store prepares in line ([`Pictures::new`]).
//! - **Uploaded** at most [`UPLOADS_PER_FRAME`] a frame (the front times them, and draws a
//!   frame between two rounds), so a row of new posters scrolling in never holds up a frame;
//!   each fades in over [`FADE_IN`] from the flip of the frame that first takes it
//!   ([`Pictures::restamp`]).
//! - **Kept** while they fit [`BUDGET_BYTES`] of GPU memory (RGBA, 4 bytes a pixel); past it
//!   those go first that were longest neither drawn nor near the focus, then what is near,
//!   never one the current frame draws.
//! - **Ahead of the focus** ([`Pictures::ahead`]): the pictures of the titles the focus is
//!   likely to reach next (`Home::near`: the focused title's backdrop and logo, its
//!   neighbours' the way the focus travels) are asked, prepared and uploaded before a frame
//!   wants them, so that the frame that first shows one has nothing to wait for and nothing
//!   to upload. They come after everything a frame wants: at most [`AHEAD_ASKED_AT_ONCE`]
//!   of the [`ASKED_AT_ONCE`] asked at a time; uploaded one at a time and only when the
//!   front says there is time for it ([`Pictures::upload_ahead`]: at rest, or in a frame
//!   with that much to spare), never in a round that uploads what a frame wants. What is
//!   uploaded ahead and not yet drawn holds at most [`AHEAD_BYTES`]. In a full store (its
//!   steady state: the budget is drawn full after some twenty heroes) one ahead takes the
//!   place of what was longest neither drawn nor near, never of a picture the last frame
//!   drew or one that is near the focus now: so the pictures near never push one another
//!   out, and going back and forth between two titles uploads nothing after the first
//!   time. A picture no longer near is no longer waited for: its answer is dropped, what
//!   was decoded freed (one near again before then waits for that answer, not asked a
//!   second time); but while the core or the pictures' thread still works on it, it
//!   still counts among what is asked ([`Pictures::pump`]), so a focus that moves fast
//!   never has more than [`AHEAD_ASKED_AT_ONCE`] decodes queued in front of a frame's own.
//!   One uploaded ahead shows whole in the first frame that draws it, as one that was
//!   drawn before does.

use std::collections::HashMap;
use std::time::Duration;

use tern_api::Request;
use tern_api::library::{
    Image, Item, LibraryError, LibraryEvent, LibraryRequest, NotYet, PictureId, QueryId,
};

use crate::prepare::{Prepared, Preparer};
use crate::scene::{Fit, PicKey, Scene, Shape};

/// The GPU memory the pictures may take (RGBA8: width x height x 4 bytes each).
pub const BUDGET_BYTES: u64 = 192 * 1024 * 1024;
/// Pictures uploaded a frame at most.
pub const UPLOADS_PER_FRAME: usize = 2;
/// Pictures asked of the core and not answered yet, at most.
pub const ASKED_AT_ONCE: usize = 8;
/// Pictures asked ahead of the focus and not answered and prepared yet, at most (of
/// [`ASKED_AT_ONCE`]).
pub const AHEAD_ASKED_AT_ONCE: usize = 2;
/// The pictures listed ahead of the focus at a time, at most.
pub const AHEAD_MOST: usize = 16;
/// The GPU memory the pictures uploaded ahead and not yet drawn may hold: seven backdrops of
/// 1920x1080 (8.3 MB each) with their logos and posters, or one of 3840x2160 (33 MB) and
/// three of 1920x1080.
pub const AHEAD_BYTES: u64 = 64 * 1024 * 1024;
/// What an upload is taken to cost before any was timed, ms a megabyte of RGBA.
pub const UPLOAD_MS_PER_MB: f64 = 1.0;
/// The uploads whose times the cost is reckoned from (the dearest of them, a megabyte).
const UPLOADS_TIMED: usize = 8;
/// A picture fades in over this, from the frame it is first drawn in.
pub const FADE_IN: Duration = Duration::from_millis(150);
/// A picture the core was too busy for is asked again this much later.
pub const RETRY_AFTER: Duration = Duration::from_secs(1);
/// The largest side a texture may have (V3D's, and GLES 3's least).
pub const MAX_SIDE: u32 = 4096;
/// The store's query ids start here, apart from the library's own (`crate::library`).
const FIRST_QUERY: u64 = 1 << 40;

/// Where a picture stands.
#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    /// Wanted, not asked yet (too many asked already).
    Wanted,
    Asked(QueryId),
    /// The core is fetching it: `PictureReady` says when to ask again.
    Fetching,
    /// The core was busy: asked again then.
    Retry(Duration),
    /// Decoded, with the pictures' thread (`crate::prepare`), sent under this id.
    Preparing(QueryId),
    /// Decoded and prepared, waiting its turn to be uploaded.
    Decoded(Image, Prepared),
    /// On the GPU, since `at` (a frame's time).
    Ready {
        tex: u32,
        width: u32,
        height: u32,
        at: Duration,
    },
    /// None to be had.
    Missing,
}

#[derive(Clone, Debug)]
struct Entry {
    state: State,
    /// The last frame it was wanted in (0: by none yet, only ahead of the focus).
    used: u64,
    /// The last frame in which it was wanted or near the focus: what is let go first is
    /// what was of no use for longest.
    seen: u64,
    /// Its place among the pictures ahead of the focus now ([`Pictures::ahead`]).
    ahead: Option<u16>,
}

impl State {
    /// On the GPU: its texture and the memory it takes, bytes.
    fn on_gpu(&self) -> Option<(u32, u64)> {
        if let State::Ready {
            tex, width, height, ..
        } = self
        {
            Some((*tex, u64::from(*width) * u64::from(*height) * 4))
        } else {
            None
        }
    }

    /// Decoded and waiting to be uploaded: the memory it will take on the GPU, bytes.
    fn waiting(&self) -> Option<u64> {
        if let State::Decoded(image, _) = self {
            Some(u64::from(image.width) * u64::from(image.height) * 4)
        } else {
            None
        }
    }
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// What the uploads and evictions came to, since the last report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub uploads: u32,
    /// Each upload's time on the CPU, ms (the front measures them).
    pub upload_ms: Vec<f64>,
    pub evicted: u32,
    /// The most uploaded in one frame.
    pub most_in_a_frame: usize,
    /// Of the uploads, those ahead of the focus; and how many pictures uploaded ahead a
    /// frame then drew.
    pub ahead: u32,
    pub ahead_drawn: u32,
}

/// The state of an entry made anew for `key`: where an ask or a job no longer waited for
/// (`asks`, `jobs`) is still on its way with that picture, it is waited for again (its ask
/// back among `queries`), not asked a second time with the first answer thrown away; else
/// wanted.
fn adopted(
    key: PicKey,
    queries: &mut HashMap<QueryId, PicKey>,
    asks: &mut HashMap<QueryId, PicKey>,
    jobs: &mut HashMap<QueryId, PicKey>,
) -> State {
    if let Some(id) = asks.iter().find(|(_, k)| **k == key).map(|(id, _)| *id) {
        asks.remove(&id);
        queries.insert(id, key);
        return State::Asked(id);
    }
    if let Some(id) = jobs.iter().find(|(_, k)| **k == key).map(|(id, _)| *id) {
        jobs.remove(&id);
        return State::Preparing(id);
    }
    State::Wanted
}

/// The store: see the module's comment.
#[derive(Debug)]
pub struct Pictures {
    entries: HashMap<PicKey, Entry>,
    queries: HashMap<QueryId, PicKey>,
    /// The asks ahead of the focus no longer waited for whose answer has not come yet from
    /// the core, with what each asked: the work goes on there, so they still count among
    /// what is asked, and one whose picture is wanted again before its answer is waited for
    /// again ([`adopted`]).
    dropped_asks: HashMap<QueryId, PicKey>,
    /// The same of the pictures no longer waited for that the pictures' thread still has.
    dropped_jobs: HashMap<QueryId, PicKey>,
    next_query: u64,
    next_tex: u32,
    /// The buffers' pixels per pixel of the 1080p frame.
    scale: f32,
    frame: u64,
    bytes: u64,
    requests: Vec<Request>,
    lines: Vec<String>,
    said: Vec<&'static str>,
    /// Textures let go outside a frame (a reset), freed at the next eviction.
    freed: Vec<u32>,
    /// The pictures the last [`Pictures::upload`] put on the GPU.
    fresh: Vec<PicKey>,
    /// Where a decoded picture is looked through before its upload.
    preparer: Preparer<(QueryId, PicKey)>,
    /// The pictures ahead of the focus, as last told ([`Pictures::ahead`]).
    near: Vec<PicKey>,
    /// [`BUDGET_BYTES`] and [`AHEAD_BYTES`] (the tests make them small).
    budget: u64,
    ahead_budget: u64,
    /// The last uploads' costs, ms a megabyte.
    timed: std::collections::VecDeque<f64>,
    pub stats: Stats,
}

impl Default for Pictures {
    fn default() -> Pictures {
        Pictures::new()
    }
}

/// A smooth step from 0 to 1 over `t` from 0 to 1.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How far a fade of `length` begun at `from` is at `now` (0 to 1, eased).
pub fn faded(from: Duration, now: Duration, length: Duration) -> f32 {
    if length.is_zero() {
        return 1.0;
    }
    ease(now.saturating_sub(from).as_secs_f32() / length.as_secs_f32())
}

/// The part of a `width` x `height` picture that covers a `w` x `h` shape, its middle kept:
/// `u0, v0, u1, v1`.
pub fn cover_uv(width: u32, height: u32, w: f32, h: f32) -> [f32; 4] {
    if width == 0 || height == 0 || w <= 0.0 || h <= 0.0 {
        return [0.0, 0.0, 1.0, 1.0];
    }
    let picture = width as f32 / height as f32;
    let shape = w / h;
    if picture > shape {
        let keep = shape / picture;
        let u0 = (1.0 - keep) * 0.5;
        [u0, 0.0, u0 + keep, 1.0]
    } else {
        let keep = picture / shape;
        let v0 = (1.0 - keep) * 0.5;
        [0.0, v0, 1.0, v0 + keep]
    }
}

/// A `width` x `height` picture inside the shape `[x, y, w, h]`, its aspect kept, placed at
/// `ax, ay` (0 left or top, 1 right or bottom): the shape it then fills.
pub fn contain(width: u32, height: u32, rect: [f32; 4], ax: f32, ay: f32) -> [f32; 4] {
    let [x, y, w, h] = rect;
    if width == 0 || height == 0 {
        return rect;
    }
    let s = (w / width as f32).min(h / height as f32);
    let (nw, nh) = (width as f32 * s, height as f32 * s);
    [x + (w - nw) * ax, y + (h - nh) * ay, nw, nh]
}

/// Why an image can't be a texture, if it can't.
fn unfit(image: &Image) -> Option<String> {
    let (w, h) = (image.width, image.height);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Some(format!("{w}x{h}"));
    }
    let need = w as usize * h as usize * 4;
    (image.rgba.len() != need).then(|| format!("{} bytes for {w}x{h}", image.rgba.len()))
}

impl Pictures {
    /// A store whose pictures are prepared for the GPU on the calling thread, in the turn
    /// their answer comes (the tests').
    pub fn new() -> Pictures {
        Pictures::with(Preparer::inline())
    }

    /// A store whose pictures are prepared on a thread of its own (`crate::prepare`), which
    /// ends with the store.
    pub fn threaded() -> Pictures {
        let (preparer, why) = Preparer::threaded(ASKED_AT_ONCE);
        let mut p = Pictures::with(preparer);
        if let Some(why) = why {
            p.once("thread", format!("{why}: prepared on the UI's thread"));
        }
        p
    }

    fn with(preparer: Preparer<(QueryId, PicKey)>) -> Pictures {
        Pictures {
            entries: HashMap::new(),
            queries: HashMap::new(),
            dropped_asks: HashMap::new(),
            dropped_jobs: HashMap::new(),
            next_query: FIRST_QUERY,
            next_tex: 1,
            scale: 1.0,
            frame: 0,
            bytes: 0,
            requests: Vec::new(),
            lines: Vec::new(),
            said: Vec::new(),
            freed: Vec::new(),
            fresh: Vec::new(),
            preparer,
            near: Vec::new(),
            budget: BUDGET_BYTES,
            ahead_budget: AHEAD_BYTES,
            timed: std::collections::VecDeque::new(),
            stats: Stats::default(),
        }
    }

    fn once(&mut self, key: &'static str, line: String) {
        if !self.said.contains(&key) {
            self.said.push(key);
            self.lines.push(format!("home-ui: pictures: {line}"));
        }
    }

    /// The buffers' scale (their width over the 1080p frame's): a new one lets every
    /// texture go (the textures to free), so each is asked again at its new size.
    pub fn set_scale(&mut self, scale: f32) -> Vec<u32> {
        let scale = if scale.is_finite() {
            scale.clamp(0.25, 4.0)
        } else {
            1.0
        };
        if (scale - self.scale).abs() < 1e-3 {
            return Vec::new();
        }
        self.scale = scale;
        self.clear()
    }

    /// Everything let go: the textures to free.
    pub fn clear(&mut self) -> Vec<u32> {
        let out = self
            .entries
            .values()
            .filter_map(|e| match e.state {
                State::Ready { tex, .. } => Some(tex),
                State::Wanted
                | State::Asked(_)
                | State::Fetching
                | State::Retry(_)
                | State::Preparing(_)
                | State::Decoded(..)
                | State::Missing => None,
            })
            .collect();
        self.entries.clear();
        self.queries.clear();
        // (an answer still to come for one of these is dropped as any that is not known)
        self.dropped_asks.clear();
        self.dropped_jobs.clear();
        self.bytes = 0;
        // what is ahead of the focus is still: asked again
        self.list_ahead();
        out
    }

    /// The core emptied its picture cache (`LibraryEvent::ArtworkReset`): every picture let
    /// go, the answers on their way dropped and the requests not sent yet with them; the
    /// textures are freed by the next [`Pictures::evict`].
    pub fn reset(&mut self) {
        let freed = self.clear();
        self.freed.extend(freed);
        self.requests
            .retain(|r| !matches!(r, Request::Library(LibraryRequest::Picture { .. })));
    }

    /// The GPU memory the textures take now, bytes.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Textures on the GPU now.
    pub fn textures(&self) -> usize {
        self.entries
            .values()
            .filter(|e| matches!(e.state, State::Ready { .. }))
            .count()
    }

    /// How far `key` has faded in at `now` (0: not on the GPU yet).
    pub fn fade(&self, key: PicKey, now: Duration) -> f32 {
        match self.entries.get(&key).map(|e| &e.state) {
            Some(State::Ready { at, .. }) => faded(*at, now, FADE_IN),
            Some(
                State::Wanted
                | State::Asked(_)
                | State::Fetching
                | State::Retry(_)
                | State::Preparing(_)
                | State::Decoded(..)
                | State::Missing,
            )
            | None => 0.0,
        }
    }

    /// Whether `key` is known to have no picture.
    pub fn missing(&self, key: PicKey) -> bool {
        self.entries
            .get(&key)
            .is_some_and(|e| e.state == State::Missing)
    }

    fn want(&mut self, key: PicKey) {
        let frame = self.frame;
        let (stats, queries, asks, jobs) = (
            &mut self.stats,
            &mut self.queries,
            &mut self.dropped_asks,
            &mut self.dropped_jobs,
        );
        self.entries
            .entry(key)
            .and_modify(|e| {
                if e.used == 0 && matches!(e.state, State::Ready { .. }) {
                    // uploaded ahead, and reached
                    stats.ahead_drawn += 1;
                }
                e.used = frame;
                e.seen = frame;
            })
            .or_insert_with(|| Entry {
                state: adopted(key, queries, asks, jobs),
                used: frame,
                seen: frame,
                ahead: None,
            });
    }

    /// The pictures ahead of the focus, the likeliest first (the first [`AHEAD_MOST`]): each
    /// is asked, prepared and uploaded after everything a frame wants, as the module's
    /// description says. One listed before and no longer, that no frame wanted meanwhile, is
    /// no longer waited for: its answer is dropped when it comes (and counted as asked until
    /// then; wanted again meanwhile, that answer is waited for again) and what was decoded
    /// of it freed; uploaded already, it stays until its room is needed.
    pub fn ahead(&mut self, keys: &[PicKey]) {
        let keys = &keys[..keys.len().min(AHEAD_MOST)];
        self.near.clear();
        self.near.extend_from_slice(keys);
        self.list_ahead();
    }

    /// The entries made to follow the list of pictures ahead ([`Pictures::ahead`]).
    fn list_ahead(&mut self) {
        let keys = std::mem::take(&mut self.near);
        let frame = self.frame;
        let (queries, asks, jobs) = (
            &mut self.queries,
            &mut self.dropped_asks,
            &mut self.dropped_jobs,
        );
        self.entries.retain(|k, e| {
            if e.ahead.is_none() || keys.contains(k) {
                return true;
            }
            // near until now
            e.ahead = None;
            e.seen = frame;
            if e.used > 0 {
                // a frame wanted it: as any picture
                return true;
            }
            match e.state {
                State::Ready { .. } | State::Missing => true,
                // the core, or the thread, still works on it: counted until its answer
                State::Asked(id) => {
                    queries.remove(&id);
                    asks.insert(id, *k);
                    false
                }
                State::Preparing(id) => {
                    jobs.insert(id, *k);
                    false
                }
                State::Wanted | State::Fetching | State::Retry(_) | State::Decoded(..) => false,
            }
        });
        let (entries, queries, asks, jobs) = (
            &mut self.entries,
            &mut self.queries,
            &mut self.dropped_asks,
            &mut self.dropped_jobs,
        );
        for (rank, key) in keys.iter().enumerate() {
            let rank = u16::try_from(rank).unwrap_or(u16::MAX);
            entries
                .entry(*key)
                .and_modify(|e| {
                    e.ahead = Some(rank);
                    e.seen = frame;
                })
                .or_insert_with(|| Entry {
                    state: adopted(*key, queries, asks, jobs),
                    used: 0,
                    seen: frame,
                    ahead: Some(rank),
                });
        }
        self.near = keys;
    }

    /// The most a picture asked as `key` can take on the GPU, bytes: its size is not known
    /// before it comes (the core never enlarges one).
    fn at_most(&self, key: PicKey) -> u64 {
        let side = |v: u16| {
            (f64::from(v) * f64::from(self.scale))
                .round()
                .clamp(1.0, 4096.0)
        };
        (side(key.w) * side(key.h) * 4.0) as u64
    }

    /// The GPU memory the pictures uploaded ahead, still near and not yet drawn hold, and
    /// what those on their way may add at most. (What was uploaded ahead and is no longer
    /// near is let go when its room is needed: it is not counted.)
    fn ahead_bytes(&self) -> (u64, u64) {
        let (mut held, mut coming) = (0, 0);
        for (k, e) in &self.entries {
            if e.used > 0 {
                continue;
            }
            match e.state {
                State::Ready { width, height, .. } => {
                    if e.ahead.is_some() {
                        held += u64::from(width) * u64::from(height) * 4;
                    }
                }
                State::Asked(_) | State::Preparing(_) => coming += self.at_most(*k),
                State::Decoded(ref image, _) => {
                    coming += u64::from(image.width) * u64::from(image.height) * 4;
                }
                State::Wanted | State::Fetching | State::Retry(_) | State::Missing => {}
            }
        }
        (held, coming)
    }

    /// Whether a picture ahead of the focus waits that [`Pictures::upload_ahead`] would
    /// take: its upload is taken to cost `within` ms at most, and there is room for it.
    pub fn ahead_upload_within(&self, within: f64) -> bool {
        // a frame's own first
        !self.has_uploads()
            && self
                .entries
                .values()
                .filter(|e| e.used == 0)
                .filter_map(|e| e.state.waiting())
                .any(|bytes| self.upload_ms(bytes) <= within && self.ahead_fits(bytes))
    }

    /// The GPU memory of what was uploaded ahead, never drawn and is no longer near.
    fn stale_bytes(&self) -> u64 {
        self.entries
            .values()
            .filter(|e| e.used == 0 && e.ahead.is_none())
            .filter_map(|e| e.state.on_gpu())
            .map(|(_, bytes)| bytes)
            .sum()
    }

    /// Whether a picture on the GPU may make room for one ahead of the focus: not one the
    /// last frame drew, and not one near the focus (those never push one another out).
    fn gives_way(&self, e: &Entry) -> bool {
        e.ahead.is_none() && (e.used == 0 || e.used < self.frame)
    }

    /// The GPU memory of what may make room for a picture ahead ([`Pictures::gives_way`]).
    fn giving_way_bytes(&self) -> u64 {
        self.entries
            .values()
            .filter(|e| self.gives_way(e))
            .filter_map(|e| e.state.on_gpu())
            .map(|(_, bytes)| bytes)
            .sum()
    }

    /// Whether `bytes` more may be uploaded ahead of the focus: beside what is uploaded
    /// ahead and still near ([`AHEAD_BYTES`]), and within the budget once what may make
    /// room for it is let go ([`Pictures::gives_way`]).
    fn ahead_fits(&self, bytes: u64) -> bool {
        self.ahead_bytes().0 + bytes <= self.ahead_budget
            && self.bytes.saturating_sub(self.giving_way_bytes()) + bytes <= self.budget
    }

    /// What uploading `bytes` is taken to cost, ms: by the dearest of the last uploads, a
    /// megabyte ([`UPLOAD_MS_PER_MB`] before any was timed).
    pub fn upload_ms(&self, bytes: u64) -> f64 {
        let rate = self
            .timed
            .iter()
            .copied()
            .fold(None, |m: Option<f64>, r| Some(m.map_or(r, |m| m.max(r))))
            .unwrap_or(UPLOAD_MS_PER_MB);
        rate * megabytes(bytes)
    }

    fn timed(&mut self, bytes: u64, ms: f64) {
        // a small picture's time is mostly the call's own: not a rate
        if bytes >= 256 * 1024 && ms.is_finite() && ms >= 0.0 {
            self.timed.push_back(ms / megabytes(bytes));
            if self.timed.len() > UPLOADS_TIMED {
                self.timed.pop_front();
            }
        }
    }

    /// A shape's picture fitted to what the store has: its texture and the part shown (a
    /// logo: the shape made its size); none while it isn't on the GPU.
    fn fitted(&self, s: &Shape) -> Option<Shape> {
        let pic = s.pic?;
        let Some(State::Ready {
            tex, width, height, ..
        }) = self.entries.get(&pic.key).map(|e| &e.state)
        else {
            return None;
        };
        let mut out = *s;
        let mut p = pic;
        p.tex = *tex;
        match pic.fit {
            Fit::Cover => p.uv = cover_uv(*width, *height, s.w, s.h),
            Fit::Contain { x, y } => {
                let [nx, ny, nw, nh] = contain(*width, *height, [s.x, s.y, s.w, s.h], x, y);
                out.x = nx;
                out.y = ny;
                out.w = nw;
                out.h = nh;
                p.uv = [0.0, 0.0, 1.0, 1.0];
            }
            Fit::Shadow { x, y } => {
                // the picture's place, and its shadow's margin round it
                let [nx, ny, nw, nh] = contain(*width, *height, [s.x, s.y, s.w, s.h], x, y);
                let m = if *height > 0 {
                    crate::silhouette::pad(*height) as f32 / *height as f32 * nh
                } else {
                    0.0
                };
                out.x = nx - m;
                out.y = ny - m;
                out.w = nw + 2.0 * m;
                out.h = nh + 2.0 * m;
                p.uv = [0.0, 0.0, 1.0, 1.0];
            }
        }
        out.pic = Some(p);
        Some(out)
    }

    /// A frame's scene made ready to draw: each picture it shows wanted; those on the GPU
    /// given their texture, the rest (and those it shows at no opacity, wanted ahead) taken
    /// out.
    pub fn resolve(&mut self, scene: &mut Scene) {
        self.frame += 1;
        let mut wanted = Vec::new();
        // a pane's turn's page and what is over it, as they are blurred ahead
        // (`crate::once`): wanted though they don't show yet, or no longer do
        let turn = scene
            .turn
            .iter()
            .flat_map(|t| t.page.iter().chain(t.over.iter()));
        let shapes = scene
            .layers
            .iter()
            .chain(turn)
            .flat_map(|l| l.shapes.iter())
            .chain(scene.background.iter());
        for s in shapes {
            if let Some(p) = s.pic {
                wanted.push(p.key);
            }
        }
        for key in wanted {
            self.want(key);
        }
        let fit = |s: &Shape| -> Option<Shape> {
            if s.pic.is_none() {
                return Some(*s);
            }
            if s.opacity <= 0.0 {
                return None;
            }
            self.fitted(s)
        };
        for l in &mut scene.layers {
            l.shapes = l.shapes.iter().filter_map(fit).collect();
        }
        if let Some(t) = scene.turn.as_mut() {
            for l in t.page.iter_mut().chain(t.over.iter_mut()) {
                l.shapes = l.shapes.iter().filter_map(fit).collect();
            }
        }
        scene.background = scene.background.iter().filter_map(fit).collect();
    }

    /// A frame resolved before (a screen fading out, as it was drawn) kept from eviction
    /// while it shows: each picture it shows marked used this frame, and any whose texture
    /// is no longer the one it names taken out (never a freed texture drawn).
    pub fn hold(&mut self, scene: &mut Scene) {
        let frame = self.frame;
        let entries = &mut self.entries;
        let mut keep = |s: &Shape| -> bool {
            let Some(p) = s.pic else {
                return true;
            };
            match entries.get_mut(&p.key) {
                Some(e) if matches!(e.state, State::Ready { tex, .. } if tex == p.tex) => {
                    e.used = frame;
                    true
                }
                Some(_) | None => false,
            }
        };
        for l in &mut scene.layers {
            l.shapes.retain(&mut keep);
        }
        scene.background.retain(&mut keep);
    }

    /// How many asks no longer waited for the core or the pictures' thread still works on.
    fn dropped(&self) -> usize {
        self.dropped_asks.len() + self.dropped_jobs.len()
    }

    fn query(&mut self) -> QueryId {
        let id = QueryId(self.next_query);
        self.next_query += 1;
        id
    }

    /// The wanted pictures asked, as many as may be at once, the latest wanted first; those
    /// whose wait for a busy core is over asked again.
    pub fn pump(&mut self, now: Duration) {
        for e in self.entries.values_mut() {
            if matches!(e.state, State::Retry(at) if now >= at) {
                e.state = State::Wanted;
            }
        }
        // with the core or the pictures' thread: what is waited for, and what no longer is
        // but is still worked on there (all of that was asked ahead of the focus)
        let asked = self
            .entries
            .values()
            .filter(|e| matches!(e.state, State::Asked(_) | State::Preparing(_)))
            .count()
            + self.dropped();
        let mut room = ASKED_AT_ONCE.saturating_sub(asked);
        if room == 0 {
            return;
        }
        // ahead of the focus: few at a time, and only what its memory has room for
        let mut ahead_room = AHEAD_ASKED_AT_ONCE.saturating_sub(
            self.entries
                .values()
                .filter(|e| e.used == 0 && matches!(e.state, State::Asked(_) | State::Preparing(_)))
                .count()
                + self.dropped(),
        );
        let (held, coming) = self.ahead_bytes();
        let mut ahead_bytes = held + coming;
        // what a frame wanted first, the latest first; then what is ahead of the focus,
        // the likeliest first
        let mut wanted: Vec<(bool, u64, u16, PicKey)> = self
            .entries
            .iter()
            .filter(|(_, e)| e.state == State::Wanted)
            .map(|(k, e)| (e.used == 0, e.used, e.ahead.unwrap_or(u16::MAX), *k))
            .collect();
        if wanted.is_empty() {
            return;
        }
        wanted.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(b.1.cmp(&a.1))
                .then(a.2.cmp(&b.2))
                .then(a.3.picture.cmp(&b.3.picture))
                .then((a.3.w, a.3.h).cmp(&(b.3.w, b.3.h)))
        });
        for (only_ahead, _, _, key) in wanted {
            if room == 0 {
                break;
            }
            if only_ahead {
                let most = self.at_most(key);
                // the first always (a picture larger than the whole allowance still comes
                // when a frame wants it)
                if ahead_room == 0 || (ahead_bytes > 0 && ahead_bytes + most > self.ahead_budget) {
                    continue;
                }
                ahead_room -= 1;
                ahead_bytes += most;
            }
            room -= 1;
            let id = self.query();
            let size = |v: u16| (f32::from(v) * self.scale).round().clamp(1.0, 4096.0) as u16;
            self.requests
                .push(Request::Library(LibraryRequest::Picture {
                    id,
                    picture: key.picture,
                    max_width: size(key.w),
                    max_height: size(key.h),
                }));
            self.queries.insert(id, key);
            if let Some(e) = self.entries.get_mut(&key) {
                e.state = State::Asked(id);
            }
        }
    }

    /// An answer for `key` (asked under `id`), at `now`: whether a picture came.
    fn answered(
        &mut self,
        id: QueryId,
        key: PicKey,
        image: Result<Image, LibraryError>,
        now: Duration,
    ) -> bool {
        let state = match image {
            Ok(img) => match unfit(&img) {
                // looked through off this thread where there is one for it
                None => match self.preparer.give((id, key), img) {
                    Some((_, img, prepared)) => State::Decoded(img, prepared),
                    None => State::Preparing(id),
                },
                Some(why) => {
                    self.once("unfit", format!("a picture can't be a texture ({why})"));
                    State::Missing
                }
            },
            Err(LibraryError::NotYet(NotYet::Picture)) => State::Fetching,
            Err(LibraryError::Busy | LibraryError::Backlog) => State::Retry(now + RETRY_AFTER),
            Err(
                LibraryError::NotYet(NotYet::Ratings | NotYet::Details | NotYet::Episodes)
                | LibraryError::NoPicture
                | LibraryError::Unreachable
                | LibraryError::NoLibrary
                | LibraryError::Store { .. }
                | LibraryError::NoSuchItem
                | LibraryError::Missing
                | LibraryError::Probe(_)
                | LibraryError::Playback(_),
            ) => State::Missing,
        };
        let came = matches!(state, State::Decoded(..));
        match self.entries.get_mut(&key) {
            Some(e) => {
                e.state = state;
                // one ahead of the focus is nothing to draw yet
                came && e.used > 0
            }
            None => false,
        }
    }

    /// An event of the library's: whether something came to draw (a picture to upload). The
    /// rest of the library's events are `crate::library`'s.
    pub fn on_event(&mut self, e: &LibraryEvent, now: Duration) -> bool {
        match e {
            LibraryEvent::Picture { id, image, .. } => {
                let Some(key) = self.queries.remove(id) else {
                    // one no longer waited for: its answer is here, the core is done with it
                    self.dropped_asks.remove(id);
                    return false;
                };
                // an answer to an id asked last for its picture only
                if !self
                    .entries
                    .get(&key)
                    .is_some_and(|e| e.state == State::Asked(*id))
                {
                    return false;
                }
                self.answered(*id, key, image.clone(), now)
            }
            LibraryEvent::PictureReady { picture } => {
                for (k, e) in self.entries.iter_mut() {
                    if k.picture == *picture && e.state == State::Fetching {
                        e.state = State::Wanted;
                    }
                }
                false
            }
            LibraryEvent::ItemChanged { item } | LibraryEvent::Item { item } => {
                self.item_changed(item);
                false
            }
            LibraryEvent::Refused {
                request: LibraryRequest::Picture { id, .. },
                refusal,
            } => {
                let Some(key) = self.queries.remove(id) else {
                    self.dropped_asks.remove(id);
                    return false;
                };
                self.answered(*id, key, Err(*refusal), now)
            }
            LibraryEvent::Row { .. }
            | LibraryEvent::All { .. }
            | LibraryEvent::Places { .. }
            | LibraryEvent::Place { .. }
            | LibraryEvent::RowChanged { .. }
            | LibraryEvent::ListChanged { .. }
            | LibraryEvent::Scanning { .. }
            | LibraryEvent::Scanned { .. }
            | LibraryEvent::Matching { .. }
            | LibraryEvent::Refused { .. }
            | LibraryEvent::Artwork { .. }
            | LibraryEvent::Episodes { .. }
            | LibraryEvent::Details { .. }
            | LibraryEvent::RatingsChanged { .. }
            | LibraryEvent::Explore { .. }
            | LibraryEvent::ExploreChanged { .. }
            | LibraryEvent::ExploreDetails { .. }
            // the episodes are asked again, their pictures with them
            | LibraryEvent::EpisodesChanged { .. }
            // a result's pictures are asked as any other's, once drawn
            | LibraryEvent::Search { .. } => false,
            // a request's answer, the instances' states: no picture
            LibraryEvent::TitleRequested { .. }
            | LibraryEvent::ArrStatus { .. }
            | LibraryEvent::ArrHookPreview { .. }
            | LibraryEvent::ArrHookDone { .. }
            | LibraryEvent::ArrTitleState { .. }
            | LibraryEvent::ArrChoices { .. }
            | LibraryEvent::ArrTitleGone { .. }
            | LibraryEvent::ArrTitleChanged { .. }
            // not shown yet (ui-dev's next round)
            | LibraryEvent::FileInfo { .. }
            | LibraryEvent::Arrived { .. } => false,
            // every picture known is gone: all let go (the textures freed at the next
            // eviction), what shows asked again by its new ids as it is drawn
            LibraryEvent::ArtworkReset { .. } => {
                self.reset();
                false
            }
            // the database checked or repaired: Settings' alone
            LibraryEvent::StoreChecked { .. }
            | LibraryEvent::StoreRepairing
            | LibraryEvent::StoreRepaired { .. } => false,
            // the player's heading is Home's; its logo is asked as any picture, once drawn
            LibraryEvent::Playing { .. } => false,
            // the next episode's still: asked as any picture, once drawn
            LibraryEvent::Marks { .. } => false,
        }
    }

    /// An item's pictures changed (matched, or matched again): those it has that had none to
    /// be had are asked again when wanted.
    fn item_changed(&mut self, item: &Item) {
        let Some(a) = item.artwork.as_deref() else {
            return;
        };
        let ids: Vec<PictureId> = [a.poster, a.backdrop, a.logo, a.still]
            .into_iter()
            .flatten()
            .collect();
        self.entries
            .retain(|k, e| !(ids.contains(&k.picture) && e.state == State::Missing));
    }

    /// Whether pictures a frame wanted wait to be uploaded (a frame is wanted for them).
    pub fn has_uploads(&self) -> bool {
        self.entries
            .values()
            .any(|e| e.used > 0 && matches!(e.state, State::Decoded(..)))
    }

    /// Whether a picture ahead of the focus waits to be uploaded
    /// ([`Pictures::upload_ahead`]).
    pub fn has_ahead_uploads(&self) -> bool {
        self.entries
            .values()
            .any(|e| e.used == 0 && matches!(e.state, State::Decoded(..)))
    }

    /// Whether a picture is with the pictures' thread, one no longer waited for among them
    /// (what is near now is asked once it is back): the loop looks again shortly
    /// ([`Pictures::collect`]), the thread having no way to wake it.
    pub fn preparing(&self) -> bool {
        !self.dropped_jobs.is_empty()
            || self
                .entries
                .values()
                .any(|e| matches!(e.state, State::Preparing(_)))
    }

    /// The pictures the thread has finished taken back, each to wait its turn to be
    /// uploaded; one whose entry was let go or asked again meanwhile is dropped. Whether
    /// any came.
    pub fn collect(&mut self) -> bool {
        let mut came = false;
        while let Some(done) = self.preparer.take() {
            came |= self.prepared(done);
        }
        came
    }

    /// A picture back from the thread: whether it is still the one waited for.
    fn prepared(
        &mut self,
        ((id, key), image, prepared): ((QueryId, PicKey), Image, Prepared),
    ) -> bool {
        match self.entries.get_mut(&key) {
            Some(e) if e.state == State::Preparing(id) => {
                e.state = State::Decoded(image, prepared);
                // one ahead of the focus is nothing to draw yet
                e.used > 0
            }
            Some(_) | None => {
                // one no longer waited for: the thread is done with it
                self.dropped_jobs.remove(&id);
                false
            }
        }
    }

    /// Waits (the tests') until the thread has given back every picture it has, up to
    /// `timeout` each: whether any came.
    #[cfg(test)]
    pub fn settle(&mut self, timeout: Duration) -> bool {
        let mut came = false;
        while self.preparing() {
            let Some(done) = self.preparer.wait(timeout) else {
                break;
            };
            came |= self.prepared(done);
        }
        came
    }

    /// Up to [`UPLOADS_PER_FRAME`] pictures uploaded through `upload` (the texture's number,
    /// the image; it answers the upload's time in ms, or why it failed), the latest wanted
    /// first, for a frame at `now`. Whether any was.
    pub fn upload(
        &mut self,
        now: Duration,
        mut upload: impl FnMut(u32, &Image, &Prepared) -> Result<f64, String>,
    ) -> bool {
        let mut waiting: Vec<(u64, PicKey)> = self
            .entries
            .iter()
            .filter(|(_, e)| e.used > 0 && matches!(e.state, State::Decoded(..)))
            .map(|(k, e)| (e.used, *k))
            .collect();
        waiting.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.picture.cmp(&b.1.picture)));
        let mut done = 0;
        for (_, key) in waiting.into_iter().take(UPLOADS_PER_FRAME) {
            let Some(e) = self.entries.get_mut(&key) else {
                continue;
            };
            let State::Decoded(image, prepared) = std::mem::replace(&mut e.state, State::Missing)
            else {
                continue;
            };
            let tex = self.next_tex;
            self.next_tex = self.next_tex.wrapping_add(1).max(1);
            match upload(tex, &image, &prepared) {
                Ok(ms) => {
                    e.state = State::Ready {
                        tex,
                        width: image.width,
                        height: image.height,
                        at: now,
                    };
                    let bytes = u64::from(image.width) * u64::from(image.height) * 4;
                    self.bytes += bytes;
                    self.stats.uploads += 1;
                    self.stats.upload_ms.push(ms);
                    self.timed(bytes, ms);
                    self.fresh.push(key);
                    done += 1;
                }
                Err(why) => self.once("upload", format!("FAILED uploading a picture: {why}")),
            }
        }
        self.stats.most_in_a_frame = self.stats.most_in_a_frame.max(done);
        done > 0
    }

    /// One picture ahead of the focus uploaded through `upload` (as [`Pictures::upload`]'s),
    /// the likeliest of those decoded whose upload is taken to cost `within` ms at most
    /// ([`Pictures::upload_ms`]) and that fits: beside what is uploaded ahead already
    /// ([`AHEAD_BYTES`], what is no longer near let go for it) and within the budget, what
    /// was longest neither drawn nor near let go for it ([`Pictures::make_room_ahead`]).
    /// None while a picture a frame wanted waits to be uploaded: a frame's own come first.
    /// What it took, ms; none where none was uploaded. It is on the GPU since `now` and
    /// shows whole in the first frame that draws it.
    pub fn upload_ahead(
        &mut self,
        now: Duration,
        within: f64,
        mut upload: impl FnMut(u32, &Image, &Prepared) -> Result<f64, String>,
    ) -> Option<f64> {
        if self.has_uploads() {
            // a frame's own first
            return None;
        }
        let mut waiting: Vec<(u16, PicKey, u64)> = self
            .entries
            .iter()
            .filter(|(_, e)| e.used == 0)
            .filter_map(|(k, e)| Some((e.ahead.unwrap_or(u16::MAX), *k, e.state.waiting()?)))
            .collect();
        waiting.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.picture.cmp(&b.1.picture)));
        for (_, key, bytes) in waiting {
            if self.upload_ms(bytes) > within || !self.ahead_fits(bytes) {
                continue;
            }
            // among what is uploaded and never drawn, what is no longer near makes room for
            // it; in the budget, what was longest of no use
            let stale = self.stale_bytes();
            let allowance =
                (self.ahead_bytes().0 + stale + bytes).saturating_sub(self.ahead_budget);
            let budget = (self.bytes + bytes).saturating_sub(self.budget);
            self.make_room_ahead(allowance, budget);
            let Some(e) = self.entries.get_mut(&key) else {
                continue;
            };
            let State::Decoded(image, prepared) = std::mem::replace(&mut e.state, State::Missing)
            else {
                continue;
            };
            let tex = self.next_tex;
            self.next_tex = self.next_tex.wrapping_add(1).max(1);
            return match upload(tex, &image, &prepared) {
                Ok(ms) => {
                    e.state = State::Ready {
                        tex,
                        width: image.width,
                        height: image.height,
                        // long in: whole when it is first drawn
                        at: now.saturating_sub(FADE_IN),
                    };
                    self.bytes += bytes;
                    self.stats.uploads += 1;
                    self.stats.ahead += 1;
                    self.stats.upload_ms.push(ms);
                    self.timed(bytes, ms);
                    Some(ms)
                }
                Err(why) => {
                    self.once("upload", format!("FAILED uploading a picture: {why}"));
                    None
                }
            };
        }
        None
    }

    /// Room made for a picture ahead of the focus (freed at the next [`Pictures::evict`]):
    /// at least `allowance` bytes of what was uploaded ahead, never drawn and is no longer
    /// near, and at least `budget` bytes in all of what may give way
    /// ([`Pictures::gives_way`]: never a picture the last frame drew, never one near the
    /// focus). Those go first that were longest neither drawn nor near.
    fn make_room_ahead(&mut self, allowance: u64, budget: u64) {
        if allowance == 0 && budget == 0 {
            return;
        }
        // (never drawn, last of use, texture, key, bytes)
        let mut give: Vec<(bool, u64, u32, PicKey, u64)> = self
            .entries
            .iter()
            .filter(|(_, e)| self.gives_way(e))
            .filter_map(|(k, e)| {
                let (tex, bytes) = e.state.on_gpu()?;
                Some((e.used == 0, e.seen, tex, *k, bytes))
            })
            .collect();
        give.sort_by_key(|g| (g.1, g.2));
        let (mut stale, mut all) = (0, 0);
        let mut go = Vec::new();
        for (never_drawn, _, tex, key, bytes) in &give {
            if *never_drawn && stale < allowance {
                stale += bytes;
                all += bytes;
                go.push((*key, *tex, *bytes));
            }
        }
        for (_, _, tex, key, bytes) in give {
            if all >= budget {
                break;
            }
            if !go.iter().any(|g| g.0 == key) {
                all += bytes;
                go.push((key, tex, bytes));
            }
        }
        for (key, tex, bytes) in go {
            self.entries.remove(&key);
            self.bytes = self.bytes.saturating_sub(bytes);
            self.stats.evicted += 1;
            self.freed.push(tex);
        }
    }

    /// How many pictures were uploaded since the last frame was laid out for them
    /// ([`Pictures::restamp`]): while any, the front uploads no more.
    pub fn fresh(&self) -> usize {
        self.fresh.len()
    }

    /// The pictures uploaded since the last call come in at `at`, the flip of the frame
    /// that is laid out now: the front uploads before it aims (the uploads' time being the
    /// frame's), and a frame that no longer fits after them is drawn a turn or more later.
    pub fn restamp(&mut self, at: Duration) {
        for key in &self.fresh {
            if let Some(Entry {
                state: State::Ready { at: stamped, .. },
                ..
            }) = self.entries.get_mut(key)
            {
                *stamped = at;
            }
        }
        self.fresh.clear();
    }

    /// While the textures take more than [`BUDGET_BYTES`], those let go that were longest
    /// neither drawn nor near the focus, then those near (never drawn: the least likely
    /// first; then the least recently drawn), never one the last frame drew: the textures to
    /// free.
    pub fn evict(&mut self) -> Vec<u32> {
        let mut out = std::mem::take(&mut self.freed);
        out.extend(self.evict_to(self.budget));
        out
    }

    fn evict_to(&mut self, budget: u64) -> Vec<u32> {
        let mut out = Vec::new();
        if self.bytes <= budget {
            return out;
        }
        // what is not near the focus goes first, the longest of no use first (a picture
        // uploaded ahead and no longer near was of use when it last was near); then what
        // is near: never drawn, the least likely first; then the least recently drawn
        let order = |e: &Entry| match (e.ahead, e.used) {
            (None, _) => (0, e.seen),
            (Some(rank), 0) => (1, u64::from(u16::MAX - rank)),
            (Some(_), used) => (2, used),
        };
        let mut ready: Vec<((u8, u64), PicKey, u32, u64)> = self
            .entries
            .iter()
            .filter_map(|(k, e)| match e.state {
                State::Ready {
                    tex, width, height, ..
                } if e.used < self.frame => {
                    Some((order(e), *k, tex, u64::from(width) * u64::from(height) * 4))
                }
                State::Ready { .. }
                | State::Wanted
                | State::Asked(_)
                | State::Fetching
                | State::Retry(_)
                | State::Preparing(_)
                | State::Decoded(..)
                | State::Missing => None,
            })
            .collect();
        ready.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.picture.cmp(&b.1.picture)));
        for (_, key, tex, bytes) in ready {
            if self.bytes <= budget {
                break;
            }
            self.entries.remove(&key);
            self.bytes = self.bytes.saturating_sub(bytes);
            self.stats.evicted += 1;
            out.push(tex);
        }
        if self.bytes > budget {
            self.once(
                "over",
                format!(
                    "the frame draws more than the budget of {} MB: kept until it doesn't",
                    budget / (1024 * 1024)
                ),
            );
        }
        out
    }

    /// Whether a picture the last frame drew is still fading in at `now`.
    pub fn animating(&self, now: Duration) -> bool {
        self.entries.values().any(|e| {
            e.used == self.frame && matches!(e.state, State::Ready { at, .. } if now < at + FADE_IN)
        })
    }

    /// When a busy core is next asked again.
    pub fn next_deadline(&self) -> Option<Duration> {
        self.entries
            .values()
            .filter_map(|e| match e.state {
                State::Retry(at) => Some(at),
                State::Wanted
                | State::Asked(_)
                | State::Fetching
                | State::Preparing(_)
                | State::Decoded(..)
                | State::Ready { .. }
                | State::Missing => None,
            })
            .min()
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    pub fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }

    /// The counts since the last call.
    pub fn take_stats(&mut self) -> Stats {
        std::mem::take(&mut self.stats)
    }

    /// The tests': the texture `key` is on the GPU as.
    #[cfg(test)]
    pub fn texture(&self, key: PicKey) -> Option<u32> {
        self.entries.get(&key)?.state.on_gpu().map(|(tex, _)| tex)
    }

    /// The audit's: every picture the store has heard of.
    #[cfg(test)]
    pub fn keys(&self) -> Vec<PicKey> {
        let mut keys: Vec<PicKey> = self.entries.keys().copied().collect();
        keys.sort_by_key(|k| (k.picture, k.w, k.h));
        keys
    }

    /// The audit's: each of `keys` wanted as a frame would want it.
    #[cfg(test)]
    pub fn want_all(&mut self, keys: &[PicKey]) {
        self.frame += 1;
        for k in keys {
            self.want(*k);
        }
    }

    /// The audit's: nothing a frame wanted is still on its way to the GPU.
    #[cfg(test)]
    pub fn settled(&self) -> bool {
        !self.entries.values().any(|e| {
            e.used > 0
                && matches!(
                    e.state,
                    State::Wanted | State::Asked(_) | State::Preparing(_) | State::Decoded(..)
                )
        })
    }

    /// For the tests: the budget and the allowance of what is uploaded ahead made small.
    #[cfg(test)]
    pub fn budgets(&mut self, budget: u64, ahead: u64) {
        self.budget = budget;
        self.ahead_budget = ahead;
    }

    /// For the tests: the budget made small.
    #[cfg(test)]
    pub fn evict_within(&mut self, budget: u64) -> Vec<u32> {
        self.evict_to(budget)
    }
}

#[cfg(test)]
mod tests;
