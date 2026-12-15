// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Links the system's SQLite (`libsqlite3`) and sets `cfg(tern_sqlite)` when it can.
//!
//! - For the Pi (aarch64 Linux, or `TERN_HW=1`, as tern-media's build script decides): always
//!   `-lsqlite3`, from the sysroot (LibreELEC's `sqlite` package installs `libsqlite3.so` and
//!   `sqlite3.h` there); a sysroot without it fails the link, loudly.
//! - On this machine: `libsqlite3.so` (the development link) where the usual library folders
//!   have it; failing that the runtime library itself, `libsqlite3.so.0`, by its exact name (the
//!   binding declares its own prototypes, so no header is needed); failing both, nothing is
//!   linked, `cfg(tern_sqlite)` stays unset, the binding's stand-ins refuse to open a database
//!   and the tests that need one say so and pass. `TERN_SQLITE=0` forces that path.

use std::env;
use std::path::Path;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(tern_sqlite)");
    println!("cargo::rerun-if-changed=build.rs");
    for var in ["TERN_HW", "TERN_SQLITE"] {
        println!("cargo::rerun-if-env-changed={var}");
    }
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let hw = match env::var("TERN_HW").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => arch == "aarch64" && os == "linux",
    };
    if hw {
        println!("cargo::rustc-link-lib=dylib=sqlite3");
        println!("cargo::rustc-cfg=tern_sqlite");
        return;
    }
    if env::var("TERN_SQLITE").as_deref() == Ok("0") {
        println!("cargo::warning=TERN_SQLITE=0: SQLite not linked; its tests are skipped");
        return;
    }
    let dirs = [
        format!("/usr/lib/{arch}-linux-gnu"),
        format!("/lib/{arch}-linux-gnu"),
        "/usr/lib64".to_string(),
        "/usr/lib".to_string(),
        "/usr/local/lib".to_string(),
    ];
    if dirs
        .iter()
        .any(|d| Path::new(d).join("libsqlite3.so").exists())
    {
        println!("cargo::rustc-link-lib=dylib=sqlite3");
        println!("cargo::rustc-cfg=tern_sqlite");
    } else if let Some(d) = dirs
        .iter()
        .find(|d| Path::new(d).join("libsqlite3.so.0").exists())
    {
        println!("cargo::rustc-link-search=native={d}");
        println!("cargo::rustc-link-lib=dylib:+verbatim=libsqlite3.so.0");
        println!("cargo::rustc-cfg=tern_sqlite");
    } else {
        println!(
            "cargo::warning=no libsqlite3 on this machine: tern-library's SQLite tests are skipped"
        );
    }
}
