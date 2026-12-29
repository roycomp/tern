// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A file's chapters, and where "next chapter" and "previous chapter" go from a position.
//!
//! Positions count from the file's start, as the player's status does. Next goes to the
//! start of the chapter after the current one (nowhere from the last); previous goes to the
//! start of the current chapter, or of the one before when the position is less than
//! [`RESTART_WINDOW`] into it, so pressing it twice walks back, from the first chapter to the
//! file's start (a first chapter may begin minutes in). A file with fewer than two
//! chapters has none to move between: the caller seeks by its setting's step instead
//! (`Settings::step_without_chapters`, [`DEFAULT_STEP_WITHOUT`] when nothing sets it), and
//! stays when less than a step is left, as next does in the last chapter. The
//! list comes from the file, so at most [`MAX_CHAPTERS`] are kept, their titles cut by the
//! reader (`tern_core::tag`).

use std::time::Duration;

/// One chapter: where it starts on the player's timeline, and its title (may be empty).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chapter {
    pub start: Duration,
    pub title: String,
}

/// Which way to move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChapterStep {
    Next,
    Previous,
}

/// Where a step goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChapterJump {
    /// To `position`, the start of chapter `chapter` (index into the list), or of the file
    /// when the position was before the first chapter or in its first seconds.
    To {
        chapter: Option<usize>,
        position: Duration,
    },
    /// Nowhere: next from the last chapter, or to a chapter past the last position a seek
    /// reaches.
    Stay,
    /// The file has fewer than two chapters: seek by `Settings::step_without_chapters`
    /// instead.
    NoChapters,
}

/// Previous chapter within this much of a chapter's start goes to the chapter before.
pub const RESTART_WINDOW: Duration = Duration::from_secs(5);
/// How far before a chapter's start a position still counts as in it: after a jump to a
/// chapter the first frame shown may be up to half a frame early (the decoder keeps the frame
/// nearest the target), and the clock moves on from there.
pub const SLACK: Duration = Duration::from_millis(500);
/// The seek for a file without chapters when nothing sets it.
pub const DEFAULT_STEP_WITHOUT: Duration = Duration::from_secs(5 * 60);
/// The most chapters read from a file (a disc has a few dozen); the rest are left out.
pub const MAX_CHAPTERS: usize = 999;

/// The chapters in order of their start, one per start (the first title kept), as the
/// container may list them in any order and twice at the same time; at most
/// [`MAX_CHAPTERS`], the earliest.
pub fn normalise(mut chapters: Vec<Chapter>) -> Vec<Chapter> {
    chapters.sort_by_key(|c| c.start);
    chapters.dedup_by_key(|c| c.start);
    chapters.truncate(MAX_CHAPTERS);
    chapters
}

/// Whether there are chapters to move between and to show.
pub fn usable(chapters: &[Chapter]) -> bool {
    chapters.len() >= 2
}

/// The chapter `position` is in (index), `None` before the first one. `chapters` in order.
pub fn current(chapters: &[Chapter], position: Duration) -> Option<usize> {
    let at = position.saturating_add(SLACK);
    chapters.iter().rposition(|c| c.start <= at)
}

/// Where `step` goes from `position`. `chapters` in order ([`normalise`]); `last`: the
/// latest position a seek can reach (the player stops a second short of the file's end),
/// `None` when the file's length is unknown. A chapter that starts after `last` can't be
/// reached, so a step to it stays.
pub fn step(
    chapters: &[Chapter],
    position: Duration,
    step: ChapterStep,
    last: Option<Duration>,
) -> ChapterJump {
    if !usable(chapters) {
        return ChapterJump::NoChapters;
    }
    let to = |i: usize| {
        let position = chapters[i].start;
        if last.is_some_and(|last| position > last) {
            ChapterJump::Stay
        } else {
            ChapterJump::To {
                chapter: Some(i),
                position,
            }
        }
    };
    let cur = current(chapters, position);
    match step {
        ChapterStep::Next => {
            let next = cur.map_or(0, |c| c + 1);
            if next < chapters.len() {
                to(next)
            } else {
                ChapterJump::Stay
            }
        }
        ChapterStep::Previous => match cur {
            None => ChapterJump::To {
                chapter: None,
                position: Duration::ZERO,
            },
            Some(c) => {
                let into = position.saturating_sub(chapters[c].start);
                if into >= RESTART_WINDOW || chapters[c].start.is_zero() {
                    to(c)
                } else if c > 0 {
                    to(c - 1)
                } else {
                    ChapterJump::To {
                        chapter: None,
                        position: Duration::ZERO,
                    }
                }
            }
        },
    }
}

/// "Chapter 3/12" and the title, when it says more than the number: for the overlay.
pub fn label(chapters: &[Chapter], position: Duration) -> Option<String> {
    if !usable(chapters) {
        return None;
    }
    let c = current(chapters, position)?;
    let mut s = format!("Chapter {}/{}", c + 1, chapters.len());
    let title = chapters[c].title.trim();
    if !title.is_empty() && !is_generic_title(title) {
        s.push_str(" · ");
        s.push_str(title);
    }
    Some(s)
}

/// "Chapter 3", "Chapter 03", "chapter3": what muxers write when the disc had no titles.
fn is_generic_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower.strip_prefix("chapter").is_some_and(|rest| {
        let rest = rest.trim();
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    fn chapters(starts: &[u64]) -> Vec<Chapter> {
        starts
            .iter()
            .enumerate()
            .map(|(i, &t)| Chapter {
                start: s(t),
                title: format!("Part {}", i + 1),
            })
            .collect()
    }

    fn at(position: Duration) -> ChapterJump {
        ChapterJump::To {
            chapter: None,
            position,
        }
    }

    fn to(i: usize, secs: u64) -> ChapterJump {
        ChapterJump::To {
            chapter: Some(i),
            position: s(secs),
        }
    }

    #[test]
    fn next_goes_to_the_next_chapter_and_nowhere_from_the_last() {
        let c = chapters(&[0, 300, 600, 900]);
        assert_eq!(step(&c, s(10), ChapterStep::Next, None), to(1, 300));
        assert_eq!(step(&c, s(300), ChapterStep::Next, None), to(2, 600));
        assert_eq!(step(&c, s(899), ChapterStep::Next, None), to(3, 900));
        assert_eq!(step(&c, s(950), ChapterStep::Next, None), ChapterJump::Stay);
        // the old behaviour (+60 s) would have gone to 70 s
        assert_ne!(step(&c, s(10), ChapterStep::Next, None), at(s(70)));
    }

    #[test]
    fn previous_restarts_the_chapter_or_goes_back_one_near_its_start() {
        let c = chapters(&[0, 300, 600, 900]);
        assert_eq!(step(&c, s(450), ChapterStep::Previous, None), to(1, 300));
        assert_eq!(step(&c, s(305), ChapterStep::Previous, None), to(1, 300));
        assert_eq!(step(&c, s(304), ChapterStep::Previous, None), to(0, 0));
        assert_eq!(step(&c, s(300), ChapterStep::Previous, None), to(0, 0));
        // in the first chapter it restarts it
        assert_eq!(step(&c, s(2), ChapterStep::Previous, None), to(0, 0));
        assert_eq!(step(&c, s(100), ChapterStep::Previous, None), to(0, 0));
    }

    #[test]
    fn a_position_just_before_a_start_counts_as_in_that_chapter() {
        // after a jump to 600 s the first frame may be shown a few ms early
        let c = chapters(&[0, 300, 600, 900]);
        let early = s(600) - Duration::from_millis(21);
        assert_eq!(current(&c, early), Some(2));
        assert_eq!(step(&c, early, ChapterStep::Next, None), to(3, 900));
        assert_eq!(step(&c, early, ChapterStep::Previous, None), to(1, 300));
    }

    #[test]
    fn before_the_first_chapter() {
        let c = chapters(&[60, 300]);
        assert_eq!(current(&c, s(10)), None);
        assert_eq!(step(&c, s(10), ChapterStep::Next, None), to(0, 60));
        assert_eq!(
            step(&c, s(10), ChapterStep::Previous, None),
            at(Duration::ZERO)
        );
        assert_eq!(label(&c, s(10)), None);
    }

    #[test]
    fn previous_reaches_the_file_s_start_past_a_late_first_chapter() {
        let c = chapters(&[540, 1080]);
        assert_eq!(step(&c, s(1080), ChapterStep::Previous, None), to(0, 540));
        assert_eq!(step(&c, s(700), ChapterStep::Previous, None), to(0, 540));
        // where that lands, a frame early or a few seconds on
        for from in [Duration::from_millis(539_998), s(540), s(544)] {
            assert_eq!(
                step(&c, from, ChapterStep::Previous, None),
                at(Duration::ZERO)
            );
        }
    }

    #[test]
    fn a_chapter_past_the_last_reachable_position_is_not_gone_to() {
        // a 600 s file, seeks stop at 599 s; the last chapter starts at 599.5 s
        let mut c = chapters(&[0, 300]);
        c.push(Chapter {
            start: Duration::from_millis(599_500),
            title: "Credits".into(),
        });
        let last = Some(s(599));
        assert_eq!(step(&c, s(400), ChapterStep::Next, last), ChapterJump::Stay);
        assert_eq!(step(&c, s(10), ChapterStep::Next, last), to(1, 300));
        assert_eq!(step(&c, s(400), ChapterStep::Previous, last), to(1, 300));
        // without a known length every chapter counts
        assert_eq!(
            step(&c, s(400), ChapterStep::Next, None),
            ChapterJump::To {
                chapter: Some(2),
                position: Duration::from_millis(599_500),
            }
        );
        // and a position at the end of time doesn't overflow
        assert_eq!(current(&c, Duration::MAX), Some(2));
    }

    #[test]
    fn a_file_listing_thousands_keeps_the_first_999() {
        let many: Vec<Chapter> = (0..5000u64)
            .rev()
            .map(|i| Chapter {
                start: s(i),
                title: String::new(),
            })
            .collect();
        let c = normalise(many);
        assert_eq!(c.len(), MAX_CHAPTERS);
        assert_eq!((c[0].start, c[998].start), (s(0), s(998)));
    }

    #[test]
    fn fewer_than_two_chapters_fall_back_to_seeking() {
        assert_eq!(
            step(&[], s(10), ChapterStep::Next, None),
            ChapterJump::NoChapters
        );
        let one = chapters(&[0]);
        assert_eq!(
            step(&one, s(10), ChapterStep::Previous, None),
            ChapterJump::NoChapters
        );
        assert_eq!(label(&one, s(10)), None);
    }

    #[test]
    fn chapters_are_put_in_order_once_each() {
        let c = normalise(vec![
            Chapter {
                start: s(600),
                title: "c".into(),
            },
            Chapter {
                start: s(0),
                title: "a".into(),
            },
            Chapter {
                start: s(0),
                title: "a again".into(),
            },
            Chapter {
                start: s(300),
                title: "b".into(),
            },
        ]);
        let titles: Vec<&str> = c.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["a", "b", "c"]);
    }

    #[test]
    fn labels_say_where_and_skip_generic_titles() {
        let mut c = chapters(&[0, 300, 600]);
        assert_eq!(label(&c, s(310)).as_deref(), Some("Chapter 2/3 · Part 2"));
        c[1].title = "Chapter 02".into();
        assert_eq!(label(&c, s(310)).as_deref(), Some("Chapter 2/3"));
        c[1].title = "  ".into();
        assert_eq!(label(&c, s(310)).as_deref(), Some("Chapter 2/3"));
        c[1].title = "Chapter Two".into();
        assert_eq!(
            label(&c, s(310)).as_deref(),
            Some("Chapter 2/3 · Chapter Two")
        );
    }
}
