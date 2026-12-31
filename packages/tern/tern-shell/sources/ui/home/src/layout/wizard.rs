// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The first-start wizard's own steps, on the 1080p frame (docs/ui/design.md, "The setup
//! wizard"): one large glass pane over Home (which fades out beneath it, its bar too), its
//! title at the top left, the step's words under it, the step's buttons as capsules with the
//! lens gliding over them (as the editor's). The phone's step draws the setup page's QR code
//! dark on a white square (its quiet zone included, whatever the UI's theme: a reader needs
//! the contrast), each module a whole number of pixels, a dark run of a row one quad: a few
//! hundred quads in one draw, no texture. The new SSH password's step shows Settings'
//! keyboard panel. Its parts on the TV are Settings' column and rows (`settings_pane`) on the
//! same pane: the pane stands still from step to step, only what is on it changes. The
//! phone's step also shows alone (WireGuard's config, from Settings): the same code, address
//! and time left, then what to do on the page and that one section's result.

use std::time::Duration;

use tern_api::setup::{QUIET_ZONE, QrMatrix, Section, SetupSession};

use crate::home::Home;
use crate::scene::{Kind, Layer, Shape, VIEW_H, VIEW_W};
use crate::text::{Face, Fonts};
use crate::view::View;
use crate::wizard::{self, Button, Mark, Session, Step};

use super::settings_pane::{self, WARN, fitted, keyboard_panel, keyboard_size, right_aligned};
use super::{LENS, MARGIN, R_PANE, TINT, WHITE, glass, grey, scale, shadow, text};

/// The pane.
pub const PANE_X: f32 = MARGIN;
pub const PANE_Y: f32 = 80.0;
pub const PANE_W: f32 = VIEW_W - 2.0 * MARGIN;
pub const PANE_H: f32 = 920.0;
/// The content's left edge and its width for words.
const X0: f32 = PANE_X + 80.0;
const WORDS_W: f32 = 1100.0;
/// The title's baseline.
const TITLE_Y: f32 = PANE_Y + 110.0;
/// The first line under the title.
const BODY_TOP: f32 = PANE_Y + 210.0;
const LINE: f32 = 40.0;
/// The buttons: a capsule's height (with a line under its word: taller), the gap, the width.
const BUTTON_H: f32 = 64.0;
const BUTTON_TALL: f32 = 96.0;
const BUTTON_GAP: f32 = 14.0;
const BUTTON_W: f32 = 820.0;

/// The QR code's white square at most, and where it sits on the phone's step.
pub const QR_MAX: f32 = 560.0;
const QR_X: f32 = X0;
const QR_Y: f32 = PANE_Y + 170.0;
/// The phone's step's right column.
const RIGHT_X: f32 = QR_X + QR_MAX + 72.0;
const RIGHT_W: f32 = PANE_X + PANE_W - 72.0 - RIGHT_X;
/// The phone's buttons, side by side under its right column.
const PHONE_BUTTON_W: f32 = 300.0;
const PHONE_BUTTONS_Y: f32 = PANE_Y + PANE_H - 64.0 - BUTTON_H;

/// Under the code: a heading, then the page's sections a row each, their results in a
/// column at `SECTION_WORDS`. As many rows as [`Section::ALL`] has fit above the buttons.
const SECTIONS_TOP: f32 = PANE_Y + 500.0;
const SECTION_PITCH: f32 = 32.0;
const SECTION_WORDS: f32 = 250.0;
const _: () = assert!(
    SECTIONS_TOP + 36.0 + Section::ALL.len() as f32 * SECTION_PITCH <= PHONE_BUTTONS_Y,
    "the page's sections run into the buttons"
);
/// The phone's screen alone: what to do on the page, and the way without a phone.
const ALONE: &str = "Choose the config from your VPN provider (a file ending in .conf) or paste \
                     its text, then Save and connect.";
const ALONE_SSH: &str = "Or over SSH: tern-wireguard import my-vpn.conf";

/// A dark module's ink, and the light's.
const DARK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const LIGHT: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

/// A mark's dot colour.
fn mark_color(m: Mark) -> [f32; 4] {
    match m {
        Mark::Waiting => grey(1.0, 0.30),
        Mark::Ok => [0.20, 0.72, 0.42, 1.0],
        Mark::Warn => [0.96, 0.68, 0.24, 1.0],
        Mark::Failed => [0.94, 0.34, 0.32, 1.0],
    }
}

/// The QR code's module size in whole pixels for a code of `size` modules, its quiet zone
/// round it, in at most `max` pixels.
pub fn module_px(size: u16, max: f32) -> f32 {
    let across = f32::from(size) + 2.0 * QUIET_ZONE as f32;
    (max / across).floor().max(1.0)
}

/// The QR code as quads: the white square (its quiet zone included) with its top left at
/// `(x, y)`, then one dark quad per run of dark modules in a row; the square's side.
pub fn qr_shapes(qr: &QrMatrix, x: f32, y: f32, max: f32) -> (Vec<Shape>, f32) {
    let m = module_px(qr.size, max);
    let size = usize::from(qr.size);
    let side = (size + 2 * QUIET_ZONE) as f32 * m;
    let (x, y) = (x.round(), y.round());
    let mut out = vec![Shape::new(Kind::Fill, x, y, side, side, (m * 2.0).min(24.0)).color(LIGHT)];
    let origin = QUIET_ZONE as f32 * m;
    for row in 0..size {
        let mut col = 0;
        while col < size {
            if !qr.dark(col, row) {
                col += 1;
                continue;
            }
            let start = col;
            while col < size && qr.dark(col, row) {
                col += 1;
            }
            out.push(
                Shape::new(
                    Kind::Fill,
                    x + origin + start as f32 * m,
                    y + origin + row as f32 * m,
                    (col - start) as f32 * m,
                    m,
                    0.0,
                )
                .color(DARK),
            );
        }
    }
    (out, side)
}

/// The step's title.
fn title(home: &Home, w: &wizard::Wizard) -> &'static str {
    if w.only.is_some() {
        return if home.settings.wireguard.has_config() {
            "Replace the WireGuard config"
        } else {
            "Add a WireGuard config"
        };
    }
    match w.step {
        Step::Welcome => "Welcome to Tern",
        Step::Choice => "How would you like to set up Tern?",
        Step::Phone => "Set up from your phone",
        Step::Tv(_) => "Set up Tern",
        Step::Ssh => "SSH",
        Step::SshChange => "The box's password",
        Step::Password => "A new SSH password",
        Step::Summary => "Ready",
    }
}

/// The step's words under its title, as paragraphs.
fn body(home: &Home, step: Step) -> Vec<String> {
    match step {
        Step::Welcome => vec![
            "Tern plays the films and shows on your network's shares. A few things to set \
             first: where your media is, the key Tern uses to fetch titles and pictures \
             (TMDB), Radarr and Sonarr if you use them, and SSH."
                .to_string(),
            "Every part can be skipped and set later in Settings.".to_string(),
        ],
        Step::Choice => vec![
            "Keys and addresses are long to type with a remote: a phone or a computer on the \
             same network is quicker."
                .to_string(),
        ],
        Step::Ssh => {
            let mut v = vec![crate::ssh::ABOUT.to_string()];
            if let Some(s) = home.settings.ssh.status {
                v.push(format!("SSH is {} now.", if s.on { "on" } else { "off" }));
            }
            v
        }
        Step::SshChange => vec![crate::ssh::CHANGE_ASK.to_string()],
        Step::Password => {
            vec!["The login stays root. Type the new password, then type it again.".to_string()]
        }
        Step::Summary => vec![
            "Anything skipped can be set later in Settings. Finish, and Tern shows Home."
                .to_string(),
        ],
        Step::Phone | Step::Tv(_) => Vec::new(),
    }
}

/// Paragraphs wrapped from `top`: the y after them.
fn paragraphs(l: &mut Layer, fonts: &Fonts, ps: &[String], top: f32, ink: [f32; 4]) -> f32 {
    let mut y = top;
    for p in ps {
        for line in fonts.wrap(Face::Body, p, WORDS_W, 4) {
            text(l, fonts, Face::Body, &line, X0, y, ink);
            y += LINE;
        }
        y += 14.0;
    }
    y
}

/// The buttons as a column from `top`, the lens at `lens` (the springs' index); dimmed while
/// an answer is awaited.
fn button_column(l: &mut Layer, fonts: &Fonts, buttons: &[Button], top: f32, lens: f32, dim: bool) {
    let tall = buttons.iter().any(|b| !b.detail().is_empty());
    let h = if tall { BUTTON_TALL } else { BUTTON_H };
    let ink_a = if dim { 0.45 } else { 1.0 };
    for (i, b) in buttons.iter().enumerate() {
        let by = top + i as f32 * (h + BUTTON_GAP);
        let fill = if b.primary() { 0.16 } else { 0.07 };
        l.shapes
            .push(Shape::new(Kind::Fill, X0, by, BUTTON_W, h, h * 0.5).color(grey(1.0, fill)));
        let detail = b.detail();
        let base = if detail.is_empty() {
            by + h * 0.5 + 9.0
        } else {
            by + 42.0
        };
        text(
            l,
            fonts,
            Face::Label,
            b.word(),
            X0 + 36.0,
            base,
            grey(1.0, ink_a),
        );
        if !detail.is_empty() {
            fitted(
                l,
                fonts,
                Face::Small,
                detail,
                X0 + 36.0,
                by + 74.0,
                BUTTON_W - 72.0,
                grey(1.0, 0.62 * ink_a),
            );
        }
    }
    if !buttons.is_empty() {
        let ly = top + lens * (h + BUTTON_GAP);
        lens_at(l, X0, ly, BUTTON_W, h);
    }
}

/// The lens over a capsule.
fn lens_at(l: &mut Layer, x: f32, y: f32, w: f32, h: f32) {
    l.shapes
        .push(shadow([x, y, w, h], h * 0.5, 14.0, 4.0, grey(0.0, 0.25)));
    l.shapes.push(glass(x, y, w, h, h * 0.5, 1.0, LENS));
}

/// The phone's step: the QR code, the address and its code, the time left, each section as
/// the phone saved it, its buttons side by side.
fn phone(
    l: &mut Layer,
    qr: &mut Layer,
    fonts: &Fonts,
    view: &View,
    w: &wizard::Wizard,
    now: Duration,
) {
    let now_left = w.left(now);
    match &w.session {
        Session::Open { session, .. } => {
            qr_and_words(l, qr, fonts, session, now_left);
        }
        Session::None | Session::Starting(_) => {
            placeholder(l, fonts, "Opening the setup page\u{2026}", grey(1.0, 0.72));
        }
        Session::Closed(why) => placeholder(l, fonts, why, WARN),
    }
    match w.only {
        Some(s) => alone(l, fonts, w, s),
        None => {
            // the sections, as the phone saves them
            text(
                l,
                fonts,
                Face::Heading,
                "From the phone",
                RIGHT_X,
                SECTIONS_TOP,
                WHITE,
            );
            for (i, s) in Section::ALL.iter().enumerate() {
                let cy = SECTIONS_TOP + 36.0 + i as f32 * SECTION_PITCH;
                section(l, fonts, w, *s, cy);
            }
        }
    }
    // the buttons, side by side
    let buttons = w.buttons();
    let n = buttons.len() as f32;
    let gap = 16.0;
    let bw = ((RIGHT_W - (n - 1.0) * gap) / n).min(PHONE_BUTTON_W + 80.0);
    for (i, b) in buttons.iter().enumerate() {
        let bx = RIGHT_X + i as f32 * (bw + gap);
        let fill = if b.primary() { 0.16 } else { 0.07 };
        l.shapes.push(
            Shape::new(
                Kind::Fill,
                bx,
                PHONE_BUTTONS_Y,
                bw,
                BUTTON_H,
                BUTTON_H * 0.5,
            )
            .color(grey(1.0, fill)),
        );
        let word = fonts.fit(Face::Label, b.word(), bw - 40.0);
        let ww = fonts.measure(Face::Label, &word);
        text(
            l,
            fonts,
            Face::Label,
            &word,
            (bx + (bw - ww) * 0.5).round(),
            PHONE_BUTTONS_Y + BUTTON_H * 0.5 + 9.0,
            WHITE,
        );
    }
    if !buttons.is_empty() {
        let lx = RIGHT_X + view.wiz.lens.value * (bw + gap);
        lens_at(l, lx, PHONE_BUTTONS_Y, bw, BUTTON_H);
    }
}

/// A section of the page and how its save went, centred on `cy`.
fn section(l: &mut Layer, fonts: &Fonts, w: &wizard::Wizard, s: Section, cy: f32) {
    let result = w.phone.iter().find(|(x, _)| *x == s).map(|(_, r)| r);
    let (mark, words) = wizard::section_words(s, result);
    l.shapes.push(
        Shape::new(Kind::Fill, RIGHT_X + 2.0, cy - 7.0, 14.0, 14.0, 7.0).color(mark_color(mark)),
    );
    text(
        l,
        fonts,
        Face::Label,
        wizard::section_name(s),
        RIGHT_X + 34.0,
        cy + 9.0,
        WHITE,
    );
    let ink = match mark {
        Mark::Waiting => grey(1.0, 0.50),
        Mark::Ok => grey(1.0, 0.86),
        Mark::Warn | Mark::Failed => WARN,
    };
    fitted(
        l,
        fonts,
        Face::Body,
        &words,
        RIGHT_X + SECTION_WORDS,
        cy + 9.0,
        RIGHT_W - SECTION_WORDS,
        ink,
    );
}

/// The phone's screen alone, under the code: what to do on the page, how the section's save
/// went, and that it can be done over SSH too.
fn alone(l: &mut Layer, fonts: &Fonts, w: &wizard::Wizard, s: Section) {
    text(
        l,
        fonts,
        Face::Heading,
        "On the page, under WireGuard VPN",
        RIGHT_X,
        SECTIONS_TOP,
        WHITE,
    );
    let mut y = SECTIONS_TOP + 44.0;
    for line in fonts.wrap(Face::Body, ALONE, RIGHT_W, 2) {
        text(l, fonts, Face::Body, &line, RIGHT_X, y, grey(1.0, 0.86));
        y += LINE;
    }
    section(l, fonts, w, s, SECTIONS_TOP + 152.0);
    let result = w.phone.iter().find(|(x, _)| *x == s).map(|(_, r)| r);
    let last = match wizard::section_words(s, result).0 {
        // the state is on the rows: this screen doesn't follow it
        Mark::Ok => "Done shows in Settings whether it is connected.",
        Mark::Waiting | Mark::Warn | Mark::Failed => ALONE_SSH,
    };
    fitted(
        l,
        fonts,
        Face::Small,
        last,
        RIGHT_X,
        SECTIONS_TOP + 216.0,
        RIGHT_W,
        grey(1.0, 0.62),
    );
}

/// Words where the QR code goes, while there is none.
fn placeholder(l: &mut Layer, fonts: &Fonts, words: &str, ink: [f32; 4]) {
    l.shapes
        .push(Shape::new(Kind::Fill, QR_X, QR_Y, QR_MAX, QR_MAX, 24.0).color(grey(0.0, 0.22)));
    for (i, line) in fonts
        .wrap(Face::Body, words, QR_MAX - 80.0, 4)
        .iter()
        .enumerate()
    {
        text(
            l,
            fonts,
            Face::Body,
            line,
            QR_X + 40.0,
            QR_Y + QR_MAX * 0.5 - 20.0 + i as f32 * LINE,
            ink,
        );
    }
}

/// The open session: its QR code (on its own layer), the address, the code, the time left.
fn qr_and_words(
    l: &mut Layer,
    qr: &mut Layer,
    fonts: &Fonts,
    session: &SetupSession,
    left: Option<Duration>,
) {
    let (shapes, side) = qr_shapes(&session.qr, QR_X, QR_Y, QR_MAX);
    // centred in its room
    let off = ((QR_MAX - side) * 0.5).round();
    qr.shapes.extend(shapes.into_iter().map(|mut s| {
        s.x += off;
        s.y += off;
        s
    }));
    let mut y = QR_Y + 34.0;
    text(
        l,
        fonts,
        Face::Heading,
        "Scan the code with your phone's camera",
        RIGHT_X,
        y,
        WHITE,
    );
    y += 48.0;
    text(
        l,
        fonts,
        Face::Body,
        "or open this address on a phone or computer on the same network:",
        RIGHT_X,
        y,
        grey(1.0, 0.72),
    );
    y += 42.0;
    fitted(
        l,
        fonts,
        Face::Body,
        &session.url,
        RIGHT_X,
        y,
        RIGHT_W,
        WHITE,
    );
    y += 70.0;
    text(
        l,
        fonts,
        Face::Body,
        "The page asks for this code:",
        RIGHT_X,
        y,
        grey(1.0, 0.72),
    );
    // the code in two groups of three, large
    let code = spaced(&session.code);
    let cw = text(l, fonts, Face::Title, &code, RIGHT_X, y + 70.0, WHITE);
    if let Some(left) = left {
        text(
            l,
            fonts,
            Face::Body,
            &wizard::left_words(left),
            RIGHT_X + cw + 48.0,
            y + 66.0,
            grey(1.0, 0.62),
        );
    }
}

/// A code in groups of three ("482 916").
fn spaced(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    chars
        .chunks(3)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The summary's lines, the warning, then Finish.
fn summary(l: &mut Layer, fonts: &Fonts, home: &Home, top: f32) -> f32 {
    let ssh = home.settings.ssh.status;
    let lines = wizard::summary(&home.settings, ssh);
    let mut y = top + 10.0;
    for line in &lines {
        text(l, fonts, Face::Label, line.label, X0, y, grey(1.0, 0.72));
        fitted(
            l,
            fonts,
            Face::Label,
            &line.value,
            X0 + 280.0,
            y,
            WORDS_W - 280.0,
            if line.set { WHITE } else { grey(1.0, 0.55) },
        );
        y += 46.0;
    }
    if ssh.is_some_and(|s| s.warn()) {
        y += 6.0;
        for w in fonts.wrap(Face::Body, crate::ssh::WARN, WORDS_W, 2) {
            text(l, fonts, Face::Body, &w, X0, y, WARN);
            y += LINE;
        }
        text(
            l,
            fonts,
            Face::Small,
            "Settings > Network > Change SSH password",
            X0,
            y,
            grey(1.0, 0.62),
        );
        y += LINE;
    }
    y
}

/// The wizard's layers over Home, at opacity `a`: its scrim, its pane, and what the step
/// shows on it.
pub fn layers(fonts: &Fonts, home: &Home, view: &View, now: Duration, a: f32) -> Vec<Layer> {
    let Some(w) = home.wizard.as_ref() else {
        return Vec::new();
    };
    let mut scrim = Layer {
        alpha: a,
        ..Layer::new()
    };
    scrim
        .shapes
        .push(Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, VIEW_H, 0.0).color(grey(0.0, 0.55)));
    let mut pane = Layer {
        alpha: a,
        ..Layer::new()
    };
    pane.shapes.push(shadow(
        [PANE_X, PANE_Y, PANE_W, PANE_H],
        R_PANE,
        40.0,
        16.0,
        grey(0.0, 0.35),
    ));
    pane.shapes
        .push(glass(PANE_X, PANE_Y, PANE_W, PANE_H, R_PANE, 0.0, TINT));
    // the step's content fades in; what the step before showed is gone at once
    let t = view.wiz.step_in.value.clamp(0.0, 1.0);
    let on_tv = w.on_tv();
    fitted(
        &mut pane,
        fonts,
        Face::Title,
        title(home, w),
        if on_tv { settings_pane::TITLE_X } else { X0 },
        TITLE_Y,
        PANE_W - 160.0,
        WHITE,
    );
    if on_tv {
        // Settings' column and rows, the titles on this pane's line
        let dy = TITLE_Y - settings_pane::TITLE_DOWN - settings_pane::PANE_Y;
        let column = view.wiz.parts.value.clamp(0.0, 1.0);
        let mut out = vec![scrim];
        out.extend(settings_pane::contents(
            fonts, home, view, dy, pane, column, t,
        ));
        return out;
    }
    let mut content = Layer {
        alpha: a * t,
        ..Layer::new()
    };
    let mut qr = Layer {
        alpha: a * t,
        ..Layer::new()
    };
    match w.step {
        Step::Phone => phone(&mut content, &mut qr, fonts, view, w, now),
        Step::Password => {
            let y = paragraphs(
                &mut content,
                fonts,
                &body(home, w.step),
                BODY_TOP,
                grey(1.0, 0.86),
            );
            if let Some(e) = &w.entry {
                let typing = crate::settings::Typing {
                    kb: &e.kb,
                    title: e.title(),
                    empty: e.empty(),
                    warn: e.problem.is_some(),
                };
                let (kw, _) = keyboard_size(e.kb.layout.columns(), e.kb.layout.rows.len());
                let kx = (PANE_X + (PANE_W - kw) * 0.5).round();
                let springs = &view.wiz;
                let mut kb = keyboard_panel(
                    fonts,
                    &typing,
                    (kx, y + 10.0),
                    (
                        springs.kb_col.value,
                        springs.kb_row.value,
                        springs.kb_w.value,
                    ),
                    a * t,
                );
                if w.waiting() {
                    kb.alpha *= 0.5;
                }
                say_message(&mut content, fonts, w, PANE_Y + PANE_H - 40.0);
                let mut out = vec![scrim, pane, content];
                out.push(kb);
                return out;
            }
        }
        Step::Welcome | Step::Choice | Step::Ssh | Step::SshChange | Step::Summary => {
            let mut y = paragraphs(
                &mut content,
                fonts,
                &body(home, w.step),
                BODY_TOP,
                grey(1.0, 0.86),
            );
            if w.step == Step::Summary {
                y = summary(&mut content, fonts, home, y + 10.0);
            }
            if w.waiting() {
                text(
                    &mut content,
                    fonts,
                    Face::Small,
                    "A moment\u{2026}",
                    X0,
                    y + 4.0,
                    grey(1.0, 0.62),
                );
            }
            button_column(
                &mut content,
                fonts,
                &w.buttons(),
                y + 30.0,
                view.wiz.lens.value,
                w.waiting(),
            );
            say_message(&mut content, fonts, w, PANE_Y + PANE_H - 40.0);
        }
        Step::Tv(_) => {}
    }
    // the hint at the bottom right: Back's way
    let back = match (w.step, w.from_settings) {
        _ if w.only.is_some() => "Back returns to Settings",
        (Step::Welcome, true) => "Back returns to Settings",
        (Step::Welcome, false) => "",
        _ => "Back goes a step back",
    };
    right_aligned(
        &mut pane,
        fonts,
        Face::Small,
        back,
        PANE_X + PANE_W - 64.0,
        PANE_Y + 104.0,
        grey(1.0, 0.55),
    );
    vec![scrim, pane, content, qr]
}

/// What failed last, in the warm red, at `y`.
fn say_message(l: &mut Layer, fonts: &Fonts, w: &wizard::Wizard, y: f32) {
    if let Some(m) = &w.message {
        fitted(
            l,
            fonts,
            Face::Body,
            m,
            X0,
            y,
            PANE_W - 160.0,
            scale(WARN, 1.0),
        );
    }
}
