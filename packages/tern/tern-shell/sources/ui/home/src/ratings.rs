// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A title's ratings as Home shows them, as data (docs/ui/design.md, "Ratings"): left to
//! right Rotten Tomatoes' critics, its audience, IMDb; each an icon and its score ("92%",
//! "7.4"), a source with no score left out with no gap. The icons are Tern's own drawings
//! (the sources' logos are their marks): a tomato for the critics (a splat under
//! [`FRESH`]), a popcorn tub for the audience (tipped over under it), a star badge for
//! IMDb; in colour, or all white (`ui.ratings.icons`). The shader draws them
//! (`scene::Kind::Rating`); this says which, in what order, with which words.

use tern_api::library::{FRESH, RatingSource, Ratings, Score};
use tern_api::settings::{Snapshot, Value};

/// The setting choosing the icons' look, and its all-white option.
pub const ICONS_KEY: &str = "ui.ratings.icons";
const MONO: &str = "mono";

/// The order the sources show in.
pub const ORDER: [RatingSource; 3] = [
    RatingSource::RtCritics,
    RatingSource::RtAudience,
    RatingSource::Imdb,
];

/// Which drawing a score gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    /// The critics, fresh: a tomato.
    Tomato,
    /// The critics, under [`FRESH`]: a splat.
    Splat,
    /// The audience, fresh: an upright popcorn tub.
    Popcorn,
    /// The audience, under [`FRESH`]: the tub tipped over.
    Spilled,
    /// IMDb: a star badge.
    Star,
}

impl Glyph {
    /// The number the shader switches on (`shaders.rs`, the rating icons).
    pub fn code(self) -> f32 {
        match self {
            Glyph::Tomato => 0.0,
            Glyph::Splat => 1.0,
            Glyph::Popcorn => 2.0,
            Glyph::Spilled => 3.0,
            Glyph::Star => 4.0,
        }
    }

    /// A source's drawing for its score.
    pub fn of(source: RatingSource, value: u8) -> Glyph {
        let fresh = value >= FRESH;
        match (source, fresh) {
            (RatingSource::RtCritics, true) => Glyph::Tomato,
            (RatingSource::RtCritics, false) => Glyph::Splat,
            (RatingSource::RtAudience, true) => Glyph::Popcorn,
            (RatingSource::RtAudience, false) => Glyph::Spilled,
            (RatingSource::Imdb, _) => Glyph::Star,
        }
    }
}

/// A score's words, kept on the stack (drawn each frame: nothing allocated): `92%`, `100%`,
/// `7.4`, `10.0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScoreText {
    buf: [u8; 5],
    len: u8,
}

impl ScoreText {
    pub fn of(source: RatingSource, value: u8) -> ScoreText {
        let v = value.min(100);
        let mut t = ScoreText {
            buf: [0; 5],
            len: 0,
        };
        let mut push = |b: u8| {
            t.buf[usize::from(t.len)] = b;
            t.len += 1;
        };
        match source {
            RatingSource::RtCritics | RatingSource::RtAudience => {
                if v >= 100 {
                    push(b'1');
                }
                if v >= 10 {
                    push(b'0' + v / 10 % 10);
                }
                push(b'0' + v % 10);
                push(b'%');
            }
            RatingSource::Imdb => {
                let whole = v / 10;
                if whole >= 10 {
                    push(b'1');
                }
                push(b'0' + whole % 10);
                push(b'.');
                push(b'0' + v % 10);
            }
        }
        t
    }

    pub fn as_str(&self) -> &str {
        // only ASCII digits, '.' and '%' are ever written
        std::str::from_utf8(&self.buf[..usize::from(self.len)]).unwrap_or("")
    }
}

/// One score as shown: its drawing and its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub source: RatingSource,
    pub glyph: Glyph,
    pub text: ScoreText,
}

impl Mark {
    fn of(source: RatingSource, s: Score) -> Mark {
        Mark {
            source,
            glyph: Glyph::of(source, s.value),
            text: ScoreText::of(source, s.value),
        }
    }
}

/// The scores shown, in [`ORDER`], those missing left out.
pub fn marks(r: &Ratings) -> impl Iterator<Item = Mark> + '_ {
    ORDER
        .into_iter()
        .filter_map(|source| r.get(source).map(|s| Mark::of(source, s)))
}

/// Whether the icons are drawn all white (`ui.ratings.icons` is `mono`; colour without the
/// setting).
pub fn mono(settings: &Snapshot) -> bool {
    settings
        .get(ICONS_KEY)
        .is_some_and(|s| s.value == Value::Choice(MONO.to_string()))
}

/// A source's name, as a note says what a list is ordered by.
pub fn source_word(s: RatingSource) -> &'static str {
    match s {
        RatingSource::Imdb => "IMDb",
        RatingSource::RtCritics => "Rotten Tomatoes critics",
        RatingSource::RtAudience => "Rotten Tomatoes audience",
    }
}

/// The source `explore.top_rated_by` names (IMDb without the setting).
pub fn top_rated_by(settings: &Snapshot) -> RatingSource {
    match settings.get("explore.top_rated_by").map(|s| &s.value) {
        Some(Value::Choice(c)) if c == "rt_critics" => RatingSource::RtCritics,
        Some(Value::Choice(c)) if c == "rt_audience" => RatingSource::RtAudience,
        Some(_) | None => RatingSource::Imdb,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::fake::FakeCore;

    fn score(value: u8) -> Option<Score> {
        Some(Score { value, votes: None })
    }

    fn shown(r: &Ratings) -> Vec<(Glyph, String)> {
        marks(r)
            .map(|m| (m.glyph, m.text.as_str().to_string()))
            .collect()
    }

    #[test]
    fn the_critics_then_the_audience_then_imdb_and_a_missing_one_is_left_out() {
        let all = Ratings {
            imdb: score(74),
            rt_critics: score(92),
            rt_audience: score(88),
        };
        assert_eq!(
            shown(&all),
            vec![
                (Glyph::Tomato, "92%".to_string()),
                (Glyph::Popcorn, "88%".to_string()),
                (Glyph::Star, "7.4".to_string()),
            ]
        );
        let some = Ratings {
            imdb: score(81),
            rt_critics: None,
            rt_audience: score(90),
        };
        assert_eq!(
            shown(&some),
            vec![
                (Glyph::Popcorn, "90%".to_string()),
                (Glyph::Star, "8.1".to_string())
            ]
        );
        assert!(shown(&Ratings::default()).is_empty());
    }

    #[test]
    fn under_sixty_the_tomato_is_a_splat_and_the_tub_tips_over() {
        assert_eq!(Glyph::of(RatingSource::RtCritics, FRESH), Glyph::Tomato);
        assert_eq!(Glyph::of(RatingSource::RtCritics, FRESH - 1), Glyph::Splat);
        assert_eq!(Glyph::of(RatingSource::RtAudience, FRESH), Glyph::Popcorn);
        assert_eq!(
            Glyph::of(RatingSource::RtAudience, FRESH - 1),
            Glyph::Spilled
        );
        // IMDb has one drawing, whatever the score
        assert_eq!(Glyph::of(RatingSource::Imdb, 10), Glyph::Star);
        let low = Ratings {
            imdb: None,
            rt_critics: score(48),
            rt_audience: score(57),
        };
        assert_eq!(
            shown(&low),
            vec![
                (Glyph::Splat, "48%".to_string()),
                (Glyph::Spilled, "57%".to_string())
            ]
        );
    }

    #[test]
    fn scores_read_as_their_sources_write_them() {
        let rt = |v| ScoreText::of(RatingSource::RtCritics, v);
        let imdb = |v| ScoreText::of(RatingSource::Imdb, v);
        assert_eq!(rt(0).as_str(), "0%");
        assert_eq!(rt(7).as_str(), "7%");
        assert_eq!(rt(60).as_str(), "60%");
        assert_eq!(rt(100).as_str(), "100%");
        assert_eq!(rt(250).as_str(), "100%");
        assert_eq!(imdb(0).as_str(), "0.0");
        assert_eq!(imdb(74).as_str(), "7.4");
        assert_eq!(imdb(100).as_str(), "10.0");
    }

    #[test]
    fn the_icons_are_coloured_unless_the_setting_says_white() {
        let mut core = FakeCore::new();
        assert!(!mono(&core.settings()));
        assert_eq!(top_rated_by(&core.settings()), RatingSource::Imdb);
        let set = |core: &mut FakeCore, key: &str, v: &str| {
            core.send(tern_api::Request::Settings(
                tern_api::settings::SettingsRequest::Set {
                    id: tern_api::settings::SettingsId(1),
                    key: tern_api::settings::SettingKey::new(key),
                    value: Value::Choice(v.to_string()),
                },
            ));
        };
        set(&mut core, ICONS_KEY, "mono");
        set(&mut core, "explore.top_rated_by", "rt_audience");
        assert!(mono(&core.settings()));
        assert_eq!(top_rated_by(&core.settings()), RatingSource::RtAudience);
        // a core without the settings: colour, IMDb
        let none = tern_api::settings::Snapshot {
            settings: Vec::new(),
            groups: Vec::new(),
            detection: tern_api::settings::Detection::Nothing,
            ui_mode: None,
            ui_mode_outcome: None,
        };
        assert!(!mono(&none));
        assert_eq!(top_rated_by(&none), RatingSource::Imdb);
    }
}
