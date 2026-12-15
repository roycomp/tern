// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Home as the core runs it: on its own thread, with a link and the fake display's plane.

use std::sync::Arc;
use std::time::Instant;

use tern_api::Request;
use tern_api::display::Mode;
use tern_api::fake::{FakeCore, FakeDisplay};
use tern_api::library::LibraryRequest;
use tern_api::plane::fake::output;
use tern_api::plane::{PlaneEvent, Transfer};
use tern_api::ui::{STOP_WITHIN, channel};

use super::*;

#[test]
fn it_runs_as_a_front_end_asks_for_the_library_and_stops_in_time() {
    let display = FakeDisplay::new(output(
        Mode {
            width: 1920,
            height: 1080,
            millihertz: 60_000,
        },
        Transfer::Sdr,
    ));
    let clock_display = display.clone();
    let clock: tern_api::ui::Clock = Arc::new(move || clock_display.now());
    let (link, core) = channel(clock, Arc::new(|| {}), None);
    let start = Start {
        roots: FakeCore::roots(),
        settings: FakeCore::new().settings(),
    };
    let ui: Box<dyn Ui> = Box::new(HomeUi::without_gl());
    assert_eq!(ui.name(), "home");
    let plane = Box::new(display.plane());
    let t = std::thread::spawn(move || ui.run(start, core, plane));
    link.plane(PlaneEvent::Ready).expect("the queue has room");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut asked = Vec::new();
    while asked.len() < 6 && Instant::now() < deadline {
        asked.extend(link.take_requests());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(asked.len(), 6, "each shelf's three rows: {asked:?}");
    assert!(
        asked
            .iter()
            .all(|r| matches!(r, Request::Library(LibraryRequest::Row { .. })))
    );
    link.stop();
    let started = Instant::now();
    t.join().expect("Home's thread ends");
    assert!(started.elapsed() < STOP_WITHIN);
}
