// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! For the Pi (aarch64 Linux, or TERN_HW=1): sets `cfg(tern_hw)`, compiles csrc/ffshim.c and
//! csrc/assshim.c with the target's C compiler against the sysroot's FFmpeg, ALSA and libass
//! headers into a static library, and links it with libavformat, libavfilter, libavcodec,
//! libswscale, libswresample, libavutil, libasound and libass. The FFmpeg shim
//! is the only code that touches FFmpeg's structs (see its header comment), so it is rebuilt
//! whenever one of the headers it includes changes (cargo is told each, from the compiler's
//! `-MD` list).
//! On this machine (no FFmpeg or ALSA development files) the crate builds with its fakes
//! only.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(tern_hw)");
    println!("cargo::rerun-if-changed=csrc/ffshim.c");
    println!("cargo::rerun-if-changed=csrc/assshim.c");
    for var in ["TERN_HW", "CC", "AR", "CFLAGS", "TERN_SYSROOT"] {
        println!("cargo::rerun-if-env-changed={var}");
    }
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
    let out = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let lib = out.join("libternffshim.a");
    let cc = tool("CC", "gcc");
    let mut objs = Vec::new();
    for name in ["ffshim", "assshim"] {
        let obj = out.join(format!("{name}.o"));
        let deps = out.join(format!("{name}.d"));
        let mut cmd = Command::new(&cc);
        cmd.args(["-std=gnu11", "-O2", "-fPIC", "-Wall", "-Werror", "-c"])
            .arg(format!("csrc/{name}.c"))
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
        objs.push(obj);
    }
    let ar = tool("AR", "ar");
    let _ = std::fs::remove_file(&lib);
    run(Command::new(&ar).arg("crs").arg(&lib).args(&objs), &ar);
    println!("cargo::rustc-link-search=native={}", out.display());
    println!("cargo::rustc-link-lib=static=ternffshim");
    for l in [
        "avformat",
        "avfilter",
        "avcodec",
        "swscale",
        "swresample",
        "avutil",
        "asound",
        "ass",
    ] {
        println!("cargo::rustc-link-lib={l}");
    }
}

fn run(cmd: &mut Command, name: &str) {
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("can't run {name}: {e}"));
    assert!(
        status.success(),
        "{name} failed: csrc/ffshim.c or csrc/assshim.c doesn't build against the sysroot's FFmpeg, ALSA or libass headers"
    );
}

/// A tool for the target: `<VAR>_<target>`, `TARGET_<VAR>`, `<VAR>` (cargo.sh and LibreELEC's
/// build set it to the cross tool), else `<target>-<default>`.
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
