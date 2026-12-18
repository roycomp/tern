// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The country Explore's lists are of (`explore.region`; `tern_library::explore`): the
//! setting's when it names one, else worked out ([`tern_library::explore::auto_region`]):
//! the library's language's country, else the box's time zone's, else the US.
//!
//! The time zone is the one the system has: `tern-timezone` makes `/var/run/localtime` a link
//! to the zone's file under the zoneinfo folder ([`ZoneFiles::zone`] reads the name from the
//! link, as that service's `current` does); its country is tzdata's `zone1970.tab`'s. Both
//! are read only when the language names no country, at a change of the settings (they are
//! small: the table is under 20 KB). Paths are the config's, so tests use their own.

use std::io::Read;
use std::path::{Path, PathBuf};

use tern_core::prefs::{LibraryPrefs, valid_time_zone};
use tern_library::explore::{auto_region, region_of_language};

/// The link to the zone's file (`tern-timezone`'s `LINK`).
pub(crate) const LINK: &str = "/var/run/localtime";
/// The system's zones (LibreELEC's `tz` package), and their countries' table in it.
pub(crate) const ZONEINFO: &str = "/usr/share/zoneinfo";
pub(crate) const TABLE: &str = "/usr/share/zoneinfo/zone1970.tab";
/// The most of the table read.
const TABLE_MAX: u64 = 256 << 10;

/// Where the box's time zone and the zones' countries are read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZoneFiles {
    pub(crate) link: PathBuf,
    pub(crate) zoneinfo: PathBuf,
    pub(crate) table: PathBuf,
}

impl ZoneFiles {
    /// The box's.
    pub(crate) fn on_the_box() -> ZoneFiles {
        ZoneFiles {
            link: PathBuf::from(LINK),
            zoneinfo: PathBuf::from(ZONEINFO),
            table: PathBuf::from(TABLE),
        }
    }

    /// The system's zone by its name (`Asia/Tokyo`): where the link points under the
    /// zoneinfo folder; none when it points elsewhere, isn't there, or names no zone the
    /// rule takes.
    pub(crate) fn zone(&self) -> Option<String> {
        let target = std::fs::read_link(&self.link).ok()?;
        let name = target.strip_prefix(&self.zoneinfo).ok()?.to_str()?;
        valid_time_zone(name)
            .then(|| name.to_string())
            .filter(|n| !n.is_empty())
    }

    /// `zone1970.tab`'s text (read only), at most [`TABLE_MAX`]; none when it can't be read.
    pub(crate) fn table(&self) -> Option<String> {
        let file = tern_core::readonly::MediaFile::open(Path::new(&self.table)).ok()?;
        let mut bytes = Vec::new();
        file.take(TABLE_MAX).read_to_end(&mut bytes).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The country Explore's lists are of for `prefs`: the setting's, else worked out (the
    /// files read only when the language names no country).
    pub(crate) fn region(&self, prefs: &LibraryPrefs) -> String {
        if !prefs.explore_region.is_empty() {
            return prefs.explore_region.clone();
        }
        if let Some(r) = region_of_language(&prefs.language) {
            return r;
        }
        auto_region(
            &prefs.language,
            self.zone().as_deref(),
            self.table().as_deref(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own, removed at the end.
    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn files(tag: &str) -> (Dir, ZoneFiles) {
        let d = std::env::temp_dir().join(format!("tern-region-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("zoneinfo/Europe")).expect("dir");
        std::fs::create_dir_all(d.join("zoneinfo/Asia")).expect("dir");
        std::fs::create_dir_all(d.join("run")).expect("dir");
        let f = ZoneFiles {
            link: d.join("run/localtime"),
            zoneinfo: d.join("zoneinfo"),
            table: d.join("zoneinfo/zone1970.tab"),
        };
        (Dir(d), f)
    }

    fn prefs(language: &str, region: &str) -> LibraryPrefs {
        LibraryPrefs {
            language: language.into(),
            explore_region: region.into(),
            ..LibraryPrefs::default()
        }
    }

    /// The setting's country first; else the language's; else the zone the link names, by an
    /// invented table; else the US (no link, a link elsewhere, no table, a zone not in it).
    #[test]
    fn the_region_is_the_setting_s_else_the_language_s_else_the_zone_s() {
        let (_d, f) = files("auto");
        assert_eq!(f.region(&prefs("en", "")), "US", "nothing there");
        std::fs::write(
            &f.table,
            "#codes\tcoordinates\tTZ\tcomments\nJP\t+353916+1394441\tAsia/Tokyo\n",
        )
        .expect("table");
        std::fs::write(f.zoneinfo.join("Asia/Tokyo"), b"TZif").expect("zone");
        std::os::unix::fs::symlink(f.zoneinfo.join("Asia/Tokyo"), &f.link).expect("link");
        assert_eq!(f.zone().as_deref(), Some("Asia/Tokyo"));
        assert_eq!(f.region(&prefs("en", "")), "JP");
        assert_eq!(f.region(&prefs("en-AU", "")), "AU", "the language's first");
        assert_eq!(f.region(&prefs("en-AU", "IE")), "IE", "the setting's first");
        // a link outside the zones: none
        std::fs::remove_file(&f.link).expect("unlink");
        std::os::unix::fs::symlink("/etc/hostname", &f.link).expect("link");
        assert_eq!(f.zone(), None);
        assert_eq!(f.region(&prefs("en", "")), "US");
        // a zone the table doesn't name
        std::fs::remove_file(&f.link).expect("unlink");
        std::fs::write(f.zoneinfo.join("Europe/Lisbon"), b"TZif").expect("zone");
        std::os::unix::fs::symlink(f.zoneinfo.join("Europe/Lisbon"), &f.link).expect("link");
        assert_eq!(f.region(&prefs("pt", "")), "US");
        // no table
        std::fs::remove_file(&f.table).expect("rm");
        assert_eq!(f.region(&prefs("en", "")), "US");
    }
}
