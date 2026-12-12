// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! For the Pi (aarch64 Linux, or TERN_HW=1): sets `cfg(tern_hw)`, links libdrm, and compiles
//! csrc/drm_layout.c with the target's C compiler against the sysroot's headers. That file
//! only holds checks: the libdrm struct layouts, constants and prototypes written by hand in
//! src/drm.rs are compared with the real headers (rebuilt when one of them changes). On this
//! machine (no libdrm development files) the crate builds with the fake device only.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(tern_hw)");
    println!("cargo::rerun-if-changed=csrc/drm_layout.c");
    println!("cargo::rerun-if-env-changed=TERN_HW");
    println!("cargo::rerun-if-env-changed=CC");
    println!("cargo::rerun-if-env-changed=TERN_SYSROOT");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let hw = match env::var("TERN_HW").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => arch == "aarch64" && os == "linux",
    };
    if !hw {
        return;
    }
    println!("cargo::rustc-cfg=tern_hw");
    println!("cargo::rustc-link-lib=drm");
    let cc = target_cc();
    let dir = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let out = dir.join("drm_layout.o");
    let deps = dir.join("drm_layout.d");
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c11",
        "-Wall",
        "-Werror",
        "-c",
        "csrc/drm_layout.c",
        "-MD",
        "-MF",
    ])
    .arg(&deps)
    .arg("-o")
    .arg(&out);
    if let Ok(sysroot) = env::var("TERN_SYSROOT") {
        cmd.arg(format!("--sysroot={sysroot}"));
    }
    cmd.arg("-I=/usr/include/libdrm");
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("can't run the C compiler {cc}: {e}"));
    assert!(
        status.success(),
        "csrc/drm_layout.c: the hand-written libdrm layouts don't match the headers"
    );
    rerun_on_headers(&deps);
}

/// The C compiler for the target: CC_<target>, TARGET_CC, CC (cargo.sh and LibreELEC's build
/// set it to the cross compiler), else <target>-gcc.
fn target_cc() -> String {
    let target = env::var("TARGET").unwrap_or_default();
    let host = env::var("HOST").unwrap_or_default();
    for var in [
        format!("CC_{}", target.replace('-', "_")),
        "TARGET_CC".to_string(),
    ] {
        if let Ok(v) = env::var(&var) {
            println!("cargo::rerun-if-env-changed={var}");
            return v;
        }
    }
    match env::var("CC") {
        Ok(v) => v,
        Err(_) if target != host => format!("{target}-gcc"),
        Err(_) => "cc".into(),
    }
}

/// Makes cargo rerun this script when any header the C file included changes (a new FFmpeg,
/// libdrm or ALSA in the sysroot): the compiler's `-MD` list of them, one `rerun-if-changed`
/// each.
fn rerun_on_headers(deps: &Path) {
    let Ok(text) = std::fs::read_to_string(deps) else {
        return;
    };
    let list = text.split_once(':').map_or("", |(_, rest)| rest);
    for path in list.split_whitespace().filter(|p| *p != "\\") {
        println!("cargo::rerun-if-changed={path}");
    }
}
