// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Tests' stand-ins for the box's helpers: a script made executable without this process
//! ever holding it open for writing.
//!
//! A script written here and run at once fails now and then with `ETXTBSY` ("Text file
//! busy") while the tests run in parallel: another test's thread that forks (to run its own
//! helper) copies every open descriptor into its child until that child's `exec`, the one
//! just written among them, and the kernel refuses to run a file someone may still write.
//! So the text is written to a file of its own, which is never run, and copied to the
//! script's path by `cp`, another process, whose descriptor no thread here can copy.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// Makes `path` a script of `text`, with `mode` (`0o700`, `0o755`).
pub(crate) fn script(path: &Path, text: &str, mode: u32) {
    let source = path.with_extension("text");
    std::fs::write(&source, text).expect("the stand-in's text");
    let copied = Command::new("cp")
        .arg(&source)
        .arg(path)
        .status()
        .expect("cp runs");
    assert!(copied.success(), "the stand-in copied");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("its mode");
}
