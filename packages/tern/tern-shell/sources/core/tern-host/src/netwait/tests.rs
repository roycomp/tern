// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The marker written, removed and followed in a folder of the test's own; never the box's
//! path.

use std::path::Path;

use super::*;

/// A fresh folder of the test's own, by its real path (`store::save` refuses a path through
/// a link, and the temporary folder may be one).
fn scratch(name: &str) -> PathBuf {
    let base = std::fs::canonicalize(std::env::temp_dir()).expect("the temp dir");
    let dir = base.join(format!("tern-netwait-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch dir");
    dir
}

fn marker(dir: &Path) -> PathBuf {
    dir.join("config").join("tern-no-network-wait")
}

/// The files in the marker's folder, sorted (no temporary file left behind).
fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir.join("config"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

#[test]
fn the_box_s_marker_is_on_its_own_storage() {
    assert_eq!(
        NetworkWait::on_the_box().marker,
        Path::new("/storage/.config/tern-no-network-wait")
    );
}

/// No marker: the box waits, and the setting (on by default) is left as it is.
#[test]
fn with_no_marker_the_box_waits_and_the_default_stands() {
    let dir = scratch("default");
    let nw = NetworkWait::new(marker(&dir));
    assert!(nw.waits());
    let mut prefs = Prefs::defaults();
    assert!(prefs.network_wait_at_boot());
    assert!(!nw.follow_marker(&mut prefs));
    assert!(prefs.network_wait_at_boot());
    assert!(
        prefs
            .describe()
            .contains("network.wait_at_boot=On (default)")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Off writes an empty marker (its folder made if missing), atomically: nothing else left
/// beside it; off again keeps it.
#[test]
fn off_creates_an_empty_marker() {
    let dir = scratch("off");
    let nw = NetworkWait::new(marker(&dir));
    assert_eq!(nw.apply(false), Ok(()));
    assert_eq!(
        std::fs::read(marker(&dir)).expect("the marker"),
        b"",
        "an empty file"
    );
    assert!(!nw.waits());
    assert_eq!(
        names(&dir),
        ["tern-no-network-wait"],
        "no temporary file left"
    );
    assert_eq!(nw.apply(false), Ok(()));
    assert!(!nw.waits());
    let _ = std::fs::remove_dir_all(&dir);
}

/// On removes the marker; on with none there (or no folder at all) is no error.
#[test]
fn on_removes_the_marker() {
    let dir = scratch("on");
    let nw = NetworkWait::new(marker(&dir));
    assert_eq!(nw.apply(true), Ok(()), "no folder yet");
    std::fs::create_dir_all(dir.join("config")).expect("the folder");
    std::fs::write(marker(&dir), b"").expect("a marker");
    assert!(!nw.waits());
    assert_eq!(nw.apply(true), Ok(()));
    assert!(nw.waits());
    assert!(names(&dir).is_empty());
    assert_eq!(nw.apply(true), Ok(()), "already gone");
    let _ = std::fs::remove_dir_all(&dir);
}

/// At start the setting follows a marker there (off), whatever the store says; and the
/// store's off follows a marker gone (on).
#[test]
fn the_setting_follows_the_marker_at_start() {
    let dir = scratch("follow");
    let nw = NetworkWait::new(marker(&dir));
    std::fs::create_dir_all(dir.join("config")).expect("the folder");
    std::fs::write(marker(&dir), b"").expect("a marker");
    let mut prefs = Prefs::defaults();
    assert!(nw.follow_marker(&mut prefs));
    assert!(!prefs.network_wait_at_boot());
    assert!(!nw.follow_marker(&mut prefs), "already follows it");
    // the marker removed by hand: the store's off gives way
    std::fs::remove_file(marker(&dir)).expect("removed");
    assert!(nw.follow_marker(&mut prefs));
    assert!(prefs.network_wait_at_boot());
    // anything at the path counts, as the unit's test sees it
    std::fs::write(marker(&dir), b"not empty\n").expect("a marker with text");
    assert!(!nw.waits());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A marker that can't be written or removed is refused `Failed`, and nothing changes.
#[test]
fn a_marker_that_can_t_be_kept_is_refused() {
    let dir = scratch("fail");
    // its folder is a file: can't be written
    let blocked = dir.join("blocked");
    std::fs::write(&blocked, b"a file").expect("a file");
    let nw = NetworkWait::new(blocked.join("tern-no-network-wait"));
    assert_eq!(nw.apply(false), Err(Refusal::Failed));
    // under the shares: refused by the store's writer, either way
    let share = NetworkWait::new(PathBuf::from("/storage/network/share/tern-no-network-wait"));
    assert_eq!(share.apply(false), Err(Refusal::Failed));
    assert_eq!(share.apply(true), Err(Refusal::Failed));
    // a folder where the marker is: it can't be removed, and stays
    let nw = NetworkWait::new(marker(&dir));
    std::fs::create_dir_all(marker(&dir)).expect("a folder in the way");
    assert_eq!(nw.apply(true), Err(Refusal::Failed));
    assert!(marker(&dir).is_dir());
    assert!(!nw.waits());
    let _ = std::fs::remove_dir_all(&dir);
}
