// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;

fn stream(index: usize, name: &str, lang: &str) -> SubtitleStream {
    SubtitleStream {
        index,
        name: name.into(),
        decodable: true,
        language: lang.into(),
        ..SubtitleStream::default()
    }
}

fn pgs(index: usize, lang: &str) -> SubtitleStream {
    stream(index, "hdmv_pgs_subtitle", lang)
}

fn srt(index: usize, lang: &str) -> SubtitleStream {
    stream(index, "subrip", lang)
}

fn track(index: usize, forced_only: bool) -> Option<SubtitleTrack> {
    Some(SubtitleTrack { index, forced_only })
}

#[test]
fn forced_only_takes_a_forced_track_in_the_audios_language() {
    let mut forced = pgs(4, "eng");
    forced.forced = true;
    let streams = vec![pgs(2, "ger"), pgs(3, "eng"), forced, srt(5, "eng")];
    let c = choose_subtitle(&streams, SubtitleMode::ForcedOnly, &[], "en", false);
    assert_eq!(
        c.selection,
        Selection::Forced(track(4, false)),
        "{}",
        c.reason
    );
    // German audio: no forced track in German, the German PGS's forced pictures
    let c = choose_subtitle(&streams, SubtitleMode::ForcedOnly, &[], "deu", false);
    assert_eq!(
        c.selection,
        Selection::Forced(track(2, true)),
        "{}",
        c.reason
    );
    // French audio: nothing
    let c = choose_subtitle(&streams, SubtitleMode::ForcedOnly, &[], "fre", false);
    assert_eq!(c.selection, Selection::Forced(None));
    assert!(
        c.reason.contains("no forced subtitles in fra"),
        "{}",
        c.reason
    );
}

#[test]
fn forced_pictures_only_from_streams_that_flag_them() {
    // DVB and text don't mark single pictures forced: not a forced-only source
    let streams = vec![stream(2, "dvb_subtitle", "eng"), srt(3, "eng")];
    let c = choose_subtitle(&streams, SubtitleMode::ForcedOnly, &[], "eng", false);
    assert_eq!(c.selection, Selection::Forced(None));
    let mut vob = stream(4, "dvd_subtitle", "eng");
    vob.hearing_impaired = true;
    let streams = vec![vob, stream(5, "dvd_subtitle", "eng")];
    let c = choose_subtitle(&streams, SubtitleMode::ForcedOnly, &[], "eng", false);
    assert_eq!(c.selection, Selection::Forced(track(5, true)), "SDH last");
}

#[test]
fn on_takes_the_preferred_language_then_the_audios() {
    let mut sdh = pgs(3, "eng");
    sdh.hearing_impaired = true;
    let mut forced = pgs(4, "eng");
    forced.forced = true;
    let mut dflt = pgs(6, "eng");
    dflt.default = true;
    let streams = vec![
        pgs(2, "ger"),
        sdh,
        forced,
        srt(5, "eng"),
        dflt,
        pgs(7, "fre"),
    ];
    let wanted = vec!["spa".to_string(), "fra".to_string()];
    let c = choose_subtitle(&streams, SubtitleMode::On, &wanted, "eng", false);
    assert_eq!(c.selection, Selection::Stream(7), "{}", c.reason);
    // no stream in the wanted ones: the audio's language; not forced, not SDH, pictures
    // before text while there is no renderer, then the default flag
    let c = choose_subtitle(&streams, SubtitleMode::On, &["spa".into()], "en", false);
    assert_eq!(c.selection, Selection::Stream(6), "{}", c.reason);
    // with a renderer, text first
    let c = choose_subtitle(&streams, SubtitleMode::On, &[], "eng", true);
    assert_eq!(c.selection, Selection::Stream(5), "{}", c.reason);
    // nothing in any of them
    let c = choose_subtitle(&streams, SubtitleMode::On, &["spa".into()], "ita", false);
    assert_eq!(c.selection, Selection::Off);
    assert!(c.reason.contains("spa, ita"), "{}", c.reason);
    // no preference, no audio language: every stream, the default first
    let c = choose_subtitle(&streams, SubtitleMode::On, &[], "", false);
    assert_eq!(c.selection, Selection::Stream(6), "{}", c.reason);
    let c = choose_subtitle(&streams, SubtitleMode::Off, &[], "eng", false);
    assert_eq!(c.selection, Selection::Off);
}

#[test]
fn undecodable_streams_are_never_chosen_or_cycled() {
    let mut tt = stream(2, "dvb_teletext", "eng");
    tt.decodable = false;
    let streams = vec![tt, pgs(3, "eng")];
    let c = choose_subtitle(&streams, SubtitleMode::On, &[], "eng", false);
    assert_eq!(c.selection, Selection::Stream(3));
    assert_eq!(
        cycle(&streams, Selection::Forced(None), None),
        Selection::Stream(3)
    );
}

#[test]
fn the_key_cycles_off_forced_each_stream_off() {
    let streams = vec![pgs(2, "eng"), srt(3, "ger")];
    let forced = track(2, true);
    let mut s = Selection::Off;
    let mut seen = Vec::new();
    for _ in 0..5 {
        s = cycle(&streams, s, forced);
        seen.push(s);
    }
    assert_eq!(
        seen,
        [
            Selection::Forced(forced),
            Selection::Stream(2),
            Selection::Stream(3),
            Selection::Off,
            Selection::Forced(forced),
        ]
    );
    assert_eq!(cycle(&[], Selection::Forced(None), None), Selection::Off);
    assert_eq!(Selection::Stream(3).label(&streams), "#3 ger SRT");
    assert_eq!(
        Selection::Forced(forced).label(&streams),
        "Forced only: #2 eng PGS"
    );
    assert_eq!(Selection::Forced(None).label(&streams), "Forced only: none");
    assert_eq!(Selection::Stream(3).track(), track(3, false));
}

#[test]
fn modes_parse_and_name() {
    for m in SubtitleMode::ALL {
        assert_eq!(SubtitleMode::parse(m.name()), Some(m));
    }
    assert_eq!(
        SubtitleMode::parse(" Forced "),
        Some(SubtitleMode::ForcedOnly)
    );
    assert_eq!(SubtitleMode::parse("sometimes"), None);
    assert_eq!(SubtitleMode::default(), SubtitleMode::ForcedOnly);
}

#[test]
fn cues_enter_and_leave_on_frame_times() {
    let mut l = CueList::new(16);
    let a = l.push(1_000_000, Some(3_000_000), Some('a'));
    assert_eq!(l.at(999_999), None, "before it");
    assert_eq!(l.at(1_000_000), Some((a, &'a')), "the frame at its start");
    assert_eq!(l.at(2_999_999), Some((a, &'a')));
    assert_eq!(l.at(3_000_000), None, "the frame at its end: gone");
    // overlap: the later start shows while it lasts, then the earlier again
    let b = l.push(2_000_000, Some(2_500_000), Some('b'));
    assert_eq!(l.at(2_200_000), Some((b, &'b')));
    assert_eq!(l.at(2_600_000), Some((a, &'a')));
}

#[test]
fn a_cue_without_end_lasts_until_the_next_or_a_clear() {
    let mut l = CueList::new(16);
    let a = l.push(1_000_000, None, Some(1));
    assert_eq!(l.at(50_000_000), Some((a, &1)), "no next: it stays");
    let b = l.push(4_000_000, None, Some(2));
    assert_eq!(l.at(3_999_999), Some((a, &1)));
    assert_eq!(l.at(4_000_000), Some((b, &2)));
    // a PGS display set with no objects clears
    l.push(6_000_000, None, None);
    assert_eq!(l.at(5_999_999), Some((b, &2)));
    assert_eq!(l.at(6_000_000), None);
    // an end before the start counts as none
    let c = l.push(9_000_000, Some(8_000_000), Some(3));
    assert_eq!(l.at(10_000_000), Some((c, &3)));
}

#[test]
fn cues_are_pruned_replaced_and_bounded() {
    let mut l = CueList::new(3);
    l.push(1_000_000, Some(2_000_000), Some(1));
    l.push(3_000_000, None, Some(2));
    l.push(5_000_000, None, Some(3));
    l.prune(4_000_000);
    assert_eq!(l.len(), 2, "the first ended, the second runs to 5 s");
    let r = l.push(5_000_000, None, Some(4));
    assert_eq!(l.at(5_000_000), Some((r, &4)), "same start replaces");
    l.push(6_000_000, None, Some(5));
    l.push(7_000_000, None, Some(6));
    assert_eq!(l.len(), 3, "bounded");
    assert_eq!(l.at(3_500_000), None, "the oldest went");
    l.clear();
    assert!(l.is_empty() && l.at(7_000_000).is_none());
}

#[test]
fn palettes_become_premultiplied() {
    assert_eq!(premultiply(0xff12_3456), 0xff12_3456);
    assert_eq!(premultiply(0x0012_3456), 0);
    assert_eq!(premultiply(0x80ff_ffff), 0x8080_8080);
    assert_eq!(premultiply(0x80ff_0000), 0x8080_0000);
    let p = palette_premultiplied(&[0xffff_ffff, 0x4000_00ff], &ColourMap::identity());
    assert_eq!(p[0], 0xffff_ffff);
    assert_eq!(p[1], 0x4000_0040);
    assert_eq!(p[2], 0, "past the palette: transparent");
}

#[test]
fn rects_compose_into_their_bounding_box() {
    let pal = [0, 0xffff_ffff, 0x8000_0000];
    // two 2x1 rects, one forced, on a 100x50 canvas
    let top = BitmapRect {
        x: 10,
        y: 5,
        w: 2,
        h: 1,
        indices: &[1, 2],
        linesize: 2,
        palette: &pal,
        forced: true,
    };
    let bottom = BitmapRect {
        x: 20,
        y: 40,
        w: 2,
        h: 1,
        indices: &[0, 1, 9, 9],
        linesize: 4,
        palette: &pal,
        forced: false,
    };
    let img = compose(&[top, bottom], (100, 50), false, &ColourMap::identity()).unwrap();
    assert_eq!(
        img.rect,
        Rect {
            x: 10,
            y: 5,
            w: 12,
            h: 36
        }
    );
    assert_eq!(img.canvas, Canvas::Track { w: 100, h: 50 });
    assert_eq!(img.pixels.len(), 12 * 36);
    assert_eq!(img.pixels[0], 0xffff_ffff);
    assert_eq!(img.pixels[1], 0x8000_0000);
    assert_eq!(img.pixels[35 * 12 + 10], 0, "index 0 is clear");
    assert_eq!(img.pixels[35 * 12 + 11], 0xffff_ffff);
    // forced only: the top rect alone
    let img = compose(&[top, bottom], (100, 50), true, &ColourMap::identity()).unwrap();
    assert_eq!(
        img.rect,
        Rect {
            x: 10,
            y: 5,
            w: 2,
            h: 1
        }
    );
    assert!(compose(&[bottom], (100, 50), true, &ColourMap::identity()).is_none());
    // clipped to the canvas; outside it entirely: nothing
    let over = BitmapRect {
        x: 99,
        y: 49,
        w: 2,
        ..top
    };
    let img = compose(&[over], (100, 50), false, &ColourMap::identity()).unwrap();
    assert_eq!(
        img.rect,
        Rect {
            x: 99,
            y: 49,
            w: 1,
            h: 1
        }
    );
    let out = BitmapRect { x: 200, ..top };
    assert!(compose(&[out], (100, 50), false, &ColourMap::identity()).is_none());
    // short index data reads as clear, not a panic
    let short = BitmapRect {
        indices: &[1],
        ..top
    };
    let img = compose(&[short], (100, 50), false, &ColourMap::identity()).unwrap();
    assert_eq!(img.pixels, [0xffff_ffff, 0]);
}

fn r(x: u32, y: u32, w: u32, h: u32) -> Rect {
    Rect { x, y, w, h }
}

#[test]
fn a_1080p_canvas_maps_onto_the_video_at_any_mode() {
    let canvas = Canvas::Track { w: 1920, h: 1080 };
    let line = r(400, 900, 1120, 100);
    // 1080p video on 1080p, 2160p and 720p
    assert_eq!(
        place(canvas, line, (1920, 1080), (1, 1), (1920, 1080)),
        Some(line)
    );
    assert_eq!(
        place(canvas, line, (1920, 1080), (1, 1), (3840, 2160)),
        Some(r(800, 1800, 2240, 200))
    );
    assert_eq!(
        place(canvas, line, (1920, 1080), (1, 1), (1280, 720)),
        Some(r(267, 600, 746, 67))
    );
    // a 2160p canvas over 2160p video on a 1080p mode
    let uhd = Canvas::Track { w: 3840, h: 2160 };
    assert_eq!(
        place(
            uhd,
            r(800, 1800, 2240, 200),
            (3840, 2160),
            (1, 1),
            (1920, 1080)
        ),
        Some(line)
    );
}

#[test]
fn a_cropped_encode_keeps_the_canvas_on_the_screen() {
    // 1920x800 video, a 1920x1080 PGS: the canvas fills the 16:9 screen, the text stays low
    // (in the bar), not squashed into the picture
    let canvas = Canvas::Track { w: 1920, h: 1080 };
    let line = r(400, 960, 1120, 80);
    assert_eq!(
        place(canvas, line, (1920, 800), (1, 1), (3840, 2160)),
        Some(r(800, 1920, 2240, 160))
    );
    // a matching 1920x800 canvas goes onto the letterboxed picture instead
    let cropped = Canvas::Track { w: 1920, h: 800 };
    assert_eq!(
        place(
            cropped,
            r(400, 700, 1120, 80),
            (1920, 800),
            (1, 1),
            (1920, 1080)
        ),
        Some(r(400, 840, 1120, 80))
    );
    // a 4:3 screen-wide canvas on a 16:9 mode is pillarboxed
    let four_three = Canvas::Track { w: 1440, h: 1080 };
    assert_eq!(
        place(
            four_three,
            r(0, 0, 1440, 1080),
            (1920, 1080),
            (1, 1),
            (1920, 1080)
        ),
        Some(r(240, 0, 1440, 1080))
    );
}

#[test]
fn an_sd_canvas_follows_the_videos_display_aspect() {
    // DVD: 720x576 anamorphic 16:9 (SAR 64:45) on a 1080p mode fills the screen
    let canvas = Canvas::Track { w: 720, h: 576 };
    assert_eq!(
        place(
            canvas,
            r(0, 0, 720, 576),
            (720, 576),
            (64, 45),
            (1920, 1080)
        ),
        Some(r(0, 0, 1920, 1080))
    );
    // a DVB track over HD video: SD canvas, mapped onto the picture
    assert_eq!(
        place(
            canvas,
            r(360, 288, 360, 288),
            (1920, 1080),
            (1, 1),
            (3840, 2160)
        ),
        Some(r(1920, 1080, 1920, 1080))
    );
    // text in screen pixels stays where it was drawn
    assert_eq!(
        place(
            Canvas::Screen,
            r(10, 20, 30, 40),
            (1920, 800),
            (1, 1),
            (3840, 2160)
        ),
        Some(r(10, 20, 30, 40))
    );
    assert_eq!(
        place(canvas, r(0, 0, 0, 5), (720, 576), (1, 1), (1920, 1080)),
        None
    );
    assert_eq!(
        place(
            Canvas::Track { w: 0, h: 0 },
            r(0, 0, 5, 5),
            (720, 576),
            (1, 1),
            (1920, 1080)
        ),
        None
    );
}

fn rgb(c: u32) -> [u32; 3] {
    [(c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff]
}

#[test]
fn hdr_outputs_put_white_at_the_reference_level() {
    // (output, white, 50 % grey) as 8-bit code values; white as tern-ui's greys (transfer.rs)
    let table = [
        (Dynamic::Sdr, 255, 128),
        (Dynamic::Hdr10, 148, 109),
        (Dynamic::Hlg, 191, 120),
    ];
    for (output, white, grey) in table {
        let m = ColourMap::new(PaletteSource::Sdr, output);
        assert_eq!(rgb(m.map(0xffff_ffff)), [white; 3], "{output:?} white");
        assert_eq!(rgb(m.map(0xff80_8080)), [grey; 3], "{output:?} grey");
        assert_eq!(m.map(0xff00_0000), 0xff00_0000, "{output:?} black");
        assert_eq!(m.map(0x40ff_ffff) >> 24, 0x40, "{output:?} alpha kept");
    }
    // SDR on SDR: every colour unchanged
    let id = ColourMap::new(PaletteSource::Sdr, Dynamic::Sdr);
    for c in [0xff12_3456, 0x80fe_dcba, 0x0000_0001] {
        assert_eq!(id.map(c), c);
    }
    // yellow keeps its hue on PQ: BT.709 primaries carried into BT.2020 (blue rises)
    let [r, g, b] = rgb(ColourMap::new(PaletteSource::Sdr, Dynamic::Hdr10).map(0xffff_ff00));
    assert!(
        r <= 148 && g <= 148 && r > 130 && g > 140 && b > 60 && b < 100,
        "{r} {g} {b}"
    );
}

#[test]
fn a_pq_palette_is_capped_on_pq_and_brought_down_on_sdr() {
    let pq = |out| ColourMap::new(PaletteSource::Pq, out);
    // a full PQ white (10,000 cd/m²) capped at 203 cd/m²; 203 cd/m² itself kept
    assert_eq!(rgb(pq(Dynamic::Hdr10).map(0xffff_ffff)), [148; 3]);
    assert_eq!(rgb(pq(Dynamic::Hdr10).map(0xff94_9494)), [148; 3]);
    assert_eq!(
        rgb(pq(Dynamic::Hdr10).map(0xff40_4040)),
        [64; 3],
        "dim kept"
    );
    // on SDR, 203 cd/m² is white
    let w = rgb(pq(Dynamic::Sdr).map(0xff94_9494));
    assert!(w.iter().all(|&c| c >= 254), "{w:?}");
    assert_eq!(
        PaletteSource::for_track("hdmv_pgs_subtitle", (3840, 2160), Dynamic::Hdr10),
        PaletteSource::Pq
    );
    for (codec, canvas, video) in [
        ("hdmv_pgs_subtitle", (1920, 1080), Dynamic::Hdr10),
        ("hdmv_pgs_subtitle", (3840, 2160), Dynamic::Sdr),
        ("dvb_subtitle", (3840, 2160), Dynamic::Hdr10),
    ] {
        assert_eq!(
            PaletteSource::for_track(codec, canvas, video),
            PaletteSource::Sdr
        );
    }
}

#[test]
fn rendered_pixels_are_mapped_through_their_alpha() {
    let mut px = [0xffff_ffff, 0x8080_8080, 0, 0xff00_0000];
    ColourMap::new(PaletteSource::Sdr, Dynamic::Sdr).map_premultiplied(&mut px);
    assert_eq!(
        px,
        [0xffff_ffff, 0x8080_8080, 0, 0xff00_0000],
        "SDR: unchanged"
    );
    ColourMap::new(PaletteSource::Sdr, Dynamic::Hdr10).map_premultiplied(&mut px);
    // white at 148; half-transparent white is 148 premultiplied by half
    assert_eq!(px, [0xff94_9494, 0x804a_4a4a, 0, 0xff00_0000]);
}

#[test]
fn merged_boxes_cover_each_other() {
    let a = SubImage {
        canvas: Canvas::Screen,
        rect: r(0, 0, 2, 1),
        pixels: vec![0xffff_0000, 0],
    };
    let b = SubImage {
        canvas: Canvas::Screen,
        rect: r(1, 0, 2, 2),
        pixels: vec![0x8000_0080, 0xff00_ff00, 0, 0xff00_00ff],
    };
    let m = merge(&[a, b]).unwrap();
    assert_eq!(m.rect, r(0, 0, 3, 2));
    assert_eq!(
        m.pixels,
        [0xffff_0000, 0x8000_0080, 0xff00_ff00, 0, 0, 0xff00_00ff]
    );
    assert!(merge(&[]).is_none());
}

#[test]
fn a_forced_text_track_waits_for_the_renderer() {
    let mut text = srt(3, "eng");
    text.forced = true;
    let full = pgs(4, "eng");
    let streams = vec![text, full];
    // no renderer: the PGS track's forced pictures, which show
    let c = choose_subtitle(&streams, SubtitleMode::ForcedOnly, &[], "eng", false);
    assert_eq!(
        c.selection,
        Selection::Forced(track(4, true)),
        "{}",
        c.reason
    );
    // with one: the forced track
    let c = choose_subtitle(&streams, SubtitleMode::ForcedOnly, &[], "eng", true);
    assert_eq!(
        c.selection,
        Selection::Forced(track(3, false)),
        "{}",
        c.reason
    );
    // only the text track: taken (shown once the renderer exists)
    let c = choose_subtitle(&streams[..1], SubtitleMode::ForcedOnly, &[], "eng", false);
    assert_eq!(
        c.selection,
        Selection::Forced(track(3, false)),
        "{}",
        c.reason
    );
}

#[test]
fn a_picture_ends_the_pictures_before_it_text_overlaps() {
    // pictures: the later event is the screen's whole subtitles
    let mut l = CueList::new(8);
    l.push_sized(1_000, Some(9_000), Some(1), 0, true);
    let b = l.push_sized(3_000, Some(5_000), Some(2), 0, true);
    assert_eq!(l.at(4_000), Some((b, &2)));
    assert_eq!(l.at(6_000), None, "the first doesn't come back");
    // text: each event keeps its own end
    let mut l = CueList::new(8);
    let a = l.push(1_000, Some(9_000), Some(1));
    l.push(3_000, Some(5_000), Some(2));
    assert_eq!(l.at(6_000), Some((a, &1)));
}

#[test]
fn the_cue_list_keeps_to_its_byte_budget() {
    let mut l = CueList::with_budget(64, 100);
    assert!(l.room_for(100));
    l.push_sized(1_000, None, Some(1), 60, true);
    assert!(l.room_for(40) && !l.room_for(41));
    assert_eq!(l.bytes(), 60);
    l.push_sized(2_000, None, Some(2), 40, true);
    assert!(!l.room_for(1));
    // the first is over once the second shows: pruned, its bytes free
    l.prune(2_500);
    assert_eq!((l.len(), l.bytes()), (1, 40));
    assert!(l.room_for(60));
    l.clear();
    assert_eq!(l.bytes(), 0);
}

#[test]
fn pruning_keeps_the_order() {
    let mut l = CueList::new(8);
    l.push(1_000, Some(10_000), Some(1));
    l.push(2_000, Some(3_000), Some(2));
    let c = l.push(4_000, None, Some(3));
    let d = l.push(6_000, None, Some(4));
    l.prune(5_000);
    assert_eq!(
        l.len(),
        3,
        "the second is over; the first and the third run on"
    );
    assert_eq!(l.at(5_000), Some((c, &3)));
    assert_eq!(l.at(6_500), Some((d, &4)));
}

#[test]
fn a_picture_too_large_is_not_made() {
    let pal = [0, 0xffff_ffff];
    let idx = [1u8; 4];
    let at = |x: i32, y: i32| BitmapRect {
        x,
        y,
        w: 2,
        h: 2,
        indices: &idx,
        linesize: 2,
        palette: &pal,
        forced: false,
    };
    // a 4096x4096 canvas with pictures in two corners: a box past 3840x2160
    let corners = [at(0, 0), at(4094, 4094)];
    assert_eq!(
        picture_size(&corners, (4096, 4096), false),
        Some((4096, 4096))
    );
    assert!(compose(&corners, (4096, 4096), false, &ColourMap::identity()).is_none());
    // the largest taken
    let edge = [at(0, 0), at(3838, 2158)];
    assert_eq!(picture_size(&edge, (4096, 4096), false), Some(MAX_PICTURE));
    let img = compose(&edge, (4096, 4096), false, &ColourMap::identity()).unwrap();
    assert_eq!((img.rect.w, img.rect.h), MAX_PICTURE);
    assert_eq!(picture_size(&edge, (4096, 4096), true), None, "none forced");
}

#[test]
fn no_placement_the_plane_cant_shrink_to() {
    let canvas = Canvas::Track { w: 1920, h: 1080 };
    let line = r(0, 1000, 1920, 64);
    // 1080p over a 1080p mode: drawn as is
    assert!(place(canvas, line, (1920, 1080), (1, 1), (1920, 1080)).is_some());
    // over a 40-pixel-wide screen: 48 times smaller, more than vc4 can (32)
    assert_eq!(place(canvas, line, (1920, 1080), (1, 1), (40, 22)), None);
    // just inside: 31.5 times; 32 times: refused
    let sq = |n: u32| {
        place(
            Canvas::Track { w: n, h: n },
            r(0, 0, n, n),
            (n, n),
            (1, 1),
            (20, 20),
        )
    };
    assert_eq!(sq(630), Some(r(0, 0, 20, 20)));
    assert_eq!(sq(640), None);
}
