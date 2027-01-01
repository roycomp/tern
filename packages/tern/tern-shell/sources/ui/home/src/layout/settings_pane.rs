// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Settings' pane, on the 1080p frame: a glass pane over Home with the sections as a column on
//! the left and the chosen section's rows on the right, scrolling under a fade at the top and
//! fading out at the bottom, above the line that says what the focused row does. Rows are
//! capsules; the focus is a lens of brighter glass that glides from row to row. A choice's
//! options, the allowed modes or the skips' steps open as a small glass list beside the row (the time zone's in
//! two steps, regions then zones). A key or a text is typed on a glass keyboard over the rows:
//! the text in a field at its top (a key as dots), the keys in a grid under it, the focus a
//! lens gliding from key to key.
//!
//! Media sources' rows end with the source's state, a word after a dot of its colour (and a
//! small "from the image" before it for a source of the image's). A source's editor is a
//! glass panel over the rows (as the keyboard is): its name and state at the top, its rows as
//! capsules under them with the lens gliding over them, the type's list beside its row, and
//! under the rows a line for a refusal and one for what the focused row is for.
//!
//! Tern's entry's dialog on a Radarr or a Sonarr (`crate::requests::HookDialog`) is the same
//! glass panel, wider: its question as the title, the instance under it, what would be added
//! line by line (the address it calls smaller), a failure in the editor's warm red, and its
//! buttons as the editor's capsules with the lens gliding over them (the one that writes to
//! the instance a little brighter, as Save).

use crate::home::Home;
use crate::keyboard::Cap;
use crate::requests::{HookDialog, LineKind};
use crate::scene::{Kind, Layer, Shape, VIEW_W};
use crate::scrollbar::{self, Extent, ListId, Rows};
use crate::settings::{Control, ItemKind, Pane, PopupList, Row, RowKind};
use crate::sources::{self as media, Dot, Field};
use crate::text::{Face, Fonts};
use crate::view::View;

use super::scrollbar::{Place, bar};
use super::{LENS, MARGIN, R_PANE, TINT, WHITE, glass, grey, scale, shadow, text};

/// The pane: its top when shown, its height.
pub const PANE_Y: f32 = 150.0;
const PANE_H: f32 = 880.0;
const PANE_X: f32 = MARGIN;
const PANE_W: f32 = VIEW_W - 2.0 * MARGIN;
const PAD: f32 = 36.0;
/// The titles' band at the top.
const HEAD_H: f32 = 116.0;
/// The column of sections.
const COL_X: f32 = PANE_X + PAD;
const COL_W: f32 = 440.0;
const COL_ITEM: f32 = 56.0;
const COL_PITCH: f32 = 60.0;
const COL_TOP: f32 = PANE_Y + HEAD_H;
const COL_BOTTOM: f32 = PANE_Y + PANE_H - PAD;
/// The rows.
pub const LIST_X: f32 = COL_X + COL_W + PAD;
pub const LIST_W: f32 = PANE_X + PANE_W - PAD - LIST_X;
pub const LIST_TOP: f32 = PANE_Y + HEAD_H;
pub const LIST_BOTTOM: f32 = PANE_Y + PANE_H - 84.0;
const LIST_H: f32 = LIST_BOTTOM - LIST_TOP;
/// A row's capsule and the room it takes.
pub const ROW_H: f32 = 58.0;
const ROW_PITCH: f32 = 64.0;
const INDENT: f32 = 32.0;
/// The room for a line between the rows (a warning, a line of information).
pub const LINE_W: f32 = LIST_W - 56.0;
/// The room kept below the focused row when the list scrolls.
const EDGE: f32 = 24.0;
/// A list over the rows.
const POP_W: f32 = 560.0;
/// The room for the words of a list's item, with no switch in it.
pub const POP_WORDS: f32 = POP_W - 58.0 - 30.0;
const POP_ITEM: f32 = 56.0;
pub const POP_MAX: usize = 8;
const POP_PAD: f32 = 10.0;
const POP_HEAD: f32 = 52.0;
/// The keyboard: a column's pitch, a key's height, the gap between keys, the room round the
/// grid, the field's height and the title's band.
pub(super) const KB_UNIT: f32 = 70.0;
pub(super) const KB_CAP: f32 = 62.0;
pub(super) const KB_GAP: f32 = 8.0;
pub(super) const KB_PAD: f32 = 34.0;
pub(super) const KB_FIELD: f32 = 64.0;
const KB_HEAD: f32 = 56.0;
/// A key's corner.
const KB_R: f32 = 18.0;
/// A switch's track.
pub(super) const SWITCH_W: f32 = 64.0;
const SWITCH_H: f32 = 36.0;
/// A slider's track and knob; larger while it is adjusted.
pub const SLIDER_TRACK: f32 = 6.0;
const SLIDER_KNOB: f32 = 24.0;
pub const SLIDER_ADJUST_TRACK: f32 = 8.0;
pub const SLIDER_ADJUST_KNOB: f32 = 32.0;
/// The picture cache's slider: its track's width and height, the line where its size is (wide,
/// high), both larger while it is adjusted; its warm yellow, and the line's red once the cache is
/// full to [`NEARLY_FULL`].
pub const LEVEL_W: f32 = 420.0;
pub const LEVEL_TRACK: f32 = 10.0;
pub const LEVEL_LINE: [f32; 2] = [4.0, 30.0];
pub const LEVEL_ADJUST_TRACK: f32 = 12.0;
pub const LEVEL_ADJUST_LINE: [f32; 2] = [6.0, 40.0];
pub const LEVEL_YELLOW: [f32; 4] = [0.98, 0.76, 0.30, 1.0];
pub const LEVEL_RED: [f32; 4] = [0.96, 0.27, 0.24, 1.0];
pub const NEARLY_FULL: f32 = 0.9;
/// A switch that is on: a calm green.
const ON: [f32; 4] = [0.20, 0.72, 0.42, 1.0];

/// What the springs aim for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Targets {
    pub col_lens: f32,
    pub col_scroll: f32,
    pub row_lens: f32,
    pub scroll: f32,
    pub side: f32,
    pub pop_lens: f32,
    pub pop_scroll: f32,
    /// The keyboard's lens: the focused key's first column, its row, its width in columns.
    pub kb_lens: Option<(f32, f32, f32)>,
    /// A source's editor's lens: its focused row.
    pub ed_lens: Option<f32>,
}

/// The room a row takes in the list.
fn height(r: &Row) -> f32 {
    match r.kind {
        RowKind::Heading => 64.0,
        RowKind::Category => 46.0,
        RowKind::Group | RowKind::Warn | RowKind::Info => 46.0,
        RowKind::Setting | RowKind::Auto | RowKind::Old => ROW_PITCH,
    }
}

/// Each row's top in the list, and the list's height.
pub fn tops(rows: &[Row]) -> (Vec<f32>, f32) {
    let mut y = 0.0;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(y);
        y += height(r);
    }
    (out, y)
}

/// The rows as a list (`crate::scrollbar`): the headings just above a row come into view
/// with it, the first row's to the list's start.
pub fn extent(rows: &[Row]) -> Extent {
    let (tops, total) = tops(rows);
    let first = rows.iter().position(Row::focusable).unwrap_or(0);
    let mut lead = 0.0;
    let mut led = false;
    let out = rows
        .iter()
        .zip(tops)
        .enumerate()
        .map(|(i, (r, top))| {
            // the first of the headings above what follows them
            if !led {
                lead = top;
            }
            led = !r.focusable();
            scrollbar::Row {
                top,
                height: height(r),
                lead: if i <= first { 0.0 } else { lead },
                stop: r.focusable(),
            }
        })
        .collect();
    Extent {
        rows: Rows::Each(out),
        window: LIST_H,
        reach: ROW_PITCH,
        room: LIST_H - EDGE,
        origin: 0.0,
        // the rows fade out over half a row past the bottom
        part: 0.6,
        end: (total - LIST_H + EDGE).max(0.0),
    }
}

/// The list over the rows as a list: the focus stops on what OK acts on.
pub fn popup_extent(l: &PopupList) -> Extent {
    let mut e = Extent::items(l.items.len(), POP_MAX);
    e.rows = Rows::Each(
        l.items
            .iter()
            .enumerate()
            .map(|(i, item)| scrollbar::Row {
                top: i as f32,
                height: 1.0,
                lead: i as f32,
                stop: item.kind == ItemKind::Choice,
            })
            .collect(),
    );
    e
}

/// The column of `n` sections as a list.
fn column_extent(n: usize) -> Extent {
    let shown = ((COL_BOTTOM - COL_TOP) / COL_PITCH).floor().max(1.0) as usize;
    Extent::items(n, shown)
}

/// The rows' scroll bar, in the pane's right rim, and the column's, between it and the rows:
/// it only shows where the column is (Right goes into the rows, Left closes Settings).
const BAR: Place = Place::beside(LIST_X + LIST_W + PAD * 0.5, LIST_TOP, LIST_BOTTOM);
const COL_BAR: Place = Place::beside(COL_X + COL_W + PAD * 0.5, COL_TOP, COL_BOTTOM);
/// The column's is quieter still: it is never reached.
const COL_BAR_INK: f32 = 0.55;

/// What the line under the rows says while their scroll bar, or a list's over them, has the
/// focus.
pub const BAR_NOTE: &str = "Up and Down move a page, Left returns to the list";

/// The springs' targets for Settings as it is; `col_scroll` its last.
pub fn targets(home: &Home, col_scroll: f32) -> Targets {
    let s = &home.settings;
    let rows = s.rows(home.frost_now());
    let (tops, _) = tops(&rows);
    let mut t = Targets {
        col_lens: s.section as f32,
        col_scroll: column_extent(s.section_names().len()).rest(s.section, col_scroll.round()),
        row_lens: tops.get(s.row).copied().unwrap_or(0.0),
        scroll: home.list_scroll_of(ListId::SetRows, &extent(&rows)),
        side: match s.pane {
            Pane::Sections => 0.0,
            Pane::Rows => 1.0,
        },
        ..Targets::default()
    };
    if let Some(list) = s.popup_list() {
        t.pop_lens = list.focus as f32;
        t.pop_scroll = home.list_scroll_of(ListId::SetPopup, &popup_extent(&list));
    }
    if let Some(typing) = s.typing() {
        let (col, w) = typing.kb.focus_span();
        t.kb_lens = Some((f32::from(col), typing.kb.row as f32, f32::from(w)));
    }
    t.ed_lens = s
        .sources
        .editor
        .as_ref()
        .map(|e| e.focus as f32)
        .or_else(|| s.hook.as_ref().map(|d| d.focus as f32));
    t
}

/// A source state's dot colour.
pub(super) fn dot_color(d: Dot) -> [f32; 4] {
    match d {
        Dot::Mounted => ON,
        Dot::Waiting => [0.42, 0.62, 0.96, 1.0],
        Dot::Offline => [0.96, 0.68, 0.24, 1.0],
        Dot::Invalid => [0.94, 0.34, 0.32, 1.0],
    }
}

/// A refusal's ink on the editor.
pub(super) const WARN: [f32; 4] = [1.0, 0.60, 0.54, 1.0];
/// The editor: its width, a row's height and pitch, its head's height, the room under its
/// rows (the refusal's line and the hint's), its corner.
const ED_W: f32 = 860.0;
const ED_ROW: f32 = 54.0;
const ED_PITCH: f32 = 60.0;
const ED_HEAD: f32 = 112.0;
const ED_FOOT: f32 = 112.0;
const ED_PAD: f32 = 30.0;
/// The type's list beside its row: its width, an item's height.
const TYPE_W: f32 = 240.0;
const TYPE_ITEM: f32 = 52.0;

/// The editor's panel for `rows` rows, `dy` the pane's slide: its x, y, height.
pub fn editor_at(rows: usize, dy: f32) -> (f32, f32, f32) {
    let h = ED_HEAD + rows as f32 * ED_PITCH + ED_FOOT;
    let x = (LIST_X + (LIST_W - ED_W) * 0.5).round();
    let y = (PANE_Y + dy + (PANE_H - 60.0 - h) * 0.5)
        .max(PANE_Y + dy + 16.0)
        .round();
    (x, y, h)
}

/// A source's editor, open over the rows.
fn editor(fonts: &Fonts, home: &Home, view: &View, dy: f32, a: f32) -> Option<Layer> {
    let t = view.set.ed.value;
    let ed = home.settings.sources.editor.as_ref()?;
    if t <= 0.01 {
        return None;
    }
    let rows = ed.rows();
    let (x, y0, h) = editor_at(rows.len(), dy);
    let y = y0 + 8.0 * (1.0 - t);
    let w = ED_W;
    let mut l = Layer {
        alpha: a * t,
        ..Layer::new()
    };
    l.shapes
        .push(shadow([x, y, w, h], 36.0, 34.0, 16.0, grey(0.0, 0.45)));
    l.shapes
        .push(glass(x, y, w, h, 36.0, 0.0, [0.10, 0.11, 0.14, 0.62]));
    fitted(
        &mut l,
        fonts,
        Face::Heading,
        &ed.title(),
        x + ED_PAD + 8.0,
        y + 50.0,
        w - 2.0 * ED_PAD,
        WHITE,
    );
    // under the title: the source's state (a dot, its word), or what a new one is
    let sub_y = y + 86.0;
    match &ed.original {
        Some(s) => {
            let (dot, word) = media::state_word(&s.state);
            let dx = x + ED_PAD + 8.0;
            l.shapes.push(
                Shape::new(Kind::Fill, dx, sub_y - 13.0, 12.0, 12.0, 6.0).color(dot_color(dot)),
            );
            let mut said = word.to_string();
            if s.from_image {
                said.push_str(" \u{b7} from the image");
            }
            text(
                &mut l,
                fonts,
                Face::Small,
                &said,
                dx + 22.0,
                sub_y,
                grey(1.0, 0.70),
            );
        }
        None => {
            text(
                &mut l,
                fonts,
                Face::Small,
                "NFS or SMB, mounted read-only: Tern never writes to it",
                x + ED_PAD + 8.0,
                sub_y,
                grey(1.0, 0.70),
            );
        }
    }
    let top = y + ED_HEAD;
    let row_y = |i: f32| top + i * ED_PITCH;
    let rx = x + ED_PAD;
    let rw = w - 2.0 * ED_PAD;
    let mut type_y = None;
    for (i, r) in rows.iter().enumerate() {
        let ry = row_y(i as f32);
        let fill = match r.field {
            Field::Save => 0.16,
            Field::Type
            | Field::Host
            | Field::Path
            | Field::User
            | Field::Password
            | Field::ClearPassword
            | Field::Name
            | Field::Browse
            | Field::Remove => 0.07,
        };
        l.shapes
            .push(Shape::new(Kind::Fill, rx, ry, rw, ED_ROW, ED_ROW * 0.5).color(grey(1.0, fill)));
        let base = ry + ED_ROW * 0.5 + 9.0;
        let vw = if r.value.is_empty() {
            0.0
        } else {
            let v = tail(fonts, Face::Label, &r.value, rw * 0.6);
            right_aligned(
                &mut l,
                fonts,
                Face::Label,
                &v,
                rx + rw - 28.0,
                base,
                grey(1.0, 0.86),
            )
        };
        let ink = if r.field == Field::Remove && ed.sure {
            WARN
        } else {
            WHITE
        };
        fitted(
            &mut l,
            fonts,
            Face::Label,
            r.label,
            rx + 28.0,
            base,
            rw - 56.0 - vw - 20.0,
            ink,
        );
        if r.field == Field::Type {
            type_y = Some(ry);
        }
    }
    // the lens over the focused row, dimmed while the keyboard or the type's list has the keys
    let busy = ed.entry.is_some() || ed.choosing.is_some();
    let la = if busy { 0.35 } else { 1.0 };
    let ly = row_y(view.set.ed_lens.value);
    l.shapes.push(shadow(
        [rx, ly, rw, ED_ROW],
        ED_ROW * 0.5,
        14.0,
        4.0,
        grey(0.0, 0.25 * la),
    ));
    l.shapes
        .push(glass(rx, ly, rw, ED_ROW, ED_ROW * 0.5, la, LENS).opacity(la));
    let foot = top + rows.len() as f32 * ED_PITCH + 10.0;
    if let Some(e) = &ed.error {
        fitted(
            &mut l,
            fonts,
            Face::Body,
            e,
            rx + 8.0,
            foot + 32.0,
            rw - 16.0,
            WARN,
        );
    }
    fitted(
        &mut l,
        fonts,
        Face::Body,
        &ed.hint(),
        rx + 8.0,
        foot + 76.0,
        rw - 16.0,
        grey(1.0, 0.72),
    );
    // the type's list, beside its row
    if let (Some(at), Some(ty)) = (ed.choosing, type_y) {
        let lx = rx + rw - TYPE_W - 12.0;
        let lh = 2.0 * TYPE_ITEM + 2.0 * POP_PAD;
        let ly = ty + ED_ROW + 6.0;
        l.shapes.push(shadow(
            [lx, ly, TYPE_W, lh],
            28.0,
            28.0,
            12.0,
            grey(0.0, 0.45),
        ));
        l.shapes.push(glass(
            lx,
            ly,
            TYPE_W,
            lh,
            28.0,
            0.0,
            [0.12, 0.13, 0.16, 0.80],
        ));
        let item_y = |i: usize| ly + POP_PAD + i as f32 * TYPE_ITEM;
        l.shapes.push(glass(
            lx + POP_PAD,
            item_y(at),
            TYPE_W - 2.0 * POP_PAD,
            TYPE_ITEM,
            TYPE_ITEM * 0.5,
            1.0,
            LENS,
        ));
        for (i, kind) in tern_api::sources::SourceKind::ALL.into_iter().enumerate() {
            let cy = item_y(i) + TYPE_ITEM * 0.5;
            if kind == ed.kind {
                l.shapes.push(
                    Shape::new(Kind::Fill, lx + 28.0, cy - 6.0, 12.0, 12.0, 6.0)
                        .color(grey(1.0, 1.0)),
                );
            }
            text(
                &mut l,
                fonts,
                Face::Body,
                media::kind_word(kind),
                lx + 56.0,
                cy + 9.0,
                WHITE,
            );
        }
    }
    Some(l)
}

/// Tern's entry's dialog: its width, a body line's pitch (a wrapped one's), the gap between
/// the body's lines and before the buttons.
const HOOK_W: f32 = 1000.0;
const HOOK_LINE: f32 = 36.0;
const HOOK_GAP: f32 = 12.0;
/// A body line wraps to at most this many.
const HOOK_WRAP: usize = 3;

/// A line of a dialog's body as drawn: its text, face, ink and baseline below the body's top.
pub type BodyLine = (String, Face, [f32; 4], f32);

/// A dialog's body as drawn, and its height.
pub fn hook_body(fonts: &Fonts, d: &HookDialog, width: f32) -> (Vec<BodyLine>, f32) {
    let mut out = Vec::new();
    let mut y = 0.0;
    for line in d.lines() {
        let (face, ink) = match line.kind {
            LineKind::Plain => (Face::Body, grey(1.0, 0.86)),
            LineKind::Url => (Face::Small, grey(1.0, 0.66)),
            LineKind::Warn => (Face::Body, WARN),
        };
        let parts = match line.kind {
            // an address is one line: its end cut when it can't fit
            LineKind::Url => vec![fonts.fit(face, &line.text, width)],
            LineKind::Plain | LineKind::Warn => fonts.wrap(face, &line.text, width, HOOK_WRAP),
        };
        for part in parts {
            y += if face == Face::Small { 30.0 } else { HOOK_LINE };
            out.push((part, face, ink, y));
        }
        y += HOOK_GAP;
    }
    (out, y)
}

/// The dialog's panel for its body's height `body` and `buttons` buttons, `dy` the pane's
/// slide: its x, y, height.
pub fn hook_at(body: f32, buttons: usize, dy: f32) -> (f32, f32, f32) {
    let h = ED_HEAD + body + HOOK_GAP + buttons as f32 * ED_PITCH + ED_PAD;
    let x = (LIST_X + (LIST_W - HOOK_W) * 0.5).round();
    let y = (PANE_Y + dy + (PANE_H - 60.0 - h) * 0.5)
        .max(PANE_Y + dy + 16.0)
        .round();
    (x, y, h)
}

/// Tern's entry's dialog, open over the rows.
fn hook_dialog(fonts: &Fonts, home: &Home, view: &View, dy: f32, a: f32) -> Option<Layer> {
    let t = view.set.ed.value;
    let d = home.settings.hook.as_ref()?;
    if t <= 0.01 {
        return None;
    }
    let w = HOOK_W;
    let rw = w - 2.0 * ED_PAD;
    let (body, body_h) = hook_body(fonts, d, rw - 16.0);
    let buttons = d.buttons();
    let (x, y0, h) = hook_at(body_h, buttons.len(), dy);
    let y = y0 + 8.0 * (1.0 - t);
    let mut l = Layer {
        alpha: a * t,
        ..Layer::new()
    };
    l.shapes
        .push(shadow([x, y, w, h], 36.0, 34.0, 16.0, grey(0.0, 0.45)));
    l.shapes
        .push(glass(x, y, w, h, 36.0, 0.0, [0.10, 0.11, 0.14, 0.62]));
    fitted(
        &mut l,
        fonts,
        Face::Heading,
        &d.title(),
        x + ED_PAD + 8.0,
        y + 50.0,
        w - 2.0 * ED_PAD,
        WHITE,
    );
    fitted(
        &mut l,
        fonts,
        Face::Small,
        &d.subtitle(),
        x + ED_PAD + 8.0,
        y + 86.0,
        w - 2.0 * ED_PAD,
        grey(1.0, 0.70),
    );
    let rx = x + ED_PAD;
    let top = y + ED_HEAD - 12.0;
    for (s, face, ink, by) in &body {
        text(&mut l, fonts, *face, s, rx + 8.0, top + by, *ink);
    }
    let row_y = |i: f32| top + 12.0 + body_h + HOOK_GAP + i * ED_PITCH;
    for (i, b) in buttons.iter().enumerate() {
        let ry = row_y(i as f32);
        let fill = if b.acts() { 0.16 } else { 0.07 };
        l.shapes
            .push(Shape::new(Kind::Fill, rx, ry, rw, ED_ROW, ED_ROW * 0.5).color(grey(1.0, fill)));
        text(
            &mut l,
            fonts,
            Face::Label,
            b.word(),
            rx + 28.0,
            ry + ED_ROW * 0.5 + 9.0,
            WHITE,
        );
    }
    if !buttons.is_empty() {
        let ly = row_y(view.set.ed_lens.value);
        l.shapes.push(shadow(
            [rx, ly, rw, ED_ROW],
            ED_ROW * 0.5,
            14.0,
            4.0,
            grey(0.0, 0.25),
        ));
        l.shapes
            .push(glass(rx, ly, rw, ED_ROW, ED_ROW * 0.5, 1.0, LENS));
    }
    Some(l)
}

/// The keyboard's panel for `columns` columns and `rows` rows: its size.
pub fn keyboard_size(columns: u8, rows: usize) -> (f32, f32) {
    let w = f32::from(columns) * KB_UNIT - KB_GAP + 2.0 * KB_PAD;
    let h = KB_HEAD + KB_FIELD + 24.0 + rows as f32 * (KB_CAP + KB_GAP) - KB_GAP + KB_PAD;
    (w, h)
}

/// Where the keyboard's panel sits: centred over the rows, in the pane's middle.
pub fn keyboard_at(columns: u8, rows: usize, dy: f32) -> (f32, f32) {
    let (w, h) = keyboard_size(columns, rows);
    let x = (LIST_X + (LIST_W - w) * 0.5).round();
    let y = (PANE_Y + dy + (PANE_H - 60.0 - h) * 0.5).round();
    (x, y)
}

/// A key of a keyboard's grid whose top left is (`gx`, `gy`): its x, y and width, for its
/// first column, its row and its width in columns.
pub(super) fn key_rect(gx: f32, gy: f32, col: f32, row: f32, width: f32) -> (f32, f32, f32) {
    (
        gx + col * KB_UNIT,
        gy + row * (KB_CAP + KB_GAP),
        width * KB_UNIT - KB_GAP,
    )
}

/// A keyboard's keys, its grid's top left at (`gx`, `gy`); its lens (a brighter glass) over
/// the key at `lens` (first column, row, width in columns: the springs'), at opacity
/// `lens_a`.
pub(super) fn keys(
    l: &mut Layer,
    fonts: &Fonts,
    kb: &crate::keyboard::Keyboard,
    (gx, gy): (f32, f32),
    lens: (f32, f32, f32),
    lens_a: f32,
) {
    for cap in kb.caps() {
        let (cx, cy, cw) = key_rect(
            gx,
            gy,
            f32::from(cap.col),
            cap.row as f32,
            f32::from(cap.width),
        );
        let fill = match cap.cap {
            Cap::Done => 0.18,
            Cap::Shift if cap.on => 0.34,
            Cap::Char(_) | Cap::Space | Cap::Shift | Cap::Delete | Cap::Clear | Cap::Cancel => 0.08,
        };
        l.shapes
            .push(Shape::new(Kind::Fill, cx, cy, cw, KB_CAP, KB_R).color(grey(1.0, fill)));
        let face = match cap.cap {
            Cap::Char(_) => Face::Body,
            Cap::Space | Cap::Shift | Cap::Delete | Cap::Clear | Cap::Cancel | Cap::Done => {
                Face::Small
            }
        };
        let lw = fonts.measure(face, &cap.label);
        text(
            l,
            fonts,
            face,
            &cap.label,
            (cx + (cw - lw) * 0.5).round(),
            cy + KB_CAP * 0.5 + if face == Face::Body { 9.0 } else { 8.0 },
            WHITE,
        );
    }
    if lens_a <= 0.01 {
        return;
    }
    let (lx, ly, lw) = key_rect(gx, gy, lens.0, lens.1, lens.2);
    l.shapes.push(shadow(
        [lx, ly, lw, KB_CAP],
        KB_R,
        12.0,
        3.0,
        grey(0.0, 0.25 * lens_a),
    ));
    l.shapes
        .push(glass(lx, ly, lw, KB_CAP, KB_R, lens_a, LENS).opacity(lens_a));
}

/// The end of `s` that fits in `max` pixels, an ellipsis before it when cut.
pub(super) fn tail(fonts: &Fonts, face: Face, s: &str, max: f32) -> String {
    if fonts.measure(face, s) <= max {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    for start in 1..chars.len() {
        let t: String = std::iter::once('\u{2026}')
            .chain(chars[start..].iter().copied())
            .collect();
        if fonts.measure(face, &t) <= max {
            return t;
        }
    }
    String::new()
}

/// The keyboard open over the rows.
fn keyboard(fonts: &Fonts, home: &Home, view: &View, dy: f32, a: f32) -> Option<Layer> {
    let t = view.set.kb.value;
    let typing = home.settings.typing()?;
    if t <= 0.01 {
        return None;
    }
    let kb = typing.kb;
    let columns = kb.layout.columns();
    let rows = kb.layout.rows.len();
    let (x, y0) = keyboard_at(columns, rows, dy);
    let springs = &view.set;
    Some(keyboard_panel(
        fonts,
        &typing,
        (x, y0 + 8.0 * (1.0 - t)),
        (
            springs.kb_col.value,
            springs.kb_row.value,
            springs.kb_w.value,
        ),
        a * t,
    ))
}

/// A keyboard's glass panel with its top left at `(x, y)`: its title (in the warm red when it
/// says what was wrong), the field with the text typed (a secret as dots) and a caret, the
/// keys, the lens over the key at `lens` (first column, row, width in columns).
pub(super) fn keyboard_panel(
    fonts: &Fonts,
    typing: &crate::settings::Typing,
    (x, y): (f32, f32),
    lens: (f32, f32, f32),
    alpha: f32,
) -> Layer {
    let kb = typing.kb;
    let (w, h) = keyboard_size(kb.layout.columns(), kb.layout.rows.len());
    let mut l = Layer {
        alpha,
        ..Layer::new()
    };
    l.shapes
        .push(shadow([x, y, w, h], 36.0, 34.0, 16.0, grey(0.0, 0.45)));
    l.shapes
        .push(glass(x, y, w, h, 36.0, 0.0, [0.10, 0.11, 0.14, 0.55]));
    fitted(
        &mut l,
        fonts,
        Face::Small,
        &typing.title,
        x + KB_PAD,
        y + 38.0,
        w - 2.0 * KB_PAD,
        if typing.warn { WARN } else { grey(1.0, 0.62) },
    );
    // the field: the text typed (a key as dots), a caret after it
    let fx = x + KB_PAD;
    let fy = y + KB_HEAD;
    let fw = w - 2.0 * KB_PAD;
    l.shapes
        .push(Shape::new(Kind::Fill, fx, fy, fw, KB_FIELD, KB_FIELD * 0.5).color(grey(0.0, 0.28)));
    let base = fy + KB_FIELD * 0.5 + 9.0;
    let shown = kb.shown();
    let room = fw - 56.0;
    let caret_x = if shown.is_empty() {
        let hint = typing.empty;
        text(
            &mut l,
            fonts,
            Face::Body,
            hint,
            fx + 28.0,
            base,
            grey(1.0, 0.40),
        );
        fx + 26.0
    } else {
        let s = tail(fonts, Face::Body, &shown, room);
        fx + 28.0 + text(&mut l, fonts, Face::Body, &s, fx + 28.0, base, WHITE) + 2.0
    };
    l.shapes.push(
        Shape::new(Kind::Fill, caret_x, fy + 16.0, 2.0, KB_FIELD - 32.0, 1.0)
            .color(grey(1.0, 0.85)),
    );
    // the keys, the lens over the focused one
    keys(
        &mut l,
        fonts,
        kb,
        (x + KB_PAD, fy + KB_FIELD + 24.0),
        lens,
        1.0,
    );
    l
}

/// Text cut to `max` pixels, at `x`.
#[allow(clippy::too_many_arguments)]
pub(super) fn fitted(
    layer: &mut Layer,
    fonts: &Fonts,
    face: Face,
    s: &str,
    x: f32,
    y: f32,
    max: f32,
    color: [f32; 4],
) -> f32 {
    let s = fonts.fit(face, s, max.max(0.0));
    text(layer, fonts, face, &s, x, y, color)
}

/// Text ending at `right`; its width.
pub(super) fn right_aligned(
    layer: &mut Layer,
    fonts: &Fonts,
    face: Face,
    s: &str,
    right: f32,
    y: f32,
    color: [f32; 4],
) -> f32 {
    let w = fonts.measure(face, s);
    text(layer, fonts, face, s, (right - w).round(), y, color);
    w
}

/// A switch whose track ends at `right`, centred on `cy`.
pub(super) fn switch(shapes: &mut Vec<Shape>, on: bool, right: f32, cy: f32, a: f32) {
    let (x, y) = (right - SWITCH_W, cy - SWITCH_H * 0.5);
    let track = if on {
        scale(ON, a)
    } else {
        grey(1.0, 0.20 * a)
    };
    shapes.push(Shape::new(Kind::Fill, x, y, SWITCH_W, SWITCH_H, SWITCH_H * 0.5).color(track));
    let k = SWITCH_H - 6.0;
    let kx = if on { right - 3.0 - k } else { x + 3.0 };
    shapes.push(shadow(
        [kx, cy - k * 0.5, k, k],
        k * 0.5,
        4.0,
        1.0,
        grey(0.0, 0.30 * a),
    ));
    shapes.push(Shape::new(Kind::Fill, kx, cy - k * 0.5, k, k, k * 0.5).color(grey(1.0, a)));
}

/// A slider whose track ends at `right`, `done` along it, centred on `cy`. While it is
/// adjusted (OK on its row, Left and Right step it) the track is thicker and the knob larger,
/// in a halo of light.
fn slider(shapes: &mut Vec<Shape>, done: f32, x: f32, w: f32, cy: f32, a: f32, adjusting: bool) {
    let ink = grey(1.0, a);
    let (th, k) = if adjusting {
        (SLIDER_ADJUST_TRACK, SLIDER_ADJUST_KNOB)
    } else {
        (SLIDER_TRACK, SLIDER_KNOB)
    };
    shapes.push(
        Shape::new(Kind::Progress, x, cy - th * 0.5, w, th, th * 0.5)
            .params(done, 0.0)
            .color(ink),
    );
    let kx = x + w * done - k * 0.5;
    if adjusting {
        shapes.push(shadow(
            [kx, cy - k * 0.5, k, k],
            k * 0.5,
            14.0,
            0.0,
            grey(1.0, 0.45 * a),
        ));
    }
    shapes.push(shadow(
        [kx, cy - k * 0.5, k, k],
        k * 0.5,
        6.0,
        2.0,
        grey(0.0, 0.35 * a),
    ));
    shapes.push(Shape::new(Kind::Fill, kx, cy - k * 0.5, k, k, k * 0.5).color(ink));
}

/// The picture cache's slider, its track from `x`: a line `at` the size given, and the yellow
/// from the left as far towards it as the cache is `full` (past it only while a smaller size
/// was just given and the core hasn't dropped pictures for it yet).
fn level(
    shapes: &mut Vec<Shape>,
    (at, full): (f32, Option<f32>),
    x: f32,
    cy: f32,
    a: f32,
    adjusting: bool,
) {
    let (th, [lw, lh]) = if adjusting {
        (LEVEL_ADJUST_TRACK, LEVEL_ADJUST_LINE)
    } else {
        (LEVEL_TRACK, LEVEL_LINE)
    };
    shapes.push(
        Shape::new(Kind::Progress, x, cy - th * 0.5, LEVEL_W, th, th * 0.5)
            .params((at * full.unwrap_or(0.0)).clamp(0.0, 1.0), 0.0)
            .color(scale(LEVEL_YELLOW, a)),
    );
    let line = [x + LEVEL_W * at - lw * 0.5, cy - lh * 0.5, lw, lh];
    let ink = if full.is_some_and(|f| f >= NEARLY_FULL) {
        LEVEL_RED
    } else {
        grey(1.0, 1.0)
    };
    if adjusting {
        shapes.push(shadow(line, lw * 0.5, 14.0, 0.0, scale(ink, 0.45 * a)));
    }
    shapes.push(shadow(line, lw * 0.5, 6.0, 2.0, grey(0.0, 0.35 * a)));
    let [lx, ly, lw, lh] = line;
    shapes.push(Shape::new(Kind::Fill, lx, ly, lw, lh, lw * 0.5).color(scale(ink, a)));
}

/// Where the pane's glass is while it turns in or out (it rises [`RISE`] pixels to its
/// place): x, y, width, height.
pub fn area() -> [f32; 4] {
    [PANE_X, PANE_Y, PANE_W, PANE_H + RISE]
}

/// How far below its place the pane starts as it comes in.
pub const RISE: f32 = 20.0;

/// Where the title starts, over the column's words, and its baseline under the pane's top.
pub const TITLE_X: f32 = COL_X + 20.0;
pub const TITLE_DOWN: f32 = 84.0;

/// The pane's layers at `y` (its top as it slides in), each at opacity `a`.
pub fn layers(fonts: &Fonts, home: &Home, view: &View, y: f32, a: f32) -> Vec<Layer> {
    let mut pane = Layer {
        alpha: a,
        ..Layer::new()
    };
    pane.shapes.push(shadow(
        [PANE_X, y, PANE_W, PANE_H],
        R_PANE,
        40.0,
        16.0,
        grey(0.0, 0.35),
    ));
    pane.shapes
        .push(glass(PANE_X, y, PANE_W, PANE_H, R_PANE, 0.0, TINT));
    text(
        &mut pane,
        fonts,
        Face::Title,
        "Settings",
        TITLE_X,
        y + TITLE_DOWN,
        WHITE,
    );
    contents(fonts, home, view, y - PANE_Y, pane, 1.0, 1.0)
}

/// What `l` holds past its first `from` shapes and glyphs, at `k` of its ink.
fn inked(l: &mut Layer, from: (usize, usize), k: f32) {
    for s in &mut l.shapes[from.0..] {
        s.opacity *= k;
    }
    for g in &mut l.glyphs[from.1..] {
        g.color = scale(g.color, k);
    }
}

/// What is on the pane, `dy` below its place in Settings' own: the column at `column` of its
/// ink, the rows with their title and the line under them at `rows`. Drawn onto `pane` (its
/// glass and its title in it already) and in layers of their own over it. A wizard's part on
/// the TV shows the same on the wizard's pane (`super::wizard`).
pub fn contents(
    fonts: &Fonts,
    home: &Home,
    view: &View,
    dy: f32,
    mut pane: Layer,
    column: f32,
    rows_in: f32,
) -> Vec<Layer> {
    let y = PANE_Y + dy;
    let a = pane.alpha * rows_in;
    let s = &home.settings;
    let live = home.frost_now();
    let rows = s.rows(live);
    let sections = s.sections();
    let springs = &view.set;
    let side = springs.side.value.clamp(0.0, 1.0);

    // the rows' title, the column and the line under the rows. A wizard's part on the TV:
    // the wizard's steps as the column (this one chosen, the rows focused), the part's name
    // over its rows
    let scope = s.scope;
    let from = (pane.shapes.len(), pane.glyphs.len());
    let sections: Vec<crate::settings::Section> = match scope {
        Some(_) => crate::wizard::TV_STEPS
            .iter()
            .map(|n| crate::settings::Section {
                name: (*n).to_string(),
                active: 0,
                inactive: 0,
            })
            .collect(),
        None => sections,
    };
    let chosen_at = scope.map_or(s.section, |sc| sc.part.index());
    if let Some(name) = scope
        .map(|sc| sc.part.name().to_string())
        .or_else(|| s.backup.title())
        .or_else(|| sections.get(s.section).map(|sec| sec.name.clone()))
    {
        fitted(
            &mut pane,
            fonts,
            Face::Title,
            &name,
            LIST_X + 20.0,
            y + TITLE_DOWN,
            LIST_W - 40.0,
            WHITE,
        );
    }
    inked(&mut pane, from, rows_in);
    let from = (pane.shapes.len(), pane.glyphs.len());
    let col_scroll = springs.col_scroll.value;
    let item_y = |i: f32| COL_TOP + dy + (i - col_scroll) * COL_PITCH;
    // the chosen section: a faint capsule; the lens over it while the column has the focus
    let chosen = item_y(chosen_at as f32);
    pane.shapes.push(
        Shape::new(Kind::Fill, COL_X, chosen, COL_W, COL_ITEM, COL_ITEM * 0.5)
            .color(grey(1.0, 0.10 * side)),
    );
    if side < 0.99 {
        let ly = item_y(springs.col_lens.value);
        pane.shapes.push(shadow(
            [COL_X, ly, COL_W, COL_ITEM],
            COL_ITEM * 0.5,
            14.0,
            4.0,
            grey(0.0, 0.25 * (1.0 - side)),
        ));
        pane.shapes.push(
            glass(COL_X, ly, COL_W, COL_ITEM, COL_ITEM * 0.5, 1.0 - side, LENS).opacity(1.0 - side),
        );
    }
    for (i, sec) in sections.iter().enumerate() {
        let iy = item_y(i as f32);
        if iy < COL_TOP + dy - 1.0 || iy + COL_ITEM > COL_BOTTOM + dy + 1.0 {
            continue;
        }
        let ink = if scope.is_some_and(|sc| i <= sc.part.index())
            || (scope.is_none() && (sec.active > 0 || sec.name == media::SECTION))
        {
            WHITE
        } else {
            grey(1.0, 0.55)
        };
        let base = iy + COL_ITEM * 0.5 + 9.0;
        let count = if sec.active > 0 {
            sec.active.to_string()
        } else {
            String::new()
        };
        let cw = right_aligned(
            &mut pane,
            fonts,
            Face::Small,
            &count,
            COL_X + COL_W - 26.0,
            base - 1.0,
            grey(1.0, 0.6),
        );
        fitted(
            &mut pane,
            fonts,
            Face::Label,
            &sec.name,
            COL_X + 26.0,
            base,
            COL_W - 52.0 - cw - 12.0,
            ink,
        );
    }
    inked(&mut pane, from, column);
    let from = (pane.shapes.len(), pane.glyphs.len());
    let on_bar = home.on_bar(ListId::SetRows) || home.on_bar(ListId::SetPopup);
    let note = match s.pane {
        Pane::Rows if on_bar => BAR_NOTE.to_string(),
        Pane::Rows => s.note(&rows),
        Pane::Sections => {
            "Up and Down choose a section, Right shows its settings, Back returns to Home"
                .to_string()
        }
    };
    // one line; a longer one in smaller type on two
    let room = LIST_W - 40.0;
    if fonts.measure(Face::Body, &note) <= room {
        text(
            &mut pane,
            fonts,
            Face::Body,
            &note,
            LIST_X + 20.0,
            y + PANE_H - 34.0,
            grey(1.0, 0.72),
        );
    } else {
        let lines = fonts.wrap(Face::Small, &note, room, 2);
        let first = if lines.len() > 1 { 48.0 } else { 34.0 };
        for (i, l) in lines.iter().enumerate() {
            text(
                &mut pane,
                fonts,
                Face::Small,
                l,
                LIST_X + 20.0,
                y + PANE_H - first + i as f32 * 28.0,
                grey(1.0, 0.72),
            );
        }
    }

    inked(&mut pane, from, rows_in);

    // the scroll bars: the column's, and the rows' own unless a list, an editor or a keyboard
    // is over them
    let from = pane.shapes.len();
    let sections = column_extent(sections.len());
    bar(
        &mut pane.shapes,
        COL_BAR.down(dy),
        &sections,
        col_scroll,
        0.0,
    );
    for s in &mut pane.shapes[from..] {
        s.opacity *= COL_BAR_INK * column;
    }
    let lit = view.bar(ListId::SetRows);
    let over = [springs.popup.value, springs.ed.value, springs.kb.value]
        .into_iter()
        .fold(0.0, f32::max)
        .clamp(0.0, 1.0);
    if over < 0.99 {
        let from = pane.shapes.len();
        let e = extent(&rows);
        bar(
            &mut pane.shapes,
            BAR.down(dy),
            &e,
            springs.scroll.value,
            lit,
        );
        for s in &mut pane.shapes[from..] {
            s.opacity *= (1.0 - over) * rows_in;
        }
    }

    // the rows, scrolling: faded out under the titles' band and above the line; nearly gone
    // under a source's editor, so nothing of them reads through its glass
    let mut list = Layer {
        alpha: a * (1.0 - 0.88 * view.set.ed.value.clamp(0.0, 1.0)),
        fade: Some((LIST_TOP + dy - 6.0, LIST_TOP + dy + 14.0)),
        ..Layer::new()
    };
    let scroll = springs.scroll.value;
    let (tops, _) = tops(&rows);
    let top_of = |t: f32| LIST_TOP + dy + t - scroll;
    // the bottom's fade: whole above the edge, gone a row below it
    let fade_at =
        |bottom: f32| (1.0 - (bottom - LIST_BOTTOM - dy) / (ROW_PITCH * 0.5)).clamp(0.0, 1.0);
    let mut controls: Vec<Shape> = Vec::new();
    let mut lens_x = LIST_X;
    for (r, t) in rows.iter().zip(&tops) {
        let ry = top_of(*t);
        let rh = height(r);
        if ry + rh < LIST_TOP + dy - 20.0 || ry > LIST_BOTTOM + dy + ROW_PITCH {
            continue;
        }
        let f = fade_at(ry + rh);
        if f <= 0.0 {
            continue;
        }
        match r.kind {
            RowKind::Heading => {
                let ink = if r.label == "Inactive" {
                    grey(1.0, 0.62)
                } else {
                    WHITE
                };
                text(
                    &mut list,
                    fonts,
                    Face::Heading,
                    &r.label,
                    LIST_X + 8.0,
                    ry + 44.0,
                    scale(ink, f),
                );
            }
            RowKind::Category => {
                text(
                    &mut list,
                    fonts,
                    Face::Label,
                    &r.label,
                    LIST_X + 10.0,
                    ry + 34.0,
                    grey(1.0, 0.88 * f),
                );
            }
            RowKind::Group => {
                let w = text(
                    &mut list,
                    fonts,
                    Face::Small,
                    &r.label,
                    LIST_X + 28.0,
                    ry + 32.0,
                    grey(1.0, 0.62 * f),
                );
                if !r.detail.is_empty() {
                    fitted(
                        &mut list,
                        fonts,
                        Face::Small,
                        &r.detail,
                        LIST_X + 28.0 + w + 12.0,
                        ry + 32.0,
                        LIST_W - w - 60.0,
                        grey(1.0, 0.45 * f),
                    );
                }
            }
            RowKind::Warn | RowKind::Info => {
                let ink = if r.kind == RowKind::Warn {
                    WARN
                } else {
                    grey(1.0, 0.62)
                };
                fitted(
                    &mut list,
                    fonts,
                    Face::Small,
                    &r.label,
                    LIST_X + 28.0,
                    ry + 32.0,
                    LINE_W,
                    scale(ink, f),
                );
            }
            RowKind::Setting | RowKind::Auto | RowKind::Old => {
                let x = LIST_X + if r.indent { INDENT } else { 0.0 };
                let w = LIST_X + LIST_W - x;
                let cy = ry + 3.0 + ROW_H * 0.5;
                let focused = s.pane == Pane::Rows && rows.get(s.row).is_some_and(|x| x.id == r.id);
                if focused {
                    lens_x = x;
                }
                let fill = if r.kind == RowKind::Old { 0.035 } else { 0.07 };
                list.shapes.push(
                    Shape::new(Kind::Fill, x, ry + 3.0, w, ROW_H, ROW_H * 0.5)
                        .color(grey(1.0, fill * f)),
                );
                let ink_a = if r.dim { 0.48 } else { 1.0 } * f;
                let right = x + w - 26.0;
                let base = cy + 9.0;
                let used = match r.control {
                    Control::Switch(on) => {
                        switch(&mut controls, on, right, cy, ink_a);
                        SWITCH_W
                    }
                    Control::SwitchState { on, warn } => {
                        switch(&mut controls, on, right, cy, ink_a);
                        let ink = if warn { WARN } else { grey(1.0, 0.86) };
                        let vw = right_aligned(
                            &mut list,
                            fonts,
                            Face::Label,
                            &r.value,
                            right - SWITCH_W - 20.0,
                            base,
                            scale(ink, ink_a),
                        );
                        SWITCH_W + 20.0 + vw
                    }
                    Control::Slider(done) => {
                        let adjusting = focused && s.adjust;
                        // adjusted: its value in full ink
                        let value_a = if adjusting { 1.0 } else { 0.8 };
                        let vw = right_aligned(
                            &mut list,
                            fonts,
                            Face::Label,
                            &r.value,
                            right,
                            base,
                            grey(1.0, value_a * ink_a),
                        );
                        let tw = 260.0;
                        let tx = right - vw.max(70.0) - 28.0 - tw;
                        slider(&mut controls, done, tx, tw, cy, ink_a, adjusting);
                        right - tx
                    }
                    Control::Level { at, full } => {
                        let adjusting = focused && s.adjust;
                        let value_a = if adjusting { 1.0 } else { 0.8 };
                        let mut number = |s: &str, right: f32, a: f32| {
                            let ink = grey(1.0, a * ink_a);
                            right_aligned(&mut list, fonts, Face::Label, s, right, base, ink)
                        };
                        // (the room of the largest, so the track stays as the sizes change)
                        let room = fonts.measure(Face::Label, "16384 MB");
                        number(&r.value, right, value_a);
                        let tx = right - room - 28.0 - LEVEL_W;
                        level(&mut controls, (at, full), tx, cy, ink_a, adjusting);
                        let vw = number(&r.detail, tx - 28.0, 0.8);
                        right - tx + 28.0 + vw
                    }
                    Control::State(dot) => {
                        let vw = right_aligned(
                            &mut list,
                            fonts,
                            Face::Label,
                            &r.value,
                            right,
                            base,
                            grey(1.0, 0.86 * ink_a),
                        );
                        let dx = right - vw - 26.0;
                        controls.push(
                            Shape::new(Kind::Fill, dx, cy - 7.0, 14.0, 14.0, 7.0)
                                .color(scale(dot_color(dot), ink_a)),
                        );
                        let mut used = vw + 26.0;
                        if !r.detail.is_empty() {
                            let dw = right_aligned(
                                &mut list,
                                fonts,
                                Face::Small,
                                &r.detail,
                                dx - 20.0,
                                base - 1.0,
                                grey(1.0, 0.55 * ink_a),
                            );
                            used += 20.0 + dw;
                        }
                        used
                    }
                    Control::Text | Control::Opens | Control::Sure | Control::None => {
                        let a = if r.control == Control::Opens {
                            0.86
                        } else {
                            0.66
                        };
                        let value = fonts.fit(Face::Label, &r.value, w * 0.45);
                        right_aligned(
                            &mut list,
                            fonts,
                            Face::Label,
                            &value,
                            right,
                            base,
                            grey(1.0, a * ink_a),
                        )
                    }
                };
                let ink = if r.control == Control::Sure {
                    WARN
                } else {
                    grey(1.0, 1.0)
                };
                fitted(
                    &mut list,
                    fonts,
                    Face::Label,
                    &r.label,
                    x + 28.0,
                    base,
                    w - 28.0 - 26.0 - used - 28.0,
                    scale(ink, ink_a),
                );
            }
        }
    }
    if side * (1.0 - lit) > 0.01 && rows.iter().any(Row::focusable) {
        let ly = top_of(springs.row_lens.value) + 3.0;
        let lw = LIST_X + LIST_W - lens_x;
        // the focused row is always whole (the scroll keeps it so): its lens fades only while
        // the rows' scroll bar has the focus
        let la = side * (1.0 - lit);
        list.shapes.push(shadow(
            [lens_x, ly, lw, ROW_H],
            ROW_H * 0.5,
            14.0,
            4.0,
            grey(0.0, 0.25 * la),
        ));
        list.shapes
            .push(glass(lens_x, ly, lw, ROW_H, ROW_H * 0.5, la, LENS).opacity(la));
    }
    list.shapes.extend(controls);
    let mut out = vec![pane, list];
    out.extend(popup(fonts, home, view, &rows, dy, a));
    out.extend(editor(fonts, home, view, dy, a));
    out.extend(hook_dialog(fonts, home, view, dy, a));
    out.extend(keyboard(fonts, home, view, dy, a));
    out
}

/// A list open over the rows, beside the focused row.
fn popup(fonts: &Fonts, home: &Home, view: &View, rows: &[Row], dy: f32, a: f32) -> Option<Layer> {
    let t = view.set.popup.value;
    let list = home.settings.popup_list()?;
    if t <= 0.01 {
        return None;
    }
    let springs = &view.set;
    let n = list.items.len();
    let shown = n.min(POP_MAX);
    let h = POP_HEAD + shown as f32 * POP_ITEM + 2.0 * POP_PAD;
    let (tops, _) = tops(rows);
    let row_y =
        LIST_TOP + dy + tops.get(home.settings.row).copied().unwrap_or(0.0) - springs.scroll.value;
    let x = LIST_X + LIST_W - POP_W - 12.0;
    let below = row_y + ROW_PITCH + 6.0;
    let mut y = if below + h <= PANE_Y + dy + PANE_H - 16.0 {
        below
    } else {
        row_y - h - 6.0
    };
    y = y.max(PANE_Y + dy + 16.0) + 8.0 * (1.0 - t);
    let mut l = Layer {
        alpha: a * t,
        ..Layer::new()
    };
    l.shapes
        .push(shadow([x, y, POP_W, h], 36.0, 34.0, 16.0, grey(0.0, 0.45)));
    l.shapes
        .push(glass(x, y, POP_W, h, 36.0, 0.0, [0.10, 0.11, 0.14, 0.55]));
    fitted(
        &mut l,
        fonts,
        Face::Small,
        &list.title,
        x + 30.0,
        y + 36.0,
        POP_W - 60.0,
        grey(1.0, 0.62),
    );
    let first = springs.pop_scroll.value;
    let item_y = |i: f32| y + POP_HEAD + POP_PAD + (i - first) * POP_ITEM;
    let ink_a = if list.dim { 0.5 } else { 1.0 };
    // the lens on what OK acts on only (a pick list's "Loading…" has none)
    // and none while the list's scroll bar has the focus
    let lit = view.bar(ListId::SetPopup);
    let ly = item_y(springs.pop_lens.value);
    if lit < 0.99
        && list
            .items
            .get(list.focus)
            .is_some_and(|i| i.kind == ItemKind::Choice)
    {
        l.shapes.push(
            glass(
                x + POP_PAD,
                ly,
                POP_W - 2.0 * POP_PAD,
                POP_ITEM,
                POP_ITEM * 0.5,
                1.0 - lit,
                LENS,
            )
            .opacity(1.0 - lit),
        );
    }
    let mut controls = Vec::new();
    for (i, item) in list.items.iter().enumerate() {
        let iy = item_y(i as f32);
        let top = y + POP_HEAD + POP_PAD;
        if iy < top - 0.5 || iy + POP_ITEM > top + shown as f32 * POP_ITEM + 0.5 {
            continue;
        }
        let cy = iy + POP_ITEM * 0.5;
        if list.switches {
            switch(
                &mut controls,
                item.on,
                x + POP_W - POP_PAD - 20.0,
                cy,
                ink_a,
            );
        } else if item.on {
            // the choice held: a dot before it
            controls.push(
                Shape::new(Kind::Fill, x + 30.0, cy - 6.0, 12.0, 12.0, 6.0).color(grey(1.0, ink_a)),
            );
        }
        let ink = match item.kind {
            ItemKind::Choice => grey(1.0, ink_a),
            ItemKind::Note => grey(1.0, 0.62 * ink_a),
            ItemKind::Warn => WARN,
        };
        fitted(
            &mut l,
            fonts,
            Face::Body,
            &item.label,
            x + 58.0,
            cy + 9.0,
            POP_WORDS - if list.switches { SWITCH_W + 20.0 } else { 0.0 },
            ink,
        );
    }
    l.shapes.extend(controls);
    let top = y + POP_HEAD + POP_PAD;
    let place = Place::rim(
        x + POP_W,
        POP_PAD,
        top + 4.0,
        top + shown as f32 * POP_ITEM - 26.0,
    );
    bar(&mut l.shapes, place, &popup_extent(&list), first, lit);
    Some(l)
}
