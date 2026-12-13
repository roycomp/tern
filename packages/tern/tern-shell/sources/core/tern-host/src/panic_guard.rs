// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a panic leaves behind. The release build aborts on a panic (Cargo.toml): no
//! destructor runs, so neither the player's teardown nor the display's return to SDR happens.
//! The kernel still closes every descriptor as the process ends, which releases the
//! keyboards' grabs (EVIOCGRAB belongs to the open file) and DRM master; the CEC adapter
//! keeps its claim, as it does after a clean exit; systemd starts the program again 2 s
//! later (`Restart=on-failure`), and its display takes the screen over in SDR.
//!
//! This hook narrows the gap for the TV: after the usual message it asks the display, from a
//! helper thread and for at most 1.5 s, to go back to the UI mode in SDR. If the thread that
//! panicked holds the display's lock, the helper only waits, and the abort ends it.

use std::sync::{Arc, Mutex, Weak, mpsc};
use std::thread;
use std::time::Duration;

use tern_display::Display;

static WATCHED: Mutex<Option<Weak<Display>>> = Mutex::new(None);

const LIMIT: Duration = Duration::from_millis(1500);

/// The display the hook puts back in SDR (the screen thread calls it once it is open).
pub(crate) fn watch(display: &Arc<Display>) {
    if let Ok(mut w) = WATCHED.lock() {
        *w = Some(Arc::downgrade(display));
    }
}

/// Installs the hook: the default message (what and where), then SDR if it can.
pub(crate) fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        // never block on the lock in a panic: the panicking thread may hold it
        let display = WATCHED
            .try_lock()
            .ok()
            .and_then(|w| w.as_ref().and_then(Weak::upgrade));
        if let Some(display) = display {
            eprintln!("tern-shell: panic: putting the display back in SDR before the abort");
            eprintln!("tern-shell: panic: {}", restore(display, LIMIT));
        }
    }));
}

/// Asks `display` for the UI mode in SDR on a helper thread, waiting at most `limit`.
pub(crate) fn restore(display: Arc<Display>, limit: Duration) -> String {
    let (tx, rx) = mpsc::channel();
    let spawned = thread::Builder::new()
        .name("panic-sdr".into())
        .spawn(move || {
            let _ = tx.send(display.restore_ui().map_err(|e| e.to_string()));
        });
    if let Err(e) = spawned {
        return format!("no thread to restore SDR on ({e})");
    }
    match rx.recv_timeout(limit) {
        Ok(Ok(())) => "the display is back in SDR".to_string(),
        Ok(Err(e)) => format!("restoring SDR failed: {e}"),
        Err(_) => format!(
            "no answer within {} ms (the display's lock is held, maybe by the thread that panicked)",
            limit.as_millis()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_core::hdr::HdrMetadata;
    use tern_core::settings::Settings;
    use tern_core::status::Dynamic;
    use tern_display::fake::{CONNECTOR, FakeDevice, prop};
    use tern_display::{DisplayConfig, OutputRequest};

    #[test]
    fn a_display_left_in_hdr_goes_back_to_sdr() {
        let modes = crate::shell::tests::modes();
        let (dev, state) = FakeDevice::pi5(modes.clone(), 0, None);
        let s = Settings::default();
        let display = Arc::new(
            Display::with_device(Box::new(dev), DisplayConfig::from_settings(&s))
                .expect("the fake display"),
        );
        let hdr = OutputRequest {
            mode: modes[4].clone(),
            dynamic: Dynamic::Hdr10,
            hdr: HdrMetadata::new(Dynamic::Hdr10, None, None),
            max_bpc: 12,
            colorspace: "BT2020_RGB".into(),
        };
        display.set_output(&hdr, None).expect("HDR set");
        assert_eq!(display.output().dynamic, Dynamic::Hdr10);
        let said = restore(display.clone(), Duration::from_secs(2));
        assert_eq!(said, "the display is back in SDR");
        assert_eq!(display.output().dynamic, Dynamic::Sdr);
        assert_eq!(display.output().mode, modes[0]);
        let st = state.lock().expect("fake state");
        assert_eq!(
            st.last_value(CONNECTOR, prop::HDR_OUTPUT_METADATA),
            Some(0),
            "no HDR infoframe"
        );
    }
}
