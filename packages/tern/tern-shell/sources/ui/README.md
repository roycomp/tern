# ui/: Tern's UIs

Where a UI author starts. Each directory here is a UI crate, a front end for the core in
`../core/` ([ADR-0011](../../../../../docs/decisions/0011-core-and-ui-apart.md)). The front
ends here are `home`, the real GPU UI (v1), and `probe`, a measuring one ("The GPU path",
below); the core's own text UI, `core/tern-text-ui`, follows the same rules and is the
reference to read. `tern-gpu-spike` is a tool, not a front end ("Tool crates", below). The whole
contract is in [the architecture](../../../../../docs/tern-shell/architecture.md), "The API
(`tern-api`)" and "The front end"; this page is the short way in.

## The rule

- A UI depends on `tern-api` and on no other Tern crate: never on a core crate, never on
  another UI, in any kind of dependency (a dev-dependency too: its tests and examples are held
  to it as well). `core/tern-core/tests/layering.rs` fails the tests otherwise, and has no
  exceptions.
- Changing a UI needs no edit to the core. What a UI needs of the core that the API lacks is
  an addition to `tern-api`, made first, as a commit of its own, by the API's keeper; a
  commit edits `ui/` or `core/`, never both.
- The UI words everything. The core sends plain data (no sentence, no label); the UI owns its
  wording, layout, focus and what each key means to it.

## A front end crate

- `ui/<name>/`, a library crate named `tern-<name>-ui`, with a type implementing
  `tern_api::ui::Ui`: `name()` returns `<name>`, `run(start, core, plane)` is its loop.
- Its manifest takes the workspace's package fields and:

  ```toml
  [dependencies]
  tern-api = { path = "../../core/tern-api" }

  [dev-dependencies]
  # the fake core, for its tests and examples only
  tern-api = { path = "../../core/tern-api", features = ["fake"] }

  [lints.clippy]
  wildcard_enum_match_arm = "forbid"
  ```

  The layering test fails a UI whose manifest doesn't forbid that lint (`forbid`, so no
  `allow` in the sources can undo it), and any normal dependency or feature that enables
  tern-api's `fake`.
- Match every enum of the API variant by variant, with no catch-all arm (the lint holds a
  `match`; a `_` inside a pattern, `if let` and `matches!` are yours to keep honest): a
  variant the API adds then stops your build until you handle it or name it as ignored.
- Its journal lines start with its own name (`<name>-ui: …`, as the text UI's `text-ui: …`);
  the core's are `tern-shell: …`.
- Other crates (crates.io) only where writing the thing would be worse, each with its reason
  and a licence that fits GPL-3.0-or-later (ADR-0008); `unsafe` only in a small binding
  module behind a safe wrapper.

## One front end per build

The binary (`tern-shell/`) names its front ends in one list, `front_ends!` in
`tern-shell/src/main.rs`, each with a Cargo feature of the binary (`text` is the default):
`<name> = ["dep:tern-<name>-ui"]` in `tern-shell/Cargo.toml`, the crate an optional
dependency. A build has exactly one: none, or two, stops it with a compile error that says
so. The image's build names it with the package's `TERN_UI` (`os-dev`'s; `text` by
default, see `docs/workflows/build.md`, "The front end"); a new front end adds its value
there. Nothing is loaded or swapped at run time. Adding a front end
is a line in that list and its feature, in the binary's crate (`shell-dev`'s).

## Testing against the fake core

`tern_api::fake::FakeCore` stands in for the core: listings (answered, failed or timed out
by the core's contract), playback sessions with a player model and its clock
(`FakeSessions`: a file opens, plays, ends or fails by its name; its media, decoding,
output, audio, subtitles and progress told as the core tells them), the settings with a TV
that connects and goes (`FakeSettings`, `FakeTv`). `tern-host`'s tests hold these fakes to
the real core. To run a front end as the core runs it, make a link with
`tern_api::ui::channel` (your clock, a waker), play the core's part on the `Link` (send
events, take requests, carry them out on the fake, `answered()`), and give `run` a plane in
memory (a `tern_api::plane::Plane` of your own). The text UI does it in
`core/tern-text-ui/src/front/tests.rs`, and as a program in
`core/tern-text-ui/examples/ui_demo.rs` (keys from stdin or a script, a PNG of the last
frame):

```text
tools/tern/cargo.sh run -p tern-text-ui --example ui_demo -- --seconds 5 --script down,ok,down,ok --png /tmp/frame.png
```

Screens can be compared with small reference images as `core/tern-text-ui/tests/screens.rs`
does (`TERN_BLESS_SCREENS=1` writes new ones).

## What the core does without a UI's say

The core has a default for every policy, so it is complete with no UI decision (ADR-0011,
point 6); a UI that wants another pins it through the API, once the API carries it.

- The TV going to standby stops the current file at once (`Ended { TvStandby }`), and the
  TV staying on another source for 3 s stops it too (`Ended { SourceLost }`; back on the box
  sooner, the file plays on), playing or paused; the stop closes the audio, so the sound
  system may sleep. The UI hears `TvEvent::Standby` or `TvEvent::SourceLost` first, then the
  end; it asks nothing itself, and what shows next is its own, as after any end (the text UI
  goes back to the list, saying why). These are the core's defaults; a UI may pin another (a
  pause at the standby, which also releases the audio kept alive, or nothing for another
  source) through the API once it carries one. The core never turns the TV on or takes its
  input.
- A file's end ends its session (`Ended { Finished }`); what shows next is the UI's.
- A file whose mode the TV no longer takes is stopped (`Ended { ModeGone }`).
- The settings are the core's: it keeps, saves and applies them, detects the TV, and tells
  the UI every change; a UI changes them by request only.
- Keys: the core's map for keyboards and the TV's remote (`tern_core::key`) is the only one
  now; a UI replacing it is a later API addition (ADR-0011, open point 6).
- The display: opened and retried by the core, the UI mode set from the settings, HDR and
  modes for each file, the plane refitted to every mode.
- A UI that returns early (`run` ends before the core stopped it) ends the program: exit 3.
  A UI that hangs (an event left unread for 10 s, its queue full, or no return within 2 s of
  the stop) ends it: exit 4. A UI that panics aborts the whole process (the build's
  `panic = "abort"`), with no exit code of Tern's. In each case systemd starts the program
  again 2 s later, with playback stopped.
- The player getting stuck (a thread of a file left behind, holding the decoder) restarts
  the program: the file's session ends `Failed` with `FailureKind::LeftBehind` (after the UI's
  own `Stop` or `Open` its end was `Stopped` or `Replaced`, and nothing more comes), a file
  opened since is stopped by the core with that end too, an `Open` is refused (`NoPlayer`),
  and 3 s after the last end the UI is told `Stop` and the program exits (5); systemd starts it
  again 2 s later. Those 3 s are the UI's to say why (the text UI: "The player got stuck:
  Tern is restarting").

## The contract's limits

- Events wait in a queue of 256 (`ui::EVENTS`); a plane's news, a session's progress and a
  held key's repeats merge with the same one waiting, nothing else does. A queue still full
  means the UI stopped reading: the program ends (exit 4).
- An event left unread for 10 s (`ui::HANG_AFTER`) is a hang (exit 4): read the link on a
  thread that never waits on anything else for that long.
- Requests wait in a queue of 64 (`ui::REQUESTS`); one more is refused at once, `Backlog` in
  its area, without the core seeing it. A `Stop` is never refused so (taken past the bound,
  one per session, `ui::STOPS_BEYOND` more): a `Stop` for the current session always ends it.
- After `Next::Stop`, return from `run` within 2 s (`ui::STOP_WITHIN`), or the program
  ends as hung.
- Draw only once the plane says `Ready`, and again at `Redraw` (a mode set, HDR on or off,
  the player's state). `present` and `hide` may wait on the display: its lock is held through
  a modeset (a few hundred milliseconds), and a frame given while nothing plays waits for its
  own commit. A UI never draws during a modeset: its call waits, on its own thread, and the
  core's loop never does. Pace frames on `present`'s answer (`Presented`), never on events.

## The GPU path (step 11, being measured)

Beside the CPU frames (`Plane::present`), the plane offers the GPU path
([ADR-0012](../../../../../docs/decisions/0012-gpu-prerequisites.md)): `Plane::gpu` lends the
plane's buffers as dma-bufs, a rendered one goes back with its fence (`tern_api::plane::gpu`),
and the video tap lends the picture on screen to sample under glass (`tern_api::plane::tap`).
Mesa is in the image only with a GPU front end or the spike (`TERN_UI`).

`probe` (`tern-probe-ui`) is a front end that measures that path inside `tern-shell`: glass
over the tapped video, slow frames, frames with no fence, a seek and a stop with a tap held,
written to the journal as `gpu-probe:` lines (not `probe-ui:`: they read as the spike's
`gpu-spike:` ones do). It finds and plays a file by itself (or the one `TERN_PROBE_FILE`
names) and returns from `run` when it is done, before the core's stop. It shares the spike's
bindings and glass by `#[path]` (its `src/sys/mod.rs`, `src/lib.rs`), so the two have one
copy of the `unsafe` code. Not the real UI: no screen, key or word for a user.

`home` (`tern-home-ui`) is the real one, v1 ([the design](../../../../../docs/ui/design.md)):
the top bar, the Movies and TV tabs with a stand-in for the library (the places' folders),
placeholders for Search and Explore, Settings with the glass's frost (the core's
`ui.glass_frost`), the Power menu, playback with a glass pill.
It renders into the lent buffers only while something changes or moves, writes a `gpu-home:`
line every ten seconds in which it drew, and shares the spike's bindings and blur by `#[path]`
as `probe` does (the blur's up pass is its own, blended for the frost); its own `unsafe` is `src/sys/readback.rs`, for the build machine's
screenshot (`cargo.sh run -p tern-home-ui --example shot`, a PNG in the temporary folder).
Its text is Selawik (Light, Semilight, Semibold; OFL-1.1, `data/OFL.txt`) and its icons
Phosphor's (MIT, `data/LICENSE-icons.txt`), both baked into outlines in `data/` by
`examples/bake_font.rs` and `examples/bake_icons.rs`.

## Tool crates

`tern-gpu-spike` is a measuring program for the GPU UI's groundwork
([ADR-0012](../../../../../docs/decisions/0012-gpu-prerequisites.md), point 6), with a binary of
its own. An image built with `TERN_UI=spike` runs it once at boot, before `tern-shell`; it takes
the display itself, writes its results to the journal and exits. It depends on no crate of the
core, and nothing depends on it; its bindings to EGL, GLES and GBM (`src/sys/`), its scene, blur
and shaders are included by path by `probe` and `home`, which keeps a change to them building
all three.

