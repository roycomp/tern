// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The picture store against the API's fake library: what is asked, when, at what size;
//! what is uploaded a frame; what fades; what is let go.

use std::sync::Arc;

use tern_api::library::fake::FakeLibrary;
use tern_api::library::{Artwork, ItemId};

use super::*;
use crate::scene::{Backdrop, Layer, Pic};

const NOW: Duration = Duration::from_secs(10);

/// A scene of one layer drawing these pictures (each a poster's size, covering).
fn scene_of(ids: &[u64], size: (f32, f32)) -> Scene {
    let mut l = Layer::new();
    for (i, id) in ids.iter().enumerate() {
        l.shapes.push(Shape::picture(
            PictureId(*id),
            size,
            Fit::Cover,
            i as f32 * 300.0,
            0.0,
            size.0,
            size.1,
            20.0,
        ));
    }
    Scene::new(
        Backdrop::Background,
        vec![l],
        tern_api::plane::Transfer::Sdr,
        0.3,
    )
}

fn key(id: u64, size: (u16, u16)) -> PicKey {
    PicKey {
        picture: PictureId(id),
        w: size.0,
        h: size.1,
    }
}

/// The pictures asked: (query, picture, width, height).
fn asked(p: &mut Pictures) -> Vec<(QueryId, PictureId, u16, u16)> {
    p.take_requests()
        .into_iter()
        .filter_map(|r| {
            if let Request::Library(LibraryRequest::Picture {
                id,
                picture,
                max_width,
                max_height,
            }) = r
            {
                Some((id, picture, max_width, max_height))
            } else {
                None
            }
        })
        .collect()
}

/// Every picture asked answered by the fake library.
fn answer(p: &mut Pictures, lib: &FakeLibrary, now: Duration) -> usize {
    let mut came = 0;
    for (id, picture, w, h) in asked(p) {
        let image = lib.picture(picture, w, h);
        if p.on_event(&LibraryEvent::Picture { id, picture, image }, now) {
            came += 1;
        }
    }
    came
}

/// Uploads (to nothing) at `now`: the textures uploaded.
fn upload(p: &mut Pictures, now: Duration) -> Vec<u32> {
    let mut out = Vec::new();
    p.upload(now, |tex, _, _| {
        out.push(tex);
        Ok(0.5)
    });
    out
}

fn pics_of(scene: &Scene) -> Vec<Pic> {
    scene
        .layers
        .iter()
        .flat_map(|l| &l.shapes)
        .filter_map(|s| s.pic)
        .collect()
}

#[test]
fn a_drawn_picture_is_asked_at_its_size_times_the_scale_uploaded_two_a_frame_and_fades_in() {
    let lib = FakeLibrary::new();
    let mut p = Pictures::new();
    assert!(p.set_scale(2.0).is_empty(), "nothing to let go yet");
    let mut s = scene_of(&[11, 21, 31], (242.0, 363.0));
    p.resolve(&mut s);
    assert!(pics_of(&s).is_empty(), "none there yet: the pattern shows");
    p.pump(NOW);
    let q = asked(&mut p);
    assert_eq!(q.len(), 3);
    // asked at the buffers' size: twice the frame's on a 4K plane
    assert!(q.iter().all(|(_, _, w, h)| (*w, *h) == (484, 726)), "{q:?}");
    for (id, picture, w, h) in q {
        let image = lib.picture(picture, w, h);
        assert!(p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW));
    }
    assert!(p.has_uploads());
    // two a frame, and that frame takes them
    assert_eq!(upload(&mut p, NOW).len(), UPLOADS_PER_FRAME);
    assert_eq!(p.fresh(), 2);
    p.restamp(NOW);
    assert_eq!(p.fresh(), 0);
    assert_eq!(upload(&mut p, NOW).len(), 1);
    assert!(!p.has_uploads());
    p.restamp(NOW);
    // another store with the same three decoded
    let decoded = || {
        let mut p = Pictures::new();
        let mut s = scene_of(&[11, 21, 31], (242.0, 363.0));
        p.resolve(&mut s);
        p.pump(NOW);
        for (id, picture, w, h) in asked(&mut p) {
            let image = lib.picture(picture, w, h);
            p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW);
        }
        p
    };
    let later = NOW + Duration::from_millis(17);
    let fades =
        |p: &Pictures| [11, 21, 31].map(|id| p.fade(key(id, (242, 363)), later + FADE_IN / 2));
    // the last upload's frame was aimed a flip later: its one picture comes in then, the
    // two of the frame before it as they were
    let mut one = decoded();
    upload(&mut one, NOW);
    one.restamp(NOW);
    upload(&mut one, NOW);
    one.restamp(later);
    let f = fades(&one);
    assert_eq!(f.iter().filter(|f| **f < 0.6).count(), 1, "{f:?}");
    assert_eq!(f.iter().filter(|f| **f > 0.6).count(), 2, "{f:?}");
    // every picture uploaded since the last frame comes in with the next one, however
    // many rounds of uploads that was
    let mut all = decoded();
    upload(&mut all, NOW);
    upload(&mut all, NOW);
    assert_eq!(all.fresh(), 3);
    all.restamp(later);
    let f = fades(&all);
    assert_eq!(f.iter().filter(|f| **f < 0.6).count(), 3, "{f:?}");
    let stats = p.take_stats();
    assert_eq!((stats.uploads, stats.most_in_a_frame), (3, 2));
    // the fake's poster fits 484x726 at 342x513 (never enlarged)
    assert_eq!(p.bytes(), 3 * 342 * 513 * 4);
    let k = key(11, (242, 363));
    assert_eq!(p.fade(k, NOW), 0.0, "the frame it came in: not yet seen");
    let half = p.fade(k, NOW + FADE_IN / 2);
    assert!(half > 0.3 && half < 0.7, "{half}");
    assert_eq!(p.fade(k, NOW + FADE_IN), 1.0);
    let mut s = scene_of(&[11, 21, 31], (242.0, 363.0));
    p.resolve(&mut s);
    assert!(p.animating(NOW + FADE_IN / 2));
    assert!(!p.animating(NOW + FADE_IN));
    let shown = pics_of(&s);
    assert_eq!(shown.len(), 3);
    assert!(shown.iter().all(|x| x.tex != 0));
    // 342x513 is 2:3 to within a pixel: next to nothing cut
    assert!(
        shown[0].uv[0] < 0.01 && shown[0].uv[2] > 0.99,
        "{:?}",
        shown[0].uv
    );
}

#[test]
fn a_picture_at_no_opacity_is_asked_ahead_and_not_drawn() {
    let mut p = Pictures::new();
    let mut s = scene_of(&[12], (1920.0, 1080.0));
    s.layers[0].shapes[0] = s.layers[0].shapes[0].opacity(0.0);
    p.resolve(&mut s);
    assert!(pics_of(&s).is_empty());
    p.pump(NOW);
    assert_eq!(
        asked(&mut p).len(),
        1,
        "wanted ahead (the next hero's backdrop)"
    );
}

#[test]
fn at_most_eight_are_asked_at_once_the_latest_wanted_first() {
    let lib = FakeLibrary::new();
    let mut p = Pictures::new();
    let ids: Vec<u64> = (1..=12).map(|i| 1000 + i).collect();
    let mut s = scene_of(&ids, (100.0, 150.0));
    p.resolve(&mut s);
    p.pump(NOW);
    let first = asked(&mut p);
    assert_eq!(first.len(), ASKED_AT_ONCE);
    p.pump(NOW);
    assert!(asked(&mut p).is_empty(), "none more while eight wait");
    // a later frame wants another; the eight are answered (the fake has none of them)
    let mut s = scene_of(&[11], (100.0, 150.0));
    p.resolve(&mut s);
    for (id, picture, w, h) in first {
        let image = lib.picture(picture, w, h);
        p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW);
    }
    p.pump(NOW);
    let q = asked(&mut p);
    assert_eq!(q.len(), 5, "the four left and the new one");
    assert_eq!(q[0].1, PictureId(11), "the latest wanted first: {q:?}");
}

#[test]
fn being_fetched_waits_for_ready_none_waits_for_the_item_and_busy_waits_a_second() {
    let mut lib = FakeLibrary::new();
    let mut p = Pictures::new();
    lib.hold_picture(PictureId(11));
    let mut s = scene_of(&[11, 7, 21], (100.0, 150.0));
    p.resolve(&mut s);
    p.pump(NOW);
    let q = asked(&mut p);
    let by = |pic: u64| q.iter().find(|x| x.1 == PictureId(pic)).copied();
    // 11: being fetched; 7: none to be had; 21: busy
    let (id11, _, w, h) = by(11).expect("asked");
    let image = lib.picture(PictureId(11), w, h);
    assert_eq!(image, Err(LibraryError::NotYet(NotYet::Picture)));
    assert!(!p.on_event(
        &LibraryEvent::Picture {
            id: id11,
            picture: PictureId(11),
            image
        },
        NOW
    ));
    let (id7, ..) = by(7).expect("asked");
    let image = lib.picture(PictureId(7), w, h);
    assert_eq!(image, Err(LibraryError::NoPicture));
    p.on_event(
        &LibraryEvent::Picture {
            id: id7,
            picture: PictureId(7),
            image,
        },
        NOW,
    );
    let (id21, ..) = by(21).expect("asked");
    p.on_event(
        &LibraryEvent::Refused {
            request: LibraryRequest::Picture {
                id: id21,
                picture: PictureId(21),
                max_width: w,
                max_height: h,
            },
            refusal: LibraryError::Backlog,
        },
        NOW,
    );
    assert!(p.missing(key(7, (100, 150))));
    assert_eq!(p.next_deadline(), Some(NOW + RETRY_AFTER));
    p.pump(NOW);
    assert!(asked(&mut p).is_empty(), "nothing asked again yet");
    // ready: asked again, and it comes
    for e in lib.release_picture(PictureId(11)) {
        if let tern_api::CoreEvent::Library(e) = e {
            p.on_event(&e, NOW);
        }
    }
    p.pump(NOW);
    let q = asked(&mut p);
    assert_eq!(q.iter().map(|x| x.1).collect::<Vec<_>>(), [PictureId(11)]);
    // the busy one a second later
    p.pump(NOW + RETRY_AFTER);
    let q = asked(&mut p);
    assert_eq!(q.iter().map(|x| x.1).collect::<Vec<_>>(), [PictureId(21)]);
    // the item matched again: its pictures that had none are asked again
    let mut item = lib.items().remove(0);
    item.artwork = Some(Box::new(Artwork {
        poster: Some(PictureId(7)),
        ..Artwork::default()
    }));
    p.on_event(&LibraryEvent::ItemChanged { item }, NOW);
    let mut s = scene_of(&[7], (100.0, 150.0));
    p.resolve(&mut s);
    p.pump(NOW + RETRY_AFTER);
    assert_eq!(asked(&mut p).first().map(|x| x.1), Some(PictureId(7)));
}

#[test]
fn an_answer_to_an_older_ask_or_a_broken_picture_is_not_drawn() {
    let mut p = Pictures::new();
    let mut s = scene_of(&[11], (100.0, 150.0));
    p.resolve(&mut s);
    p.pump(NOW);
    let (id, ..) = asked(&mut p)[0];
    let stale = QueryId(id.0 + 100);
    let image = Ok(Image {
        width: 2,
        height: 2,
        rgba: Arc::new(vec![255; 16]),
    });
    assert!(!p.on_event(
        &LibraryEvent::Picture {
            id: stale,
            picture: PictureId(11),
            image: image.clone()
        },
        NOW
    ));
    // the wrong number of bytes: none to be had, said once
    let broken = Ok(Image {
        width: 4,
        height: 4,
        rgba: Arc::new(vec![0; 3]),
    });
    assert!(!p.on_event(
        &LibraryEvent::Picture {
            id,
            picture: PictureId(11),
            image: broken
        },
        NOW
    ));
    assert!(p.missing(key(11, (100, 150))));
    assert_eq!(p.take_lines().len(), 1);
}

#[test]
fn past_the_budget_the_least_recently_drawn_go_never_one_drawn_now() {
    let lib = FakeLibrary::new();
    let mut p = Pictures::new();
    // frame 1 draws 11 and 21; frame 2 draws 31 alone
    let mut s = scene_of(&[11, 21], (100.0, 150.0));
    p.resolve(&mut s);
    p.pump(NOW);
    answer(&mut p, &lib, NOW);
    upload(&mut p, NOW);
    let mut s = scene_of(&[31], (100.0, 150.0));
    p.resolve(&mut s);
    p.pump(NOW);
    answer(&mut p, &lib, NOW);
    upload(&mut p, NOW);
    let each = 100 * 150 * 4;
    assert_eq!(p.bytes(), 3 * each);
    // room for two: one of the first frame's goes, never 31
    let freed = p.evict_within(2 * each);
    assert_eq!(freed.len(), 1);
    assert_eq!(p.bytes(), 2 * each);
    assert!(p.fade(key(31, (100, 150)), NOW + FADE_IN) > 0.99);
    // room for none: only those not drawn now go
    let freed = p.evict_within(0);
    assert_eq!(freed.len(), 1);
    assert_eq!(p.textures(), 1, "the one drawn now stays");
    assert_eq!(p.take_stats().evicted, 2);
    // a new scale lets everything go
    assert_eq!(p.set_scale(1.5).len(), 1);
    assert_eq!((p.bytes(), p.textures()), (0, 0));
}

#[test]
fn a_cover_cuts_the_middle_and_a_logo_takes_its_own_shape() {
    // a 16:9 picture on a 2:3 shape: its middle third or so, all its height
    let uv = cover_uv(1600, 900, 200.0, 300.0);
    assert!((uv[0] - (1.0 - uv[2])).abs() < 1e-6, "centred: {uv:?}");
    assert!((uv[2] - uv[0] - (200.0 / 300.0) / (16.0 / 9.0)).abs() < 1e-4);
    assert_eq!((uv[1], uv[3]), (0.0, 1.0));
    // a 2:3 picture on a 16:9 shape: its middle band
    let uv = cover_uv(200, 300, 160.0, 90.0);
    assert_eq!((uv[0], uv[2]), (0.0, 1.0));
    assert!(uv[1] > 0.3 && uv[3] < 0.7);
    // a wide logo in a box, at its bottom left
    let r = contain(500, 100, [10.0, 20.0, 400.0, 160.0], 0.0, 1.0);
    assert_eq!(r, [10.0, 100.0, 400.0, 80.0]);
    // a tall one, centred
    let r = contain(100, 200, [0.0, 0.0, 400.0, 100.0], 0.5, 0.5);
    assert_eq!(r, [175.0, 0.0, 50.0, 100.0]);
    assert_eq!(ease(0.0), 0.0);
    assert_eq!(ease(2.0), 1.0);
    assert_eq!(faded(NOW, NOW, Duration::ZERO), 1.0);
    let _ = ItemId(1);
}

#[test]
fn an_artwork_reset_drops_every_texture_and_every_ask_and_asks_again_what_is_drawn() {
    let lib = FakeLibrary::new();
    let mut p = Pictures::new();
    let size = (242.0, 363.0);
    // two on the GPU
    let mut s = scene_of(&[11, 21], size);
    p.resolve(&mut s);
    p.pump(NOW);
    answer(&mut p, &lib, NOW);
    let up = upload(&mut p, NOW);
    assert_eq!(up.len(), 2);
    // a third asked, not answered yet
    let mut s = scene_of(&[11, 21, 31], size);
    p.resolve(&mut s);
    p.pump(NOW);
    let late = asked(&mut p);
    assert_eq!(late.len(), 1);
    // and one wanted whose ask isn't sent yet
    let mut s = scene_of(&[11, 21, 31, 12], size);
    p.resolve(&mut s);
    p.pump(NOW);
    let reset = LibraryEvent::ArtworkReset {
        titles: 2,
        pictures: 4,
    };
    assert!(!p.on_event(&reset, NOW));
    assert_eq!((p.textures(), p.bytes()), (0, 0));
    assert!(p.take_requests().is_empty(), "the ask not sent dropped");
    // the textures freed at the next eviction, once
    let mut freed = p.evict();
    freed.sort_unstable();
    let mut want = up.clone();
    want.sort_unstable();
    assert_eq!(freed, want);
    assert!(p.evict().is_empty());
    // the late answer is not drawn
    let (id, picture, w, h) = late[0];
    let image = lib.picture(picture, w, h);
    assert!(!p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW));
    assert!(!p.has_uploads());
    // what the next frame draws is asked afresh
    let mut s = scene_of(&[11, 21], size);
    p.resolve(&mut s);
    assert!(pics_of(&s).is_empty(), "the pattern until they come");
    p.pump(NOW);
    assert_eq!(asked(&mut p).len(), 2);
}

#[test]
fn a_logo_s_shadow_is_the_logo_s_place_with_a_margin_round_it_from_the_same_texture() {
    let lib = FakeLibrary::new();
    let mut p = Pictures::new();
    let rect = (520.0, 150.0);
    let shape = |fit| Shape::picture(PictureId(53), rect, fit, 96.0, 56.0, rect.0, rect.1, 0.0);
    let mut l = Layer::new();
    l.shapes.push(shape(Fit::Shadow { x: 0.0, y: 0.0 }));
    l.shapes.push(shape(Fit::Contain { x: 0.0, y: 0.0 }));
    let scene = Scene::new(
        Backdrop::Background,
        vec![l],
        tern_api::plane::Transfer::Sdr,
        0.3,
    );
    let mut s = scene.clone();
    p.resolve(&mut s);
    p.pump(NOW);
    assert_eq!(answer(&mut p, &lib, NOW), 1, "one picture asked for both");
    assert_eq!(
        upload(&mut p, NOW).len(),
        1,
        "one texture: the shadow is made with it"
    );
    let mut s = scene.clone();
    p.resolve(&mut s);
    let shapes = &s.layers[0].shapes;
    assert_eq!(shapes.len(), 2);
    let (under, logo) = (shapes[0], shapes[1]);
    assert_eq!(under.pic.map(|q| q.tex), logo.pic.map(|q| q.tex));
    // the margin: the shadow's share of the logo's height, on each side
    let m = under.x - logo.x;
    assert!(m < 0.0);
    assert!((under.y - (logo.y + m)).abs() < 1e-3);
    assert!((under.w - (logo.w - 2.0 * m)).abs() < 1e-3);
    assert!((under.h - (logo.h - 2.0 * m)).abs() < 1e-3);
    assert!((-m / logo.h - crate::silhouette::PAD).abs() < 0.02);
}

#[test]
fn a_picture_with_the_thread_is_not_uploaded_until_it_is_back_and_then_whole() {
    let lib = FakeLibrary::new();
    let mut p = Pictures::threaded();
    assert!(p.take_lines().is_empty(), "the thread started");
    let rect = (520.0, 150.0);
    let shape = |fit| Shape::picture(PictureId(53), rect, fit, 96.0, 56.0, rect.0, rect.1, 0.0);
    let mut l = Layer::new();
    l.shapes.push(shape(Fit::Shadow { x: 0.0, y: 0.0 }));
    l.shapes.push(shape(Fit::Contain { x: 0.0, y: 0.0 }));
    let scene = Scene::new(
        Backdrop::Background,
        vec![l],
        tern_api::plane::Transfer::Sdr,
        0.3,
    );
    let mut s = scene.clone();
    p.resolve(&mut s);
    p.pump(NOW);
    // the answer is taken by the thread: nothing to upload and nothing drawn yet, and no
    // second ask goes out for it meanwhile
    assert_eq!(answer(&mut p, &lib, NOW), 0);
    assert!(p.preparing());
    assert!(!p.has_uploads());
    assert!(upload(&mut p, NOW).is_empty());
    p.pump(NOW);
    assert!(asked(&mut p).is_empty());
    let mut s = scene.clone();
    p.resolve(&mut s);
    assert!(pics_of(&s).is_empty());
    // back from the thread: one upload carries the logo, that it is not opaque, and its
    // shadow
    assert!(p.settle(Duration::from_secs(20)));
    assert!(!p.preparing());
    assert!(!p.collect(), "nothing more to come");
    let mut got = Vec::new();
    p.upload(NOW, |tex, image, prepared| {
        got.push((tex, image.clone(), prepared.clone()));
        Ok(0.5)
    });
    assert_eq!(got.len(), 1);
    let (_, image, prepared) = &got[0];
    assert!(!prepared.opaque);
    // the shadow the UI's thread made of it before, pixel for pixel
    let made = crate::silhouette::shadow(image.width, image.height, &image.rgba);
    assert!(made.is_some(), "a logo has a shadow");
    assert_eq!(prepared.shadow, made);
    // both shapes drawn from the frame it is uploaded in
    let mut s = scene.clone();
    p.resolve(&mut s);
    assert_eq!(pics_of(&s).len(), 2);
}

#[test]
fn a_picture_let_go_while_with_the_thread_is_dropped_when_it_comes_back() {
    let lib = FakeLibrary::new();
    let mut p = Pictures::threaded();
    let mut s = scene_of(&[11], (242.0, 363.0));
    p.resolve(&mut s);
    p.pump(NOW);
    assert_eq!(answer(&mut p, &lib, NOW), 0);
    assert!(p.preparing());
    // the core emptied its cache meanwhile: asked again, under a new id
    p.reset();
    assert!(!p.preparing());
    let mut s = scene_of(&[11], (242.0, 363.0));
    p.resolve(&mut s);
    p.pump(NOW);
    let again = asked(&mut p);
    assert_eq!(again.len(), 1);
    // the thread's picture belongs to the ask before the reset: not taken
    let old = p
        .preparer
        .wait(Duration::from_secs(20))
        .expect("the thread's");
    assert!(!p.prepared(old));
    assert!(!p.has_uploads());
    // the new answer is prepared and uploaded as any
    for (id, picture, w, h) in again {
        let image = lib.picture(picture, w, h);
        p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW);
    }
    assert!(p.settle(Duration::from_secs(20)));
    assert_eq!(upload(&mut p, NOW).len(), 1);
    // dropped with its thread idle: joined
    drop(p);
}

/// A full-screen backdrop's key and a logo's, as the layout asks for them.
fn backdrop_key(id: u64) -> PicKey {
    key(id, (1920, 1080))
}

/// The store's answers given for what it asked, as [`answer`], and the pictures asked.
fn answer_all(p: &mut Pictures, lib: &FakeLibrary) -> Vec<u64> {
    let mut which = Vec::new();
    for (id, picture, w, h) in asked(p) {
        which.push(picture.0);
        let image = lib.picture(picture, w, h);
        p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW);
    }
    which
}

#[test]
fn pictures_ahead_are_asked_after_what_a_frame_wants_the_likeliest_first_few_at_a_time() {
    let mut p = Pictures::new();
    // four ahead of the focus, the likeliest first; a frame wants two posters
    let ahead = [
        backdrop_key(22),
        key(33, (640, 160)),
        backdrop_key(32),
        backdrop_key(12),
    ];
    p.ahead(&ahead);
    let mut s = scene_of(&[11, 31], (242.0, 363.0));
    p.resolve(&mut s);
    p.pump(NOW);
    let q: Vec<u64> = asked(&mut p).iter().map(|a| a.1.0).collect();
    // what the frame wants first, then the first two ahead in their order, no more
    assert_eq!(q.len(), 2 + AHEAD_ASKED_AT_ONCE);
    assert_eq!(
        q[..2]
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>(),
        [11, 31].into()
    );
    assert_eq!(q[2..], [22, 33]);
    // nothing more while those are out, however often it is asked
    p.pump(NOW);
    assert!(asked(&mut p).is_empty());
    // a frame's own always has its room: six of the eight are never taken by what is ahead
    let mut s = scene_of(&[11, 21, 31, 51, 61, 63], (242.0, 363.0));
    p.resolve(&mut s);
    p.pump(NOW);
    assert_eq!(asked(&mut p).len(), 4, "the frame's four new ones at once");
}

#[test]
fn a_picture_ahead_is_uploaded_alone_when_there_is_time_and_shows_whole_when_reached() {
    let lib = FakeLibrary::new();
    let mut p = Pictures::new();
    let (first, second) = (backdrop_key(22), backdrop_key(32));
    p.ahead(&[first, second]);
    p.pump(NOW);
    // answered: nothing to draw yet, so no frame is asked for them
    for (id, picture, w, h) in asked(&mut p) {
        let image = lib.picture(picture, w, h);
        assert!(!p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW));
    }
    assert!(!p.has_uploads() && p.has_ahead_uploads());
    // a frame's round of uploads leaves them
    assert!(upload(&mut p, NOW).is_empty());
    // 1280x720 is 3.5 MB: taken to cost 3.5 ms before any upload was timed
    let bytes = 1280 * 720 * 4;
    assert!((p.upload_ms(bytes) - 3.515).abs() < 0.01);
    assert!(!p.ahead_upload_within(3.0) && p.ahead_upload_within(4.0));
    assert_eq!(p.upload_ahead(NOW, 3.0, |_, _, _| Ok(9.0)), None);
    // with time for it: one, the likeliest
    let mut texs = Vec::new();
    let took = p.upload_ahead(NOW, 4.0, |tex, _, _| {
        texs.push(tex);
        Ok(7.0)
    });
    assert_eq!((took, texs.len()), (Some(7.0), 1));
    assert_eq!(p.fade(first, NOW), 1.0, "whole when it is first drawn");
    assert_eq!(p.fade(second, NOW), 0.0);
    assert_eq!(p.fresh(), 0, "no frame's own");
    // that upload was timed: 7 ms for 3.5 MB is what the next is taken to cost
    assert!((p.upload_ms(bytes) - 7.0).abs() < 0.01);
    assert_eq!(p.upload_ahead(NOW, 4.0, |_, _, _| Ok(7.0)), None);
    assert_eq!(p.upload_ahead(NOW, 8.0, |_, _, _| Ok(7.0)), Some(7.0));
    assert!(!p.has_ahead_uploads());
    let stats = p.take_stats();
    assert_eq!((stats.uploads, stats.ahead, stats.ahead_drawn), (2, 2, 0));
    // reached: a frame draws it at once, whole
    let mut s = Scene::new(
        Backdrop::Background,
        vec![{
            let mut l = Layer::new();
            l.shapes.push(Shape::picture(
                PictureId(22),
                (1920.0, 1080.0),
                Fit::Cover,
                0.0,
                0.0,
                1920.0,
                1080.0,
                0.0,
            ));
            l
        }],
        tern_api::plane::Transfer::Sdr,
        0.3,
    );
    p.resolve(&mut s);
    let shown = pics_of(&s);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].tex, texs[0]);
    assert!(!p.animating(NOW), "no fade to draw frames for");
    assert_eq!(p.take_stats().ahead_drawn, 1);
    p.pump(NOW);
    assert!(asked(&mut p).is_empty(), "not asked a second time");
}

#[test]
fn what_is_uploaded_ahead_keeps_to_its_allowance_and_takes_the_place_of_what_was_longest_of_no_use()
{
    let lib = FakeLibrary::new();
    let backdrop = 1280 * 720 * 4u64;
    let poster = 342 * 513 * 4u64;
    let mut p = Pictures::new();
    // room for two posters and a backdrop in all; one backdrop's worth ahead
    p.budgets(2 * poster + backdrop + 1000, backdrop + 1000);
    // two posters drawn
    let mut s = scene_of(&[11, 21], (342.0, 513.0));
    p.resolve(&mut s);
    p.pump(NOW);
    answer_all(&mut p, &lib);
    assert_eq!(upload(&mut p, NOW).len(), 2);
    p.restamp(NOW);
    // three backdrops ahead: asked one at a time, as the allowance has room for one (a
    // picture's size is not known before it comes: its largest is reckoned with)
    let ahead = [backdrop_key(12), backdrop_key(22), backdrop_key(32)];
    p.ahead(&ahead);
    p.pump(NOW);
    assert_eq!(answer_all(&mut p, &lib), [12]);
    p.pump(NOW);
    assert!(asked(&mut p).is_empty(), "the second waits for room");
    assert!(p.upload_ahead(NOW, 100.0, |_, _, _| Ok(1.0)).is_some());
    assert_eq!(p.bytes(), 2 * poster + backdrop);
    p.pump(NOW);
    assert!(asked(&mut p).is_empty(), "the allowance is taken");
    // the focus moves on: the first is no longer near, the next comes and takes its room
    p.ahead(&ahead[1..]);
    p.pump(NOW);
    assert_eq!(answer_all(&mut p, &lib), [22]);
    assert!(p.ahead_upload_within(100.0));
    assert!(p.upload_ahead(NOW, 100.0, |_, _, _| Ok(1.0)).is_some());
    assert_eq!(
        p.bytes(),
        2 * poster + backdrop,
        "the one no longer near let go for it"
    );
    assert_eq!(p.evict().len(), 1, "its texture freed");
    assert_eq!(p.fade(ahead[0], NOW), 0.0);
    assert_eq!(p.fade(ahead[1], NOW), 1.0);
    // a third poster drawn takes the budget's last room: what is ahead goes, never what
    // was drawn
    let mut s = scene_of(&[11, 21, 31], (342.0, 513.0));
    p.resolve(&mut s);
    p.pump(NOW);
    answer_all(&mut p, &lib);
    upload(&mut p, NOW);
    p.restamp(NOW);
    let gone = p.evict();
    assert_eq!(gone.len(), 1);
    assert_eq!(p.fade(ahead[1], NOW), 0.0, "the one uploaded ahead went");
    assert_eq!(p.bytes(), 3 * poster);
    // the budget full of what was drawn: one ahead takes the place of what was longest of
    // no use, never of a picture the last frame drew
    p.budgets(3 * poster + backdrop + 1000, backdrop + 1000);
    let mut s = scene_of(&[21, 31], (342.0, 513.0));
    p.resolve(&mut s);
    let mut s = scene_of(&[31], (342.0, 513.0));
    p.resolve(&mut s);
    p.ahead(&ahead[2..]);
    p.pump(NOW);
    assert_eq!(answer_all(&mut p, &lib), [32]);
    assert!(p.upload_ahead(NOW, 100.0, |_, _, _| Ok(1.0)).is_some());
    assert!(p.evict().is_empty(), "it fits: nothing goes");
    p.budgets(2 * poster + backdrop + 1000, backdrop + 1000);
    assert_eq!(p.evict().len(), 1);
    assert_eq!(p.fade(key(11, (342, 513)), NOW + FADE_IN), 0.0, "11 went");
    for id in [21, 31] {
        assert_eq!(p.fade(key(id, (342, 513)), NOW + FADE_IN), 1.0, "{id} kept");
    }
    assert_eq!(p.fade(ahead[2], NOW), 1.0, "what is near stays");
}

/// A hero's picture of the tests below, small (a sixteenth of a backdrop's pixels).
const HERO: (u16, u16) = (320, 180);
const HERO_BYTES: u64 = 320 * 180 * 4;

fn hero(title: u64) -> PicKey {
    key(title, HERO)
}

/// The heroes near the focus on `title` of a long row, as Home lists them: its own, the
/// three the way the focus travels (`right`, or left), the one behind.
fn near_of(title: u64, right: bool) -> Vec<PicKey> {
    let step = |n: u64| {
        if right {
            title + n
        } else {
            title.saturating_sub(n)
        }
    };
    let behind = if right { title - 1 } else { title + 1 };
    [title, step(1), step(2), step(3), behind]
        .into_iter()
        .map(hero)
        .collect()
}

/// A scene drawing the hero of `title` over the whole frame.
fn hero_scene(title: u64) -> Scene {
    let mut l = Layer::new();
    l.shapes.push(Shape::picture(
        PictureId(title),
        (f32::from(HERO.0), f32::from(HERO.1)),
        Fit::Cover,
        0.0,
        0.0,
        1920.0,
        1080.0,
        0.0,
    ));
    Scene::new(
        Backdrop::Background,
        vec![l],
        tern_api::plane::Transfer::Sdr,
        0.3,
    )
}

/// A picture of the core's as large as was asked for, opaque.
fn sized(w: u16, h: u16) -> Result<Image, LibraryError> {
    Ok(Image {
        width: u32::from(w),
        height: u32::from(h),
        rgba: Arc::new(vec![255; usize::from(w) * usize::from(h) * 4]),
    })
}

/// The focus rests on `title` (it came `right`, or left): a frame draws its hero, then
/// the store is turned until nothing more is asked or uploaded, as the front does at
/// rest. Whether the first frame drew the hero.
fn rest_on(p: &mut Pictures, title: u64, right: bool) -> bool {
    p.ahead(&near_of(title, right));
    let mut s = hero_scene(title);
    p.resolve(&mut s);
    let drawn = !pics_of(&s).is_empty();
    for _ in 0..40 {
        p.pump(NOW);
        let q = asked(p);
        let mut busy = !q.is_empty();
        for (id, picture, w, h) in q {
            let image = sized(w, h);
            p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW);
        }
        busy |= !upload(p, NOW).is_empty();
        p.restamp(NOW);
        while p.upload_ahead(NOW, 100.0, |_, _, _| Ok(0.1)).is_some() {
            busy = true;
        }
        p.evict();
        let mut s = hero_scene(title);
        p.resolve(&mut s);
        if !busy {
            break;
        }
    }
    drawn
}

#[test]
fn the_hundredth_hero_along_a_row_is_uploaded_before_the_focus_reaches_it() {
    let mut p = Pictures::new();
    // as the store is on the box, a sixteenth the size: room for 52 heroes, 17 ahead
    let (budget, ahead) = (BUDGET_BYTES / 16, AHEAD_BYTES / 16);
    p.budgets(budget, ahead);
    assert!(!rest_on(&mut p, 1, true), "the first comes with its frame");
    for title in 2..=100 {
        assert!(
            p.texture(hero(title)).is_some(),
            "hero {title} is not on the GPU before the focus reaches it"
        );
        assert!(
            rest_on(&mut p, title, true),
            "hero {title} is not drawn in its first frame"
        );
        assert_eq!(p.fade(hero(title), NOW), 1.0, "{title} whole at once");
        assert!(p.bytes() <= budget, "{} bytes at {title}", p.bytes());
        // what is near is all there: nothing of it gave way to another of it
        for k in near_of(title, true) {
            assert!(p.texture(k).is_some(), "{k:?} near {title}");
        }
    }
    let stats = p.take_stats();
    // the first hero came with a frame; every other was uploaded ahead and then drawn
    assert_eq!(stats.uploads - stats.ahead, 1);
    assert_eq!(stats.ahead_drawn, 99);
    // the store was full long before the end, and what was let go was what was longest
    // of no use: the heroes far behind
    assert!(stats.evicted >= 100 - 52, "{} let go", stats.evicted);
    assert!(p.texture(hero(40)).is_none() && p.texture(hero(95)).is_some());
    assert!(p.bytes() > budget - 2 * HERO_BYTES, "the store stays full");
}

#[test]
fn going_back_and_forth_between_two_titles_uploads_nothing_after_the_first_time() {
    let mut p = Pictures::new();
    p.budgets(BUDGET_BYTES / 16, AHEAD_BYTES / 16);
    // a full store: the focus went along 80 titles
    for title in 1..=80 {
        rest_on(&mut p, title, true);
    }
    // back by one and on again: what is near the one is not near the other
    rest_on(&mut p, 79, false);
    rest_on(&mut p, 80, true);
    p.take_stats();
    for _ in 0..10 {
        assert!(rest_on(&mut p, 79, false));
        assert!(rest_on(&mut p, 80, true));
    }
    let stats = p.take_stats();
    assert_eq!(
        (stats.uploads, stats.evicted),
        (0, 0),
        "back and forth costs nothing after the first time"
    );
    p.pump(NOW);
    assert!(asked(&mut p).is_empty());
}

#[test]
fn pictures_near_the_focus_never_push_one_another_out() {
    let mut p = Pictures::new();
    // room for three heroes in all: the frame's and two of the four others near
    p.budgets(3 * HERO_BYTES + 1000, 3 * HERO_BYTES + 1000);
    rest_on(&mut p, 10, true);
    assert_eq!(p.bytes(), 3 * HERO_BYTES);
    // the likeliest two are there, the others wait decoded: nothing goes round
    for (title, there) in [(10, true), (11, true), (12, true), (13, false), (9, false)] {
        assert_eq!(p.texture(hero(title)).is_some(), there, "{title}");
    }
    let stats = p.take_stats();
    assert_eq!((stats.uploads, stats.evicted), (3, 0));
    for _ in 0..20 {
        rest_on(&mut p, 10, true);
    }
    let stats = p.take_stats();
    assert_eq!((stats.uploads, stats.evicted), (0, 0));
    assert!(
        !p.ahead_upload_within(100.0),
        "nothing the loop would turn for"
    );
}

#[test]
fn a_frame_s_own_pictures_always_come_first() {
    let mut p = Pictures::new();
    p.budgets(2 * HERO_BYTES + 1000, 2 * HERO_BYTES + 1000);
    // a frame draws two pictures, and one ahead of the focus is decoded
    let mut both = hero_scene(1);
    both.layers[0]
        .shapes
        .extend(hero_scene(2).layers[0].shapes.clone());
    let answer = |p: &mut Pictures| {
        let q = asked(p);
        let which: Vec<u64> = q.iter().map(|a| a.1.0).collect();
        for (id, picture, w, h) in q {
            let image = sized(w, h);
            p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW);
        }
        which
    };
    p.ahead(&[hero(3)]);
    let mut s = both.clone();
    p.resolve(&mut s);
    p.pump(NOW);
    let which = answer(&mut p);
    assert_eq!(which.len(), 3);
    assert_eq!(which[2], 3, "asked after the frame's own");
    // while the frame's own wait to be uploaded, nothing ahead is
    assert!(p.has_uploads() && p.has_ahead_uploads());
    assert!(!p.ahead_upload_within(100.0));
    assert_eq!(p.upload_ahead(NOW, 100.0, |_, _, _| Ok(1.0)), None);
    assert_eq!(upload(&mut p, NOW).len(), 2);
    p.restamp(NOW);
    // the store is full of what the last frame drew: the one ahead takes no place of it
    let mut s = both.clone();
    p.resolve(&mut s);
    assert!(!p.ahead_upload_within(100.0));
    assert_eq!(p.upload_ahead(NOW, 100.0, |_, _, _| Ok(1.0)), None);
    assert!(p.texture(hero(1)).is_some() && p.texture(hero(2)).is_some());
    // a frame that draws one of them only: the other may go for it, the frame's never
    let mut s = hero_scene(1);
    p.resolve(&mut s);
    assert!(p.upload_ahead(NOW, 100.0, |_, _, _| Ok(1.0)).is_some());
    assert_eq!(p.evict().len(), 1);
    assert!(p.texture(hero(1)).is_some() && p.texture(hero(2)).is_none());
    assert!(p.texture(hero(3)).is_some());
    // and a picture the frame wants now takes the place of the one uploaded ahead
    let mut s = both.clone();
    p.resolve(&mut s);
    p.pump(NOW);
    assert_eq!(answer(&mut p), [2]);
    assert_eq!(upload(&mut p, NOW).len(), 1);
    p.restamp(NOW);
    assert_eq!(p.evict().len(), 1);
    assert!(p.texture(hero(1)).is_some() && p.texture(hero(2)).is_some());
    assert!(p.texture(hero(3)).is_none());
    assert_eq!(p.bytes(), 2 * HERO_BYTES);
}

#[test]
fn a_held_key_along_a_long_row_never_has_more_than_two_asks_ahead_with_the_core() {
    let mut p = Pictures::new();
    // the core is slow: it answers one ask in the time the focus passes seven titles
    let mut out: Vec<(QueryId, PictureId, u16, u16)> = Vec::new();
    let mut sent = 0;
    for title in 2..=200u64 {
        p.ahead(&near_of(title, true));
        // the frames of a held key draw no hero of the titles passed
        let mut s = scene_of(&[], (242.0, 363.0));
        p.resolve(&mut s);
        p.pump(NOW);
        let q = asked(&mut p);
        sent += q.len();
        out.extend(q);
        assert!(
            out.len() <= AHEAD_ASKED_AT_ONCE,
            "{} asks ahead with the core at title {title}",
            out.len()
        );
        if title % 7 == 0 {
            let (id, picture, w, h) = out.remove(0);
            let image = sized(w, h);
            assert!(!p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW));
        }
    }
    assert_eq!(out.len(), AHEAD_ASKED_AT_ONCE, "both still with the core");
    assert!(sent < 40, "{sent} asked along 199 titles");
    assert!(!out.iter().any(|a| a.1.0 == 200));
    // the focus rests: the title's hero is the frame's, asked at once whatever is out
    let mut s = hero_scene(200);
    p.resolve(&mut s);
    p.pump(NOW);
    let q = asked(&mut p);
    assert_eq!(q.iter().map(|a| a.1.0).collect::<Vec<_>>(), [200]);
    let (id, picture, w, h) = q[0];
    let image = sized(w, h);
    assert!(p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW));
    assert_eq!(upload(&mut p, NOW).len(), 1);
    // what is near it is asked as the old answers come, one for one
    p.pump(NOW);
    assert!(asked(&mut p).is_empty());
    let (id, picture, w, h) = out.remove(0);
    let image = sized(w, h);
    assert!(!p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW));
    p.pump(NOW);
    assert_eq!(asked(&mut p).len(), 1);
    // a refusal is an answer too
    let (id, picture, max_width, max_height) = out.remove(0);
    assert!(!p.on_event(
        &LibraryEvent::Refused {
            request: LibraryRequest::Picture {
                id,
                picture,
                max_width,
                max_height,
            },
            refusal: LibraryError::Busy,
        },
        NOW
    ));
    p.pump(NOW);
    assert_eq!(asked(&mut p).len(), 1);
    assert!(p.keys().len() <= 5, "nothing kept of the titles passed");
}

#[test]
fn a_picture_no_longer_near_still_counts_while_the_thread_has_it() {
    let mut p = Pictures::threaded();
    assert!(p.take_lines().is_empty(), "the thread started");
    p.ahead(&[hero(1), hero(2)]);
    p.pump(NOW);
    for (id, picture, w, h) in asked(&mut p) {
        let image = sized(w, h);
        p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW);
    }
    assert!(p.preparing());
    // the focus went on: neither is waited for, and the thread has both
    p.ahead(&[hero(3), hero(4)]);
    assert!(p.preparing(), "the loop still looks for them");
    p.pump(NOW);
    assert!(asked(&mut p).is_empty(), "no third and fourth beside them");
    // back from the thread: dropped, and what is near now is asked
    assert!(!p.settle(Duration::from_secs(20)));
    assert!(!p.preparing() && !p.has_ahead_uploads());
    p.pump(NOW);
    assert_eq!(
        asked(&mut p).iter().map(|a| a.1.0).collect::<Vec<_>>(),
        [3, 4]
    );
    drop(p);
}

#[test]
fn a_picture_near_again_before_its_answer_waits_for_that_answer() {
    let lib = FakeLibrary::new();
    let mut p = Pictures::new();
    let (a, b) = (backdrop_key(12), backdrop_key(22));
    p.ahead(&[a, b]);
    p.pump(NOW);
    let q = asked(&mut p);
    assert_eq!(q.len(), 2);
    let of = |picture: u64| q.iter().find(|x| x.1.0 == picture).copied().expect("asked");
    // the focus went on and came back to one before the answers: it is not asked again
    p.ahead(&[]);
    p.ahead(&[a]);
    p.pump(NOW);
    assert!(asked(&mut p).is_empty(), "not asked a second time");
    // its answer is taken, the other's dropped
    let (id, picture, w, h) = of(12);
    let image = lib.picture(picture, w, h);
    p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW);
    assert!(p.has_ahead_uploads(), "the first answer, taken");
    let (id, picture, w, h) = of(22);
    let image = lib.picture(picture, w, h);
    assert!(!p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW));
    // a frame wanting one whose ask was dropped: the same
    let mut p = Pictures::new();
    p.ahead(&[b]);
    p.pump(NOW);
    let q = asked(&mut p);
    assert_eq!(q.len(), 1);
    p.ahead(&[]);
    let mut s = scene_of(&[22], (1920.0, 1080.0));
    p.resolve(&mut s);
    p.pump(NOW);
    assert!(asked(&mut p).is_empty(), "not asked a second time");
    let (id, picture, w, h) = q[0];
    let image = lib.picture(picture, w, h);
    assert!(p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW));
    assert!(p.has_uploads(), "the frame's, from the first answer");
}

#[test]
fn a_picture_no_longer_near_is_not_waited_for() {
    let lib = FakeLibrary::new();
    let mut p = Pictures::new();
    let (a, b, c) = (backdrop_key(12), backdrop_key(22), backdrop_key(32));
    // one decoded and waiting, one asked, one not asked yet
    p.ahead(&[a, b, c]);
    p.pump(NOW);
    let q = asked(&mut p);
    assert_eq!(q.len(), 2);
    let (id_a, pic_a, w, h) = q[0];
    let image = lib.picture(pic_a, w, h);
    p.on_event(
        &LibraryEvent::Picture {
            id: id_a,
            picture: pic_a,
            image,
        },
        NOW,
    );
    assert!(p.has_ahead_uploads());
    // the focus went elsewhere: none of them is near any more
    p.ahead(&[]);
    assert!(!p.has_ahead_uploads(), "what was decoded is freed");
    assert!(p.keys().is_empty());
    // the answer on its way is dropped when it comes
    let (id_b, pic_b, w, h) = q[1];
    let image = lib.picture(pic_b, w, h);
    assert!(!p.on_event(
        &LibraryEvent::Picture {
            id: id_b,
            picture: pic_b,
            image,
        },
        NOW
    ));
    assert!(!p.has_ahead_uploads() && !p.has_uploads());
    p.pump(NOW);
    assert!(asked(&mut p).is_empty(), "and nothing of them is asked");
    // one a frame wanted meanwhile is the frame's: it stays when it is no longer near
    p.ahead(&[a]);
    let mut s = Scene::new(
        Backdrop::Background,
        vec![{
            let mut l = Layer::new();
            l.shapes.push(Shape::picture(
                PictureId(12),
                (1920.0, 1080.0),
                Fit::Cover,
                0.0,
                0.0,
                1920.0,
                1080.0,
                0.0,
            ));
            l
        }],
        tern_api::plane::Transfer::Sdr,
        0.3,
    );
    p.resolve(&mut s);
    p.ahead(&[]);
    p.pump(NOW);
    assert_eq!(answer_all(&mut p, &lib), [12]);
    assert!(
        p.has_uploads(),
        "a frame's own: uploaded with a frame, fading in"
    );
    // a new scale lets everything go and what is near is asked again at its new size
    let mut p = Pictures::new();
    p.ahead(&[a]);
    p.pump(NOW);
    answer_all(&mut p, &lib);
    p.set_scale(2.0);
    p.pump(NOW);
    let q = asked(&mut p);
    assert_eq!(q.len(), 1);
    assert_eq!((q[0].2, q[0].3), (3840, 2160));
}
