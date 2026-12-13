// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The player's choices for a file, as plain functions: whether the output goes HDR. (Which
//! audio stream goes out is `tern_core::audio::choose_audio`.)

use tern_core::edid::Edid;
use tern_core::settings::HdrPolicy;
use tern_core::status::Dynamic;

/// The output's dynamic range for a stream's, and why when it differs.
pub fn output_dynamic(
    stream: Dynamic,
    policy: HdrPolicy,
    has_property: bool,
    edid: Option<&Edid>,
) -> (Dynamic, Option<String>) {
    if stream == Dynamic::Sdr {
        return (Dynamic::Sdr, None);
    }
    match policy {
        HdrPolicy::Off => {
            return (
                Dynamic::Sdr,
                Some("HDR output is off (the settings, or TERN_HDR=off)".into()),
            );
        }
        HdrPolicy::Force if has_property => return (stream, None),
        _ => {}
    }
    if !has_property {
        return (
            Dynamic::Sdr,
            Some("the connector has no HDR_OUTPUT_METADATA property".into()),
        );
    }
    let Some(edid) = edid else {
        return (
            stream,
            Some("no EDID to check the TV's HDR support against; sending HDR".into()),
        );
    };
    match (&edid.hdr, stream) {
        (None, _) => (
            Dynamic::Sdr,
            Some(
                "the TV's EDID has no HDR static metadata block (TERN_HDR=force overrides)".into(),
            ),
        ),
        (Some(h), Dynamic::Hdr10) if !h.pq => (
            Dynamic::Sdr,
            Some("the TV doesn't list SMPTE ST 2084 (PQ)".into()),
        ),
        (Some(h), Dynamic::Hlg) if !h.hlg => (Dynamic::Sdr, Some("the TV doesn't list HLG".into())),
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
