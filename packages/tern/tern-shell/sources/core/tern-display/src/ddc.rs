// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Whether a sink's EDID answers on its DDC bus, asked directly (i2c-dev), without the
//! kernel's connector probe.
//!
//! Why: some TVs keep the hot-plug line up in standby while their EDID can't be read, and
//! may not pulse it when they wake, so no hot-plug event comes. The display then looks for
//! the EDID now and then ([`crate::Display::recheck`]). A forced probe of the connector
//! would find it, but on a connected HDMI port each probe also tells the sound driver
//! (vc4_hdmi.c `vc4_hdmi_handle_hotplug` → drm_hdmi_state_helper.c
//! `drm_atomic_helper_connector_hdmi_update` → `drm_connector_hdmi_audio_plugged_notify`),
//! which logs "HDMI: Unknown ELD version 0" for an empty ELD (sound/core/pcm_drm_eld.c,
//! `snd_parse_eld`): a kernel log line per look. Reading the EDID's 8-byte header at 0x50
//! is silent (the bus driver reports a missing answer at debug level only:
//! i2c-brcmstb.c), and the probe is made only once it answers.
//!
//! The bus: the connector's sysfs `ddc` link (drm_sysfs.c) names its i2c adapter `i2c-N`,
//! whose node is `/dev/i2c-N` (`CONFIG_I2C_CHARDEV=y`); opened read-only. The kernel
//! serialises the bus, so this and its own reads (EDID, SCDC) don't interleave.

use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};

use crate::sys;

/// The EDID's address on the DDC bus.
const EDID_ADDR: u16 = 0x50;
const EDID_HEADER: [u8; 8] = [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0];

/// Whether `b` starts as an EDID does.
pub fn is_edid_header(b: &[u8]) -> bool {
    b.starts_with(&EDID_HEADER)
}

/// The i2c-dev node of the bus a connector's sysfs directory links as `ddc`.
pub fn ddc_node(connector_dir: &Path) -> Option<PathBuf> {
    let target = std::fs::read_link(connector_dir.join("ddc")).ok()?;
    let name = target.file_name()?.to_str()?;
    let n = name.strip_prefix("i2c-")?;
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Path::new("/dev").join(name))
}

/// Whether an error from the bus means "nothing answered" (the sink asleep or absent), as
/// opposed to "this bus can't be asked".
fn is_no_answer(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::EREMOTEIO | libc::ENXIO | libc::ETIMEDOUT | libc::EIO | libc::EAGAIN)
    )
}

/// A connector's DDC bus, opened when first asked and kept open.
pub struct Ddc {
    node: PathBuf,
    file: Option<File>,
}

impl Ddc {
    /// The DDC bus of connector `connector` (`HDMI-A-1`) on card `card` (`card1`), if sysfs
    /// names one.
    pub fn for_connector(card: &str, connector: &str) -> Option<Ddc> {
        Ddc::at(&Path::new("/sys/class/drm").join(format!("{card}-{connector}")))
    }

    /// The DDC bus linked from the sysfs directory `connector_dir`.
    pub fn at(connector_dir: &Path) -> Option<Ddc> {
        Some(Ddc {
            node: ddc_node(connector_dir)?,
            file: None,
        })
    }

    pub fn node(&self) -> &Path {
        &self.node
    }

    /// Whether an EDID answers: `Ok(true)` when its header reads back, `Ok(false)` when
    /// nothing answers or something else does; `Err` when the bus can't be asked (no node,
    /// no access, not an i2c-dev node).
    pub fn edid_answers(&mut self) -> io::Result<bool> {
        if self.file.is_none() {
            self.file = Some(File::open(&self.node)?);
        }
        let Some(file) = self.file.as_ref() else {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        };
        let mut header = [0u8; 8];
        match sys::i2c_read_at(file.as_fd(), EDID_ADDR, 0, &mut header) {
            Ok(()) => Ok(is_edid_header(&header)),
            Err(e) if is_no_answer(&e) => Ok(false),
            Err(e) => {
                self.file = None;
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sysfs-like connector directory with a `ddc` link; deleted on drop.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str, link: Option<&str>) -> Dir {
            let dir = std::env::temp_dir().join(format!("tern-ddc-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            if let Some(target) = link {
                std::os::unix::fs::symlink(target, dir.join("ddc")).unwrap();
            }
            Dir(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_bus_is_found_from_the_connector_s_ddc_link() {
        // as on the Pi 5: card1-HDMI-A-1/ddc -> ../../../../…/i2c@7d508200/i2c-12
        let d = Dir::new(
            "pi",
            Some("../../../../platform/axi/107c000000.soc/107d508200.i2c/i2c-12"),
        );
        assert_eq!(ddc_node(&d.0), Some(PathBuf::from("/dev/i2c-12")));
        assert_eq!(
            Ddc::at(&d.0).map(|b| b.node().to_path_buf()),
            Some(PathBuf::from("/dev/i2c-12"))
        );
        for (name, odd) in [
            ("none", None),
            ("odd", Some("../i2c-x")),
            ("bare", Some("../i2c-")),
        ] {
            let d = Dir::new(name, odd);
            assert_eq!(ddc_node(&d.0), None, "{odd:?}");
        }
    }

    #[test]
    fn only_an_edid_header_counts() {
        assert!(is_edid_header(&[
            0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0, 0x4c
        ]));
        assert!(
            !is_edid_header(&[0xff; 8]),
            "a bus pulled high, nothing there"
        );
        assert!(!is_edid_header(&[0; 8]));
        assert!(!is_edid_header(&[0, 0xff]));
    }

    #[test]
    fn a_bus_that_can_t_be_asked_is_an_error_not_a_no() {
        let mut missing = Ddc {
            node: PathBuf::from("/dev/tern-no-such-i2c"),
            file: None,
        };
        assert!(missing.edid_answers().is_err());
        let mut not_i2c = Ddc {
            node: PathBuf::from("/dev/null"),
            file: None,
        };
        assert_eq!(
            not_i2c.edid_answers().unwrap_err().raw_os_error(),
            Some(libc::ENOTTY)
        );
        assert!(is_no_answer(&io::Error::from_raw_os_error(libc::EREMOTEIO)));
        assert!(!is_no_answer(&io::Error::from_raw_os_error(libc::ENOTTY)));
    }
}
