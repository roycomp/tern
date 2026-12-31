// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What the TV (and a sound system behind or before it) says it takes, read from what the
//! display already has at each connection: the connector's mode list (the modes the sink
//! lists that the Pi's HDMI can drive: the kernel drops the others) and the sink's EDID (its
//! HDR static metadata block and its short audio descriptors, the same descriptors the
//! kernel copies into the ELD that ALSA shows).
//!
//! The last detection is kept in the store under `cache.*`, so with the TV off at start the
//! settings screen shows what was last seen, marked as such.

use crate::edid::Edid;
use crate::mode::{ModeKey, ModeTiming};
use crate::store::Store;

/// The bitstream formats a sink takes, by the switches the settings have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Formats {
    pub ac3: bool,
    pub eac3: bool,
    pub truehd: bool,
    pub dts: bool,
    pub dtshd: bool,
}

/// The formats in the order the settings show them: (passthrough name, CTA-861 audio format
/// code, label).
pub const FORMATS: [(&str, u8, &str); 5] = [
    ("ac3", 2, "Dolby Digital"),
    ("eac3", 10, "Dolby Digital Plus"),
    ("truehd", 12, "Dolby TrueHD"),
    ("dts", 7, "DTS"),
    ("dtshd", 11, "DTS-HD"),
];

impl Formats {
    pub fn get(&self, name: &str) -> bool {
        match name {
            "ac3" => self.ac3,
            "eac3" => self.eac3,
            "truehd" => self.truehd,
            "dts" => self.dts,
            "dtshd" => self.dtshd,
            _ => false,
        }
    }

    pub fn set(&mut self, name: &str, on: bool) {
        match name {
            "ac3" => self.ac3 = on,
            "eac3" => self.eac3 = on,
            "truehd" => self.truehd = on,
            "dts" => self.dts = on,
            "dtshd" => self.dtshd = on,
            _ => {}
        }
    }

    pub fn any(&self) -> bool {
        FORMATS.iter().any(|(n, _, _)| self.get(n))
    }

    /// `ac3,eac3,truehd`, or `none`.
    pub fn to_text(&self) -> String {
        let on: Vec<&str> = FORMATS
            .iter()
            .map(|(n, _, _)| *n)
            .filter(|n| self.get(n))
            .collect();
        if on.is_empty() {
            "none".into()
        } else {
            on.join(",")
        }
    }

    fn from_text(text: &str) -> Option<Formats> {
        let mut f = Formats::default();
        for name in text.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            if name == "none" {
                continue;
            }
            if !FORMATS.iter().any(|(n, _, _)| *n == name) {
                return None;
            }
            f.set(name, true);
        }
        Some(f)
    }
}

/// What a connection found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detected {
    /// The sink's name from its EDID (or its maker's code), for the screen; may be empty.
    pub sink: String,
    /// The modes offered: progressive, each size and rate once, largest first, then fastest.
    pub modes: Vec<ModeKey>,
    /// The sink's preferred mode (else the first offered).
    pub preferred: Option<ModeKey>,
    /// The EDID lists SMPTE ST 2084 (HDR10) and HLG.
    pub pq: bool,
    pub hlg: bool,
    /// The bitstream formats its audio descriptors list.
    pub formats: Formats,
    /// The most channels any of its audio descriptors lists (0: no audio block).
    pub channels: u8,
}

/// The longest sink name kept.
const MAX_SINK: usize = 40;

/// The kernel copies the first 15 short audio descriptors of the EDID into the ELD
/// (drm_edid.c, `drm_edid_to_eld`), and the player checks the ELD at each file
/// (`tern_core::audio`); the detection reads the same ones, so the two agree on a TV.
const ELD_SADS: usize = 15;

/// Detection from a connector's modes and the sink's parsed EDID.
pub fn detect(modes: &[ModeTiming], edid: &Edid) -> Detected {
    let mut keys: Vec<ModeKey> = modes.iter().filter_map(ModeKey::of).collect();
    sort_modes(&mut keys);
    let preferred = modes
        .iter()
        .filter(|m| m.preferred())
        .find_map(ModeKey::of)
        .or_else(|| keys.first().copied());
    let mut formats = Formats::default();
    for sad in edid.sads.iter().take(ELD_SADS) {
        for (name, code, _) in FORMATS {
            if sad.format_code == code {
                formats.set(name, true);
            }
        }
    }
    let sink = edid
        .monitor_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| edid.manufacturer.clone());
    Detected {
        sink: clean_name(&sink),
        modes: keys,
        preferred,
        pq: edid.hdr.is_some_and(|h| h.pq),
        hlg: edid.hdr.is_some_and(|h| h.hlg),
        formats,
        channels: edid
            .sads
            .iter()
            .take(ELD_SADS)
            .map(|s| s.max_channels)
            .max()
            .unwrap_or(0),
    }
}

/// Largest first, then the fastest; each key once.
pub fn sort_modes(keys: &mut Vec<ModeKey>) {
    keys.sort_by(|a, b| {
        let area = |k: &ModeKey| u32::from(k.width) * u32::from(k.height);
        (area(b), b.width, b.millihertz).cmp(&(area(a), a.width, a.millihertz))
    });
    keys.dedup();
}

fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(MAX_SINK)
        .collect::<String>()
        .trim()
        .to_string()
}

const CACHE_SINK: &str = "cache.sink";
const CACHE_MODES: &str = "cache.modes";
const CACHE_PREFERRED: &str = "cache.preferred";
const CACHE_HDR: &str = "cache.hdr";
const CACHE_AUDIO: &str = "cache.audio";
const CACHE_CHANNELS: &str = "cache.channels";
/// Every line of the cache.
pub(super) const CACHE: [&str; 6] = [
    CACHE_SINK,
    CACHE_MODES,
    CACHE_PREFERRED,
    CACHE_HDR,
    CACHE_AUDIO,
    CACHE_CHANNELS,
];

impl Detected {
    /// Writes the detection into `store` as the cache. Returns whether anything changed.
    pub fn to_store(&self, store: &mut Store) -> bool {
        let modes: Vec<String> = self.modes.iter().map(|k| k.to_string()).collect();
        let hdr = match (self.pq, self.hlg) {
            (true, true) => "pq,hlg",
            (true, false) => "pq",
            (false, true) => "hlg",
            (false, false) => "none",
        };
        let preferred = self.preferred.map(|p| p.to_string());
        let values = [
            (CACHE_SINK, Some(self.sink.clone())),
            (CACHE_MODES, Some(modes.join(","))),
            (CACHE_PREFERRED, preferred),
            (CACHE_HDR, Some(hdr.to_string())),
            (CACHE_AUDIO, Some(self.formats.to_text())),
            (CACHE_CHANNELS, Some(self.channels.to_string())),
        ];
        // one value the store can't hold (a mode list past its length) and the cache would
        // mix two TVs: then there is no cache at all
        if values
            .iter()
            .any(|(_, v)| v.as_deref().is_some_and(|v| !crate::store::valid_value(v)))
        {
            let mut changed = false;
            for (key, _) in &values {
                changed |= store.remove(key);
            }
            return changed;
        }
        let mut changed = false;
        for (key, value) in &values {
            changed |= match value {
                Some(v) => store.set(key, v),
                None => store.remove(key),
            };
        }
        changed
    }

    /// The cache, if the store has one that reads whole (a damaged cache is no cache).
    pub fn from_store(store: &Store) -> Option<Detected> {
        let modes_text = store.get(CACHE_MODES)?;
        let mut modes = Vec::new();
        for m in modes_text.split(',').filter(|m| !m.trim().is_empty()) {
            modes.push(ModeKey::parse(m)?);
        }
        sort_modes(&mut modes);
        let preferred = match store.get(CACHE_PREFERRED) {
            Some(p) => Some(ModeKey::parse(p)?),
            None => None,
        };
        let hdr = store.get(CACHE_HDR)?;
        let (mut pq, mut hlg) = (false, false);
        for h in hdr.split(',').map(str::trim) {
            match h {
                "pq" => pq = true,
                "hlg" => hlg = true,
                "none" | "" => {}
                _ => return None,
            }
        }
        Some(Detected {
            sink: clean_name(store.get(CACHE_SINK).unwrap_or("")),
            modes,
            preferred,
            pq,
            hlg,
            formats: Formats::from_text(store.get(CACHE_AUDIO)?)?,
            channels: store.get(CACHE_CHANNELS)?.parse().ok()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edid::SinkHdr;
    use crate::iec61937::Sad;
    use crate::mode::{FLAG_INTERLACE, TYPE_PREFERRED};

    fn mode(w: u16, h: u16, clock_khz: u32, htotal: u16, vtotal: u16) -> ModeTiming {
        ModeTiming {
            clock_khz,
            hdisplay: w,
            vdisplay: h,
            htotal,
            vtotal,
            ..Default::default()
        }
    }

    /// A 4K TV's modes: preferred 2160p60, the 1000/1001 twins, a duplicate timing, 1080i.
    pub(crate) fn tv_modes() -> Vec<ModeTiming> {
        vec![
            mode(1920, 1080, 148500, 2200, 1125),
            ModeTiming {
                type_: TYPE_PREFERRED,
                ..mode(3840, 2160, 594000, 4400, 2250)
            },
            mode(3840, 2160, 296703, 5500, 2250),
            mode(3840, 2160, 297000, 5500, 2250),
            mode(1920, 1080, 74176, 2750, 1125),
            mode(1920, 1080, 148500, 2200, 1125),
            ModeTiming {
                flags: FLAG_INTERLACE,
                ..mode(1920, 1080, 74250, 2200, 1125)
            },
        ]
    }

    /// A soundbar with Dolby Digital, Dolby Digital Plus and TrueHD, no DTS.
    pub(crate) fn dolby_only() -> Vec<Sad> {
        vec![
            Sad::from_bytes([0x09, 0x07, 0x07]), // LPCM 2 ch
            Sad::from_bytes([0x15, 0x07, 0x50]), // AC3 6 ch
            Sad::from_bytes([0x57, 0x06, 0x01]), // E-AC3 8 ch
            Sad::from_bytes([0x67, 0x54, 0x01]), // MAT (TrueHD) 8 ch
        ]
    }

    pub(crate) fn hdr_tv() -> Edid {
        Edid {
            manufacturer: "TST".into(),
            monitor_name: Some("Test TV".into()),
            hdr: Some(SinkHdr {
                sdr: true,
                pq: true,
                hlg: true,
                static_type1: true,
                ..Default::default()
            }),
            sads: dolby_only(),
            ..Default::default()
        }
    }

    #[test]
    fn modes_are_progressive_each_once_largest_first() {
        let d = detect(&tv_modes(), &hdr_tv());
        let names: Vec<String> = d.modes.iter().map(|k| k.to_string()).collect();
        assert_eq!(
            names,
            [
                "3840x2160@60.000",
                "3840x2160@24.000",
                "3840x2160@23.976",
                "1920x1080@60.000",
                "1920x1080@23.976"
            ]
        );
        assert_eq!(
            d.preferred.map(|k| k.to_string()).as_deref(),
            Some("3840x2160@60.000")
        );
        assert_eq!(d.sink, "Test TV");
        // no preferred flag: the first offered
        let plain: Vec<ModeTiming> = tv_modes()
            .into_iter()
            .map(|m| ModeTiming { type_: 0, ..m })
            .collect();
        assert_eq!(
            detect(&plain, &hdr_tv()).preferred,
            d.modes.first().copied()
        );
        assert_eq!(detect(&[], &Edid::default()).preferred, None);
    }

    #[test]
    fn a_dolby_only_sink_takes_no_dts() {
        let d = detect(&tv_modes(), &hdr_tv());
        assert_eq!(
            d.formats,
            Formats {
                ac3: true,
                eac3: true,
                truehd: true,
                dts: false,
                dtshd: false
            }
        );
        assert_eq!(d.channels, 8);
        assert!(d.pq && d.hlg);
        // a TV without PQ, and with no audio block at all
        let sdr = Edid {
            hdr: None,
            sads: Vec::new(),
            ..hdr_tv()
        };
        let d = detect(&tv_modes(), &sdr);
        assert!(!d.pq && !d.hlg);
        assert!(!d.formats.any());
        assert_eq!(d.channels, 0);
        // DTS and DTS-HD listed
        let dts = Edid {
            sads: vec![
                Sad::from_bytes([0x3d, 0x07, 0xc0]), // DTS 6 ch
                Sad::from_bytes([0x5f, 0x7f, 0x01]), // DTS-HD 8 ch
            ],
            ..hdr_tv()
        };
        let f = detect(&tv_modes(), &dts).formats;
        assert!(f.dts && f.dtshd && !f.ac3);
    }

    /// Only the descriptors the kernel puts in the ELD count: a 16th is not there at
    /// playback, so it isn't detected either.
    #[test]
    fn descriptors_past_the_eld_s_fifteen_are_not_counted() {
        let mut sads = vec![Sad::from_bytes([0x09, 0x07, 0x07]); 14];
        sads.push(Sad::from_bytes([0x15, 0x07, 0x50])); // AC-3, the 15th
        sads.push(Sad::from_bytes([0x3d, 0x07, 0xc0])); // DTS, the 16th
        let e = Edid { sads, ..hdr_tv() };
        let f = detect(&tv_modes(), &e).formats;
        assert!(f.ac3 && !f.dts);
    }

    #[test]
    fn the_cache_reads_back_and_a_damaged_one_is_none() {
        let d = detect(&tv_modes(), &hdr_tv());
        let mut store = Store::new();
        assert!(d.to_store(&mut store));
        assert!(!d.to_store(&mut store), "the same again: no change");
        assert_eq!(Detected::from_store(&store), Some(d.clone()));
        let (reread, w) = Store::parse(store.to_text().as_bytes());
        assert_eq!(w, None);
        assert_eq!(Detected::from_store(&reread), Some(d.clone()));
        let mut bad = store.clone();
        bad.set("cache.modes", "3840x2160@sixty");
        assert_eq!(Detected::from_store(&bad), None);
        let mut bad = store.clone();
        bad.set("cache.audio", "ac3,mp3");
        assert_eq!(Detected::from_store(&bad), None);
        assert_eq!(Detected::from_store(&Store::new()), None);
        // a TV whose mode list is past what the store holds: no cache, not half of one
        let mut many = d.clone();
        many.sink = "Another TV".into();
        many.modes = (1..=200u32)
            .filter_map(|r| ModeKey::parse(&format!("3840x2160@{r}")))
            .collect();
        assert!(many.to_store(&mut store));
        assert_eq!(Detected::from_store(&store), None);
        assert_eq!(store.get("cache.sink"), None);
    }
}
