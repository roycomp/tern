# ADR-0012: What a GPU UI needs from the image and the core

- **Status:** accepted in its three open points by the user, 2026-12-14 ("Settled by the
  user", below). The rest under "Decision" is Claude's proposal, from sources read and
  nothing measured (`docs/logs/2026-12-14-gpu-prerequisites-reference.md`, local). A spike
  on the Pi comes first and may change it.
- **Builds on:** ADR-0011 (a core and a UI apart; this is its step 11), ADR-0008.

## Context

Tern's text UI is drawn in software into a buffer the core lends, on a plane above the
video, and goes out in one atomic commit with the video frame. The real UI is to be drawn
by the Pi 5's GPU (V3D) and wants a glass look: panels that blur and bend what is behind
them, the playing video included. Four things have to exist before such a UI can be
written, and each has a cost that only the Pi can measure:

1. the GPU's libraries in the image;
2. a way for the UI to draw into what the display shows;
3. a rule that keeps a slow UI frame from delaying a video frame;
4. a way for the UI to see the video, for glass.

## Decision

### 1. Mesa, only in a GPU-UI image

LibreELEC's own `mesa` recipe, unchanged, as a dependency of `tern-shell` only when the
build option names a GPU front end. It gives GLES 3.1 on V3D with the extensions needed,
without LLVM, X11 or Wayland, for about 3 MB more in the image. A text-UI image stays as
it is. The bindings to EGL and GLES are `unsafe` code in the UI's binding module; none of
it is in the core (the layering test).

### 2. The core lends the buffers; the UI renders into them

The core allocates the UI plane's buffers (1920x1080, with alpha, three of them), as it
does for the text UI, and lends them through the API. The UI wraps each once as a render
target and draws into it off screen. The core keeps the display and the commit; the UI
never opens the display.

- The UI is always drawn at 1080p; the display's scaler brings it to a 4K mode, as now.
- A rule for UI authors: never read back from these buffers (each read costs a full-frame
  copy). The UI keeps its own off-screen targets for blur.

### 3. Only finished UI frames are shown

The UI hands back a buffer with a fence that signals when the GPU has finished it. The
core looks at the fence without waiting: a finished buffer goes into the next commit, an
unfinished one waits and the previous UI frame stays. A video frame is never held for
the UI. The UI times its motion from the display's own flip timestamps, so it runs at the
display's rate (24 Hz under a film).

A UI that is late shows as a counter of late UI frames, never as a video fault.

### 4. The video tap, for glass

While a panel is over video, the core lends the UI the video frame about to be shown.
The UI draws it once, small, into a backdrop of its own (with the HDR mapping in that
draw), and blurs from the backdrop. The frame is held until that draw has finished.

- This is the expensive part: the GPU converts the whole frame before sampling it. At 4K
  24 Hz it should fit; 4K 60 Hz HDR is the tight case.
- The aim is glass that reacts to the video under it, refraction included, on every
  frame. If the Pi can't afford it, the step down is the user's: the effects off on the
  playback UI, which is then a transparent layer with a fixed specular and reflection
  that does not react to what is under it. Steps between the two (every second frame)
  are tried only if the numbers suggest them.
- Subtitles are on their own plane; glass does not see them.

### 5. Which front end, and what happens when it fails

- The build option `TERN_UI` names the front end (`text` by default; `home` since 2026-12-22,
  ADR-0011, point 5); it decides the dependency on Mesa.
- The GPU UI is built not to fail: no panic on data, a late or lost GPU job gives a frame
  up, never the UI. The text UI is the net under it. A GPU-UI image keeps it (ADR-0011's
  open point 2, settled so); if the GPU front end fails to start, or fails repeatedly,
  the program starts the text UI instead and says so on screen, so the box is never left
  blank.
- The text UI's home list then has "Restart the UI": the program ends and is started
  again with the GPU front end, in about two seconds; nothing else on the box restarts.
  A reboot is the list's other entry, for when that fails too: it takes far longer and
  mends only what a restart of the program does not (the GPU driver's own state). Every
  boot tries the GPU front end first.

### 6. A spike first

Before the API grows any of this: a small test program, in an image of its own, installed
on the Pi as an update, that measures and logs:

- that EGL comes up and what the GPU reports;
- the time to draw a full 1080p frame into a lent buffer;
- a full-screen blur at 1080p, sustained at 60 Hz;
- the tap's cost at 4K 24 Hz and 4K 60 Hz, HDR and SDR, and what it does to the video's
  late and dropped frames;
- a deliberately late UI frame during playback: the video must stay on time;
- memory, and the first run's shader compile;
- the UI scaled to 4K above a scaled video, and UI gradients on HDR output.

The numbers decide the tap's default step, whether glass over 4K 60 Hz video is offered,
and whether the plan above stands.

## Risks

- The tap's conversion at 4K 60 Hz may cost too much memory traffic beside decoding.
- The GPU marks buffers it reads as written, so a tapped video frame's commit could wait
  on the GPU; the spike measures it, with a known way round it to try.
- The decoder reuses a frame as soon as it is handed back; a frame returned while the GPU
  still reads it would be overwritten. The hold in point 4 prevents it and must be right.

## Measured on the Pi: the spike, phase 1 (2026-12-14)

A 1080p frame at 60 Hz (16.7 ms a frame), each run four seconds, no frame late and no
flip missed in any of them. GPU time a frame, average:

| Run | GPU time | Spare |
|---|---|---|
| A clear | 1.7 ms | 15 ms |
| A UI scene (gradient, 25 cards, 30 text quads) | 2.9 ms | 14 ms |
| Glass over a still backdrop (blurred once), 4 panels | 4.5 ms | 12 ms |
| Glass, backdrop blurred every frame, 16-bit float, 1 / 4 / 12 panels | 14.9 / 14.8 / 14.7 ms | 2.4 ms |
| The same over a moving backdrop, 4 panels | 14.5 ms | 2.8 ms |
| The same in 8-bit, 1 / 4 / 12 panels | 10.9 / 10.8 / 10.7 ms | 5 to 6.5 ms |

- **Everything ADR-0012 relies on is there:** GLES 3.1 on V3D 7.1, fences, dma-buf
  import, float render targets, timer queries; a linear 1080p buffer of the core's is
  rendered into and shown through a scaled plane; a render-node buffer is accepted too.
- **Panels are free; the blur is the cost.** One panel or twelve cost the same: about
  10 ms of the 14.9 is the blur of the whole backdrop (half to an eighth and back), 16-bit
  float costing 4 ms more than 8-bit.
- **So:** blur only when the backdrop changes (a still menu: 4.5 ms); over video the
  backdrop changes at the video's rate, and at 24 Hz a frame has 41.7 ms; a backdrop
  that moves at 60 Hz (scrolling under glass, 60 Hz video) fits in 16-bit float with
  2.4 ms to spare, which is too little to rely on: start the blur from a smaller
  backdrop (the tap already makes a small one), or use 8-bit there. To measure in
  phase 2.
- **Render straight into the lent buffer** (2.9 ms; through a texture and a copy,
  5.1 ms), and never sample it (5.6 ms for a full-screen read, 1.7 ms from a texture).
- **Memory and start-up:** 26 MiB of process memory, 57 MiB of GPU buffers at most, none
  of the 512 MiB CMA; eight shaders compile in 34 ms cold, 2.6 ms from Mesa's cache.
- **Not measured:** the TV was in standby, so the run was in the mode at boot
  (1024x768 at 60 Hz) and the 1080p frame scaled into a 4K mode was not tried; the tap
  of real video; a late UI frame under playback. All for phase 2.

## Measured on the Pi: the spike, phase 2a (2026-12-14)

Image `89d4d8c-spike`, the TV on: the mode at boot 3840x2160@60, the 1080p frame scaled by
the plane in every run. 25 flipped runs of 4 s; the spike took 107 s and exited 0.

| Glass, 4 panels over a backdrop redrawn every frame | rgba8 | rgba16f |
|---|---|---|
| the full blur chain (phase 1's) | 10.97 ms | 14.41 ms |
| blur only under the panels (81% of the frame here) | 10.30 ms | 13.42 ms |
| blur from a 1/2-size copy | 9.83 ms | 12.73 ms |
| blur from a 1/4-size copy | 8.57 ms | 11.07 ms |
| still backdrop, blurred once (for comparison) | | 4.51 ms |

- **The frame scaled into 4K costs nothing on the GPU:** the UI scene 2.94 ms and the glass
  8.59 / 11.02 ms in 3840x2160@60, the same as before; at 23.976 Hz the same times with 38
  to 40 ms of slack. The commit test and the mode sets were accepted, with no missed flip.
- **Phase 1's numbers repeat** within 0.2 ms with the TV on.
- **One missed flip** in all the runs: rgba16f with 12 panels at 14.6 ms, slack down to
  0.4 ms. Full-size rgba16f blurred every frame at 60 Hz has no margin, as phase 1 said.
- **The smaller start saves less than hoped:** 2.4 ms in rgba8 and 3.3 ms in rgba16f. The
  blur is not the whole of the 6.5 ms over a still backdrop; the redraw of the backdrop
  and the passes that remain cost the rest. What each pass costs is not measured yet.
- **For the design:** a backdrop that moves at 60 Hz fits in rgba8 from a 1/4-size copy
  with 8 ms to spare, and in rgba16f from a 1/4-size copy with 5.6 ms. Still screens and
  24 Hz video have room for the full chain in either format.

## Measured on the Pi: the probe, phase 2b (2026-12-15)

Image `bf63e09-probe`: the probe front end inside `tern-shell`, on the core's GPU plane and
video tap, over a 2160p HDR10 HEVC file decoded in hardware. The TV was in standby, so the
output was the fallback 1024x768@60; 18.8 s, exit as planned, `tern-shell` then up.

- **V3D imports the decoder's frames.** P030, Broadcom SAND128, two objects: EGLImage,
  external texture and 2D texture all ok, in 0.33 ms. EGL lists the SAND modifiers for P030
  and NV12 as external only. Glass over real video is possible as designed.
- **The UI never disturbed the video.** Four UI frames made to take 56 to 60 ms on the GPU,
  and two submitted with no fence while still rendering (31 and 39 ms): in the 300 ms after
  each, video frames dropped 0, late commits 0, audio underruns 0.
- **Sampling 4K video is the cost.** A UI frame that takes a new picture (into a 1/4-size
  copy, blurred) costs about 20 ms on the GPU, in rgba8 and rgba16f alike, against 8.6 ms
  over the spike's synthetic backdrop. At 24 fps a new picture comes every 41.7 ms, so it
  fits, but such a UI frame misses a 60 Hz refresh. Glass over a still backdrop with video
  playing under it: 3 to 4 ms.
- **Revokes work:** a held tap was revoked 86 ms after a seek's request and 121 ms after a
  stop's; the first tap after the seek imported.
- **Memory:** 80 MiB rss; V3D buffers up to 54 MiB; CMA 239 of 512 MiB free during the 4K
  playback with the tap on.
- **Not understood yet:** the core counted 545 of 550 UI frames late, the idle phase
  included (2.8 ms of GPU work, shown at a steady 16.67 ms). That is the accounting of
  `Target::Next` or the probe's pacing, not slowness; to be found before the numbers for
  lateness mean anything.
- **Not measured:** a 4K mode and HDR output (TV off); where the 20 ms goes (the
  external-texture read of the SAND frame, or the passes after it).

## Settled by the user (2026-12-14)

1. **Glass over playing video: yes,** reacting to the content, with refraction. The step
   down if needed: the effects off on the playback UI (a fixed specular and reflection
   on a transparent layer).
2. **The UI at 1080p, scaled to 4K,** for now; 4K perhaps later. A smooth 1080p at 60 Hz
   is preferred to 4K at 30 Hz: smoothness and responsiveness come first, with the
   effects kept.
3. **The text UI is the fallback,** with an entry on its home list to restart the GPU UI.
   The GPU UI should not fail in the first place.

## Consequences

- The API gains three things, each its own commit before the UI uses it: lent GPU
  buffers with fences, flip timestamps, the video tap.
- `os-dev` adds `TERN_UI` and Mesa; `media-dev` the fence-gated commit and the tap;
  `shell-dev` the API and the fallback; `ui-dev` the spike and then the UI.
- Nothing changes for a text-UI image.
