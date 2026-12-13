// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The guard against a catch-all arm over the API's enums, shown failing: clippy's driver is
//! run on three small crates built on tern-api, written here into a temporary directory,
//! never into the program. One matches `tern_api::input::KeyState` with a wildcard arm
//! (planted), and must fail; one does the same under an `allow` of the lint, and must fail
//! too (the lint is forbidden, so no source can undo it); the third names each variant, and
//! must pass (so the setup works and it is the wildcard that fails the others). The lint's
//! level is this crate's own, read from its manifest (`[lints.clippy]
//! wildcard_enum_match_arm = "forbid"`), which the layering test
//! (core/tern-core/tests/layering.rs) requires of every front end.
//!
//! It needs `clippy-driver` (in the repository's `.work/rust-tools/bin/`, where
//! `tools/tern/cargo.sh`'s first `clippy` or `fmt` installs it, or else on the PATH) and
//! tern-api's library as cargo built it for this test.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

const PLANTED: &str = "\
use tern_api::input::KeyState;

pub fn down(state: KeyState) -> bool {
    match state {
        KeyState::Pressed => true,
        _ => false,
    }
}
";

const ALLOWED: &str = "\
use tern_api::input::KeyState;

#[allow(clippy::wildcard_enum_match_arm)]
pub fn down(state: KeyState) -> bool {
    match state {
        KeyState::Pressed => true,
        _ => false,
    }
}
";

const NAMED: &str = "\
use tern_api::input::KeyState;

pub fn down(state: KeyState) -> bool {
    match state {
        KeyState::Pressed => true,
        KeyState::Repeated | KeyState::Released => false,
    }
}
";

/// The lint's level in this crate's manifest, as a command-line flag: forbidden, or an error.
fn level() -> Result<&'static str, String> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let text =
        std::fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let mut table = "";
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            table = line;
        } else if table == "[lints.clippy]"
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "wildcard_enum_match_arm"
        {
            return match value.trim().trim_matches('"') {
                "forbid" => Ok("-F"),
                other => Err(format!("the lint is {other:?} here, not forbidden")),
            };
        }
    }
    Err(format!(
        "{}: no `wildcard_enum_match_arm` under [lints.clippy]",
        manifest.display()
    ))
}

/// `clippy-driver`: the repository's own in `.work/rust-tools/bin/` (the toolchain cargo.sh
/// built tern-api with, so its metadata reads), else the first on the PATH.
fn driver() -> Option<PathBuf> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../../..");
    [repo.join(".work/rust-tools/bin")]
        .into_iter()
        .chain(
            std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
                .unwrap_or_default(),
        )
        .map(|dir| dir.join("clippy-driver"))
        .find(|f| f.is_file())
}

/// The newest `libtern_api-*.rlib` near this test's executable: in `deps/` beside it (cargo's
/// old layout) or in `build/tern-api/*/out/` (its build directory's layout since 2026).
fn tern_api() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut look = |dir: &Path| {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("libtern_api-")
                && name.ends_with(".rlib")
                && let Ok(t) = e.metadata().and_then(|m| m.modified())
            {
                found.push((t, e.path()));
            }
        }
    };
    for up in exe.ancestors().skip(1).take(5) {
        look(&up.join("deps"));
        look(up);
        for e in std::fs::read_dir(up.join("build/tern-api"))
            .into_iter()
            .flatten()
            .flatten()
        {
            look(&e.path().join("out"));
        }
    }
    found.into_iter().max().map(|(_, p)| p)
}

/// Clippy over `source` as a library crate on tern-api: whether it passed, and what it said.
fn clippy(
    driver: &Path,
    api: &Path,
    level: &str,
    dir: &Path,
    name: &str,
    source: &str,
) -> (bool, String) {
    let file = dir.join(format!("{name}.rs"));
    if let Err(e) = std::fs::write(&file, source) {
        return (false, format!("{}: {e}", file.display()));
    }
    let out = Command::new(driver)
        .args([
            "--edition",
            "2024",
            "--crate-type",
            "lib",
            "--crate-name",
            name,
        ])
        .args(["--emit", "metadata", "--out-dir"])
        .arg(dir)
        .args([level, "clippy::wildcard_enum_match_arm"])
        .arg("--extern")
        .arg(format!("tern_api={}", api.display()))
        .arg(&file)
        .output();
    match out {
        Ok(o) => (
            o.status.success(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        ),
        Err(e) => (false, format!("{}: {e}", driver.display())),
    }
}

#[test]
fn a_planted_wildcard_over_an_api_enum_fails_the_lint() {
    let level = level().unwrap_or_else(|e| panic!("{e}"));
    let driver = driver().unwrap_or_else(|| {
        panic!(
            "no clippy-driver in .work/rust-tools/bin or on the PATH: run tools/tern/cargo.sh \
             clippy once (it installs it), then the tests through tools/tern/cargo.sh"
        )
    });
    let api = tern_api().unwrap_or_else(|| {
        panic!("no libtern_api-*.rlib near this test's executable: has cargo's layout moved?")
    });
    let dir = std::env::temp_dir().join(format!("tern-wildcards-{}", std::process::id()));
    let made = std::fs::create_dir_all(&dir);
    let named = clippy(&driver, &api, level, &dir, "named", NAMED);
    let planted = clippy(&driver, &api, level, &dir, "planted", PLANTED);
    let allowed = clippy(&driver, &api, level, &dir, "allowed", ALLOWED);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(made.is_ok(), "{}: {made:?}", dir.display());
    assert!(
        named.0,
        "the crate with every variant named should pass clippy ({}):\n{}",
        driver.display(),
        named.1
    );
    assert!(
        !planted.0
            && planted
                .1
                .contains("wildcard match will also match any future added variants"),
        "the planted wildcard should fail clippy's wildcard_enum_match_arm:\n{}",
        planted.1
    );
    assert!(
        !allowed.0 && allowed.1.contains("incompatible with previous forbid"),
        "an `allow` of the forbidden lint should fail the build:\n{}",
        allowed.1
    );
}
