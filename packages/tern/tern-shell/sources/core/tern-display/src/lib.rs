// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The DRM device, planes, modes, HDR properties and the one atomic-commit path.
//! See docs/tern-shell/architecture.md for the crate's owner and its contracts.
//!
//! Binding modules (the only ones with `unsafe`): `sys` (system calls, every target) and `drm`
//! (libdrm, built for the Pi only: `cfg(tern_hw)`, set by build.rs for aarch64 Linux).
//! `uevent` hears the kernel's hot-plug events (its socket is in `sys`); `ddc` asks a sink's
//! EDID on the DDC bus without the kernel's probe (its i2c-dev read is in `sys`); `scanout`
//! holds software-decoded frames in DMA-heap buffers (its ioctls are in `sys`).

pub mod ddc;
mod device;
mod display;
pub mod fake;
pub mod formats;
pub mod scanout;
pub mod sys;
pub mod uevent;

#[cfg(tern_hw)]
mod drm;

#[cfg(test)]
mod tests;

pub use device::{
    ColorEncoding, ColorRange, Connection, ConnectorInfo, ConnectorProbe, CrtcInfo, Device,
    DrmEvent, DumbBuffer, Holdable, PlaneInfo, PlaneType, PrimeDesc, PrimeFrame, PrimeObject,
    PrimePlane, Prop, PropKind, Props, Topology, parse_events,
};
pub use display::gpu::{
    GpuBuffer, GpuCounters, GpuEvent, GpuFlip, GpuLendError, GpuOutput, GpuRelease, GpuSet,
    GpuSubmitError, GpuTarget,
};
pub use display::tap::{
    TAP_HOLD, TapFrame, TapNews, TapObject, TapRefused, TapUnavailable, VideoColour,
    tap_extra_frames,
};
pub use display::{
    Display, DisplayConfig, DisplayError, FlipInfo, Hotplug, HotplugPlan, OutputRequest,
    OutputState, SubtitleBuffer, UiSurface, UiTransfer, modeinfo_bytes, plan_hotplug,
};
pub use uevent::{DrmHotplug, HotplugMonitor};

use tern_core::settings::Settings;

/// Opens the DRM device for the display: `settings.drm_device`, or the first
/// `/dev/dri/card*` whose driver is vc4 and that has `settings.connector`. With `master`, it
/// becomes DRM master (playback); without, it only reads (`--probe` beside a running shell).
#[cfg(tern_hw)]
pub fn open_device(settings: &Settings, master: bool) -> Result<Box<dyn Device>, DisplayError> {
    drm::open(settings, master)
}

#[cfg(not(tern_hw))]
pub fn open_device(_settings: &Settings, _master: bool) -> Result<Box<dyn Device>, DisplayError> {
    Err(DisplayError::Unsupported(
        "this build has no DRM device support (it is built for the Pi only)".into(),
    ))
}

/// What `tern-shell --probe` prints about the display: the DRM cards, the connector, its modes
/// with exact rates, its HDR-related properties and EDID, the CRTCs and the planes with their
/// formats. Opens the devices read-only (no master, no commit).
pub fn probe_report(settings: &Settings) -> String {
    #[cfg(tern_hw)]
    {
        drm::probe_report(settings)
    }
    #[cfg(not(tern_hw))]
    {
        let _ = settings;
        "display: this build has no DRM device support (built for the Pi only)\n".into()
    }
}

/// A readable report of a topology, for the probe and the log.
pub fn describe_topology(t: &Topology) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "  driver {}, monotonic timestamps {}, framebuffer modifiers {}",
        t.driver, t.monotonic_timestamps, t.fb_modifiers
    );
    for c in &t.connectors {
        let _ = writeln!(
            s,
            "  connector {} (id {}): {:?}, {} modes, possible CRTCs 0b{:b}, current CRTC {:?}",
            c.name,
            c.id,
            c.connection,
            c.modes.len(),
            c.possible_crtcs,
            c.current_crtc
        );
        for m in &c.modes {
            let _ = writeln!(
                s,
                "    mode {}{}{} \"{}\" flags 0x{:x}",
                m,
                if m.preferred() { " preferred" } else { "" },
                if m.interlaced() { " interlaced" } else { "" },
                m.name,
                m.flags
            );
        }
        for p in &c.props.0 {
            let _ = writeln!(s, "    prop {}", p.describe());
        }
        match c.edid.as_deref().map(tern_core::edid::parse) {
            Some(Ok(e)) => {
                let _ = writeln!(
                    s,
                    "    EDID: {} {:?}, HDR {:?}, deep colour 30 {} 36 {}, YCbCr 4:4:4 {} 4:2:2 {}, physical address {:?}",
                    e.manufacturer,
                    e.monitor_name,
                    e.hdr,
                    e.deep_color_30,
                    e.deep_color_36,
                    e.ycbcr444,
                    e.ycbcr422,
                    e.physical_address.map(|a| format!(
                        "{}.{}.{}.{}",
                        a >> 12,
                        (a >> 8) & 0xf,
                        (a >> 4) & 0xf,
                        a & 0xf
                    ))
                );
                for sad in &e.sads {
                    let _ = writeln!(s, "    EDID audio: {sad}");
                }
            }
            Some(Err(e)) => {
                let _ = writeln!(s, "    EDID: {e}");
            }
            None => {
                let _ = writeln!(s, "    EDID: none");
            }
        }
    }
    for c in &t.crtcs {
        let _ = writeln!(
            s,
            "  CRTC {} (index {}): mode {}",
            c.id,
            c.index,
            c.mode.as_ref().map_or("off".to_string(), |m| m.to_string())
        );
        for p in &c.props.0 {
            let _ = writeln!(s, "    prop {}", p.describe());
        }
    }
    for p in &t.planes {
        let _ = writeln!(
            s,
            "  plane {} {:?}: possible CRTCs 0b{:b}, on CRTC {}",
            p.id, p.kind, p.possible_crtcs, p.crtc_id
        );
        let fmts: Vec<String> = p
            .formats
            .iter()
            .map(|f| {
                let mods: Vec<String> = f
                    .modifiers
                    .iter()
                    .map(|&m| formats::modifier_name(m))
                    .collect();
                format!("{}[{}]", formats::fourcc_name(f.format), mods.join("|"))
            })
            .collect();
        let _ = writeln!(s, "    formats {}", fmts.join(" "));
        for pr in &p.props.0 {
            if pr.name != "IN_FORMATS" {
                let _ = writeln!(s, "    prop {}", pr.describe());
            }
        }
    }
    s
}
