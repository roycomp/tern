// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The first-start wizard and Settings' setup rows, through the front against the API's fake
//! core: every step reached and left by Back, the session ended whenever the phone's screen
//! is left, SSH's choices and the password typed twice, Finish.

use std::time::Duration;

use tern_api::setup::{
    EndReason, SESSION_FOR, Section, SectionResult, SetupRequest, SshPassword, SshSharing,
    SshStatus,
};

use super::*;
use crate::home::Overlay;
use crate::levels::{self, Fresh, Kept, MAX_CAPTURES};
use crate::scene::{Kind, Scene, VIEW_H, VIEW_W};
use crate::settings::{RowId, RowKind};
use crate::wizard::{Button, Session, Step, TvPart};

pub(super) fn step(r: &Rig) -> Option<Step> {
    r.front.home.wizard.as_ref().map(|w| w.step)
}

pub(super) fn setup_asked(r: &Rig, f: fn(&SetupRequest) -> bool) -> usize {
    r.core
        .requests()
        .iter()
        .filter(|q| matches!(q, Request::Setup(s) if f(s)))
        .count()
}

/// A key, the requests carried to the fake core and its answers back.
pub(super) fn press(r: &mut Rig, k: Key) {
    r.key(k);
    r.turn();
}

/// Up to the button `b` of the step shown, and OK.
pub(super) fn choose(r: &mut Rig, b: Button) {
    let at = r
        .front
        .home
        .wizard
        .as_ref()
        .and_then(|w| w.buttons().iter().position(|x| *x == b))
        .expect("the button shows");
    for _ in 0..4 {
        press(r, Key::Up);
    }
    for _ in 0..at {
        press(r, Key::Down);
    }
    press(r, Key::Select);
}

/// A password typed on the remote's digits, then Done (the last key of the last row).
pub(super) fn type_password(r: &mut Rig, digits: &str) {
    for d in digits.bytes() {
        if let Some(k) = Key::number(d - b'0') {
            press(r, k);
        }
    }
    for _ in 0..6 {
        press(r, Key::Down);
    }
    press(r, Key::Left);
    press(r, Key::Select);
}

#[test]
fn a_box_not_set_up_starts_on_the_wizard_and_a_set_up_one_does_not() {
    let r = Rig::first_start();
    assert_eq!(step(&r), Some(Step::Welcome));
    let r = Rig::new();
    assert_eq!(step(&r), None);
}

#[test]
fn the_phone_s_screen_opens_a_session_shows_the_saves_and_ends_it_when_left() {
    let mut r = Rig::first_start();
    r.rest();
    // Back on Welcome at the first start: nowhere to go
    press(&mut r, Key::Back);
    assert_eq!(step(&r), Some(Step::Welcome));
    press(&mut r, Key::Select);
    assert_eq!(step(&r), Some(Step::Choice));
    let w = r.front.home.wizard.as_ref().expect("the wizard");
    assert_eq!(w.buttons(), vec![Button::Phone, Button::Tv]);
    assert_eq!(w.focus, 0, "the phone, recommended, focused");
    press(&mut r, Key::Select);
    assert_eq!(step(&r), Some(Step::Phone));
    assert!(r.core.setup().open());
    assert!(matches!(
        r.front.home.wizard.as_ref().map(|w| &w.session),
        Some(Session::Open { .. })
    ));
    // the phone saves two sections
    let saved = r.core.phone_saved(Section::Tmdb, SectionResult::Saved);
    r.events(saved);
    let refused = r.core.phone_saved(
        Section::Radarr,
        SectionResult::CheckFailed(tern_api::setup::CheckFailure::Unreachable),
    );
    r.events(refused);
    let w = r.front.home.wizard.as_ref().expect("the wizard");
    assert_eq!(w.phone.len(), 2);
    assert_eq!(w.phone[0].0, Section::Tmdb);
    // the time left counts down: a frame each second
    let left = w.left(r.now()).expect("open");
    assert!(left <= SESSION_FOR && left > SESSION_FOR - Duration::from_secs(2));
    // Back: the session ended, the choice again
    press(&mut r, Key::Back);
    assert_eq!(step(&r), Some(Step::Choice));
    assert!(
        !r.core.setup().open(),
        "the server never outlives its screen"
    );
    assert_eq!(
        setup_asked(&r, |s| matches!(s, SetupRequest::End { .. })),
        1
    );
    // again, then on to the TV: ended again
    press(&mut r, Key::Select);
    assert!(r.core.setup().open());
    choose(&mut r, Button::Tv);
    assert!(!r.core.setup().open());
    assert_eq!(step(&r), Some(Step::Tv(TvPart::Sources)));
}

#[test]
fn a_session_that_ends_by_itself_offers_the_page_again() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    press(&mut r, Key::Select);
    let ended = r.core.setup_advance(SESSION_FOR);
    r.events(ended);
    let w = r.front.home.wizard.as_ref().expect("the wizard");
    assert_eq!(
        w.session,
        Session::Closed("The setup page closed after 10 minutes".to_string())
    );
    assert_eq!(w.buttons()[0], Button::Again);
    press(&mut r, Key::Select);
    assert!(r.core.setup().open(), "opened again");
    let ended = r.core.setup_wrong_codes();
    r.events(ended);
    assert!(matches!(
        r.front.home.wizard.as_ref().map(|w| &w.session),
        Some(Session::Closed(why)) if why.contains("wrong code")
    ));
    let _ = EndReason::WrongCodes;
}

#[test]
fn done_on_the_phone_goes_to_ssh_keep_the_default_warns_and_finish_sets_it_up() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    press(&mut r, Key::Select);
    choose(&mut r, Button::Done);
    assert_eq!(step(&r), Some(Step::Ssh));
    assert!(!r.core.setup().open());
    choose(&mut r, Button::On);
    assert_eq!(step(&r), Some(Step::SshChange));
    let w = r.front.home.wizard.as_ref().expect("the wizard");
    assert_eq!(w.buttons(), vec![Button::Change, Button::Keep]);
    assert_eq!(w.focus, 0, "Change, recommended, focused");
    choose(&mut r, Button::Keep);
    assert_eq!(step(&r), Some(Step::Summary));
    // the summary's SSH line and its warning
    let lines = crate::wizard::summary(&r.front.home.settings, r.front.home.settings.ssh.status);
    let ssh = lines.iter().find(|l| l.label == "SSH").expect("SSH's line");
    assert_eq!(ssh.value, "On, with Tern's default password");
    assert!(r.front.home.settings.ssh.warn());
    // Back goes a step back at a time
    press(&mut r, Key::Back);
    assert_eq!(step(&r), Some(Step::SshChange));
    choose(&mut r, Button::Keep);
    press(&mut r, Key::Select);
    assert_eq!(step(&r), None, "finished");
    assert_eq!(
        r.core
            .settings()
            .get(tern_api::setup::SETUP_DONE)
            .map(|s| s.value.clone()),
        Some(Value::Switch(true))
    );
    assert_eq!(
        r.front.home.toast.as_ref().map(|t| t.text.as_str()),
        Some("Tern is set up")
    );
    assert_eq!(r.front.home.overlay, None);
}

#[test]
fn a_new_password_is_typed_twice_and_set_never_logged() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    choose(&mut r, Button::Tv);
    // the TV's parts skipped to SSH
    for part in [TvPart::Sources, TvPart::Keys, TvPart::Arr] {
        assert_eq!(step(&r), Some(Step::Tv(part)));
        for _ in 0..30 {
            press(&mut r, Key::Down);
        }
        press(&mut r, Key::Select);
    }
    assert_eq!(step(&r), Some(Step::Ssh));
    choose(&mut r, Button::On);
    choose(&mut r, Button::Change);
    assert_eq!(step(&r), Some(Step::Password));
    type_password(&mut r, "1234");
    let w = r.front.home.wizard.as_ref().expect("the wizard");
    assert_eq!(
        w.entry.as_ref().and_then(|e| e.problem),
        Some("Too short: at least 8 characters")
    );
    type_password(&mut r, "24681357");
    type_password(&mut r, "24681357");
    assert_eq!(r.core.setup().passwords_set(), 1);
    assert_eq!(step(&r), Some(Step::Summary));
    assert!(!r.front.home.settings.ssh.warn());
    let lines = r.front.take_lines().join("\n");
    assert!(lines.contains("setup: a new SSH password asked"));
    assert!(!lines.contains("24681357"), "{lines}");
}

#[test]
fn the_tv_s_parts_are_settings_rows_with_skip_and_back_is_a_step_back() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    choose(&mut r, Button::Tv);
    assert_eq!(r.front.home.overlay, Some(Overlay::Settings));
    let live = r.front.home.frost_now();
    let rows = r.front.home.settings.rows(live);
    // the fake's image sources are there: Next (Skip with none)
    assert_eq!(rows.last().map(|x| x.id.clone()), Some(RowId::WizardNext));
    assert_eq!(rows.last().map(|x| x.label.as_str()), Some("Next"));
    assert!(rows.iter().any(|x| x.id == RowId::AddSource));
    assert!(!rows.iter().any(|x| x.label == "Inactive"));
    // on to the keys: only TMDB's and MDBList's
    for _ in 0..12 {
        press(&mut r, Key::Down);
    }
    press(&mut r, Key::Select);
    assert_eq!(step(&r), Some(Step::Tv(TvPart::Keys)));
    let rows = r.front.home.settings.rows(live);
    let keys: Vec<_> = rows
        .iter()
        .filter_map(|x| {
            if let RowId::Setting(k) = &x.id {
                Some(k.as_str())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(keys, ["library.tmdb_key", "library.mdblist_key"]);
    // Left goes nowhere; Back to the sources, then to the choice
    press(&mut r, Key::Left);
    assert_eq!(step(&r), Some(Step::Tv(TvPart::Keys)));
    press(&mut r, Key::Back);
    assert_eq!(step(&r), Some(Step::Tv(TvPart::Sources)));
    press(&mut r, Key::Back);
    assert_eq!(step(&r), Some(Step::Choice));
    assert_eq!(r.front.home.overlay, None);
    assert!(r.front.home.settings.scope.is_none());
}

/// Settings open on `section`, its rows entered.
pub(super) fn settings_on(r: &mut Rig, section: &str) {
    let h = &mut r.front.home;
    h.overlay = Some(Overlay::Settings);
    h.settings.open();
    h.settings.section = h
        .settings
        .sections()
        .iter()
        .position(|s| s.name == section)
        .expect("the section");
    r.key(Key::Right);
    r.turn();
    r.turn();
}

pub(super) fn focus_row(r: &mut Rig, id: &RowId) {
    let live = r.front.home.frost_now();
    let at = r
        .front
        .home
        .settings
        .rows(live)
        .iter()
        .position(|x| x.id == *id)
        .expect("the row");
    r.front.home.settings.row = at;
}

#[test]
fn settings_runs_the_wizard_again_and_left_early_it_doesn_t_come_back_at_the_next_start() {
    let mut r = Rig::new();
    let id = tern_api::setup::SetupId(9000);
    r.core.send(SetupRequest::Finish { id }.into());
    r.turn();
    settings_on(&mut r, "System");
    let live = r.front.home.frost_now();
    let rows = r.front.home.settings.rows(live);
    assert_eq!(rows[1].label, "Setup", "first in System");
    focus_row(&mut r, &RowId::SetupWizard);
    press(&mut r, Key::Select);
    assert_eq!(step(&r), Some(Step::Welcome));
    assert!(!crate::home::wants_wizard(&r.core.settings()));
    // a step in, then left: the box is still set up, so the next start shows Home
    press(&mut r, Key::Select);
    assert_ne!(step(&r), Some(Step::Welcome));
    press(&mut r, Key::Back);
    press(&mut r, Key::Back);
    assert!(!crate::home::wants_wizard(&r.core.settings()));
    assert_eq!(step(&r), None);
    assert_eq!(r.front.home.overlay, Some(Overlay::Settings));
}

#[test]
fn settings_ssh_rows_warn_switch_and_change_the_password() {
    let mut r = Rig::new();
    settings_on(&mut r, crate::ssh::SECTION);
    assert_eq!(
        setup_asked(&r, |s| matches!(s, SetupRequest::SshStatus { .. })),
        1,
        "asked as the section shows"
    );
    let live = r.front.home.frost_now();
    let rows = r.front.home.settings.rows(live);
    let warn = rows
        .iter()
        .find(|x| x.kind == RowKind::Warn)
        .expect("warned");
    assert_eq!(warn.label, crate::ssh::WARN);
    assert!(
        !rows.iter().any(|x| x.label == "Enable SSH"),
        "the old row gone"
    );
    // the password changed: no warning
    focus_row(&mut r, &RowId::SshPassword);
    press(&mut r, Key::Select);
    assert!(r.front.home.settings.ssh_entry.is_some());
    type_password(&mut r, "13572468");
    type_password(&mut r, "13572468");
    assert_eq!(r.core.setup().passwords_set(), 1);
    assert_eq!(
        r.front.home.toast.as_ref().map(|t| t.text.as_str()),
        Some("SSH's password is changed")
    );
    let rows = r.front.home.settings.rows(live);
    assert!(!rows.iter().any(|x| x.kind == RowKind::Warn));
    // the switch: off
    focus_row(&mut r, &RowId::Ssh);
    press(&mut r, Key::Select);
    assert!(!r.core.setup().ssh().on);
    assert_eq!(
        r.front.home.settings.ssh.status,
        Some(SshStatus {
            on: false,
            password: SshPassword::Changed,
            sharing: SshSharing::Ready
        })
    );
    // a helper that fails: said, the state kept
    r.core
        .setup_mut()
        .fail_ssh(Some(tern_api::setup::SshError::Failed));
    press(&mut r, Key::Select);
    assert_eq!(
        r.front.home.toast.as_ref().map(|t| t.text.as_str()),
        Some("SSH's change failed: try again")
    );
    assert_eq!(r.front.home.settings.ssh.status.map(|s| s.on), Some(false));
}

#[test]
fn a_session_answered_after_its_screen_was_left_is_ended_at_once() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    // OK on the phone and Back before the core's answer comes
    r.key(Key::Select);
    r.key(Key::Back);
    r.turn();
    r.turn();
    assert_eq!(step(&r), Some(Step::Choice));
    assert!(!r.core.setup().open());
}

/// The wizard's pane, wherever it shows.
const PANE: [f32; 4] = [96.0, 80.0, 1728.0, 920.0];

/// Every frame drawn from here until all rests.
fn drawn(r: &mut Rig) -> Vec<Scene> {
    let mut out = Vec::new();
    for _ in 0..200 {
        let before = r.frames();
        r.turn();
        if r.frames() == before {
            r.display.advance(Duration::from_micros(16_667));
            r.turn();
        }
        assert!(r.frames() <= before + 1);
        if r.frames() > before {
            out.extend(r.log.borrow().scene.clone());
        } else if !r.front.busy() && !r.front.owes_rest() {
            break;
        }
    }
    out
}

/// The large glass of a frame (Settings' pane, the wizard's): its rectangle, its opacity
/// with its layer's.
fn panes(s: &Scene) -> Vec<([f32; 4], f32)> {
    s.layers
        .iter()
        .flat_map(|l| l.shapes.iter().map(move |g| (g, l.alpha)))
        .filter(|(g, _)| g.kind == Kind::Glass && g.w > 1000.0 && g.h > 600.0)
        .map(|(g, a)| ([g.x, g.y, g.w, g.h], g.opacity * a))
        .collect()
}

/// The black fills over the whole frame, each as dark as it is.
fn scrims(s: &Scene) -> Vec<f32> {
    s.layers
        .iter()
        .flat_map(|l| l.shapes.iter().map(move |g| (g, l.alpha)))
        .filter(|(g, _)| g.kind == Kind::Fill && g.w >= VIEW_W && g.h >= VIEW_H)
        .map(|(g, a)| g.color[3] * g.opacity * a)
        .collect()
}

/// Checks each frame of a turn from one step to another, and says how far in the new step's
/// content is in each: the wizard's pane where it was at its full opacity and no other, one
/// scrim, nothing of Home beneath them; the capture the pane's glass samples kept (`kept`,
/// from frame to frame), one other made at most.
fn on_one_pane(frames: &[Scene], kept: &mut [Option<Kept>; MAX_CAPTURES], turn: &str) -> Vec<f32> {
    assert!(frames.len() > 8, "{turn}: {} frames", frames.len());
    let mut far = Vec::new();
    for (n, s) in frames.iter().enumerate() {
        let at = format!("{turn}, frame {n}");
        assert_eq!(panes(s), [(PANE, 1.0)], "{at}");
        assert_eq!(scrims(s), [0.55], "{at}");
        // the scrim is the first thing over the ground: Home's page and bars are not there
        assert!(s.layers[0].shapes.len() == 1 && s.layers[0].glyphs.is_empty());
        assert_eq!(s.layers[0].shapes[0].w, VIEW_W, "{at}");
        assert!(s.layers.iter().all(|l| !l.steady), "{at}: Home's bars");
        assert_eq!(s.layers[1].shapes[1].w, PANE[2], "{at}: then the pane");
        assert!(s.turn.is_none(), "{at}");
        far.push(s.layers[2].alpha);
        let plan = levels::plan(s);
        let (mut sigs, mut made) = (Vec::new(), Vec::new());
        for (k, kept) in kept.iter_mut().enumerate().take(plan.captures.len()) {
            match levels::fresh(*kept, s, &plan, k, &sigs) {
                Fresh::Keep(sig) => sigs.push(sig),
                Fresh::Capture(c) => {
                    made.push(k);
                    sigs.push(c.sig);
                    *kept = Some(c);
                }
            }
        }
        assert!(!made.contains(&0) && made.len() <= 1, "{at}: {made:?}");
    }
    assert!(far[0] < 0.3, "{turn}: {far:?}");
    assert!(far.windows(2).all(|w| w[0] <= w[1]), "{turn}: {far:?}");
    assert!(far.last().is_some_and(|a| *a > 0.999), "{turn}: {far:?}");
    far
}

/// How much of its ink each word and shape on the pane itself has at most, past the first
/// `title` glyphs and the pane's own shadow and glass.
fn ink_on_the_pane(s: &Scene, title: usize) -> f32 {
    let l = &s.layers[1];
    let glyphs = l.glyphs[title..].iter().map(|g| g.color[3]);
    let shapes = l.shapes[2..].iter().map(|s| s.opacity);
    glyphs.chain(shapes).fold(0.0, f32::max)
}

#[test]
fn the_wizard_keeps_one_pane_through_every_turn_onto_the_tv_and_back() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    press(&mut r, Key::Down);
    let rest = drawn(&mut r);
    assert_eq!(step(&r), Some(Step::Choice));
    // what the renderer holds at that rest
    let mut kept = [None; MAX_CAPTURES];
    let last = rest.last().expect("frames");
    let plan = levels::plan(last);
    let mut sigs = Vec::new();
    for (k, kept) in kept.iter_mut().enumerate().take(plan.captures.len()) {
        if let Fresh::Capture(c) = levels::fresh(None, last, &plan, k, &sigs) {
            sigs.push(c.sig);
            *kept = Some(c);
        }
    }
    // Continue on the TV: the column, the rows and their words come in together
    let title = "SetupTern".len();
    r.key(Key::Select);
    let frames = drawn(&mut r);
    assert_eq!(step(&r), Some(Step::Tv(TvPart::Sources)));
    let far = on_one_pane(&frames, &mut kept, "onto the TV");
    for (s, a) in frames.iter().zip(&far) {
        assert!(ink_on_the_pane(s, title) <= a + 1e-6, "with the rows");
    }
    // from part to part the column stays; the rows and their words come in anew
    for part in [TvPart::Keys, TvPart::Arr] {
        for _ in 0..12 {
            press(&mut r, Key::Down);
        }
        let _ = drawn(&mut r);
        r.key(Key::Select);
        let frames = drawn(&mut r);
        assert_eq!(step(&r), Some(Step::Tv(part)));
        // (the glide's captures are not followed: the lens's is made anew)
        kept[1..].fill(None);
        let far = on_one_pane(&frames, &mut kept, part.name());
        let column = ink_on_the_pane(&frames[0], title);
        assert!(far[0] < 0.3 && column == 1.0, "{} {column}", far[0]);
    }
    // back over the parts, then to the choice
    for to in [
        Step::Tv(TvPart::Keys),
        Step::Tv(TvPart::Sources),
        Step::Choice,
    ] {
        r.key(Key::Back);
        let frames = drawn(&mut r);
        assert_eq!(step(&r), Some(to));
        on_one_pane(&frames, &mut kept, &format!("back to {to:?}"));
    }
    // on to SSH from the last part, and back onto it
    choose(&mut r, Button::Tv);
    for _ in TvPart::ALL {
        let _ = drawn(&mut r);
        for _ in 0..40 {
            press(&mut r, Key::Down);
        }
        let _ = drawn(&mut r);
        r.key(Key::Select);
    }
    kept[1..].fill(None);
    let frames = drawn(&mut r);
    assert_eq!(step(&r), Some(Step::Ssh));
    on_one_pane(&frames, &mut kept, "on to SSH");
    r.key(Key::Back);
    let frames = drawn(&mut r);
    assert_eq!(step(&r), Some(Step::Tv(TvPart::Arr)));
    on_one_pane(&frames, &mut kept, "back from SSH");
}

#[test]
fn the_wizard_comes_over_settings_and_goes_back_to_it_as_before() {
    let mut r = Rig::new();
    settings_on(&mut r, "System");
    focus_row(&mut r, &RowId::SetupWizard);
    r.rest();
    r.key(Key::Select);
    let frames = drawn(&mut r);
    assert_eq!(step(&r), Some(Step::Welcome));
    // Settings' pane goes as the wizard's comes
    let first = panes(&frames[0]);
    assert_eq!(first.len(), 2, "{first:?}");
    assert_eq!(
        first[0].0,
        [96.0, 150.0 + 20.0 * (1.0 - first[0].1), 1728.0, 880.0]
    );
    assert!(first[0].1 > 0.7 && first[1].1 < 0.3, "{first:?}");
    assert_eq!(panes(frames.last().expect("frames")), [(PANE, 1.0)]);
    // Back from Welcome: Settings' own pane, where it was
    r.key(Key::Back);
    let frames = drawn(&mut r);
    assert_eq!(step(&r), None);
    assert_eq!(
        panes(frames.last().expect("frames")),
        [([96.0, 150.0, 1728.0, 880.0], 1.0)]
    );
}

#[test]
fn a_folder_browsed_from_a_part_on_the_tv_covers_the_wizard_until_it_closes() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    choose(&mut r, Button::Tv);
    // the first source's editor (the focus is on Add a source, there before the sources
    // were), its Browse
    for _ in 0..12 {
        press(&mut r, Key::Up);
    }
    press(&mut r, Key::Select);
    let down = {
        let editor = r.front.home.settings.sources.editor.as_ref();
        let fields = editor.expect("the editor").fields();
        let browse = crate::sources::Field::Browse;
        fields.iter().position(|f| *f == browse).expect("Browse")
    };
    for _ in 0..down {
        press(&mut r, Key::Down);
    }
    r.rest();
    press(&mut r, Key::Select);
    assert!(r.front.home.browser.is_some());
    let frames = drawn(&mut r);
    let last = frames.last().expect("frames");
    assert!(panes(last).is_empty() && scrims(last).is_empty());
    assert!(!last.layers.is_empty(), "the browser");
    // closed: the part again, on the wizard's pane
    r.key(Key::Back);
    assert!(r.front.home.browser.is_none());
    let frames = drawn(&mut r);
    assert_eq!(step(&r), Some(Step::Tv(TvPart::Sources)));
    assert_eq!(panes(frames.last().expect("frames")), [(PANE, 1.0)]);
}
