// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The store put in order: what is kept from an image, what is pruned, and above all what never
//! is. Every key, address and name here is invented.

use super::super::*;
use super::*;
use crate::store::Store;

const IMAGE: &str = "player.audio_language=ger,eng\nradarr.url=http://arr.example:7878\n";
const KEYS: &str = "library.tmdb_key=invented-one\nradarr.api_key=invented-two\n";

fn store(text: &str) -> Store {
    let (store, warning) = Store::parse(text.as_bytes());
    assert_eq!(warning, None);
    store
}

fn prefs(image: &str, keys: &str, own: &str) -> Prefs {
    Prefs::new(Settings::default(), &|_| None, store(image), store(own))
        .0
        .with_keys(store(keys))
}

/// `text` with the line of the set it was put in order by.
fn of_today(text: &str) -> String {
    format!("{text}{VERSION_KEY}={VERSION}\n")
}

fn lines(p: &Prefs) -> Vec<(String, String)> {
    let entries = p.store().entries();
    entries.map(|(k, v)| (k.into(), v.into())).collect()
}

fn a_tv() -> Detected {
    let mode = |m: &str| ModeKey::parse(m).expect("a mode");
    let mut cache = Store::new();
    for (key, value) in [
        ("cache.sink", "Test TV"),
        ("cache.modes", "3840x2160@60,1920x1080@60,1920x1080@50"),
        ("cache.preferred", "3840x2160@60"),
        ("cache.hdr", "pq,hlg"),
        ("cache.audio", "ac3,eac3"),
        ("cache.channels", "8"),
    ] {
        cache.set(key, value);
    }
    let tv = Detected::from_store(&cache).expect("a cache that reads");
    assert!(tv.modes.contains(&mode("1920x1080@60")));
    tv
}

#[test]
fn what_only_the_image_has_becomes_the_box_s_own() {
    let mut p = prefs(IMAGE, KEYS, "ui.glass_frost=30\n");
    let shown = (p.settings(), p.library(), p.arr());
    let done = p.tidy();
    assert_eq!(
        done.kept,
        [
            "player.audio_language",
            "library.tmdb_key",
            "radarr.url",
            "radarr.api_key"
        ]
    );
    assert!(done.pruned.is_empty() && done.renamed.is_empty());
    assert_eq!((p.settings(), p.library(), p.arr()), shown);
    let own = p.store_text();
    assert!(own.contains("\nui.glass_frost=30\n"));
    // names only
    let said = done.said().join("\n");
    assert!(said.contains("4 of the image's kept") && said.contains("library.tmdb_key"));
    assert!(!said.contains("invented") && !said.contains("example"));
    // once: nothing more to do at the next start
    assert_eq!(p.tidy(), Tidied::default());
    assert_eq!(p.store_text(), own);

    // a later image with nothing of them, and one with other values, change nothing
    let other = "player.audio_language=fra\nradarr.url=http://other.example\n";
    let other_keys = "library.tmdb_key=another\nradarr.api_key=another\n";
    for (image, keys) in [("", ""), (other, other_keys)] {
        let mut later = prefs(image, keys, &own);
        assert_eq!(later.tidy(), Tidied::default());
        assert_eq!(later.store_text(), own);
        assert_eq!((later.settings(), later.library(), later.arr()), shown);
    }
    // what a later image has and the box doesn't is taken
    let mut later = prefs("sonarr.url=http://son.example\n", KEYS, &own);
    assert_eq!(later.tidy().kept, ["sonarr.url"]);

    // back to the default is the image's, and kept again at the next start
    assert_eq!(later.reset(LIBRARY_TMDB_KEY), Ok(true));
    assert_eq!(later.library().tmdb_key.as_deref(), Some("invented-one"));
    assert_eq!(later.tidy().kept, ["library.tmdb_key"]);
}

#[test]
fn what_the_box_has_itself_isn_t_replaced_even_if_empty() {
    // the key taken out, the address changed, some of it as the image has it
    let own = "library.tmdb_key=\nradarr.url=http://mine.example\nradarr.api_key=\n\
               player.audio_language=ger,eng\n";
    let mut p = prefs(IMAGE, KEYS, own);
    assert_eq!(p.tidy(), Tidied::default());
    assert_eq!(p.store(), &store(&of_today(own)));
    assert_eq!(p.library().tmdb_key, None);
    // the image's own empty and unusable values are no values; nor is a key among its defaults,
    // or a default among its keys
    let image = "explore.region=\nlibrary.adult=perhaps\nlibrary.mdblist_key=invented\n\
                 some.future=1\nsetup.done=on\ncache.sink=image\nvideo.modes=x\naudio.channels=8\n";
    let mut p = prefs(image, "sonarr.api_key=\nui.glass_blur=off\n", "");
    assert_eq!(p.tidy(), Tidied::default());
    assert_eq!(p.store(), &store(&of_today("")));
}

/// While its Auto is on nothing uses what the image or the store has for a member, and turning it
/// off writes what is shown.
#[test]
fn an_auto_group_s_members_are_kept_only_with_its_auto_off() {
    let members = "video.hdr10=off\nvideo.modes_off=1920x1080@50\naudio.dts=on\n";
    let mut p = prefs(members, "", "");
    assert_eq!(p.tidy(), Tidied::default());

    let off = format!("{members}video.auto=off\n");
    let mut p = prefs(&off, "", "");
    p.sink_detected(a_tv());
    let shown = p.settings();
    assert_eq!(
        p.tidy().kept,
        ["video.auto", "video.hdr10", "video.modes_off"]
    );
    assert_eq!(p.settings(), shown);
    assert!(!shown.hdr10_output && shown.modes_off.len() == 1);
    // the user has it on: the image's off doesn't count, nor do its members
    let mut p = prefs(&off, "", "video.auto=on\n");
    assert_eq!(p.tidy(), Tidied::default());
    assert!(p.settings().hdr10_output);
}

/// What the wizard goes by is decided before the image's values are in the store.
#[test]
fn a_new_box_with_the_image_s_values_still_shows_its_setup() {
    let mut p = prefs(IMAGE, KEYS, "");
    assert!(p.first_start(false));
    assert_eq!(p.tidy().kept.len(), 4);
    assert!(!p.setup_done());
    let mut again = prefs(IMAGE, KEYS, &p.store_text());
    assert!(!again.first_start(true));
    assert!(!again.setup_done());
}

/// A box's store as it is today: nothing of it goes, whatever is known of the TV, the time zones
/// or the kernel at the time.
#[test]
fn a_real_store_loses_nothing() {
    let own = "\
# Tern's settings, written by tern-shell's settings screen: key=value, one a line.
cache.audio=ac3,eac3,truehd
cache.channels=8
cache.hdr=pq,hlg
cache.modes=3840x2160@60,3840x2160@23.976,1920x1080@60
cache.preferred=3840x2160@60
cache.sink=Test TV
explore.english_only=off
explore.region=JP
interface.hero_seconds=12
library.language=en-GB
library.picture_cache_mb=4096
network.wait_at_boot=on
radarr.quality_profile=Any one, 2160p
radarr.url=http://arr.example:7878
setup.done=on
sonarr.url=https://son.example/tv
ui.debug_overlay=off
ui.glass_blur=on
ui.glass_frost=40
ui.sort.films=18
ui.sort.shows=3
";
    let mut with_tv = prefs("", "", own);
    with_tv.sink_detected(a_tv());
    // (the TV there writes its own cache, this one's)
    let cached: Vec<_> = lines(&prefs("", "", own))
        .into_iter()
        .filter(|(k, _)| !k.starts_with("cache."))
        .collect();
    for mut p in [
        prefs("", "", own),
        prefs(IMAGE, KEYS, own).with_suspend(false),
        prefs("", "", own).with_time_zones(vec!["Etc/UTC".into()]),
        with_tv,
    ] {
        let before = lines(&p);
        let done = p.tidy();
        assert!(done.pruned.is_empty() && done.renamed.is_empty());
        let after = lines(&p);
        assert_eq!(after[..before.len()], before[..]);
        assert!(cached.iter().all(|line| after.contains(line)));
        assert_eq!(before.len(), 21);
    }
    let mut p = prefs("", "", own);
    p.tidy();
    assert_eq!(p.store_text(), of_today(own));
    let kept = p.store_to_back_up();
    assert_eq!(
        kept.entries().count(),
        15,
        "all but the box's 7, and the set"
    );
}

/// Every setting given every value a UI can give it, with the Auto groups on and off: what the
/// program writes, it never prunes.
#[test]
fn nothing_the_program_writes_is_pruned() {
    let mut p = Prefs::defaults().with_time_zones(vec!["Etc/UTC".into()]);
    p.first_start(false);
    p.sink_detected(a_tv());
    let check = |p: &mut Prefs| {
        let before = lines(p);
        assert!(before.iter().all(|(k, _)| known(k)), "{before:?}");
        assert_eq!(p.tidy(), Tidied::default());
        assert!(before.iter().all(|line| lines(p).contains(line)));
    };
    check(&mut p);
    for group in Group::ALL {
        assert!(p.set_auto(group, false));
    }
    check(&mut p);
    let mut set = 0;
    for s in p.all() {
        let values: Vec<Value> = match &s.kind {
            Kind::Switch => vec![Value::Switch(true), Value::Switch(false)],
            Kind::Choice { options } => options.iter().cloned().map(Value::Choice).collect(),
            Kind::Number { min, max, .. } => vec![Value::Number(*min), Value::Number(*max)],
            Kind::Text { rule, suggestions } => {
                let own = match rule {
                    TextRule::ArrUrl => "https://arr.example/a/",
                    TextRule::Plain => "a name, with é and 1",
                    TextRule::Languages => "ger, any",
                    TextRule::Locale => "de",
                    TextRule::TimeZone | TextRule::Region => "",
                };
                let all = suggestions.iter().cloned().chain([own.to_string()]);
                all.map(Value::Text).collect()
            }
            Kind::List { items } => vec![Value::List(
                items.iter().map(|m| (m.clone(), false)).collect(),
            )],
            Kind::Secret => vec![Value::Text("k-1".into()), Value::Text(String::new())],
            Kind::Info => continue,
        };
        assert!(!values.is_empty(), "{}", s.key);
        for value in values {
            assert!(p.set(s.key, &value).is_ok(), "{} {value:?}", s.key);
            check(&mut p);
        }
        set += 1;
    }
    assert!(set > 50);
    for group in Group::ALL {
        assert!(p.set_auto(group, true));
    }
    check(&mut p);
}

/// Every name of the form of a setting's in this folder's sources is a line of the store's that
/// `known` knows. A setting that isn't kept under its name is named here.
#[test]
fn every_name_in_the_settings_sources_is_known() {
    const NO_LINE: [&str; 2] = [VIDEO_MODES, AUDIO_CHANNELS];
    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("the sources") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.file_name().is_some_and(|n| n != "tests.rs") {
                out.push(path);
            }
        }
    }
    let named = |s: &str| {
        s.contains('.')
            && s.split('.').all(|part| {
                part.starts_with(|c: char| c.is_ascii_lowercase())
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            })
    };
    let mut files = Vec::new();
    sources(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/prefs"),
        &mut files,
    );
    assert!(files.len() >= 5);
    let mut seen = std::collections::BTreeSet::new();
    for file in &files {
        let text = std::fs::read_to_string(file).expect("read");
        let code = text.split("#[cfg(test)]").next().unwrap_or("");
        for line in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
            for (i, literal) in line.split('"').enumerate() {
                if i % 2 == 1 && named(literal) {
                    assert!(
                        known(literal) != NO_LINE.contains(&literal),
                        "{literal} ({}): is it a line of the store's? Then `known` must say so",
                        file.display()
                    );
                    seen.insert(literal.to_string());
                }
            }
        }
    }
    let lines = DEFS.iter().map(|d| d.key).chain(detect::CACHE);
    for key in lines.chain([VIDEO_MODES_OFF, VERSION_KEY]) {
        assert!(seen.contains(key), "{key} isn't found by this test");
    }
    for (format, _, _) in FORMATS {
        assert!(known(&format!("audio.{format}")));
    }
    for key in ["video.mode", "videoauto", "cache.other", "", "setup", "ui"] {
        assert!(!known(key), "{key}");
    }
}

/// The mark in [`SETS`]: every line known, and what values it takes.
#[test]
fn a_change_of_the_settings_has_its_mark() {
    let mut set = String::new();
    let p = Prefs::defaults();
    for d in &DEFS {
        let options = match d.shape {
            Shape::Choice => p.choice(d.key, None).0,
            Shape::Steps => SKIP_STEPS.map(str::to_string).to_vec(),
            _ => Vec::new(),
        };
        set += &format!("{} {:?} {options:?}\n", d.key, d.shape);
    }
    set += &format!("{:?}\n", (detect::CACHE, VIDEO_MODES_OFF, VERSION_KEY));
    // FNV-1a
    let mark = set.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    assert_eq!(
        SETS.last(),
        Some(&mark),
        "the settings changed: add {mark:#010x} at the end of SETS (tidy.rs), so that an older \
         Tern leaves the new ones alone; a renamed one goes into RENAMED too"
    );
}

/// A box from the Tern before the skips' settings: its lines stay, and the new ones, once set,
/// are kept, pruned of what they can't take, and backed up like any.
#[test]
fn an_older_tern_s_store_stays_and_takes_the_skips() {
    let own = "player.skip_without_chapters=10\nplayer.subtitles=on\nui.glass_frost=40\n";
    let mut p = prefs("", "", &format!("{own}{VERSION_KEY}=1\n"));
    assert_eq!(p.tidy(), Tidied::default());
    assert_eq!(p.store(), &store(&of_today(own)));
    assert_ne!(VERSION, 1, "the skips have a mark of their own");

    let steps = "player.skip_steps=-30,-10,10\nplayer.skip_delay=500\n";
    for line in [steps, "player.skip_steps=none\nplayer.skip_delay=0\n"] {
        let mut p = prefs("", "", &format!("{own}{line}"));
        assert_eq!(p.tidy(), Tidied::default());
        let whole = store(&of_today(&format!("{own}{line}")));
        assert_eq!(p.store(), &whole);
        let kept = p.store_to_back_up();
        assert_eq!(kept, whole);
        let (restored, done) = Prefs::defaults().restored(kept);
        assert_eq!(done, Tidied::default());
        for key in [PLAYER_SKIP_STEPS, PLAYER_SKIP_DELAY] {
            assert_eq!(restored.setting(key), p.setting(key));
        }
    }
    let mut p = prefs("", "", "player.skip_steps=-10,7\nplayer.skip_delay=9000\n");
    let pruned = p.tidy().pruned;
    assert_eq!(pruned, [PLAYER_SKIP_STEPS, PLAYER_SKIP_DELAY]);
    // the image's own are kept as any
    let mut p = prefs("player.skip_steps=none\n", "", "");
    assert_eq!(p.tidy().kept, [PLAYER_SKIP_STEPS]);
}

#[test]
fn what_this_version_doesn_t_use_is_removed() {
    let own = "\
# by hand
some.old_setting=1
ui.glass_frost=30
library.adult=perhaps
interface.hero_seconds=3000
video.mode.1920x1080@60=off
audio.channels=8
radarr.url=not an address
player.audio_language=ger
";
    let mut p = prefs(IMAGE, KEYS, own);
    let shown = (p.settings(), p.library(), p.arr());
    let done = p.tidy();
    assert_eq!(
        done.pruned,
        [
            "some.old_setting",
            "library.adult",
            "interface.hero_seconds",
            "video.mode.1920x1080@60",
            "audio.channels",
            "radarr.url"
        ]
    );
    // the default counts, as it did: the image's, where it has one
    assert_eq!(
        done.kept,
        ["library.tmdb_key", "radarr.url", "radarr.api_key"]
    );
    assert_eq!((p.settings(), p.library(), p.arr()), shown);
    assert!(
        p.store_text()
            .starts_with("# by hand\nui.glass_frost=30\nplayer.audio_language=ger\n")
    );
    let said = done.said().join("\n");
    assert!(said.contains("6 that this version doesn't use removed: some.old_setting, "));
    assert!(!said.contains("perhaps") && !said.contains("address"));
    assert_eq!(p.tidy(), Tidied::default());
    // a long list is cut
    let many: String = (0..100).map(|n| format!("old.k{n}=1\n")).collect();
    let said = prefs("", "", &many).tidy().said().join("\n");
    assert!(said.ends_with(", old.k23 and 76 more"), "{said}");
}

#[test]
fn an_older_tern_leaves_a_newer_one_s_settings() {
    let newer = VERSION + 1;
    for by in [newer.to_string(), "900".into(), String::new(), "?".into()] {
        let own =
            format!("ui.new_look=on\nui.glass_frost=300\nlibrary.adult=on\n{VERSION_KEY}={by}\n");
        let mut p = prefs(IMAGE, "", &own);
        let done = p.tidy();
        assert!(done.pruned.is_empty(), "{by}");
        assert_eq!(done.kept, ["player.audio_language", "radarr.url"]);
        assert!(p.store_text().contains(&own), "{by}");
        // it goes by its own default, and its backup has what it knows
        assert_eq!(
            p.settings().ui_glass_frost,
            Settings::default().ui_glass_frost
        );
        let kept = p.store_to_back_up();
        let keys: Vec<&str> = kept.entries().map(|(k, _)| k).collect();
        assert_eq!(
            keys,
            [
                "library.adult",
                "player.audio_language",
                "radarr.url",
                VERSION_KEY
            ]
        );
        assert_eq!(kept.get(VERSION_KEY), Some(VERSION.to_string().as_str()));
    }
    // from before there was a number, or of the same settings: pruned
    for by in ["", &format!("{VERSION_KEY}=0\n"), &of_today("")] {
        let mut p = prefs("", "", &format!("ui.new_look=on\n{by}"));
        assert_eq!(p.tidy().pruned, ["ui.new_look"]);
        assert_eq!(p.store(), &store(&of_today("")));
    }
}

#[test]
fn a_renamed_setting_keeps_its_value() {
    let table = [("ui.a", "ui.b"), ("ui.b", "ui.c"), ("ui.x", "ui.y")];
    let mut own = store("ui.a=1\nui.x=2\nui.y=3\n");
    let done = rename(&mut own, &table);
    assert_eq!(done.len(), 3);
    assert_eq!(
        own,
        store("ui.y=3\nui.c=1\n"),
        "the new line stays as it is"
    );
    assert_eq!(rename(&mut own, &table), []);
    let said = Tidied {
        renamed: done,
        ..Tidied::default()
    };
    assert_eq!(said.said()[0], "settings: ui.a is ui.b now");
    // today's: from a name no longer used to one that is, now or after another line of it
    for (i, (old, new)) in RENAMED.iter().enumerate() {
        assert!(!known(old), "{old}");
        assert!(known(new) || RENAMED[i..].iter().any(|(o, _)| o == new));
    }
}

/// A backup's settings go the same way, an older Tern's without the image's keys among them.
#[test]
fn a_restored_store_is_put_in_order_too() {
    let now = prefs(
        IMAGE,
        KEYS,
        "setup.done=on\ncache.sink=new\nui.glass_frost=10\n",
    );
    let old = "some.old_setting=1\nlibrary.adult=on\nsetup.done=off\ncache.sink=old\n";
    let (after, done) = now.restored(store(old));
    assert_eq!(done.pruned, ["some.old_setting"]);
    assert_eq!(done.kept.len(), 4, "the image's, at once");
    assert_eq!(after.library().tmdb_key.as_deref(), Some("invented-one"));
    assert!(
        after
            .store_text()
            .ends_with("setup.done=on\ncache.sink=new\n")
    );
    assert_eq!(after.store().get(UI_GLASS_FROST), None);
    let mut again = after.clone();
    assert_eq!(
        again.tidy(),
        Tidied::default(),
        "nothing is left for the start"
    );
    assert_eq!(again, after);
    // a newer Tern's: left, for the day it is back
    let newer = format!("ui.new_look=on\n{VERSION_KEY}={}\n", VERSION + 1);
    let (after, done) = now.restored(store(&newer));
    assert!(done.pruned.is_empty());
    assert_eq!(after.store().get("ui.new_look"), Some("on"));
    assert_eq!(after.clone().tidy(), Tidied::default());
    // nothing the user set: nothing to back up
    let empty = prefs(
        "",
        "",
        "setup.done=on\ncache.sink=new\nsettings.version=1\n",
    );
    assert_eq!(empty.store_to_back_up(), Store::new());
}
