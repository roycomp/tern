// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The UI's plane as the front end gets it (`tern_api::plane::Plane`): the display's UI
//! surface (`Display::ui_surface`, `submit_ui`, `hide_ui`), lent to the UI's thread. The
//! display stays the core's: the screen thread opens it, its player sets the modes, and the
//! one commit path carries the video, the subtitles and the UI. The UI gets no `Display`,
//! only this, through a slot the main loop fills once the display is open and empties
//! before it closes.
//!
//! Every call here may wait on the display's lock (held through a modeset) or for a flip:
//! they run on the UI's thread, never on the main loop.

use std::sync::{Arc, Mutex, MutexGuard};

use tern_api::plane::{Frame, Plane, PlaneError, PlaneInfo, Presented, Transfer};
use tern_display::{Display, DisplayError, UiTransfer};
use tern_input::monotonic_now;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: screen: {}", format!($($arg)*)) };
}

/// The UI's drawing curve for the display's output.
pub(crate) fn transfer_of(t: UiTransfer) -> Transfer {
    match t {
        UiTransfer::Sdr => Transfer::Sdr,
        UiTransfer::Pq => Transfer::Pq,
        UiTransfer::Hlg => Transfer::Hlg,
    }
}

/// The display while the UI may draw on it: set when it opens, taken before it closes.
#[derive(Clone, Default)]
pub(crate) struct PlaneSlot(Arc<Mutex<Option<Arc<Display>>>>);

impl PlaneSlot {
    fn lock(&self) -> MutexGuard<'_, Option<Arc<Display>>> {
        // held only to clone or set the handle: nothing panics under it
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn set(&self, display: Arc<Display>) {
        *self.lock() = Some(display);
    }

    pub(crate) fn clear(&self) {
        *self.lock() = None;
    }

    fn display(&self) -> Result<Arc<Display>, PlaneError> {
        self.lock().clone().ok_or(PlaneError::NotReady)
    }
}

/// What the plane has done (for the tests: frames shown, times taken off).
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PlaneCounts {
    pub(crate) frames: u64,
    pub(crate) hides: u64,
}

/// The front end's plane: the display in the slot, its buffers `size` (the settings'
/// `ui_size`, `TERN_UI_SIZE`, which the display's plane scales to the mode).
pub(crate) struct HostPlane {
    slot: PlaneSlot,
    size: (u32, u32),
    #[cfg(test)]
    pub(crate) counts: Arc<Mutex<PlaneCounts>>,
}

impl HostPlane {
    pub(crate) fn new(slot: PlaneSlot, size: (u32, u32)) -> HostPlane {
        HostPlane {
            slot,
            size,
            #[cfg(test)]
            counts: Arc::default(),
        }
    }

    #[cfg(test)]
    fn count(&self, f: impl FnOnce(&mut PlaneCounts)) {
        f(&mut self.counts.lock().unwrap_or_else(|p| p.into_inner()));
    }
}

/// A display's error as the plane's: its words go to the journal here.
fn plane_error(e: &DisplayError) -> PlaneError {
    match e {
        DisplayError::Busy => PlaneError::Busy,
        DisplayError::Io(_, err) | DisplayError::Rejected(_, err) => PlaneError::Failed {
            errno: err.raw_os_error(),
        },
        DisplayError::NoConnector { .. }
        | DisplayError::NoCrtc
        | DisplayError::NoPlane(_)
        | DisplayError::NoHdrProperty
        | DisplayError::Unsupported(_) => PlaneError::Failed { errno: None },
    }
}

impl Plane for HostPlane {
    fn info(&self) -> Option<PlaneInfo> {
        let display = self.slot.display().ok()?;
        Some(PlaneInfo {
            width: self.size.0,
            height: self.size.1,
            transfer: transfer_of(display.ui_transfer()),
        })
    }

    fn present(
        &mut self,
        draw: &mut dyn FnMut(&mut Frame<'_>) -> bool,
    ) -> Result<Presented, PlaneError> {
        let display = self.slot.display()?;
        let transfer = transfer_of(display.ui_transfer());
        let Some(mut surface) = display.ui_surface() else {
            return Err(PlaneError::Busy);
        };
        let (w, h, stride) = (surface.width(), surface.height(), surface.stride());
        let show = match Frame::new(surface.pixels(), w, h, stride, transfer) {
            Some(mut frame) => draw(&mut frame),
            None => {
                log!("the UI buffer doesn't hold its frame ({w}x{h}, stride {stride})");
                return Err(PlaneError::Failed { errno: None });
            }
        };
        if !show {
            // the surface goes back unshown when dropped
            drop(surface);
            return Ok(Presented::new(false, monotonic_now()));
        }
        match display.submit_ui(surface) {
            Ok(()) => {
                #[cfg(test)]
                self.count(|c| c.frames += 1);
                // what the display says of the frame today: that it took it
                Ok(Presented::new(true, monotonic_now()))
            }
            Err(e) => {
                log!("UI submit failed: {e}");
                Err(plane_error(&e))
            }
        }
    }

    fn hide(&mut self) -> Result<(), PlaneError> {
        let display = self.slot.display()?;
        match display.hide_ui() {
            Ok(()) => {
                #[cfg(test)]
                self.count(|c| c.hides += 1);
                Ok(())
            }
            Err(e) => {
                log!("taking the UI plane off failed: {e}");
                Err(plane_error(&e))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_error_is_the_plane_s() {
        assert_eq!(plane_error(&DisplayError::Busy), PlaneError::Busy);
        let rejected = DisplayError::Rejected("commit", std::io::Error::from_raw_os_error(22));
        assert_eq!(
            plane_error(&rejected),
            PlaneError::Failed { errno: Some(22) }
        );
        assert_eq!(
            plane_error(&DisplayError::NoPlane("overlay")),
            PlaneError::Failed { errno: None }
        );
    }

    #[test]
    fn no_display_no_drawing() {
        let mut plane = HostPlane::new(PlaneSlot::default(), (1920, 1080));
        assert_eq!(plane.info(), None);
        let mut called = false;
        let out = plane.present(&mut |_| {
            called = true;
            true
        });
        assert_eq!(out, Err(PlaneError::NotReady));
        assert!(!called);
        assert_eq!(plane.hide(), Err(PlaneError::NotReady));
    }
}
