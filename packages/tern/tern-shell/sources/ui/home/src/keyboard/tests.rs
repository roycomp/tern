// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The keyboard as data: moving over the keys, typing, Shift, Delete and Clear, Back and
//! Cancel keeping nothing, Done handing the text over, the mask and its moment in the clear.
//! Every text here is made up.

use super::*;

const T0: Duration = Duration::from_secs(10);

/// Moves the focus onto the key showing `label` (by the arrows, as a remote would) and
/// presses OK.
fn tap(k: &mut Keyboard, label: &str, now: Duration) -> Step {
    let target = k
        .caps()
        .into_iter()
        .find(|c| c.label.eq_ignore_ascii_case(label))
        .unwrap_or_else(|| panic!("no key {label}"));
    while k.row > target.row {
        k.press(Press::Up, now);
    }
    while k.row < target.row {
        k.press(Press::Down, now);
    }
    for _ in 0..20 {
        if k.focus_span().0 == target.col {
            break;
        }
        k.press(Press::Right, now);
    }
    assert_eq!(k.focus_span().0, target.col, "{label}");
    k.press(Press::Ok, now)
}

fn typed(k: &mut Keyboard, s: &str) {
    for ch in s.chars() {
        if ch.is_ascii_uppercase() != k.shift && ch.is_ascii_alphabetic() {
            tap(k, "Shift", T0);
        }
        assert_eq!(tap(k, &ch.to_string(), T0), Step::Stay);
    }
}

#[test]
fn the_layouts_fill_their_rows_and_carry_what_a_key_needs() {
    for layout in [KEY, TEXT, URL] {
        assert_eq!(layout.columns(), 10);
        for row in layout.rows {
            assert_eq!(row.iter().map(|(_, w)| *w).sum::<u8>(), 10);
        }
        let caps: Vec<Cap> = layout
            .rows
            .iter()
            .flat_map(|r| r.iter().map(|(c, _)| *c))
            .collect();
        for needed in [Cap::Shift, Cap::Delete, Cap::Cancel, Cap::Done] {
            assert!(caps.contains(&needed), "{needed:?}");
        }
        for ch in ('a'..='z').chain('0'..='9').chain(['-', '_']) {
            assert!(caps.contains(&Cap::Char(ch)), "{ch}");
        }
    }
    // a key has no space; text has
    assert!(
        !KEY.rows
            .iter()
            .any(|r| r.iter().any(|(c, _)| *c == Cap::Space))
    );
    assert!(
        TEXT.rows
            .iter()
            .any(|r| r.iter().any(|(c, _)| *c == Cap::Space))
    );
    assert!(
        KEY.rows
            .iter()
            .any(|r| r.iter().any(|(c, _)| *c == Cap::Clear))
    );
}

#[test]
fn the_arrows_move_over_the_keys_and_wrap_along_a_row() {
    let mut k = Keyboard::new(KEY, false, "");
    assert_eq!((k.row, k.at), (0, 0));
    k.press(Press::Left, T0);
    assert_eq!((k.row, k.at), (0, 9), "round to the row's end");
    k.press(Press::Right, T0);
    assert_eq!((k.row, k.at), (0, 0));
    k.press(Press::Up, T0);
    assert_eq!((k.row, k.at), (0, 0), "nothing above the first row");
    // down to the wide keys: the one under the same place
    for _ in 0..5 {
        k.press(Press::Right, T0);
    }
    for _ in 0..4 {
        k.press(Press::Down, T0);
    }
    assert_eq!(k.row, 4);
    assert_eq!(
        k.caps().iter().find(|c| c.focused).map(|c| c.cap),
        Some(Cap::Clear)
    );
    k.press(Press::Down, T0);
    assert_eq!(k.row, 4, "nothing below the last row");
    // and back up: the key under Clear's middle
    k.press(Press::Up, T0);
    assert_eq!(k.focus_span(), (5, 1));
    assert_eq!(k.text(), "", "moving types nothing");
}

#[test]
fn ok_types_shift_capitals_delete_and_clear() {
    let mut k = Keyboard::new(KEY, false, "");
    typed(&mut k, "ab3-X_y");
    assert_eq!(k.text(), "ab3-X_y");
    assert!(!k.shift, "Shift stays as it was last pressed");
    assert_eq!(tap(&mut k, "Delete", T0), Step::Stay);
    assert_eq!(k.text(), "ab3-X_");
    assert_eq!(tap(&mut k, "Clear", T0), Step::Stay);
    assert!(k.is_empty());
    // a digit key types wherever the focus is
    k.press(Press::Char('7'), T0);
    assert_eq!(k.text(), "7");
    assert_eq!(tap(&mut k, "Done", T0), Step::Done("7".to_string()));
}

#[test]
fn back_and_cancel_keep_nothing() {
    let mut k = Keyboard::new(TEXT, false, "old");
    typed(&mut k, "x");
    assert_eq!(k.press(Press::Back, T0), Step::Cancel);
    let mut k = Keyboard::new(TEXT, false, "old");
    assert_eq!(tap(&mut k, "Cancel", T0), Step::Cancel);
    // text starts from what it was; a space only in text
    let mut k = Keyboard::new(TEXT, false, "old");
    tap(&mut k, "Space", T0);
    typed(&mut k, "a");
    assert_eq!(tap(&mut k, "Done", T0), Step::Done("old a".to_string()));
}

#[test]
fn a_masked_text_shows_dots_its_last_character_for_a_moment() {
    let mut k = Keyboard::new(KEY, true, "");
    tap(&mut k, "q", T0);
    tap(&mut k, "w", T0);
    assert_eq!(k.shown(), "\u{2022}w");
    assert_eq!(k.deadline(), Some(T0 + REVEAL));
    assert!(!k.tick(T0 + REVEAL - Duration::from_millis(1)));
    assert!(k.tick(T0 + REVEAL));
    assert_eq!(k.shown(), "\u{2022}\u{2022}");
    assert_eq!(k.deadline(), None);
    // Delete hides at once
    tap(&mut k, "e", T0);
    tap(&mut k, "Delete", T0);
    assert_eq!(k.shown(), "\u{2022}\u{2022}");
    // never in Debug, nor a step's
    typed(&mut k, "zzz");
    assert!(!format!("{k:?}").contains("zzz"));
    let done = tap(&mut k, "Done", T0);
    assert!(!format!("{done:?}").contains("zzz"));
    assert_eq!(done, Step::Done("qwzzz".to_string()));
    // unmasked: no reveal, nothing to wait for
    let mut k = Keyboard::new(KEY, false, "");
    tap(&mut k, "q", T0);
    assert_eq!((k.shown().as_str(), k.deadline()), ("q", None));
}

#[test]
fn a_text_stops_at_its_most_characters() {
    let long = "a".repeat(MAX_CHARS + 10);
    let mut k = Keyboard::new(KEY, false, &long);
    assert_eq!(k.len(), MAX_CHARS);
    k.press(Press::Char('1'), T0);
    assert_eq!(k.len(), MAX_CHARS);
}

#[test]
fn the_source_layout_types_every_character_a_host_and_a_path_take() {
    let mut k = Keyboard::new(SOURCE, false, "");
    for ch in ['.', '_', '-', '/', '+', '@', '=', '~', ':'] {
        assert_eq!(tap(&mut k, &ch.to_string(), T0), Step::Stay);
    }
    tap(&mut k, "a", T0);
    tap(&mut k, "7", T0);
    tap(&mut k, "space", T0);
    assert_eq!(k.text(), "._-/+@=~:a7 ");
    let path = "/srv/media";
    let mut k = Keyboard::new(SOURCE, false, "");
    for ch in path.chars() {
        tap(&mut k, &ch.to_string(), T0);
    }
    assert_eq!(tap(&mut k, "done", T0), Step::Done(path.to_string()));
}

#[test]
fn a_password_shows_no_character_in_the_clear() {
    let mut k = Keyboard::new(SOURCE, true, "").unrevealed();
    tap(&mut k, "q", T0);
    tap(&mut k, "w", T0);
    assert_eq!(k.shown(), format!("{DOT}{DOT}"));
    assert_eq!(k.deadline(), None);
    assert!(!format!("{k:?}").contains("qw"));
}

#[test]
fn the_url_layout_types_every_character_an_address_takes() {
    let mut k = Keyboard::new(URL, false, "");
    for ch in [
        ':', '/', '.', '-', '_', '?', '=', '&', '%', '~', '@', '[', ']',
    ] {
        assert_eq!(tap(&mut k, &ch.to_string(), T0), Step::Stay);
    }
    assert_eq!(k.text(), ":/.-_?=&%~@[]");
    let url = "http://192.0.2.10:7878/radarr";
    let mut k = Keyboard::new(URL, false, "");
    for ch in url.chars() {
        tap(&mut k, &ch.to_string(), T0);
    }
    assert_eq!(tap(&mut k, "done", T0), Step::Done(url.to_string()));
    // no space in a URL
    assert!(
        !URL.rows
            .iter()
            .any(|r| r.iter().any(|(c, _)| *c == Cap::Space))
    );
}
