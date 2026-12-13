// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The display: what it did that a UI has to answer.

/// What the display did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisplayEvent {
    /// The TV changed (a new EDID after a hot-plug) and no longer takes the mode the playing
    /// file is shown in: the file can't stay. The screen goes back to the new TV's UI mode
    /// once the file stops.
    PlayingModeGone,
}

/// A display mode: its size and exact refresh rate. The settings write it as `3840x2160` (its
/// size) and `23.976` (its rate, three decimals), together `3840x2160@23.976`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mode {
    pub width: u16,
    pub height: u16,
    /// The refresh rate in thousandths of a hertz (23.976 Hz is 23 976).
    pub millihertz: u32,
}

impl Mode {
    /// `3840x2160`: a resolution's value in the settings.
    pub fn size_text(&self) -> String {
        format!("{}x{}", self.width, self.height)
    }

    /// `23.976`: a refresh rate's value in the settings.
    pub fn rate_text(&self) -> String {
        format!("{}.{:03}", self.millihertz / 1000, self.millihertz % 1000)
    }

    /// `3840x2160@23.976`: a mode in the settings (an allowed mode's item).
    pub fn text(&self) -> String {
        format!("{}@{}", self.size_text(), self.rate_text())
    }

    /// Reads [`Mode::text`].
    pub fn parse(text: &str) -> Option<Mode> {
        let (size, rate) = text.trim().split_once('@')?;
        let (width, height) = Mode::parse_size(size)?;
        Some(Mode {
            width,
            height,
            millihertz: Mode::parse_rate(rate)?,
        })
    }

    /// Reads [`Mode::size_text`]: a width and height above 0.
    pub fn parse_size(text: &str) -> Option<(u16, u16)> {
        let (w, h) = text.trim().split_once('x')?;
        let (w, h): (u16, u16) = (w.parse().ok()?, h.parse().ok()?);
        (w > 0 && h > 0).then_some((w, h))
    }

    /// Reads a rate in hertz with up to three decimals (`60`, `59.94`, `23.976`, as
    /// [`Mode::rate_text`] writes it) as millihertz, above 0 and at most 1000 Hz.
    pub fn parse_rate(text: &str) -> Option<u32> {
        let text = text.trim();
        let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
        if whole.is_empty() || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let whole: u32 = whole.parse().ok()?;
        let frac: u32 = if frac.is_empty() {
            0
        } else {
            format!("{frac:0<3}").parse().ok()?
        };
        let mhz = whole.checked_mul(1000)?.checked_add(frac)?;
        (mhz > 0 && mhz <= 1_000_000).then_some(mhz)
    }
}

/// What the display made of the UI mode the settings ask for (at start, at each TV
/// connection, after a change, after a file). The settings carry it
/// ([`crate::settings::Snapshot::ui_mode_outcome`]), so a UI can say why the screen isn't in
/// the mode chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UiModeOutcome {
    /// None was asked for (the Video group's Auto is on): the TV's preferred mode.
    Auto,
    /// The mode asked for is the UI mode (on screen now, or once the file playing ends).
    Applied(Mode),
    /// The TV connected doesn't list the mode asked for: the screen uses `used`, the TV's
    /// preferred mode (none when the display couldn't say which).
    NotOffered { wanted: Mode, used: Option<Mode> },
    /// The switch to the mode asked for was refused (by the kernel: the TV can't take it from
    /// the box): the screen stays in `kept` (none when the display couldn't say which).
    Refused { wanted: Mode, kept: Option<Mode> },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_reads_as_the_settings_write_it() {
        let m = Mode {
            width: 3840,
            height: 2160,
            millihertz: 23_976,
        };
        assert_eq!(m.text(), "3840x2160@23.976");
        assert_eq!(Mode::parse(&m.text()), Some(m));
        assert_eq!(Mode::parse_rate("59.94"), Some(59_940));
        assert_eq!(Mode::parse_rate("60"), Some(60_000));
        for bad in ["", "0", ".5", "60.0001", "1000.001", "6O", "-1"] {
            assert_eq!(Mode::parse_rate(bad), None, "{bad}");
        }
        for bad in ["", "1920", "0x1080", "1920x", "x1080", "1920x1080x2"] {
            assert_eq!(Mode::parse_size(bad), None, "{bad}");
        }
        assert_eq!(Mode::parse("1920x1080"), None);
    }
}
