// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The player's choices for a file, as plain functions: whether the output goes HDR. (Which
//! audio stream goes out is `tern_core::audio::choose_audio`.)

use tern_core::edid::Edid;
use tern_core::settings::HdrPolicy;
use tern_core::status::{Dynamic, SdrReason};

/// Why the output's dynamic range differs from the stream's, or is sent unchecked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynamicNote {
    /// HDR output is off: SDR.
    Off,
    /// The connector has no `HDR_OUTPUT_METADATA` property: SDR.
    NoProperty,
    /// No EDID to check against: HDR sent anyway.
    NoEdid,
    /// The EDID has no HDR static metadata block: SDR.
    NoHdrBlock,
    /// The TV doesn't list PQ: SDR.
    NoPq,
    /// The TV doesn't list HLG: SDR.
    NoHlg,
}

impl DynamicNote {
    /// Why HDR goes out as SDR, as the status says it; none for a note that sends HDR.
    pub fn sdr_reason(self) -> Option<SdrReason> {
        match self {
            DynamicNote::Off => Some(SdrReason::Off),
            DynamicNote::NoProperty => Some(SdrReason::NoHdrProperty),
            DynamicNote::NoEdid => None,
            DynamicNote::NoHdrBlock => Some(SdrReason::NoHdrBlock),
            DynamicNote::NoPq => Some(SdrReason::NoPq),
            DynamicNote::NoHlg => Some(SdrReason::NoHlg),
        }
    }
}

/// For the log.
impl std::fmt::Display for DynamicNote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            DynamicNote::Off => "HDR output is off (the settings, or TERN_HDR=off)",
            DynamicNote::NoProperty => "the connector has no HDR_OUTPUT_METADATA property",
            DynamicNote::NoEdid => "no EDID to check the TV's HDR support against; sending HDR",
            DynamicNote::NoHdrBlock => {
                "the TV's EDID has no HDR static metadata block (TERN_HDR=force overrides)"
            }
            DynamicNote::NoPq => "the TV doesn't list SMPTE ST 2084 (PQ)",
            DynamicNote::NoHlg => "the TV doesn't list HLG",
        })
    }
}

/// The output's dynamic range for a stream's, and why when it differs.
pub fn output_dynamic(
    stream: Dynamic,
    policy: HdrPolicy,
    has_property: bool,
    edid: Option<&Edid>,
) -> (Dynamic, Option<DynamicNote>) {
    if stream == Dynamic::Sdr {
        return (Dynamic::Sdr, None);
    }
    match policy {
        HdrPolicy::Off => return (Dynamic::Sdr, Some(DynamicNote::Off)),
        HdrPolicy::Force if has_property => return (stream, None),
        _ => {}
    }
    if !has_property {
        return (Dynamic::Sdr, Some(DynamicNote::NoProperty));
    }
    let Some(edid) = edid else {
        return (stream, Some(DynamicNote::NoEdid));
    };
    match (&edid.hdr, stream) {
        (None, _) => (Dynamic::Sdr, Some(DynamicNote::NoHdrBlock)),
        (Some(h), Dynamic::Hdr10) if !h.pq => (Dynamic::Sdr, Some(DynamicNote::NoPq)),
        (Some(h), Dynamic::Hlg) if !h.hlg => (Dynamic::Sdr, Some(DynamicNote::NoHlg)),
        _ => (stream, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_core::edid::SinkHdr;

    fn edid_with(hdr: Option<SinkHdr>) -> Edid {
        Edid {
            manufacturer: "TST".into(),
            monitor_name: None,
            hdr,
            deep_color_30: true,
            deep_color_36: true,
            ycbcr444: true,
            ycbcr422: true,
            sads: Vec::new(),
            physical_address: None,
        }
    }

    #[test]
    fn hdr_goes_out_only_where_the_tv_takes_it() {
        let pq_tv = edid_with(Some(SinkHdr {
            sdr: true,
            pq: true,
            ..SinkHdr::default()
        }));
        let sdr_tv = edid_with(None);
        assert_eq!(
            output_dynamic(Dynamic::Hdr10, HdrPolicy::Auto, true, Some(&pq_tv)),
            (Dynamic::Hdr10, None)
        );
        assert_eq!(
            output_dynamic(Dynamic::Hlg, HdrPolicy::Auto, true, Some(&pq_tv)).0,
            Dynamic::Sdr
        );
        assert_eq!(
            output_dynamic(Dynamic::Hdr10, HdrPolicy::Auto, true, Some(&sdr_tv)).0,
            Dynamic::Sdr
        );
        assert_eq!(
            output_dynamic(Dynamic::Hdr10, HdrPolicy::Force, true, Some(&sdr_tv)).0,
            Dynamic::Hdr10
        );
        assert_eq!(
            output_dynamic(Dynamic::Hdr10, HdrPolicy::Off, true, Some(&pq_tv)).0,
            Dynamic::Sdr
        );
        assert_eq!(
            output_dynamic(Dynamic::Hdr10, HdrPolicy::Force, false, None).0,
            Dynamic::Sdr
        );
        assert_eq!(
            output_dynamic(Dynamic::Sdr, HdrPolicy::Force, true, None),
            (Dynamic::Sdr, None)
        );
    }
}
