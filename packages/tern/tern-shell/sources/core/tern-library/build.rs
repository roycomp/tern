// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Links the system's SQLite (`libsqlite3`) and sets `cfg(tern_sqlite)` when it can; for the
//! Pi, also FFmpeg (`cfg(tern_hw)`): csrc/ffpic.c compiled with the target's C compiler
//! against the sysroot's FFmpeg headers (rebuilt when one it includes changes) and linked
//! with libavformat, libavcodec, libswscale and libavutil, for src/ff.rs (TLS for HTTPS,
//! pictures decoded). On this machine (no FFmpeg development files) there is no `ff` module:
//! the host gives the library no network and no decoder.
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
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(tern_sqlite)");
    println!("cargo::rustc-check-cfg=cfg(tern_hw)");
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=csrc/ffpic.c");
    for var in [
        "TERN_HW",
        "TERN_SQLITE",
        "CC",
        "AR",
        "CFLAGS",
        "TERN_SYSROOT",
    ] {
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
        ffmpeg();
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

/// csrc/ffpic.c built into a static library and FFmpeg linked (the Pi's build).
fn ffmpeg() {
    println!("cargo::rustc-cfg=tern_hw");
    let out = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let lib = out.join("libternffpic.a");
    let obj = out.join("ffpic.o");
    let deps = out.join("ffpic.d");
    let cc = tool("CC", "gcc");
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=gnu11",
        "-O2",
        "-fPIC",
        "-Wall",
        "-Werror",
        "-c",
        "csrc/ffpic.c",
    ])
    .args(["-MD", "-MF"])
    .arg(&deps)
    .arg("-o")
    .arg(&obj);
    if let Ok(flags) = env::var("CFLAGS") {
        cmd.args(flags.split_whitespace());
    }
    if let Ok(sysroot) = env::var("TERN_SYSROOT") {
        cmd.arg(format!("--sysroot={sysroot}"));
    }
    run(&mut cmd, &cc);
    rerun_on_headers(&deps);
    let ar = tool("AR", "ar");
    let _ = std::fs::remove_file(&lib);
    run(Command::new(&ar).arg("crs").arg(&lib).arg(&obj), &ar);
    println!("cargo::rustc-link-search=native={}", out.display());
    println!("cargo::rustc-link-lib=static=ternffpic");
    for l in ["avformat", "avcodec", "swscale", "avutil"] {
        println!("cargo::rustc-link-lib={l}");
    }
}

fn run(cmd: &mut Command, name: &str) {
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("can't run {name}: {e}"));
    assert!(
        status.success(),
        "{name} failed: csrc/ffpic.c doesn't build against the sysroot's FFmpeg headers"
    );
}

/// A tool for the target: `<VAR>_<target>`, `TARGET_<VAR>`, `<VAR>` (cargo.sh and LibreELEC's
/// build set it to the cross tool), else `<target>-<default>` (as tern-media's build script).
fn tool(var: &str, default: &str) -> String {
    let target = env::var("TARGET").unwrap_or_default();
    let host = env::var("HOST").unwrap_or_default();
    for v in [
        format!("{var}_{}", target.replace('-', "_")),
        format!("TARGET_{var}"),
    ] {
        if let Ok(val) = env::var(&v) {
            println!("cargo::rerun-if-env-changed={v}");
            return val;
        }
    }
    match env::var(var) {
        Ok(v) => v,
        Err(_) if target != host => format!("{target}-{default}"),
        Err(_) => default.into(),
    }
}

/// Reruns this script when a header the C file included changes (the compiler's `-MD`
/// list).
fn rerun_on_headers(deps: &Path) {
    let Ok(text) = std::fs::read_to_string(deps) else {
        return;
    };
    let list = text.split_once(':').map_or("", |(_, rest)| rest);
    for path in list.split_whitespace().filter(|p| *p != "\\") {
        println!("cargo::rerun-if-changed={path}");
    }
}
