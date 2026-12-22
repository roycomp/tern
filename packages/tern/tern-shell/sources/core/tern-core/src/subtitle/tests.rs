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

/// A subtitle got online before is listed and stepped to, and no mode takes it by itself.
#[test]
fn one_got_online_shows_only_when_picked() {
    let online = |index, forced| SubtitleStream {
        index,
        name: "subrip".into(),
        decodable: true,
        language: "eng".into(),
        forced,
        external: true,
        online: true,
        ..SubtitleStream::default()
    };
    let streams = [online(5, false), online(6, true)];
    for (mode, selection) in [
        (SubtitleMode::Off, Selection::Off),
        (SubtitleMode::ForcedOnly, Selection::Forced(None)),
        (SubtitleMode::On, Selection::Off),
    ] {
        let c = choose_subtitle(&streams, mode, &["eng".into()], "eng", true);
        assert_eq!(c.selection, selection, "{mode:?}: {}", c.reason);
    }
    let next = cycle(&streams, Selection::Forced(None), None);
    assert_eq!(next, Selection::Stream(5));
    assert_eq!(next.label(&streams), "#5 eng SRT online");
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
    assert_eq!(SubtitleMode::default(), SubtitleMode::Off);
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
    // (output, white, 50 % grey) as 8-bit code values; white as tern-text-ui's greys (transfer.rs)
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

// --- nit 11: the cap and HLG keep a colour's hue ---

/// HLG signal to scene light (the OETF's inverse), for the test.
fn hlg_inverse(e: f64) -> f64 {
    const A: f64 = 0.178_832_77;
    const B: f64 = 0.284_668_92;
    const C: f64 = 0.559_910_73;
    if e <= 0.5 {
        e * e / 3.0
    } else {
        (((e - C) / A).exp() + B) / 12.0
    }
}

#[test]
fn the_cap_and_hlg_keep_a_colours_hue() {
    // a saturated orange from an SDR palette on HLG: the scene-light ratios of the result are
    // those of the display light (one factor for the three channels), which a per-channel
    // inverse OOTF would bend toward grey
    let c = 0xffff_8020u32;
    let out = rgb(ColourMap::new(PaletteSource::Sdr, Dynamic::Hlg).map(c));
    let scene = out.map(|v| hlg_inverse(f64::from(v) / 255.0));
    let lin = rgb(c).map(|v| srgb_eotf(f64::from(v) / 255.0));
    let display = mat(&BT709_TO_BT2020, lin);
    for (i, j) in [(0, 1), (0, 2)] {
        let got = scene[i] / scene[j];
        let want = display[i] / display[j];
        assert!(
            (got / want - 1.0).abs() < 0.08,
            "channels {i}/{j}: {got} against {want}"
        );
    }
    // greys are what they were per channel: white 191, 50 % 120
    let m = ColourMap::new(PaletteSource::Sdr, Dynamic::Hlg);
    assert_eq!(rgb(m.map(0xffff_ffff)), [191; 3]);
    // a bright saturated PQ red (thousands of cd/m² in red, little in green) is capped as a
    // whole: red at 203 cd/m², green and blue scaled with it (not left as they were)
    let pq = ColourMap::new(PaletteSource::Pq, Dynamic::Hdr10);
    let [r, g, b] = rgb(pq.map(0xffe0_8060)).map(|v| pq_eotf(f64::from(v) / 255.0) * 10_000.0);
    assert!((r - 203.0).abs() < 12.0, "red {r}");
    let input = rematrix_709_to_2020(rgb(0xffe0_8060).map(|v| f64::from(v) / 255.0))
        .map(|v| pq_eotf(v) * 10_000.0);
    assert!(
        (g / r - input[1] / input[0]).abs() < 0.05 && (b / r - input[2] / input[0]).abs() < 0.05,
        "ratios {} {} against {} {}",
        g / r,
        b / r,
        input[1] / input[0],
        input[2] / input[0]
    );
}

// --- text ---

fn ev(start: i64, end: Option<i64>, text: &str) -> TextEvent {
    TextEvent {
        start_us: start,
        end_us: end,
        ass: format!("0,0,Default,,0,0,0,,{text}"),
    }
}

#[test]
fn moving_events_are_told_from_still_ones() {
    for (text, moves) in [
        ("plain words", false),
        (r"{\i1}italic{\i0} and {\b1}bold", false),
        (r"{\an8}at the top", false),
        (r"{\pos(10,20)}placed", false),
        (r"{\move(0,0,100,100)}moving", true),
        (r"{\fad(200,200)}fading", true),
        (r"{\fade(255,0,255,0,100,200,300)}fading", true),
        (r"{\t(\frz360)}turning", true),
        (r"{\k20}ka{\k30}ra", true),
        (r"{\kf50}sweep", true),
        (r"{\ko10}outline", true),
        (r"{\K40}fill", true),
        (r"\k20 outside a block", false),
        (r"{\blur3\fs20}still", false),
        (r"{unclosed \move", true),
    ] {
        assert_eq!(ev(0, None, text).animated(), moves, "{text}");
    }
    let banner = TextEvent {
        start_us: 0,
        end_us: None,
        ass: "0,0,Default,,0,0,0,Banner;10,0,0,text".into(),
    };
    assert!(banner.animated());
    // an event too short to have fields, or empty, moves nothing
    for s in ["", "0,0", ",,,,,,,,,"] {
        let e = TextEvent {
            start_us: 0,
            end_us: None,
            ass: s.into(),
        };
        assert!(!e.animated());
    }
}

#[test]
fn an_event_has_an_end_and_a_bounded_text() {
    assert_eq!(ev(1000, Some(3000), "a").end(), 3000);
    assert_eq!(ev(1000, None, "a").end(), 1000 + NO_END_US);
    assert_eq!(ev(1000, Some(500), "a").end(), 1000 + NO_END_US);
    // a huge event is cut at a character boundary
    let big = ev(0, None, &"ж".repeat(MAX_EVENT_BYTES)).bounded();
    assert!(big.ass.len() <= MAX_EVENT_BYTES && big.ass.len() > MAX_EVENT_BYTES - 4);
    assert!(big.ass.ends_with('ж'));
    assert_eq!(ev(0, None, "short").bounded().ass, ev(0, None, "short").ass);
}

#[test]
fn only_fonts_are_taken_from_attachments() {
    let ttf = [0u8, 1, 0, 0, 0, 0x10];
    assert!(is_font("Title.ttf", "application/x-truetype-font", &ttf));
    assert!(is_font("a.otf", "", b"OTTO...."));
    assert!(is_font("x", "font/collection", b"ttcf...."));
    assert!(is_font("X.TTF", "application/octet-stream", &ttf));
    // a cover picture, a text file, a font name over other bytes, nothing at all
    assert!(!is_font(
        "cover.jpg",
        "image/jpeg",
        &[0xff, 0xd8, 0xff, 0xe0]
    ));
    assert!(!is_font("notes.txt", "text/plain", b"OTTO is a name"));
    assert!(!is_font("fake.ttf", "font/ttf", b"\x89PNG"));
    assert!(!is_font("empty.ttf", "font/ttf", &[]));
}

#[test]
fn text_is_laid_out_for_the_picture_on_the_screen() {
    // a 2.39:1 film on a 2160p screen: bars of 270 lines above and below
    let l = TextLayout::new((3840, 1606), (1, 1), (3840, 2160));
    assert_eq!(l.video.h, 1606);
    // fit_rect keeps the picture on even lines
    assert_eq!(l.margins(), (276, 278, 0, 0));
    assert_eq!(l.storage, (3840, 1606));
    // an anamorphic DVD (720x576, 16:9) on 1080p: the full height, 1440 wide
    let dvd = TextLayout::new((720, 576), (64, 45), (1920, 1080));
    assert_eq!((dvd.video.w, dvd.video.h), (1920, 1080));
    let sd43 = TextLayout::new((720, 576), (16, 15), (1920, 1080));
    assert_eq!(sd43.margins(), (0, 0, 240, 240));
    assert!((sd43.aspect() - 4.0 / 3.0).abs() < 0.01);
    assert_eq!(TextLayout::default().aspect(), 16.0 / 9.0);
}

#[test]
fn unstyled_text_gets_terns_style() {
    let h = plain_header(16.0 / 9.0);
    assert!(h.contains("PlayResX: 1920\nPlayResY: 1080\n"), "{h}");
    // 1/19 of the height, white, black outline, half-transparent shadow, bottom-centred with
    // 10 % side margins and 5.5 % above the bottom
    assert!(
        h.contains(
            "Style: Default,Liberation Sans,56,&H00FFFFFF,&H00FFFFFF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,3.1,1.6,2,192,192,59,1\n"
        ),
        "{h}"
    );
    assert!(h.ends_with(
        "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    ));
    assert!(plain_header(2.39).contains("PlayResX: 2581\n"));
    // nonsense aspects fall back to 16:9
    for a in [0.0, f64::NAN, f64::INFINITY, -1.0] {
        assert!(plain_header(a).contains("PlayResX: 1920\n"));
    }
    assert!(styled_codec("ass") && styled_codec("ssa") && !styled_codec("subrip"));
}

fn mask(w: u32, h: u32, v: u8) -> Vec<u8> {
    vec![v; (w * h) as usize]
}

#[test]
fn libass_images_blend_into_one_premultiplied_picture() {
    // a black outline 6x3 at (10,20) under a white letter 4x1 at (11,21); the screen's edge
    // cuts a shadow that starts off it
    let outline = mask(6, 3, 255);
    let letter = mask(4, 1, 255);
    let shadow = mask(4, 4, 128);
    let images = [
        AssImage {
            x: -2,
            y: 19,
            w: 4,
            h: 4,
            stride: 4,
            mask: &shadow,
            colour: 0x0000_0080, // black, half transparent
        },
        AssImage {
            x: 10,
            y: 20,
            w: 6,
            h: 3,
            stride: 6,
            mask: &outline,
            colour: 0x0000_0000,
        },
        AssImage {
            x: 11,
            y: 21,
            w: 4,
            h: 1,
            stride: 4,
            mask: &letter,
            colour: 0xffff_ff00,
        },
    ];
    let id = ColourMap::identity();
    let p = blend_ass(&images, (1920, 1080), &id).expect("a picture");
    assert_eq!(p.canvas, Canvas::Screen);
    assert_eq!(
        p.rect,
        Rect {
            x: 0,
            y: 19,
            w: 16,
            h: 4
        }
    );
    let at = |x: u32, y: u32| p.pixels[((y - 19) * 16 + x) as usize];
    // the shadow: mask 128 at opacity 127/255 → alpha 64, black
    assert_eq!(at(0, 19), 0x4000_0000);
    assert_eq!(at(1, 22), 0x4000_0000);
    assert_eq!(at(5, 19), 0);
    // the outline is opaque black, the letter opaque white over it
    assert_eq!(at(10, 20), 0xff00_0000);
    assert_eq!(at(12, 21), 0xffff_ffff);
    assert_eq!(at(15, 22), 0xff00_0000);
    // on a PQ output the letter's white is the reference white, 148
    let pq = ColourMap::new(PaletteSource::Sdr, Dynamic::Hdr10);
    let p = blend_ass(&images, (1920, 1080), &pq).expect("a picture");
    assert_eq!(p.pixels[((21 - 19) * 16 + 12) as usize], 0xff94_9494);
    // a half-covered letter pixel over the outline: premultiplied white over black
    let soft = [128u8; 4];
    let half = [
        images[1],
        AssImage {
            mask: &soft,
            ..images[2]
        },
    ];
    let p = blend_ass(&half, (1920, 1080), &id).expect("a picture");
    assert_eq!(
        p.rect,
        Rect {
            x: 10,
            y: 20,
            w: 6,
            h: 3
        }
    );
    assert_eq!(p.pixels[6 + 2], 0xff80_8080);
}

#[test]
fn nothing_fully_transparent_or_off_the_screen_makes_a_picture() {
    let m = mask(10, 10, 255);
    let img = |x, y, colour| AssImage {
        x,
        y,
        w: 10,
        h: 10,
        stride: 10,
        mask: &m,
        colour,
    };
    let id = ColourMap::identity();
    assert!(blend_ass(&[], (1920, 1080), &id).is_none());
    assert!(blend_ass(&[img(0, 0, 0xffff_ffff)], (1920, 1080), &id).is_none());
    assert!(blend_ass(&[img(1920, 0, 0xffff_ff00)], (1920, 1080), &id).is_none());
    assert!(blend_ass(&[img(-10, -10, 0xffff_ff00)], (1920, 1080), &id).is_none());
    // a mask shorter than its size says (the last row unpadded, or bad data) is read as far
    // as it goes
    let short = [255u8; 15];
    let cut = AssImage {
        mask: &short,
        ..img(0, 0, 0xffff_ff00)
    };
    let p = blend_ass(&[cut], (1920, 1080), &id).expect("a picture");
    assert_eq!(p.pixels.iter().filter(|&&px| px != 0).count(), 15);
}

#[test]
fn a_picture_larger_than_the_cap_is_not_made() {
    let big = mask(4096, 2304, 255);
    let img = AssImage {
        x: 0,
        y: 0,
        w: 4096,
        h: 2304,
        stride: 4096,
        mask: &big,
        colour: 0xffff_ff00,
    };
    let id = ColourMap::identity();
    // clipped to a 2160p screen it fits; on a larger (DCI 4K) screen it doesn't
    assert_eq!(
        blend_ass(&[img], (3840, 2160), &id).map(|p| (p.rect.w, p.rect.h)),
        Some((3840, 2160))
    );
    assert!(blend_ass(&[img], (4096, 2160), &id).is_none());
    assert_eq!(
        ass_bounds(&[img], (4096, 2160)),
        Some(Rect {
            x: 0,
            y: 0,
            w: 4096,
            h: 2160
        })
    );
}

/// Runs a schedule (rendering takes no time) and gives the render times up to `until`.
fn renders(s: &mut TextSchedule, until: i64) -> Vec<i64> {
    let mut out = Vec::new();
    // the picture is where the next render is due, so nothing is behind or far ahead
    while let Some(next) = s.next() {
        let Some(t) = s.due(Some(next), i64::MAX, 0) else {
            break;
        };
        if t > until {
            break;
        }
        out.push(t);
        s.rendered(t);
    }
    out
}

#[test]
fn still_text_renders_at_each_start_and_end() {
    let mut s = TextSchedule::new(41_708);
    s.reset(0, false);
    assert_eq!(s.due(None, i64::MAX, 0), Some(0));
    for e in [
        ev(1_000_000, Some(3_000_000), "one"),
        ev(2_000_000, Some(4_000_000), "two, overlapping"),
        ev(6_000_000, None, "no end"),
    ] {
        assert!(s.add(&e));
    }
    assert_eq!(
        renders(&mut s, i64::MAX),
        [
            0, 1_000_000, 2_000_000, 3_000_000, 4_000_000, 6_000_000, 11_000_000
        ]
    );
}

#[test]
fn moving_text_renders_every_frame_while_it_shows() {
    let mut s = TextSchedule::new(40_000);
    s.reset(0, false);
    s.add(&ev(100_000, Some(260_000), r"{\k10}ka{\k10}ra"));
    s.add(&ev(500_000, Some(600_000), "still"));
    let got = renders(&mut s, 1_000_000);
    assert_eq!(
        got,
        [
            0, 100_000, 140_000, 180_000, 220_000, 260_000, 500_000, 600_000
        ]
    );
}

#[test]
fn a_renderer_behind_the_picture_skips_to_it() {
    let mut s = TextSchedule::new(40_000);
    s.reset(0, false);
    s.add(&ev(0, Some(10_000_000), r"{\move(0,0,100,100)}moving"));
    assert_eq!(s.due(Some(0), i64::MAX, 0), Some(0));
    s.rendered(0);
    // the render took 300 ms: the picture is at 300 ms, and renders take that long, so the
    // next lands ahead of the picture rather than at 40 ms
    assert_eq!(s.due(Some(300_000), i64::MAX, 60_000), Some(360_000));
    assert_eq!(s.skipped, 1);
    s.rendered(360_000);
    assert_eq!(s.next(), Some(400_000));
    // not behind: no skip
    assert_eq!(s.due(Some(380_000), i64::MAX, 60_000), Some(400_000));
    assert_eq!(s.skipped, 1);
    // a new track (reset to the earliest time) or a seek the picture is past already: the
    // first render goes to the picture, and that is a start, not a skip
    s.reset(i64::MIN, false);
    s.add(&ev(0, Some(10_000_000), "still"));
    assert_eq!(s.due(Some(2_000_000), i64::MAX, 60_000), Some(2_060_000));
    s.reset(1_000_000, true);
    assert_eq!(s.due(Some(1_500_000), i64::MAX, 60_000), Some(1_560_000));
    assert_eq!(s.skipped, 1);
}

#[test]
fn nothing_renders_past_what_the_demuxer_read_or_far_ahead() {
    let mut s = TextSchedule::new(40_000);
    s.reset(5_000_000, false);
    // the demuxer hasn't read up to the seek's target yet
    assert_eq!(s.due(None, 4_000_000, 0), None);
    assert_eq!(s.due(None, 5_000_001, 0), Some(5_000_000));
    s.rendered(5_000_000);
    s.add(&ev(9_000_000, Some(9_500_000), "later"));
    // read, but more than a second ahead of the picture
    assert_eq!(s.due(Some(5_000_000), i64::MAX, 0), None);
    assert_eq!(s.due(Some(8_000_000), i64::MAX, 0), Some(9_000_000));
}

#[test]
fn an_event_read_late_renders_again_from_its_start() {
    let mut s = TextSchedule::new(40_000);
    s.reset(0, false);
    s.add(&ev(1_000_000, Some(2_000_000), "first"));
    for t in [0, 1_000_000] {
        assert_eq!(s.due(Some(t), i64::MAX, 0), Some(t));
        s.rendered(t);
    }
    assert_eq!(s.next(), Some(2_000_000));
    // an event starting at 1.5 s arrives after the render at 1 s: render at 1.5 s
    s.add(&ev(1_500_000, Some(1_800_000), "overlap"));
    assert_eq!(s.next(), Some(1_500_000));
    assert!(!s.rewinds(1_500_000));
    // one starting at 0.5 s arrives: from 0.5 s again, and the cues after it are stale
    s.add(&ev(500_000, Some(800_000), "late"));
    assert_eq!(s.next(), Some(500_000));
    assert!(s.rewinds(500_000));
    // events over before the generation's start change nothing
    let mut s = TextSchedule::new(40_000);
    s.reset(10_000_000, false);
    s.rendered(10_000_000);
    s.add(&ev(1_000_000, Some(2_000_000), "before the seek"));
    assert_eq!(s.next(), None);
    // one still showing at the seek's target renders from the target
    s.add(&ev(9_000_000, Some(12_000_000), "across the target"));
    assert_eq!(s.next(), Some(10_000_000));
}

#[test]
fn a_seek_keeps_a_whole_files_events_and_forgets_a_streams() {
    let mut s = TextSchedule::new(40_000);
    s.reset(0, true);
    for i in 0..10 {
        s.add(&ev(i * 1_000_000, Some(i * 1_000_000 + 500_000), "x"));
    }
    s.reset(4_200_000, true);
    assert_eq!(s.len(), 10);
    assert_eq!(s.due(None, i64::MAX, 0), Some(4_200_000));
    s.rendered(4_200_000);
    assert_eq!(s.next(), Some(4_500_000));
    s.forget(4_000_000);
    assert_eq!(s.len(), 6);
    s.reset(0, false);
    assert!(s.is_empty());
}

#[test]
fn thousands_of_events_are_bounded() {
    let mut s = TextSchedule::new(40_000);
    s.reset(0, true);
    let mut taken = 0;
    for i in 0..(MAX_TEXT_EVENTS as i64 + 500) {
        if s.add(&ev(i * 10_000, Some(i * 10_000 + 5_000), "x")) {
            taken += 1;
        }
    }
    assert_eq!(taken, MAX_TEXT_EVENTS);
    assert_eq!(s.len(), MAX_TEXT_EVENTS);
    // still answers quickly at the far end
    s.reset(150_000_000, true);
    assert_eq!(s.due(None, i64::MAX, 0), Some(150_000_000));
    s.rendered(150_000_000);
    assert_eq!(s.next(), Some(150_005_000));
}

#[test]
fn the_cue_list_can_drop_its_tail() {
    let mut l: CueList<u32> = CueList::new(16);
    for t in [0, 10, 20, 30] {
        l.push(t, None, Some(t as u32));
    }
    assert_eq!(l.last_start(), Some(30));
    l.truncate_from(20);
    assert_eq!(l.len(), 2);
    assert_eq!(l.last_start(), Some(10));
    assert_eq!(l.at(25).map(|(_, v)| *v), Some(10));
}

#[test]
fn a_picture_read_late_ends_where_a_later_one_starts() {
    let mut l: CueList<u32> = CueList::new(16);
    l.push_sized(20, Some(40), Some(2), 0, true);
    // read after it, but earlier: shown until 20, not again after the later one ends
    l.push_sized(10, Some(60), Some(1), 0, true);
    assert_eq!(l.at(15).map(|(_, v)| *v), Some(1));
    assert_eq!(l.at(30).map(|(_, v)| *v), Some(2));
    assert_eq!(l.at(50), None);
    // text (not replacing) keeps its own end
    let mut t: CueList<u32> = CueList::new(16);
    t.push(20, Some(40), Some(2));
    t.push(10, Some(60), Some(1));
    assert_eq!(t.at(50).map(|(_, v)| *v), Some(1));
}

#[test]
fn pruned_items_can_be_handed_on() {
    let mut l: CueList<u32> = CueList::new(16);
    for t in [0, 10, 20, 30] {
        l.push(t, Some(t + 5), Some(t as u32));
    }
    let mut gone = Vec::new();
    l.prune_with(22, |v| gone.push(v));
    assert_eq!(gone, [0, 10]);
    assert_eq!(l.len(), 2);
}
