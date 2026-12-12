// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The TV remote and the TV's state over CEC on HDMI0, through the kernel's CEC API (no
//! libcec). `adapter` drives the device; `follower`, `keys` and `msg` are pure and tested
//! with recorded message bytes; `fake` is an adapter that behaves as the kernel's, for tests.

pub mod adapter;
pub mod fake;
pub mod follower;
pub mod keys;
pub mod msg;

use std::env;

/// The CEC device type Tern claims a logical address for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceType {
    /// Recording device (logical address 1, 2 or 9): what the box claimed under Kodi
    /// (libcec's default). Kept selectable for a TV that treats a recorder better than a
    /// player; the TV then shows a recorder. A recording device has the playback functions
    /// too (the kernel refuses a claim of both types), and Tern does none of a recorder's
    /// own (One Touch Record, timers, a tuner): the follower answers those with Feature
    /// Abort either way.
    Recording,
    /// Playback device (logical address 4, 8 or 11, the first no other device on the bus
    /// holds; under CEC 2.0 also the backup addresses 12 and 13): what the box is, and the
    /// default (the user, 2026-12-12). The address can differ from one start to the next
    /// with the other players present; tern-cec-wake writes the one claimed into the
    /// bootloader's wake settings.
    Playback,
}

impl DeviceType {
    pub fn parse(s: &str) -> Option<DeviceType> {
        match s.trim().to_ascii_lowercase().as_str() {
            "recording" | "record" => Some(DeviceType::Recording),
            "playback" => Some(DeviceType::Playback),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            DeviceType::Recording => "recording",
            DeviceType::Playback => "playback",
        }
    }

    /// `CEC_LOG_ADDR_TYPE_*`.
    pub fn log_addr_type(self) -> u8 {
        match self {
            DeviceType::Recording => 1,
            DeviceType::Playback => 3,
        }
    }

    /// `CEC_OP_PRIM_DEVTYPE_*`.
    pub fn primary_device_type(self) -> u8 {
        match self {
            DeviceType::Recording => 1,
            DeviceType::Playback => 4,
        }
    }

    /// `CEC_OP_ALL_DEVTYPE_*` (CEC 2.0).
    pub fn all_device_types(self) -> u8 {
        match self {
            DeviceType::Recording => 0x40,
            DeviceType::Playback => 0x10,
        }
    }
}

/// The CEC version Tern claims with; the kernel answers Get CEC Version with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CecVersion {
    /// 1.4, as libcec claimed under Kodi.
    V1_4,
    V2_0,
}

impl CecVersion {
    /// `CEC_OP_CEC_VERSION_*`.
    pub fn code(self) -> u8 {
        match self {
            CecVersion::V1_4 => 5,
            CecVersion::V2_0 => 6,
        }
    }

    pub fn parse(s: &str) -> Option<CecVersion> {
        match s.trim() {
            "1.4" => Some(CecVersion::V1_4),
            "2.0" | "2" => Some(CecVersion::V2_0),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            CecVersion::V1_4 => "1.4",
            CecVersion::V2_0 => "2.0",
        }
    }
}

/// How Tern uses CEC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CecConfig {
    /// The adapter to use, by the name in `CEC_ADAP_G_CAPS`. The Pi 5's HDMI0 (next to the
    /// USB-C power input) is "vc4-hdmi-0" (the vc4 driver's card name for the BCM2712's first
    /// HDMI controller); device numbers aren't stable, names are.
    pub adapter: String,
    pub device_type: DeviceType,
    /// The name the TV shows for the box; at most 14 ASCII characters.
    pub osd_name: String,
    pub version: CecVersion,
}

impl Default for CecConfig {
    fn default() -> Self {
        CecConfig {
            adapter: "vc4-hdmi-0".to_string(),
            device_type: DeviceType::Playback,
            osd_name: "Tern".to_string(),
            version: CecVersion::V1_4,
        }
    }
}

impl CecConfig {
    /// The defaults, with what the environment overrides (a systemd drop-in can set them
    /// until Tern has a settings store): `TERN_CEC_DEVICE_TYPE` (playback or recording),
    /// `TERN_CEC_ADAPTER` (an adapter name) and `TERN_CEC_VERSION` (1.4 or 2.0). Returns the
    /// config and a warning for each value it couldn't use.
    pub fn from_env() -> (CecConfig, Vec<String>) {
        let get = |name: &str| env::var(name).ok().filter(|v| !v.trim().is_empty());
        CecConfig::from_values(
            get("TERN_CEC_DEVICE_TYPE").as_deref(),
            get("TERN_CEC_ADAPTER").as_deref(),
            get("TERN_CEC_VERSION").as_deref(),
        )
    }

    fn from_values(
        device_type: Option<&str>,
        adapter: Option<&str>,
        version: Option<&str>,
    ) -> (CecConfig, Vec<String>) {
        let mut config = CecConfig::default();
        let mut warnings = Vec::new();
        if let Some(v) = device_type {
            match DeviceType::parse(v) {
                Some(t) => config.device_type = t,
                None => warnings.push(format!(
                    "TERN_CEC_DEVICE_TYPE={v:?} is not playback or recording; using {}",
                    config.device_type.name()
                )),
            }
        }
        if let Some(v) = adapter {
            config.adapter = v.trim().to_string();
        }
        if let Some(v) = version {
            match CecVersion::parse(v) {
                Some(ver) => config.version = ver,
                None => warnings.push(format!(
                    "TERN_CEC_VERSION={v:?} is not 1.4 or 2.0; using {}",
                    config.version.name()
                )),
            }
        }
        (config, warnings)
    }

    /// The OSD name as the kernel takes it: ASCII, at most 14 bytes and NUL-terminated.
    pub fn osd_name_bytes(&self) -> [u8; 15] {
        let mut out = [0u8; 15];
        let ascii = self
            .osd_name
            .chars()
            .filter(|c| c.is_ascii() && !c.is_ascii_control());
        for (slot, c) in out.iter_mut().take(14).zip(ascii) {
            *slot = c as u8;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let c = CecConfig::default();
        assert_eq!(c.adapter, "vc4-hdmi-0");
        assert_eq!(c.device_type, DeviceType::Playback);
        assert_eq!(c.osd_name, "Tern");
        assert_eq!(c.version, CecVersion::V1_4);
        assert_eq!(&c.osd_name_bytes()[..5], b"Tern\0");
    }

    #[test]
    fn device_type_codes_match_the_uapi_header() {
        // CEC_LOG_ADDR_TYPE_RECORD, CEC_OP_PRIM_DEVTYPE_RECORD, CEC_OP_ALL_DEVTYPE_RECORD
        assert_eq!(DeviceType::Recording.log_addr_type(), 1);
        assert_eq!(DeviceType::Recording.primary_device_type(), 1);
        assert_eq!(DeviceType::Recording.all_device_types(), 0x40);
        // CEC_LOG_ADDR_TYPE_PLAYBACK, CEC_OP_PRIM_DEVTYPE_PLAYBACK, CEC_OP_ALL_DEVTYPE_PLAYBACK
        assert_eq!(DeviceType::Playback.log_addr_type(), 3);
        assert_eq!(DeviceType::Playback.primary_device_type(), 4);
        assert_eq!(DeviceType::Playback.all_device_types(), 0x10);
        assert_eq!(CecVersion::V1_4.code(), 5);
        assert_eq!(CecVersion::V2_0.code(), 6);
    }

    #[test]
    fn settings_from_values() {
        let (c, w) = CecConfig::from_values(Some("Recording"), Some("vc4-hdmi-1"), Some("2.0"));
        assert!(w.is_empty());
        assert_eq!(c.device_type, DeviceType::Recording);
        assert_eq!(c.adapter, "vc4-hdmi-1");
        assert_eq!(c.version, CecVersion::V2_0);
        for (v, t) in [
            ("record", DeviceType::Recording),
            (" playback ", DeviceType::Playback),
            ("PLAYBACK", DeviceType::Playback),
        ] {
            let (c, w) = CecConfig::from_values(Some(v), None, None);
            assert!(w.is_empty(), "{v:?}");
            assert_eq!(c.device_type, t, "{v:?}");
        }
        let (c, w) = CecConfig::from_values(Some("tuner"), None, Some("3"));
        assert_eq!(w.len(), 2);
        assert_eq!(
            w[0],
            "TERN_CEC_DEVICE_TYPE=\"tuner\" is not playback or recording; using playback"
        );
        assert_eq!(c, CecConfig::default());
    }

    #[test]
    fn osd_name_is_cut_to_fit() {
        let c = CecConfig {
            osd_name: "A very long name for a TV".into(),
            ..CecConfig::default()
        };
        let b = c.osd_name_bytes();
        assert_eq!(&b[..14], b"A very long na");
        assert_eq!(b[14], 0);
        let c = CecConfig {
            osd_name: "Tërn\n".into(),
            ..CecConfig::default()
        };
        assert_eq!(&c.osd_name_bytes()[..4], b"Trn\0");
    }
}
