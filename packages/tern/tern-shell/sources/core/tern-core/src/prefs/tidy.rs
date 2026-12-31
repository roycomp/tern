// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The store kept in order from one Tern to the next (docs/decisions/0010-settings-store-and-
//! auto.md, "Kept through updates"): [`Prefs::tidy`], at the program's start and for a backup's
//! settings restored, in this order:
//!
//! 1. **Renamed** ([`RENAMED`]): a setting's old line becomes its new one, unless that is there.
//! 2. **Pruned:** a line this version doesn't read ([`known`]) goes, and so does one whose value
//!    the setting can never take, by its own rule and nothing found out at run time (no TV, no
//!    list of time zones). Its default counts from then on, as it did while the line was there.
//! 3. **Kept from the image:** what the image gives a value for (its defaults and its keys) and
//!    the box has no line for is written into the store, so that a later image without it, or
//!    with another, changes nothing. Not an Auto group's member while its Auto is on: it isn't
//!    used then, and turning Auto off writes the values shown.
//!
//! **An older Tern** put on a box after a newer one must not prune the newer one's settings. So
//! the store says which set of settings it was last put in order by ([`VERSION_KEY`]), a number that
//! grows with every change to them ([`SETS`]); a store of a higher one, or one that doesn't say
//! it in a number, is not pruned. (Not the build's time: an older commit built today would be
//! the newer one by it. No line: from before there was one, so older.)

use super::{DEFS, Def, Prefs, SETUP_DONE, Shape, VIDEO_MODES_OFF, def_of, detect, is_auto_switch};
use crate::store::Store;

/// The store's line that says which set of settings ([`VERSION`]) it was last put in order by.
pub const VERSION_KEY: &str = "settings.version";

/// A mark for each set of settings Tern has had, the oldest first; the last is today's. When a
/// setting is added, renamed or removed, or takes other values, a test fails and says the mark
/// to **add** here (one that no image had yet may be replaced). It doesn't see a rule for texts
/// changed in its own code (`language::parse_preferences`): that needs a mark too.
const SETS: [u32; 2] = [
    0x58d3_0330,
    // the skips' steps and delay
    0x0ade_738e,
];

/// Today's set of settings.
pub const VERSION: usize = SETS.len();

/// The settings renamed so far, old name and new, in the order it was done. A setting that gets
/// another name needs its line here, or what the user set is pruned.
const RENAMED: [(&str, &str); 0] = [];

/// How many names a line for the journal has at most.
const NAMES: usize = 24;

/// Whether this version reads the store's line `key`. **The one place that says so:** a line it
/// doesn't name is pruned.
pub fn known(key: &str) -> bool {
    key == VERSION_KEY
        // `video.modes` is kept as the modes that are off
        || key == VIDEO_MODES_OFF
        || detect::CACHE.contains(&key)
        // ([`SETUP_DONE`] among them)
        || def_of(key).is_some_and(|d| !matches!(d.shape, Shape::List | Shape::Info))
}

/// Whether the store's `key` is what the box is or what it learnt, not what the user set:
/// [`SETUP_DONE`], and what is kept of the TV's detection.
pub fn of_the_box(key: &str) -> bool {
    key == SETUP_DONE || key.starts_with("cache.")
}

/// What [`Prefs::tidy`] did, by the settings' names; never a value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tidied {
    /// Old name and new.
    pub renamed: Vec<(String, String)>,
    pub pruned: Vec<String>,
    /// Kept from the image.
    pub kept: Vec<String>,
}

impl Tidied {
    /// The journal's lines; none when nothing was done.
    pub fn said(&self) -> Vec<String> {
        let names = |names: &[String]| {
            let more = names.len().saturating_sub(NAMES);
            let shown = names[..names.len() - more].join(", ");
            match more {
                0 => shown,
                n => format!("{shown} and {n} more"),
            }
        };
        let mut out = Vec::new();
        for (old, new) in &self.renamed {
            out.push(format!("settings: {old} is {new} now"));
        }
        if !self.pruned.is_empty() {
            out.push(format!(
                "settings: {} that this version doesn't use removed: {}",
                self.pruned.len(),
                names(&self.pruned)
            ));
        }
        if !self.kept.is_empty() {
            out.push(format!(
                "settings: {} of the image's kept as the box's own: {}",
                self.kept.len(),
                names(&self.kept)
            ));
        }
        out
    }
}

/// Whether the store may hold what only a newer Tern knows.
fn of_a_newer(store: &Store) -> bool {
    store
        .get(VERSION_KEY)
        .is_some_and(|set| set.parse::<usize>().map_or(true, |set| set > VERSION))
}

fn rename(store: &mut Store, table: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut done = Vec::new();
    for (old, new) in table {
        let Some(value) = store.get(old).map(str::to_string) else {
            continue;
        };
        if store.get(new).is_none() {
            store.set(new, &value);
        }
        store.remove(old);
        done.push((old.to_string(), new.to_string()));
    }
    done
}

impl Prefs {
    /// Puts the store in order (the module's comment); what was done, for the journal. The
    /// caller saves the store if it changed. At the start only after [`Prefs::first_start`],
    /// which takes any line in the store for a setting the user made.
    pub fn tidy(&mut self) -> Tidied {
        let renamed = rename(&mut self.store, &RENAMED);
        let pruned = match of_a_newer(&self.store) {
            true => Vec::new(),
            false => {
                let pruned = self.prune();
                self.store.set(VERSION_KEY, &VERSION.to_string());
                pruned
            }
        };
        Tidied {
            renamed,
            pruned,
            kept: self.keep_the_image_s(),
        }
    }

    /// Removes the lines this version doesn't read and those whose value it never takes.
    fn prune(&mut self) -> Vec<String> {
        let gone: Vec<String> = (self.store.entries())
            .filter(|(key, value)| !known(key) || !self.value_ok(key, value))
            .map(|(key, _)| key.to_string())
            .collect();
        for key in &gone {
            self.store.remove(key);
        }
        gone
    }

    /// The image's values for what the store has no line for, into the store.
    fn keep_the_image_s(&mut self) -> Vec<String> {
        let mut kept = Vec::new();
        let used = |d: &&Def| known(d.key) && !of_the_box(d.key);
        let own = DEFS.iter().filter(used).map(|d| (d.key, d.group, Some(d)));
        let modes = (VIDEO_MODES_OFF, super::VIDEO, None);
        for (key, group, d) in own.chain([modes]) {
            let secret = d.is_some_and(|d| matches!(d.shape, Shape::Secret | Shape::Password));
            let image = if secret { &self.keys } else { &self.image };
            let Some(value) = image.get(key).filter(|v| !v.is_empty()) else {
                continue;
            };
            let unused = group.is_some_and(|g| self.auto(g)) && !d.is_some_and(is_auto_switch);
            if self.store.get(key).is_some() || unused || !self.value_ok(key, value) {
                continue;
            }
            let value = value.to_string();
            if self.store.set(key, &value) {
                kept.push(key.to_string());
            }
        }
        kept
    }

    /// What a backup keeps of the store (docs/decisions/0023-weekly-backup.md): all this version
    /// reads but what the box is or learnt of the TV ([`of_the_box`]), and the set it is of.
    pub fn store_to_back_up(&self) -> Store {
        let mut kept = Prefs {
            store: self.store.clone(),
            ..Prefs::defaults()
        };
        kept.prune();
        let mut store = without_the_box_s(kept.store);
        store.remove(VERSION_KEY);
        if store.entries().next().is_some() {
            store.set(VERSION_KEY, &VERSION.to_string());
        }
        store
    }

    /// These settings with a backup's store in place of theirs, put in order ([`Prefs::tidy`]):
    /// one it doesn't name is the image's if this image has one, else back at its default. What
    /// the box is or learnt stays as it is, whatever the backup says.
    pub fn restored(&self, backup: Store) -> (Prefs, Tidied) {
        let mut next = self.clone();
        next.store = without_the_box_s(backup);
        let done = next.tidy();
        for (key, value) in self.store.entries().filter(|(k, _)| of_the_box(k)) {
            next.store.set(key, value);
        }
        (next, done)
    }
}

fn without_the_box_s(mut store: Store) -> Store {
    let own: Vec<String> = (store.entries().map(|(k, _)| k))
        .filter(|k| of_the_box(k))
        .map(str::to_string)
        .collect();
    for key in own {
        store.remove(&key);
    }
    store
}

#[cfg(test)]
mod tests;
