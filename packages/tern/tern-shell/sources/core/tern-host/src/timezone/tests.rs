// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The zones listed and checked in a zoneinfo folder of the test's own, the choice written
//! atomically into a folder of the test's own, and the tool run by a harmless stand-in (a
//! shell script that notes its arguments, or sleeps); never the box's paths.

use std::os::unix::fs::{PermissionsExt, symlink};

use super::*;

/// A fresh folder of the test's own, by its real path (`store::save` refuses a path through
/// a link, and the temporary folder may be one).
fn scratch(name: &str) -> PathBuf {
    let base = std::fs::canonicalize(std::env::temp_dir()).expect("the temp dir");
    let dir = base.join(format!("tern-tz-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch dir");
    dir
}

fn tzif(path: &Path) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
    std::fs::write(path, b"TZif2\0\0\0 a zone's rules").expect("a zone");
}

/// A zoneinfo folder as tzdata lays it out, smaller: zones by `Region/City` (one three deep),
/// old single names, a link inside and one leading out, files that are no zone, and the
/// folders of other copies.
fn zoneinfo(dir: &Path) -> PathBuf {
    let z = dir.join("zoneinfo");
    for name in [
        "Europe/Paris",
        "Europe/Berlin",
        "America/New_York",
        "America/Argentina/Buenos_Aires",
        "Etc/GMT+5",
        "UTC",
        "Japan",
        "Factory",
        "posixrules",
        "posix/Europe/Paris",
        "right/Europe/Paris",
        "Deep/A/B/C",
    ] {
        tzif(&z.join(name));
    }
    std::fs::write(z.join("zone.tab"), b"# a table\n").expect("a table");
    std::fs::write(z.join("leapseconds"), b"# leap seconds\n").expect("a table");
    std::fs::write(z.join("Europe/Not_A_Zone"), b"no magic here").expect("a file");
    symlink(z.join("Europe/Berlin"), z.join("Europe/Busingen")).expect("a link");
    tzif(&dir.join("outside/Zone"));
    symlink(dir.join("outside/Zone"), z.join("Europe/Outside")).expect("a link out");
    z
}

/// A stand-in for the tool: notes its arguments in `ran`, then sleeps `sleep` seconds (by
/// `exec`, so killing it leaves nothing behind).
fn tool(dir: &Path, sleep: u32) -> PathBuf {
    let path = dir.join("tern-timezone");
    let ran = dir.join("ran");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\nexec sleep {sleep}\n",
            ran.display()
        ),
    )
    .expect("the stand-in");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("mode");
    path
}

fn config(dir: &Path, sleep: u32) -> TimeZoneConfig {
    TimeZoneConfig {
        zoneinfo: zoneinfo(dir),
        choice: dir.join("config").join("tern-timezone"),
        tool: tool(dir, sleep),
        within: Duration::from_secs(5),
    }
}

/// What the stand-in noted, once it has (or empty after 5 s).
fn ran(dir: &Path) -> String {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let text = std::fs::read_to_string(dir.join("ran")).unwrap_or_default();
        if !text.is_empty() || Instant::now() >= end {
            return text;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_zone_is_a_tzif_file_inside_the_folder() {
    let dir = scratch("has");
    let z = zoneinfo(&dir);
    for name in [
        "Europe/Paris",
        "America/Argentina/Buenos_Aires",
        "Etc/GMT+5",
        "UTC",
        "Europe/Busingen",
    ] {
        assert!(has_zone(&z, name), "{name}");
    }
    for name in [
        "",
        "Europe",
        "Europe/Not_A_Zone",
        "Europe/Outside",
        "Europe/Nowhere",
        "zone.tab",
        "../outside/Zone",
        "/etc/localtime",
        "Europe//Paris",
        "Europe/Paris/",
    ] {
        assert!(!has_zone(&z, name), "{name:?}");
    }
    assert!(!has_zone(&dir.join("missing"), "Europe/Paris"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_zones_offered_are_the_folder_s_by_region_sorted() {
    let dir = scratch("list");
    let z = zoneinfo(&dir);
    assert_eq!(
        zones(&z),
        [
            "America/Argentina/Buenos_Aires",
            "America/New_York",
            "Etc/GMT+5",
            "Europe/Berlin",
            "Europe/Busingen",
            "Europe/Paris",
            "UTC",
        ]
    );
    assert!(zones(&dir.join("missing")).is_empty());
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).expect("a folder");
    assert!(zones(&empty).is_empty());
    // at most MAX_ZONES
    let many = dir.join("many");
    for i in 0..(MAX_ZONES + 5) {
        tzif(&many.join(format!("Region/Zone_{i:04}")));
    }
    let listed = zones(&many);
    assert_eq!(listed.len(), MAX_ZONES);
    assert_eq!(listed[0], "Region/Zone_0000");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A zone the folder has: written as one line, atomically (no temporary file left), and the
/// tool asked with `once`; automatic: an empty file, and the tool asked again.
#[test]
fn a_zone_is_written_atomically_and_the_tool_asked() {
    let dir = scratch("apply");
    let cfg = config(&dir, 0);
    let choice = cfg.choice.clone();
    let mut tz = TimeZone::new(cfg);
    assert_eq!(tz.apply("Europe/Paris"), Ok(()));
    assert_eq!(
        std::fs::read_to_string(&choice).expect("written"),
        "Europe/Paris\n"
    );
    let parent = choice.parent().expect("its folder");
    let names: Vec<String> = std::fs::read_dir(parent)
        .expect("the folder")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["tern-timezone"], "no temporary file left");
    assert_eq!(ran(&dir), "once\n");
    // automatic
    std::fs::remove_file(dir.join("ran")).expect("noted");
    assert_eq!(tz.apply(""), Ok(()));
    assert_eq!(std::fs::read_to_string(&choice).expect("written"), "");
    assert_eq!(ran(&dir), "once\n");
    drop(tz);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A zone the system lacks, a name the rule doesn't take, a choice that can't be written:
/// refused `Invalid`, the file as it was, the tool not run.
#[test]
fn a_zone_that_can_t_be_set_is_refused_and_nothing_written() {
    let dir = scratch("refuse");
    let cfg = config(&dir, 0);
    let choice = cfg.choice.clone();
    let mut tz = TimeZone::new(cfg.clone());
    assert_eq!(tz.apply("Europe/Paris"), Ok(()));
    assert_eq!(ran(&dir), "once\n");
    std::fs::remove_file(dir.join("ran")).expect("noted");
    for bad in [
        "Europe/Nowhere",
        "Europe/Outside",
        "../outside/Zone",
        "Europe/Not_A_Zone",
    ] {
        assert_eq!(tz.apply(bad), Err(Refusal::Invalid), "{bad}");
    }
    assert_eq!(
        std::fs::read_to_string(&choice).expect("kept"),
        "Europe/Paris\n"
    );
    // its folder is a file: can't be written
    let blocked = dir.join("blocked");
    std::fs::write(&blocked, b"a file").expect("a file");
    let mut tz2 = TimeZone::new(TimeZoneConfig {
        choice: blocked.join("tern-timezone"),
        ..cfg.clone()
    });
    assert_eq!(tz2.apply("Europe/Paris"), Err(Refusal::Failed));
    // under the shares: refused by the store's writer
    let mut tz3 = TimeZone::new(TimeZoneConfig {
        choice: PathBuf::from("/storage/network/share/tern-timezone"),
        ..cfg
    });
    assert_eq!(tz3.apply("Europe/Paris"), Err(Refusal::Failed));
    drop((tz, tz2, tz3));
    assert_eq!(
        std::fs::read_to_string(dir.join("ran")).unwrap_or_default(),
        "",
        "the tool not run"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The tool's exit is logged; one that runs too long is killed at `within`; the program
/// stopping kills it at once; a tool that can't start is reported.
#[test]
fn the_tool_is_waited_for_within_its_time_then_killed() {
    let dir = scratch("run");
    let stop = AtomicBool::new(false);
    let quick = tool(&dir, 0);
    assert_eq!(run(&quick, Duration::from_secs(5), &stop), Ran::Done(0));
    let slow = tool(&dir, 30);
    let t = Instant::now();
    assert_eq!(run(&slow, Duration::from_millis(200), &stop), Ran::TooLong);
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    stop.store(true, Ordering::Relaxed);
    let t = Instant::now();
    assert_eq!(run(&slow, Duration::from_secs(30), &stop), Ran::Stopped);
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert!(matches!(
        run(&dir.join("missing"), Duration::from_secs(1), &stop),
        Ran::NotStarted(_)
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The thread never holds the program: dropped while the tool runs, it kills the tool and
/// is joined at once.
#[test]
fn the_runner_stops_at_once_on_drop() {
    let dir = scratch("drop");
    let mut tz = TimeZone::new(TimeZoneConfig {
        within: Duration::from_secs(30),
        ..config(&dir, 30)
    });
    assert_eq!(tz.apply("UTC"), Ok(()));
    assert_eq!(ran(&dir), "once\n");
    // asked again while it runs: queued once, never blocking
    for _ in 0..5 {
        assert_eq!(tz.apply("Europe/Berlin"), Ok(()));
    }
    let t = Instant::now();
    drop(tz);
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_box_s_paths() {
    let cfg = TimeZoneConfig::on_the_box();
    assert_eq!(cfg.zoneinfo, Path::new("/usr/share/zoneinfo"));
    assert_eq!(cfg.choice, Path::new("/storage/.config/tern-timezone"));
    assert_eq!(cfg.tool, Path::new("/usr/bin/tern-timezone"));
    assert_eq!(cfg.within, Duration::from_secs(20));
}

/// At start the setting follows the choice file (the box goes by it): a zone the system has
/// is what it shows; no file, an empty one, a comment only or a zone the system lacks is
/// automatic, whatever the store or the image's defaults said.
#[test]
fn at_start_the_setting_follows_the_choice_file() {
    use tern_core::settings::Settings;
    use tern_core::store::Store;
    let dir = scratch("follow");
    let cfg = config(&dir, 0);
    let choice = cfg.choice.clone();
    std::fs::create_dir_all(choice.parent().expect("its folder")).expect("a folder");
    let tz = TimeZone::new(cfg);
    let zones = vec![
        "America/New_York".into(),
        "Europe/Paris".into(),
        "UTC".into(),
    ];
    let prefs = |image: &str, store: &str| {
        let none = |_: &str| None;
        let (p, _) = Prefs::new(
            Settings::default(),
            &none,
            Store::parse(image.as_bytes()).0,
            Store::parse(store.as_bytes()).0,
        );
        p.with_time_zones(zones.clone())
    };
    let stored_paris = "interface.time_zone=Europe/Paris\n";
    let image_utc = "interface.time_zone=UTC\n";
    // no file: automatic
    assert_eq!(tz.chosen(), "");
    let mut p = prefs("", stored_paris);
    assert!(tz.follow_choice(&mut p));
    assert_eq!(p.time_zone(), "");
    let mut p = prefs(image_utc, "");
    assert!(tz.follow_choice(&mut p));
    assert_eq!(
        p.time_zone(),
        "",
        "an image's zone gives way to the file's absence"
    );
    let mut p = prefs("", "");
    assert!(!tz.follow_choice(&mut p), "already automatic");
    // a zone by hand: shown, whatever the store said
    for (text, zone) in [
        ("Europe/Paris\n", "Europe/Paris"),
        (
            "# by hand\n\n  America/New_York  # here\nUTC\n",
            "America/New_York",
        ),
        ("UTC", "UTC"),
    ] {
        std::fs::write(&choice, text).expect("a choice");
        assert_eq!(tz.chosen(), zone, "{text:?}");
        let mut p = prefs(image_utc, stored_paris);
        assert_eq!(tz.follow_choice(&mut p), zone != "Europe/Paris");
        assert_eq!(p.time_zone(), zone);
        let mut p = prefs("", "");
        assert!(tz.follow_choice(&mut p));
        assert_eq!(p.time_zone(), zone);
    }
    // nothing usable in it: automatic, as the service looks the zone up then
    for text in [
        "",
        "\n  \n",
        "# nothing\n",
        "Europe/Nowhere\n",
        "../etc/passwd\n",
    ] {
        std::fs::write(&choice, text).expect("a choice");
        assert_eq!(tz.chosen(), "", "{text:?}");
        let mut p = prefs("", stored_paris);
        assert!(tz.follow_choice(&mut p));
        assert_eq!(p.time_zone(), "");
    }
    drop(tz);
    let _ = std::fs::remove_dir_all(&dir);
}
