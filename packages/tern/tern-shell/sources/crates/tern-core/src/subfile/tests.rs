// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;

fn names(list: &[&str]) -> Vec<(String, u64)> {
    list.iter().map(|n| (n.to_string(), 1000)).collect()
}

#[test]
fn files_named_for_the_media_are_found_with_what_their_names_say() {
    let found = find(
        "The Film (2020).mkv",
        &names(&[
            "The Film (2020).mkv",
            "The Film (2020).srt",
            "The Film (2020).en.srt",
            "The Film (2020).eng.forced.srt",
            "the film (2020).de.sdh.ass",
            "The Film (2020).English.vtt",
            "The Film (2020).pt-BR.srt",
            "The Film (2020).en.hi.srt",
            "The Film (2020).hi.srt",
            "The Film (2020).Commentary.en.default.sup",
            "The Film (2020).idx",
            "The Film (2020).sub",
            "The Film (2020).nfo",
            "Another Film.en.srt",
            "The Film (2020)-sample.en.srt",
        ]),
    )
    .subs;
    let got: Vec<(&str, &str, &str, bool, bool, bool)> = found
        .iter()
        .map(|s| {
            (
                s.file.as_str(),
                s.codec,
                s.language.as_str(),
                s.forced,
                s.hearing_impaired,
                s.default,
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "The Film (2020).Commentary.en.default.sup",
                "hdmv_pgs_subtitle",
                "eng",
                false,
                false,
                true
            ),
            (
                "The Film (2020).English.vtt",
                "webvtt",
                "eng",
                false,
                false,
                false
            ),
            (
                "The Film (2020).en.hi.srt",
                "subrip",
                "eng",
                false,
                true,
                false
            ),
            (
                "The Film (2020).en.srt",
                "subrip",
                "eng",
                false,
                false,
                false
            ),
            (
                "The Film (2020).eng.forced.srt",
                "subrip",
                "eng",
                true,
                false,
                false
            ),
            (
                "The Film (2020).hi.srt",
                "subrip",
                "hin",
                false,
                false,
                false
            ),
            (
                "The Film (2020).pt-BR.srt",
                "subrip",
                "por",
                false,
                false,
                false
            ),
            ("The Film (2020).srt", "subrip", "", false, false, false),
            (
                "the film (2020).de.sdh.ass",
                "ass",
                "deu",
                false,
                true,
                false
            ),
        ]
    );
    assert_eq!(found[0].title, "Commentary");
    assert!(!found[0].text() && found[1].text());
}

#[test]
fn empty_huge_and_too_many_files_are_left_out() {
    let mut list = vec![
        ("A.en.srt".to_string(), 0),
        ("A.de.srt".to_string(), MAX_TEXT_BYTES + 1),
        ("A.fr.srt".to_string(), MAX_TEXT_BYTES),
        ("A.sup".to_string(), MAX_SUP_BYTES + 1),
    ];
    let found = find("A.mkv", &list);
    assert_eq!(
        found
            .subs
            .iter()
            .map(|s| s.file.as_str())
            .collect::<Vec<_>>(),
        ["A.fr.srt"]
    );
    // the ones too large are named for the log; an empty one is not
    assert_eq!(found.too_large, ["A.de.srt", "A.sup"]);
    assert_eq!(MAX_SUP_BYTES, 256 << 20);
    for i in 0..100 {
        list.push((format!("A.{i:03}.srt"), 10));
    }
    assert_eq!(find("A.mkv", &list).subs.len(), MAX_FILES);
    // a name with no dot after the base name, or only the base name, is not a subtitle
    assert!(find("A.mkv", &names(&["A.", "Asrt", "A"])).subs.is_empty());
}

#[test]
fn names_whose_letters_change_length_in_lower_case_are_matched_by_letter() {
    // `İ` (2 bytes) is `i̇` (3) in lower case, the Kelvin sign (3) `k` (1), `ẞ` (3) `ß` (2)
    let found = |media: &str, list: &[&str]| -> Vec<(String, String, String)> {
        find(media, &names(list))
            .subs
            .into_iter()
            .map(|s| (s.file, s.language, s.title))
            .collect()
    };
    assert_eq!(
        found("İz.mkv", &["İz.çeviri.srt", "iz.en.srt", "İzmir.srt"]),
        [("İz.çeviri.srt".into(), "".into(), "çeviri".into())]
    );
    assert_eq!(
        found("\u{212a}.mkv", &["\u{212a}.en.srt", "k.de.srt", "K.fr.srt"]),
        [
            ("K.fr.srt".into(), "fra".into(), "".into()),
            ("k.de.srt".into(), "deu".into(), "".into()),
            ("\u{212a}.en.srt".into(), "eng".into(), "".into()),
        ]
    );
    assert_eq!(
        found("İstanbul.mkv", &["İstanbul.tr.srt", "İSTANBUL.TR.SRT"]),
        [
            ("İSTANBUL.TR.SRT".into(), "tur".into(), "".into()),
            ("İstanbul.tr.srt".into(), "tur".into(), "".into()),
        ]
    );
    assert_eq!(
        found("STRAẞE.mkv", &["straße.de.srt", "Straße.ελληνικά.srt"]),
        [
            ("Straße.ελληνικά.srt".into(), "".into(), "ελληνικά".into()),
            ("straße.de.srt".into(), "deu".into(), "".into()),
        ]
    );
    assert_eq!(
        found(
            "Σ日本語.mkv",
            &["σ日本語.ja.ass", "日本語.ja.ass", "Σ日本.ja.ass"]
        ),
        [("σ日本語.ja.ass".into(), "jpn".into(), "".into())]
    );
    // the same rule decides which names are worth a stat
    assert!(belongs("İz.mkv", "İz.çeviri.srt"));
    assert!(belongs("\u{212a}.mkv", "k.srt"));
    assert!(!belongs("İz.mkv", "İz.mkv") && !belongs("İz.mkv", "İz.") && !belongs("İz.mkv", "İ"));
    assert!(!belongs("a.mkv", "\u{0301}a.srt"));
}

#[test]
fn a_text_file_is_demuxed_as_its_name_says() {
    assert_eq!(text_demuxer("A.en.SRT"), Some("srt"));
    assert_eq!(text_demuxer("A.ssa"), Some("ass"));
    assert_eq!(text_demuxer("A.ass"), Some("ass"));
    assert_eq!(text_demuxer("A.vtt"), Some("webvtt"));
    assert_eq!(text_demuxer("A.sup"), None);
    assert_eq!(text_demuxer("A"), None);
}

#[test]
fn utf8_with_or_without_its_mark_and_utf16_pass() {
    assert_eq!(
        decode_text("Grüße\n".as_bytes(), "deu"),
        ("Grüße\n".into(), "UTF-8")
    );
    let mut bom = vec![0xef, 0xbb, 0xbf];
    bom.extend_from_slice("Привет".as_bytes());
    assert_eq!(decode_text(&bom, ""), ("Привет".into(), "UTF-8"));
    let mut le = vec![0xff, 0xfe];
    for u in "Ωmega".encode_utf16() {
        le.extend_from_slice(&u.to_le_bytes());
    }
    assert_eq!(decode_text(&le, ""), ("Ωmega".into(), "UTF-16LE"));
    let mut be = vec![0xfe, 0xff];
    for u in "Ωmega".encode_utf16() {
        be.extend_from_slice(&u.to_be_bytes());
    }
    // an odd byte at the end is dropped
    be.push(0x41);
    assert_eq!(decode_text(&be, ""), ("Ωmega".into(), "UTF-16BE"));
    // UTF-32's marks (LE starts like UTF-16LE's); a value past Unicode is replaced
    let mut le32 = vec![0xff, 0xfe, 0, 0];
    for c in "Ω語".chars() {
        le32.extend_from_slice(&u32::from(c).to_le_bytes());
    }
    le32.extend_from_slice(&0x0011_0000u32.to_le_bytes());
    assert_eq!(decode_text(&le32, ""), ("Ω語\u{fffd}".into(), "UTF-32LE"));
    let mut be32 = vec![0, 0, 0xfe, 0xff];
    be32.extend_from_slice(&u32::from('Ω').to_be_bytes());
    be32.extend_from_slice(&[0xd8, 0x00]);
    assert_eq!(decode_text(&be32, ""), ("Ω".into(), "UTF-32BE"));
}

#[test]
fn other_bytes_are_read_in_the_languages_code_page() {
    // "Žluťoučký kůň" in Windows-1250
    let cz = [
        0x8e, 0x6c, 0x75, 0x9d, 0x6f, 0x75, 0xe8, 0x6b, 0xfd, 0x20, 0x6b, 0xf9, 0xf2,
    ];
    assert_eq!(
        decode_text(&cz, "cze"),
        ("Žluťoučký kůň".into(), "Windows-1250")
    );
    // "Мир" in Windows-1251
    assert_eq!(
        decode_text(&[0xcc, 0xe8, 0xf0], "ru"),
        ("Мир".into(), "Windows-1251")
    );
    // "Café – 5 €" in Windows-1252, for no language too
    let fr = [0x43, 0x61, 0x66, 0xe9, 0x20, 0x96, 0x20, 0x35, 0x20, 0x80];
    assert_eq!(decode_text(&fr, ""), ("Café – 5 €".into(), "Windows-1252"));
    assert_eq!(decode_text(&[0xe1], "el").0, "α");
    assert_eq!(decode_text(&[0xfe], "tur").0, "ş");
    assert_eq!(decode_text(&[0xf9], "heb").0, "ש");
    assert_eq!(decode_text(&[0xc7], "ara").0, "ا");
    assert_eq!(decode_text(&[0xe0], "lit").0, "ą");
}

#[test]
fn no_byte_stops_the_decoding() {
    let all: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
    for lang in [
        "", "eng", "cze", "rus", "ell", "tur", "heb", "ara", "lit", "xx",
    ] {
        let (text, _) = decode_text(&all, lang);
        assert_eq!(text.chars().count(), 4096, "{lang}");
    }
    // a byte with no character in its code page is U+FFFD
    assert_eq!(decode_text(&[0x81], "").0, "\u{fffd}");
    // UTF-16 with a lone surrogate
    assert_eq!(decode_text(&[0xff, 0xfe, 0x00, 0xd8], "").0, "\u{fffd}");
}
