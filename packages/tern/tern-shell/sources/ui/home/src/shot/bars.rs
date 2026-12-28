// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Shots of the lists' scroll bars (`crate::scrollbar`): a scene that has the list, the list
//! made long enough not to fit, and the bar at rest or with the focus after some pages down.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::library::{ItemId, Title, UserState, Version};

use super::{Shot, StateShot, subtitles::SubtitlesShot};
use crate::home::Home;

/// The list of `Shot::Bars`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Movies,
    Episodes,
    Browser,
    Search,
    Settings,
    Zones,
    Subtitles,
    Languages,
    Seasons,
    Versions,
}

/// A list's bar: at rest, or with the focus and so many pages down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarsShot {
    pub list: List,
    pub downs: Option<u8>,
}

impl BarsShot {
    /// `scroll-<list>`, `scroll-<list>-<pages down>`.
    pub fn parse(s: &str) -> Option<BarsShot> {
        let mut it = s.strip_prefix("scroll-")?.split('-');
        let list = match it.next()? {
            "movies" => List::Movies,
            "episodes" => List::Episodes,
            "browser" => List::Browser,
            "search" => List::Search,
            "settings" => List::Settings,
            "zones" => List::Zones,
            "subtitles" => List::Subtitles,
            "languages" => List::Languages,
            "seasons" => List::Seasons,
            "versions" => List::Versions,
            _ => return None,
        };
        let downs = match it.next() {
            Some(n) => Some(n.parse().ok()?),
            None => None,
        };
        Some(BarsShot { list, downs })
    }

    /// The scene the list is in.
    pub fn scene(self) -> Shot {
        match self.list {
            List::Movies => Shot::ArtAll,
            List::Episodes => Shot::ArtShow,
            List::Browser => Shot::Browser,
            List::Search => Shot::Search,
            List::Settings => Shot::Settings,
            List::Zones => Shot::SettingsZones,
            List::Subtitles => Shot::Subtitles(SubtitlesShot::Many),
            List::Languages => Shot::Subtitles(SubtitlesShot::Languages),
            List::Seasons => Shot::ExploreState(StateShot::ShowPartly(true)),
            List::Versions => Shot::ArtHero,
        }
    }

    /// The list made long, the keys that follow pressed.
    pub fn show(self, home: &mut Home, now: Duration) {
        match self.list {
            List::Movies => {
                if let Some(a) = home.all.as_mut() {
                    a.items = again(&a.items, 64, |i, n| i.id = ItemId(9000 + n));
                }
            }
            List::Episodes => {
                if let Some(s) = home.show.as_mut().and_then(|v| v.seasons.first_mut()) {
                    s.episodes = again(&s.episodes, 22, |i, n| {
                        i.id = ItemId(9000 + n);
                        if let Title::Episode { episodes, .. } = &mut i.title {
                            *episodes = u16::try_from(n + 1).into_iter().collect();
                        }
                    });
                }
            }
            List::Browser => {
                if let Some(l) = home.browser.as_mut().and_then(|b| b.levels.last_mut()) {
                    l.entries = again(&l.entries, 43, |_, _| {});
                }
            }
            List::Search => {
                let s = &mut home.search;
                let split = s.split();
                let more = again(&s.entries[split..], 18, |_, _| {});
                s.entries.truncate(split);
                s.entries.extend(more);
                s.at = crate::search::At::Result(0);
            }
            List::Seasons => {
                if let Some(p) = home.requests.pick.as_mut() {
                    let seasons = p.rows.split_off(1);
                    p.rows.extend(again(&seasons, 17, |r, n| {
                        r.label = format!("Season {}", n + 1);
                    }));
                }
            }
            List::Versions => {
                home.key(Key::Down, false, now);
                many_versions(home);
                home.key(Key::Select, false, now);
            }
            List::Settings | List::Zones | List::Subtitles | List::Languages => {}
        }
        home.settle_lists();
        if let Some(downs) = self.downs {
            for _ in 0..10 {
                if home.bar_on().is_some() {
                    break;
                }
                home.key(Key::Right, false, now);
            }
            for _ in 0..downs {
                home.key(Key::Down, false, now);
            }
        }
    }
}

/// Home with the list open, longer than fits, its bar at rest: for the tests of the lists'
/// bars, and the time it is then.
#[cfg(test)]
pub(crate) fn long(list: List) -> (Home, Duration) {
    use tern_api::playback::{PlaybackEvent, SessionId, fake::sample_media};
    // the scene opens Europe: the sixth region, after Automatic and UTC
    let regions = [
        "Africa",
        "America",
        "Asia",
        "Atlantic",
        "Australia",
        "Europe",
        "Indian",
        "Pacific",
    ];
    let zones = regions
        .map(|r| format!("{r}/Town"))
        .into_iter()
        .chain((0..12).map(|n| format!("Europe/Town {n:02}")))
        .chain(["UTC".to_string()]);
    let settings = tern_api::settings::fake::FakeSettings::new()
        .with_time_zones(zones.collect())
        .snapshot();
    let session = SessionId(1);
    let media = Box::new(sample_media("The Glass Harbour 2160p.mkv"));
    let playback = [
        PlaybackEvent::Opening { session },
        PlaybackEvent::Media { session, media },
    ];
    let bars = BarsShot { list, downs: None };
    super::posed(
        bars.scene(),
        Some(super::Over::Bars(bars)),
        None,
        settings,
        &playback,
        None,
    )
}

/// `n` of `items`, from the first again after the last, each made its own.
fn again<T: Clone>(items: &[T], n: usize, own: impl Fn(&mut T, u64)) -> Vec<T> {
    let mut out: Vec<T> = items.iter().cycle().take(n).cloned().collect();
    for (i, x) in out.iter_mut().enumerate() {
        own(x, i as u64);
    }
    out
}

/// The hero's film in eleven made-up versions.
fn many_versions(home: &mut Home) {
    let Some(id) = home.hero().map(|i| i.id) else {
        return;
    };
    let versions: Vec<_> = (0..11u64)
        .map(|n| Version {
            item: if n == 0 { id } else { ItemId(9100 + n) },
            label: format!("Cut {}", n + 1),
            edition: None,
            tags: Vec::new(),
            runtime: Some(Duration::from_secs((97 + 3 * n) * 60)),
            state: UserState::default(),
        })
        .collect();
    let items = home
        .content
        .iter_mut()
        .flat_map(|c| c.rows.iter_mut())
        .flat_map(|r| r.items.iter_mut())
        .filter(|i| i.id == id);
    for item in items {
        if let Some(d) = item.details.as_mut() {
            d.versions.clone_from(&versions);
        }
    }
}
