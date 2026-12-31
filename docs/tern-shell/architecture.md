# tern-shell: architecture

Tern's own program (ADR-0008). This page is the contract between the agents that write it;
`media-dev` keeps it current, the main session settles changes to the shared parts.

## Workspace

A Cargo workspace in `packages/tern/tern-shell/sources/` (build route:
[build.md](../workflows/build.md)), laid out as a core and a UI apart
([ADR-0011](../decisions/0011-core-and-ui-apart.md)): `core/` holds the core's crates and its
text UI, `ui/` the UIs (none yet; `ui/README.md` is where a UI's author starts: the rule, a
front end crate's layout, the one front end per build, testing against the fake core, what the
core does without a UI's say, the contract's limits, the GPU path to come), `tern-shell/` the
binary, which reads its arguments and calls the core's runtime, `core/tern-host`.
`core/tern-core/tests/layering.rs` reads the manifests and fails the tests when a UI depends on
a Tern crate other than `tern-api`, the core on a UI, `tern-api` on any Tern crate, the binary
on anything of Tern's but `tern-host`, `tern-api` and front ends, or a crate sits outside that
layout, in any kind of dependency (a dev-only one too); it has no exceptions since ADR-0011's
step 10, and a line added to its empty list fails by itself. Crates, with their owners:

| Crate | Owner | Holds | C libraries |
|---|---|---|---|
| `tern-core` | shared, by module | plain data and pure logic, tested on the build machine | none |
| `tern-display` | `media-dev` | the DRM device, planes (video, subtitles, UI), modes, HDR properties, the one atomic-commit path | libdrm |
| `tern-media` | `media-dev` | demuxing, HEVC decoding, audio passthrough and decoding, the player and its clock | FFmpeg, alsa-lib |
| `tern-input` | `shell-dev` | USB keyboards (evdev) and the TV remote (kernel CEC on HDMI0) | none (ioctls) |
| `tern-api` | `shell-dev` keeps it; its playback, track, display and plane parts are `media-dev`'s contract with every UI | the boundary between the core and its UIs: requests, events, their data ("The API" below) | none |
| `tern-text-ui` | `shell-dev` | the text UI: screens, focus, drawing into a pixel buffer | none |
| `tern-library` | `shell-dev` | the library ([ADR-0013](../decisions/0013-the-library.md); "The library" below): recognising files from their paths, the box's database of places, files and the user's state, the scanner | SQLite |
| `tern-host` | `shell-dev`, but `play.rs` (`media-dev`'s) | the core's runtime: start-up, wiring, the main loop, the screen thread, the front end's thread and its plane, the lister threads, the library's worker and scanner threads and the records of where a file stopped, the two HTTP servers (Radarr's and Sonarr's listener on port 8376, while a notification entry of Tern's exists, ADR-0016; the setup page's own server on 8377, only during a setup session, ADR-0017), `--play` and `--probe` | |
| `tern-shell` | binary; see below | its arguments, the front end it names (a Cargo feature each, `text` by default), and the call into `tern-host` | |

`tern-core` modules: `mode` (choosing a display mode for a frame rate and picture size),
`hdr` (metadata blobs), `sync` (frame scheduling against a clock trait), `iec61937` (framing
checks, ELD parsing, idle fill), `noise` (decoded audio's low-level noise), `audio` (the audio
stream's choice), `pcm` (decoded audio's layout),
`subtitle` (the subtitle choice, cues, pictures, placement, HDR colours; `subtitle::text`:
text events, the layout, Tern's style, the blend of libass's images, the render schedule),
`subfile` (subtitle files beside the media: names, folders, caps, character sets), `vobsub`
(a VobSub pair's `.idx` and the pictures in its `.sub`), `cuetimes` (when
the cues of a film's own subtitle tracks start, from the Matroska index alone: a few small
reads and the index, 24 MB and 5 s at most, on a read-only handle of its own; what a subtitle
got online is compared with; "not available" is a normal answer, as for a file that isn't
Matroska), `language` (ISO 639 codes),
`chapters` (chapter steps), `tag` (a file's text, bounded and cleaned), `status` (below) are
`media-dev`'s; `key` and `event` (below), `prefs` and `store` ("Settings" below), `browse`
(the media places and a folder's listing, with typed failures: "Read-only media" below) are
`shell-dev`'s; `readonly` (the only way to open media or list a media folder: "Read-only
media" below) is shared.
A crate may depend on `tern-core` and on nothing of the other owner's, except that
`tern-host` depends on all the core's crates and on no front end (since ADR-0011's step 8), and
the binary on `tern-host`, `tern-api` and the front end it names (a Cargo feature each: `text`,
the default). `tern-api` depends on no Tern crate; the text UI depends on it alone, its
examples and tests included (since ADR-0011's step 10).

The binary: `media-dev` writes `tern-shell --play <file>` (plays one file with no UI or
input, logs the status once a second, stops on SIGTERM), the way to test playback alone.
`shell-dev` writes the normal mode (the UI loop) on top of the same player.

## Contracts between the two halves

- **Player** (`tern-media`): `tern_media::hw_player(display: Arc<Display>, settings, events:
  Sender<PlayerEvent>) -> Result<Player, MediaError>` on the Pi (`Player::new` with any
  `Backend` in tests); `Player` implements `tern_core::status::PlayerControl`: `open(path)`,
  `play`, `pause`, `seek(seconds, relative)`, `chapter(ChapterStep::Next | Previous)` (the next
  chapter's start; the current one's, or the previous one's in the first 5 s of a chapter; ±the
  setting `player.skip_without_chapters`, 5 minutes by default, in
  a file with fewer than two chapters), `stop`, `release_audio` (the TV's standby: the
  audio kept alive through a pause closes, below), `status()`. No call blocks the caller.
  `cycle_subtitles` (off, forced only, each subtitle stream) and `cycle_audio` (the next
  playable audio stream) answer the subtitle and audio keys; `select_audio(index)`,
  `select_subtitles(index)` (a stream by its index) and `set_subtitle_mode(mode)` (chosen as
  when the file opened) are the API's track requests; a switch holds for that file only. Each
  of these five track commands the player takes is answered, in order, by one
  `TrackDone(Ok(TrackKind::Audio | Subtitles))` or `TrackDone(Err(NoSuchTrack | NotPlayable))`
  (no file: `NoSuchTrack`); none has a default in the trait, so a wrapper can't let one fall.
  `add_subtitle(path)` lists a subtitle got online for the file playing (a file kept in the
  film's folder, `tern_core::kept`) after the other tracks and shows it, playing or paused,
  with no seek; its one answer is `SubtitleAdded(Ok(index))`, the status then listing and
  showing it, or `SubtitleAdded(Err(..))` (`NoSuchTrack`: not one kept for this film;
  `NotPlayable`: unreadable or empty), nothing changed.
  `Changed` says the status's typed facts changed without a command (the software decoder
  taking over, a subtitle track that couldn't be shown).
  Events come over the `mpsc` channel given at start (not a pollable fd: the normal mode
  forwards them into its wake-up pipe on a small thread), in the order the player does things:
  `Opening` for every `open` it takes, once its status names the file and before any other
  event about it (the core's sessions count on it), then `ModeChanged`, `Started`, `Paused`/`Resumed` (each pause or play
  carried out), `Seeking`/`Seeked` (each seek or chapter step; no `Seeked` when the seek failed
  the file), `Fallback(failure, fallback)` (something failed and the file goes on without it:
  `Silent` for the audio sink, `Sdr` or `UiMode` for a refused mode), `Stopped`, and the end:
  `Ended`, or `Failed(Failure { kind, errno, text })` (`kind` a `FailureKind`: `NotFound`,
  `Unreadable`, `NotMedia`, `NoVideo` (no video stream), `VideoUnsupported` (no decoder for
  its format: FFmpeg's "no decoder" codes only; any other failure to open the decoder, such
  as the HEVC block busy, is `Decoder` with its number), `ModeRefused`, `AudioSink`,
  `Decoder`, `Display`, `Stalled`, `LeftBehind` (the file's decode thread stuck and left
  behind at its end, holding the decoder: the program needs a restart; `LeftBehind` the
  event comes first), `NoDisplay`, `NoPlayer`, `Internal`; `errno` the system's number where
  there is one; `text` the journal's words, also in the status's `Failed`). A command the
  player's queue can't take is not silent: `PlayerControl::dropped` says why (`Busy`,
  `Stopped`) right after the call, and
  the caller reports it (the player writes no line of its own, so a retry doesn't fill the
  journal). The `Display` is shared (`Arc`): the player drives the commits while a file plays
  (`set_driven`); UI changes ride on its next commit.
- **`tern_core::status::PlayerStatus`** (the typed facts of step 9 first: `video.decoding`
  (`Decoding::Hardware`, or `Software { decoder, threads, threading, conversion,
  deinterlacing }`), `video.dolby_vision`, `video.colour` and `video.assumed_colour`
  (`tern_core::colour::ColourTags`), `output: OutputInfo` (the mode on screen and the
  one asked for, `ModeMatch` and whether the rate is adjusted, the dynamic set and asked,
  `max bpc`, colourspace, the static metadata, `SdrReason` when HDR content plays as SDR),
  `audio.track`, `audio.delivery` (`Passthrough(WireFormat)` or `Decoded { rate, channels,
  downmix: Option<pcm::Downmix> }`), `audio.failed`, `audio.by_request`, `audio_list`
  (`AudioTrackInfo { stream, playable: audio::Playable }`, whether and how each track plays
  here, by `tern_core::audio::tracks`), `subtitle_list` (both shared, `Arc<[_]>`, as
  `chapters`), `subtitle: SubtitleInfo { selection, failed: Option<SubtitleFailure>,
  by_request }`, `position_at` (when the presenter took `position`, on `CLOCK_MONOTONIC`) and
  `advancing` (whether the playback clock ran then); the core's runtime turns them into the
  API's, below. The strings below stay for the player's own journal and `--play`'s status
  line; no UI reads them): state (idle, opening, playing, paused, ended, failed),
  the file's name and `opened` (the count of opens, so the UI tells this file's "failed" from
  the last one's in the same words), position and duration; the video (codec, size, frame rate,
  bit depth, SDR, HDR10 or HLG, hardware or software and the decoder's label for the overlay,
  "software h264, 4 frame threads, bwdif", empty until the first frame); the display as set
  (mode with exact refresh rate, HDR on or off, `max bpc`, colourspace, output format where the
  driver tells); the audio (codec, passthrough or decoded, rate and channels on the wire, HBR,
  Atmos flagged where the stream says so, the stream's language tag, a downmix such as "5.1 to
  2.0", a note on why it isn't passed through; the overlay: "decoded, PCM 48 kHz 2 ch, downmix
  5.1 to 2.0 (<note>)"); `subtitles` ("Off", "Forced only: #3 eng PGS", "Forced only: none", "#4
  eng SRT"; empty for a file without subtitle streams, and the overlay then has no Subtitles
  row) and `audio_tracks` (the count); counters (frames shown, dropped and of those in jumps and
  those a software decoder delivered too late, `dropped_decoding`, repeated, late, corrupt;
  audio underruns); the A/V offset at the last shown frame; the file's chapters (start on the
  position's timeline, title), in order, at most 999, a shared `Arc<[Chapter]>` so a status read
  copies no list (`tern_core::chapters::label` gives "Chapter 3/12 · Title" for a position).
- **UI surface** (`tern-display`): `Display::ui_surface()` gives the UI a buffer to draw
  (ARGB8888, premultiplied alpha, with its size and stride) and `Display::submit_ui()` shows
  it on the UI plane with the next commit; `Display::ui_transfer()` says whether the output
  is SDR, PQ or HLG at that moment, so the UI draws its greys through the right curve (an
  sRGB UI on a PQ output glares; reference white 203 cd/m²). The front end gets them as
  `tern_api::plane::Plane`, through `tern-host`'s `plane`, on its own thread (step 8).
- **Input** (`tern-input`): one stream of `tern_core::event::Event`: `Key { key, state }`
  with `tern_core::key::Key` (up, down, left, right, select, back, play, pause, play/pause,
  stop, fast forward, rewind, subtitle, audio, and what the remote sends beyond that) and
  state (pressed,
  repeated, released); from CEC also `TvStandby`, `TvOn`, `SourceSelected`, `SourceLost`.
  A pollable fd, so the main loop waits on input and player events together.

## media-dev's crates

- `tern-core` (media-dev's modules): `mode` (exact refresh from clock/htotal/vtotal; the mode
  for a frame rate and the content's size; `fit_rect`), `hdr` (`HDR_OUTPUT_METADATA` blob),
  `sync` (the playback clock, the scheduler, `FlipTracker`), `iec61937` (wire formats, burst
  checks, ELD, idle fill: pause bursts, zeros, empty MAT frames), `noise` (`PcmIdle`,
  `NoiseFormat`, `IdleNoise`: the low-level noise decoded audio may idle on), `edid` (the sink's
  HDR, deep colour and audio blocks), `audio` (`AudioStream`, `choose_audio`: below), `pcm`
  (decoded audio: below), `language` (ISO 639-1, 639-2/B and /T to one form), `chapters`
  (`step`, `current`, `label`; a step to a chapter past the last position a seek reaches, a
  second before the end, stays), `tag` (a stream's language and title and a chapter's title as
  read from the file: control characters out, at most 200 characters), `settings` (below),
  `status`.
- The audio stream (`tern_core::audio::choose_audio`): each stream has up to two outputs.
  Passed through: its passthrough on in the settings or `TERN_PASSTHROUGH`, an IEC 61937 rate
  the Pi's HDMI has, listed in the ELD, at a rate and channel count the kernel's HDMI audio
  driver opens for that ELD (`Eld::kernel_takes`, pcm_drm_eld.c's rule). The ELD wins over
  the settings: a format switched on that the ELD doesn't list is not sent
  (`TERN_ELD_CHECK=0` overrides). DTS-HD that can't go out (switched off, not listed, or a
  core at 44.1 or 32 kHz, whose period the `spdif` muxer refuses) goes as its DTS core where
  DTS can. DTS Express has no core and is only decoded. Decoded: any stream FFmpeg has a
  decoder for, sent as LPCM (`pcm` below). The note says why a decoded stream wasn't passed
  through; "no sound: <each stream and why>" is left only for a file whose streams FFmpeg
  can't decode. Within a language, tiers: lossless passed through (TrueHD, DTS-HD MA), then
  lossless decoded to more than two channels (MA, TrueHD, FLAC, PCM), then lossy passed
  through (E-AC-3, DTS, AC-3), then the other decoded ones (lossy, or lossless to stereo). In
  a passthrough tier the format (TrueHD, DTS-HD MA, E-AC-3, DTS-HD HRA, DTS, AC-3), then more
  channels; in a decoded tier more channels delivered first, then lossless before lossy, then
  the format (MP3 last), so AAC 5.1 beats FLAC 2.0. So DTS-HD MA decoded to 7.1 beats a lossy
  AC-3 passed through, but on a TV that takes stereo LPCM only the AC-3 passthrough wins.
  Streams of more than 16 channels are not decoded (the binding describes 16).
  Main tracks before commentary, audio description and tracks for the hearing or visually
  impaired (dispositions; a title with "commentary", "audio description" or "descriptive"),
  which play only when nothing else can; then the earliest language of `TERN_AUDIO_LANG` (none
  by default: then every track matches); then the tiers; then Atmos (passed through); then the
  default flag; then the lowest index, passthrough before decoding. No stream in a wanted
  language: the default-flagged one, else the first, with its better output. The journal
  lists every stream and one line with the choice and why.
- Decoded audio (`tern_core::pcm::plan`, before the open): the HDMI PCM in LPCM mode (channel
  status AES0 0x04, AES1 0x82, AES3 the rate's code), S32_LE, an even channel count. The kernel
  picks the channel allocation at `hw_params` from the count and the ELD's speaker byte
  (hdmi-codec.c: the first of its table that fits; none fitting refuses the open), so the plan
  models it: the count of 2, 4, 6 or 8 that puts most of the stream's channels on their own
  speakers, the fewer on ties, within the ELD's LPCM descriptors. No ELD (a TV in standby, no
  sink) is stereo at 48, 44.1 or 32 kHz, what the kernel then opens: sound, not silence. The
  rate is the stream's unless the ELD lacks it (then the same family's nearest). After the open
  the channel map is read back (`snd_pcm_get_chmap`) and the samples follow it, else the plan's
  model. `pcm::matrix` routes the stream's channels to those slots: a reorder when they all have
  one (samples unchanged); otherwise a downmix by ITU-R BS.775 levels (centre and surrounds -3
  dB, back pairs into the surrounds, LFE dropped when the sink has none, mono to both fronts at
  -3 dB), scaled down as a whole so no output can clip (5.1 to 2.0 is -7.7 dB). libswresample
  applies that matrix, converts to S32 and resamples when the rate differs (`tern_ff_swr_new`,
  float inside). A refused open is retried as stereo. The decoders apply no dynamic range
  compression (`pcm::decoder_options`: AC-3 and E-AC-3, the only ones that compress by default,
  open with `drc_scale` 0; DTS skips its core's DRC byte, TrueHD, AAC and Opus apply none;
  `TERN_AUDIO_DRC=1` for FFmpeg's default). The decoder's priming (AAC, Opus, TrueHD before its
  first major sync) becomes silence before its first samples, so the clock keeps the stream's
  time; the player drives this sink exactly as a passthrough one (clock, pause, seek, underruns,
  end of file), and each file opens the PCM afresh, so passthrough and decoded files alternate
  cleanly.
- The mode (`tern_core::mode::choose_mode`): with `TERN_MATCH_RESOLUTION`, the smallest of
  1280x720, 1920x1080, 3840x2160 (4096x2160 for content wider than 3840) that the sink has
  progressively and that covers the picture size (1920x800 is 1080p) is tried first at the
  exact rate; an exact rate in another size (the old order) beats it at a multiple; it at a
  multiple beats the old order's multiples (any whole multiple shows each frame equally
  often, so its 3x beats the UI size's 2x); with no mode of that size at the rate, the old
  order: the UI size at the exact rate, then multiples, then other sizes. The planes follow
  the mode at each modeset (`fit_rect`: the video letterboxed, the 1080p UI buffer scaled),
  and the file's end puts the UI mode back, unless another file follows (ADR-0022): an open
  over a playing file, or within 500 ms of the end of one said to be followed
  (`PlayerControl::set_followed`, given with an episode's marks), finds the output held
  (`Display::hold_output`: the video plane off, its frames released), so two files that want
  the same output play with no modeset between them; HDR metadata that differs costs one
  (vc4 sends it only as it lights the output). A stop, a failure, a thread left behind or the
  time up restores the UI mode. Modes the Pi can't drive are not in the list
  (vc4 prunes them: pixel clock over 600 MHz, HDMI 2.0 rates without the firmware's core
  clock, 4096x2160 at 50 Hz and up below a 600 MHz core clock; doublescan); interlaced and
  3D modes (and modes of an unknown refresh) are never chosen, and a timing listed twice
  (16:9 and 64:27 picture aspect) is taken in its 16:9 form. With the refresh rate not
  adjusted (`mode_switch` off), resolution matching still applies at the screen's rate
  (`choose_size_only`: the content's size at the UI mode's refresh, if the TV has it); with
  both off, the UI mode. A filter (`ModePolicy::excluded`) that leaves no suitable mode
  gives the UI mode, never a failure.
- The UI mode (`Display::set_ui_mode`, `tern_core::mode::ui_mode_for`): the settings' Resolution
  and Refresh rate while the Video group's Auto is off (`Settings::ui_mode`, taken at open; at
  each change, from the core's settings keeper, `tern_host`'s `settings`, through the screen
  thread), else Auto's mode (`tern_core::mode::auto_ui_index`, ADR-0010): the TV's best up
  to 1920x1080 at 60 Hz (`AUTO_UI_CAP`; the largest size within it, then the fastest rate;
  with nothing within it, the TV's preferred mode), never its larger or faster preferred mode.
  The cap is the UI mode's only: `choose_mode` and `choose_size_only` still give a file its
  own mode (2160p, 23.976 Hz, HDR). Taken at the take-over (with Auto too, so a console left
  in 2160p comes down to 1080p60), at every new sink (hot-plug or look), at once when it
  changes and no file plays (one SDR modeset, the UI plane refitted), and at a file's end. A
  mode the connected TV doesn't list gives Auto's mode; a switch the kernel refuses keeps the
  mode on screen (at a hot-plug or a file's end: Auto's mode)
  and isn't tried again until the choice or the TV changes. What became of it (`UiModeOutcome`)
  goes back to the core's settings (`Note::UiMode`), which tell the UI
  (`Snapshot::ui_mode_outcome`), where the Resolution and Refresh rate rows say it; the stored
  choice is never changed by it.
- Software video (`tern-media` `hw` and `soft`, `tern-display` `scanout`): every codec but HEVC,
  and HEVC the Pi's block can't decode (not 4:2:0 8 or 10-bit, no hardware path, or
  `TERN_VIDEO_DECODER=software`; get_format's own fallback too, which switches the overlay to
  software at the first frame) is decoded by FFmpeg on the CPU: h264, vc1, wmv3, mpeg1/2video,
  mpeg4, msmpeg4, vp8, vp9, hevc, and AV1 through libdav1d only (FFmpeg's own av1 decodes
  through hwaccels alone). `TERN_SOFT_THREADS` (4) threads, frame threading first (FFmpeg takes
  frame or slice, not both), low delay off, error concealment (guess MVs, deblock); a damaged
  packet is skipped and counted as for HEVC. Each frame is copied (or converted) into a scanout
  buffer the video plane shows as it is, LINEAR: yuv420p as `YUV420`, yuv422p `YUV422`, yuv444p
  `YUV444`, nv12 `NV12`, nv16 `NV16`, p010 `P010`, yuv420p10le `S010` and yuv420p12le `S012`
  (gen 6's formats with the samples in the low bits, byte for byte FFmpeg's); anything else the
  plane doesn't take (10 and 12-bit 4:2:2 and 4:4:4, 4:4:0, 4:1:1, grey, RGB) goes through
  libswscale (bicubic) to `S010` above 8 bits, else `YUV420` (`soft::frame_path`). Buffers
  (`formats::layout`): planes one after another in one dma-buf, pitches a multiple of 64 bytes,
  chroma rounded up for odd sizes, 64 bytes slack after the last plane for libswscale's vector
  writes, the whole rounded to pages. They come from a DMA heap (`TERN_DMA_HEAP`, default
  `system`, then `linux,cma`, `reserved`: the first whose test buffer the display imports,
  `Display::check_import`), cached, each write bracketed by `DMA_BUF_IOCTL_SYNC`, in a pool
  (`scanout::Pool`) of the frame queue + 4 (queue, the presenter's frame, on screen, pending,
  the one being written) made as needed and kept across seeks; the display imports each buffer
  once (`ImportedFrames`), and a size or format change makes a new pool (the old framebuffers
  forgotten). A frame holds its buffer until the display has flipped away from it; the decoder's
  own buffer goes back at once. Colour (`soft::color`, the hardware path's too): the stream's
  matrix and range tags; untagged, BT.2020 for PQ or HLG and for UHD above 8 bits (wider than
  2560 or taller than 1440), BT.709 for HD (1280 wide or more, or taller than 576) and 8-bit
  UHD, else BT.601 (PAL, NTSC, anamorphic and half-width SD); full range for yuvj formats and
  range tags. Full-range HEVC (`yuvj420p`) stays on the hardware decoder, its plane range full.
  libswscale writes only into its target's own layout at the frame's size (`Target::takes`,
  checked in `ff::Scaler::convert`). Converted frames: YUV keeps its tags, RGB becomes BT.601
  limited. HDR metadata comes from the stream and frame side data as for HEVC (VP9 and AV1
  profile 2 in Matroska or WebM). Interlaced frames (`AV_FRAME_FLAG_INTERLACED`) go through
  libavfilter's `bwdif` (send-field, parity from each frame, interlaced frames only, the graph's
  threads `TERN_SOFT_THREADS`) when `TERN_DEINTERLACE` is on: a frame per field, timestamps in
  the sink's half time base, and the mode chosen for the field rate (`soft::field_rate`: 25i to
  50, 29.97i to 59.94; a stream already reporting more than 30.5 fps keeps its rate); the graph
  is made at the first interlaced frame, drained at the end and dropped on a seek. Off, or
  without bwdif, frames are shown woven. A seek flushes a software decoder (no reopen). Catch-up
  (`soft::Governor`, `TERN_CATCH_UP`): a software frame decoded more than a frame period behind
  the running clock is dropped in the decode thread, not queued (`dropped_decoding`, part of
  `dropped`), and the decoder sheds work one lever a second while it is behind: no loop filter
  on non-reference frames, then those frames skipped, then (over 500 ms behind) key frames only;
  it steps back after 5 s ahead. A late frame is still let through when none was queued for 250
  ms (`SHOW_LATE_US`, counted as shown late), so a decoder that never catches up (libdav1d reads
  `skip_frame` only at open, vp9 has no levers) shows a moving picture a few times a second
  rather than a frozen one; with no lever to shed work, that picture trails the sound by a lag
  that grows for as long as the decoder stays behind. The sound is never held back. The overlay
  says `software <decoder>, <threads>[, bwdif]`; each file ends with a journal line of decode
  time per frame (average, worst, headroom against the output frame period), frames dropped and
  skipped, the levers reached, copy time and pool, and the CPU's temperature. Not yet: decoding
  straight into scanout buffers (`get_buffer2`, no copy), left for a later step until the copy
  is measured on the Pi.
- Subtitles (`tern_core::subtitle`, `tern-media` `subs`, `tern-display`'s subtitle plane):
  - Streams: every subtitle stream is listed beside the audio (codec, language, title,
    default, forced, hearing-impaired) and logged. The choice (`choose_subtitle`) by the mode
    (`TERN_SUBTITLES` / the settings' "Subtitles": `off` (default), `forced`, `on`) and the
    preferred subtitle languages (`TERN_SUB_LANG`, none by default): forced only takes a
    stream flagged forced in the chosen audio's language (any language when the audio has
    none), else a PGS or VobSub stream in that language with only its pictures marked forced
    (`AV_SUBTITLE_FLAG_FORCED`; filtered by Tern, not by the decoders' `forced_subs_only`);
    on takes the earliest wanted language that has a stream, else the audio's: not forced
    tracks, not SDH, text before pictures (pictures first where no text renderer exists),
    a file beside the media before the file's own streams (put there to be used), the
    default flag, the lowest index. Files beside the media are listed after the file's
    streams. The subtitle key steps
    off → forced only → each decodable stream → off (`subtitle::cycle`). A new track of the
    file, or a `.sup` beside it, is read again from the picture on screen: the player seeks
    to where it is (as any seek: the demuxer from the keyframe before, the HEVC decoder
    reopened, the frames before the target decoded and not shown; on the Pi expect a seek's
    pause, under a second), so it shows at once; off and a text file beside the media need
    no seek. The overlay names the track first, with " (can't be shown)" added when its
    decoder or the file fails.
  - Audio switching: the audio key (`A`, `KEY_LANGUAGE`, green) steps through the file's
    audio streams that play (passthrough or decoded, as `audio::choose_audio` would take
    each), in file order. The audio thread is stopped and joined, its device closed and
    opened again for the new stream's format (passthrough and PCM differ), and the player
    seeks to the picture on screen so the new track sounds at once. Forced-only subtitles
    then follow the new audio's language, unless the user chose a track.
  - Decoding (`subs::Stage`, on the demux thread): FFmpeg's decoder with `pkt_timebase` the
    stream's (`ff::SubDecoder`, `avcodec_decode_subtitle2`): shown from `pts + start` to
    `pts + end`; PGS's end (`UINT32_MAX`) or none known lasts until the next event, an event
    without pictures (or with none forced in forced-only) clears. Bitmaps (PGS, VobSub, DVB,
    XSUB; the decoders in the image) are expanded through their palettes, mapped
    (`ColourMap`) and premultiplied into one ARGB picture of their bounding box on the
    decoder's canvas (PGS's presentation size; 720×576 when a DVB or VobSub decoder gives
    none, 720×480 for VobSub over 480-line video), the canvas at most 4096 a side, the
    picture at most 3840×2160 (a larger one isn't made: its cue clears the screen, logged
    once); text decoders give ASS events (below). An event with no time at all is skipped.
    Packets read before the file's output is set wait (32 at most) so their colours fit that
    output; the player waits up to 500 ms for them before the presenter starts. Each picture
    goes into a dumb buffer of its own (`Display::subtitle_buffer`, on the demux thread,
    made through a `DumbMaker` on the display's open file, without the display's lock) and
    into the cue list (`subs::Cues`: 64 cues and 64 MB of pictures at most, sorted by
    start; one with the same start replaces; a picture past the budget isn't made, its cue
    clears, logged once: the buffers are CMA, which the video decoder's frames share). A
    picture event ends the pictures before it (PGS, DVB and VobSub events are the screen's
    whole subtitles; one decoded late, before a picture already held, ends where that one
    starts); text events overlap, each to its own end. A seek or a change of track empties
    the list and starts a new epoch (a picture made for the old one is refused); a change
    of track is taken while the demux thread waits for queue room too (paused). After a
    seek in a file's own stream, the events read from the keyframe on that span the target
    show at once; one that started before the keyframe is lost (FFmpeg reads no
    subtitles back; the next one shows). A file beside the media is in memory whole, so a
    seek shows the cue at the target. Pictures the presenter passes are freed on the demux
    thread (`Cues::release`), not in the presenter's commit path.
  - Showing: the presenter, before each frame's commit, looks the list up at the frame's pts
    (`Cues::for_frame`: the latest-starting cue whose span holds it) and, when the cue
    differs, hands the picture (or none) to `Display::show_subtitle`, which goes out in that
    same commit; while a frame stays up (paused, repeated) it looks again at each refresh, so
    a track picked then shows too. So subtitles follow the video clock, `TERN_AUDIO_OFFSET_MS` included. Pause
    keeps the picture; stop, end of file and a failure take the plane off (`restore_ui`,
    `clear_video`).
  - The plane (`tern-display`): a third plane, an overlay taking ARGB8888 LINEAR, between the
    video and the UI, zpos given explicitly: video 0 (primary; 1 as an overlay), subtitles 1
    (2), UI 2 (3); "Pre-multiplied", alpha 0xffff. Its buffer is the picture's bounding box,
    `SRC` the whole buffer, `CRTC` the picture placed by `subtitle::place` for the mode and
    the video on screen: a canvas of the video's own aspect (or 720×576/480) onto the
    letterboxed video rectangle, any other (a 1920×1080 PGS over a 1920×800 encode) fitted
    into the screen keeping its aspect. The plane scales: vc4 scales up by any factor, down
    by less than 32 (its TPZ ratio field, vc4_plane.c), and `place` gives no destination
    past that (the cue doesn't show). A picture the kernel refuses all the same (a scaler
    memory it lacks) is left out: the plane goes off and the frame's commit (or the
    refresh, the paused picture's own commit, the modeset's test) is made again at once
    without it, logged once a file, so a subtitle never costs a frame or the mode. A modeset
    places the picture again for the new mode in its own commit. A picture stays referenced
    until the flip that replaced it. The Pi 5 has 16 overlays per
    CRTC (vc4_plane.c), so the plane is always there; with no third plane subtitles are off
    (logged once at open), not drawn into the UI plane.
  - HDR (`ColourMap`): on a PQ or HLG output, an SDR palette is mapped so its white is the
    BT.2408 graphics white (203 cd/m²: PQ code 148/255; HLG 75 %, 191/255), BT.709 primaries
    carried into BT.2020; a 3840×2160 PGS canvas over PQ video is taken as PQ (FFmpeg's
    BT.709 YCbCr matrix undone, BT.2020's applied), capped at 203 cd/m², and on SDR output
    brought down to sRGB. SDR palettes on SDR output pass unchanged.
  - Text (`subtitle::TextRenderer`, libass behind it: `tern-media` `ass`, csrc/assshim.c):
    FFmpeg's text decoders (SubRip, ASS/SSA, WebVTT, mov_text, MicroDVD, SubViewer, the
    others in the image, EIA-608 captions) give ASS events (`TextEvent`: start, end, the
    Dialogue fields after the timing; 16 KiB each at most), which the demux thread sends to
    the `text` thread (`text::TextFeed`: a queue of 256; a message that finds it full waits
    20 ms, then is held behind it in order, so the demux thread never waits long and no
    control message (track, seek, off) or file's events are lost; held ones that a later
    one makes moot go; a stream's events past 64 held messages are dropped and counted).
    One libass library and renderer per player, lent
    to each file; a track per stream, made from the stream's header for ASS/SSA (their own
    styles, and the file's fonts: Matroska attachments that are fonts by type and magic, 64
    and 48 MB at most, from memory) and from Tern's header for the rest
    (`subtitle::plain_header`: Liberation Sans at 1/19 of the picture's height, white with a
    dark outline and shadow, bottom-centred, margins a tenth of the width; `PlayResY`
    1080). The default font is given by path
    (/usr/share/fonts/liberation/LiberationSans-Regular.ttf) for every family, with no font
    provider (no fontconfig scan). Liberation Sans covers Latin, Greek, Cyrillic and Hebrew
    (checked in its cmap); a script it lacks (Arabic, CJK, Thai, Indic) shows nothing for
    those glyphs. libass's messages reach the journal, 20 a track at most.
    libass's frame is the screen (the mode), its margins the bars around the picture, its
    storage size the video's pixels, its pixel aspect the picture's on screen against its
    pixels': text is laid out for the picture and drawn at the output's resolution; plain
    text may sit in the bars (`use_margins`), ASS keeps to the picture. ReadOrder checking
    is off (Tern forgets events at a seek itself).
  - Rendering (`text` thread, `subtitle::TextSchedule`): at each event's start and end, and
    every frame (the output's frame time) while a moving event (`\move`, `\fad`, `\t`,
    karaoke, a Banner or Scroll effect) shows; up to a second ahead of the picture, never
    past what the demuxer has read. Behind the picture, it skips to the picture plus its
    own average render time (counted, logged with the render times when the file ends:
    "text subtitles: N renders …"). A picture is made only when libass says the result
    changed: its images are blended (`subtitle::blend_ass`, each colour mapped for the
    output once, a 256-entry table per image) into one premultiplied ARGB box (3840×2160 at
    most), put in a buffer of its own and into the cue list like a bitmap subtitle (the
    same budget; the thread waits while the list holds half of it).
  - Files beside the media (`beside` looks them up, `tern_core::subfile` tells by their
    names whose they are): the media's folder is listed (`readonly::read_dir`,
    `readonly::metadata` for sizes) when a file opens; names that start with the media's
    name and a dot (any case), ending `.srt`, `.ass`, `.ssa`, `.vtt`, `.sup` or `.idx` (with
    its `.sub`); the parts between give the language (a code or an English name),
    `forced`/`foreign`, `sdh`/`cc`/`hi`, `default`, else a title. The name is compared with
    the media's letter by letter without case (never by byte length: `İ` and the Kelvin
    sign change length in lower case); a file named after another video there with a longer
    name (`Film.2.mkv` beside `Film.mkv`) is that one's.
  - Subtitle folders: `Subs`, `Sub` or `Subtitles` (any case) beside the media, one level:
    files named after the media as above; when it is the only video in its folder (a sample
    aside), also those whose name says a language and no more (`2_English.srt`,
    `eng.forced.srt`, `Latin American.spa.srt`); any other word in it, and it may be another
    film's: left out. A folder in there with the media's own name
    (`Subs/Show.S01E02/2_English.srt`) is all its own, whatever else is beside it. Listed
    after the files beside the media, by the number in front, then by name.
  - Bounds: 10 000 names a folder, 4 subtitle folders, 128 `stat`s a folder, 64 tracks; text
    files 4 MB, `.sup` 256 MB (larger ones are logged and left out: a seek reads a `.sup`
    from where it was read last up to the target, FFmpeg's `sup` demuxer having only a
    generic index, and that must stay within the player's 10 s for a seek), `.idx` 4 MB,
    `.sub` 512 MB, 4 pairs.
  - VobSub beside the media (`tern_core::vobsub`): FFmpeg's `vobsub` demuxer opens the
    `.sub` by a path it makes itself, through a context that passes on no `io_open`
    (`mpeg.c`), past Tern's opener; so Tern reads the container and FFmpeg only decodes.
    The `.idx` is read when the media opens (each language with pictures is a track); a
    picture's packets are put together from the `.sub` (a `MediaFile`) at the place the
    `.idx` gives, 1 MB at most, and go to the `dvd_subtitle` decoder with the `.idx`'s
    header as extradata (`HwSource::VobSub`), so palette and forced pictures are an embedded
    VobSub track's. A seek is a look-up in the `.idx`. A picture that isn't there is skipped
    and not looked for again; after 8 in a row the pair is read no further until a seek, after
    64 in all not again until it is picked anew.
  - Opened when chosen: a text file is read whole (`MediaFile`), its bytes decoded
    to UTF-8 in Rust (`subfile::decode_text`: a UTF-8, UTF-16 or UTF-32 BOM, valid UTF-8,
    else the language's Windows code page, 1250 to 1257, else 1252; never fails), demuxed
    from memory by the demuxer its extension names (`ff::Input::open_memory`: no probe;
    `io_open` refused) and decoded by FFmpeg's decoder at once, 20 000 events at most,
    sent to the text thread as one message; a `.sup` or VobSub pair is read beside the file
    (its own `MediaFile`), up to a second past the video.
  - Got online (ADR-0021, `tern_core::kept`): the subtitles in the film's folder on the box
    are listed when the file opens, after those beside it (`SubtitleStream::online`), read
    and shown as a text file beside the media is. No mode takes one by itself: they show
    when picked. One got while the film plays (`add_subtitle`) is read on the control
    thread and handed to the demux thread in memory (`Shared::sub_new`), with a text thread
    started for it where the film had no text subtitles: nothing that plays waits for it.
  - Forced only with text: a whole track flagged forced (text has no per-event flag).
  - Not yet: a setting for the subtitles' size, position or
    character set (the settings' subtitle rows stay inactive); fonts for scripts Liberation
    Sans lacks (Arabic, CJK, Thai, Indic); a `.sup` seek in bounded steps.
- `tern-display`: `device` (the `Device` trait, topology and frame types), `display` (the
  `Display`: one commit path for the three planes, modesets, the decoder buffers' framebuffers
  (`ImportedFrames`, one per dma-buf, keyed by inode), the UI surface; every request with an
  event carries a tag, so a late event of a request given up on completes nothing; its child
  `display::gpu`: the UI buffers lent as dma-bufs to a GPU front end, fence-gated, the flip
  count, the GPU path's events; and `display::tap`: the video frame on screen lent to it,
  held until its fence, revoked with the decoder's frames), `formats`
  (fourccs, SAND modifiers, `IN_FORMATS`, the software frames' buffer layouts), `scanout` (the
  software frames' buffers: DMA heap, pool, `PrimeFrame`), `uevent` (the kernel's DRM hot-plug
  events: `HotplugMonitor`, a netlink socket on the kernel's uevent group, and the parser),
  `ddc` (whether a sink's EDID answers on the connector's DDC bus: its header read at 0x50
  through `/dev/i2c-N`, found from sysfs `card1-HDMI-A-1/ddc`, opened read-only), `fake` (a Pi
  5-shaped fake device whose clock jumps from event to event, or follows the system clock for
  tests with audio; it can refuse commits with `EBUSY` or `EINVAL`; two overlays (UI, subtitles;
  `remove_plane` takes one away), and a plane refused as the kernel would: a source outside its
  dumb buffer (`ENOSPC`), an empty destination, a zpos out of range or a source shrunk 32
  times or more (`EINVAL`; vc4 scales up by any factor); `refuse_plane` refuses any picture
  on one plane (a test of the fallback); its `sink` is
  what a probe of the connector finds, for hot-plug tests; `no_ddc` takes the DDC bus away);
  binding modules `sys` (poll, mmap, fstat, clock, the uevent socket, the i2c-dev read, DMA heap
  allocation and dma-buf cache sync) and `drm` (libdrm, Pi only), checked by
  `csrc/drm_layout.c`.
- Following the TV (`Display::hotplug`): the display reads the connector once at open; a
  hot-plug event for it (`HOTPLUG=1`, `CONNECTOR=<id>` or none) makes it probe the connector
  again (`ConnectorProbe`, a `drmModeGetConnector` on the master's descriptor, which runs the
  kernel's probe: EDID and mode list) and `plan_hotplug` decide: no EDID, not connected or
  no modes (the TV in standby or unplugged) keeps everything (mode, mode list, EDID: the box
  never falls back to the kernel's no-EDID modes once it had a TV's); the same EDID and modes
  change nothing; a new sink's list is adopted with the settings' mode, else Auto's, as
  the UI mode, switched to at once when idle (one tested SDR modeset that refits the UI
  plane: its 1920x1080 buffers are scaled, so nothing is re-created; a refused switch leaves
  everything as it was), left alone while a file plays if its mode is still listed
  (the file's end restores to the new UI mode), and reported as `PlayingModeGone` if not,
  for the main loop to stop the file.
- Looking for the TV (`Display::edid_recheck`, `Display::recheck`): a TV may keep hot plug
  up in standby with no readable EDID (the user's did) and wake without a pulse, so no
  event comes. While the connector's last reading had no EDID and no file plays, the screen
  thread looks every `TERN_EDID_RECHECK_MS` (5 s; 0: off): it asks the DDC bus for the
  EDID header (silent: a forced probe on a connected HDMI port makes the sound driver log
  "HDMI: Unknown ELD version 0" each time), and only when it answers probes the connector
  (that one probe also sets the CEC physical address: vc4's detect →
  `drm_atomic_helper_connector_hdmi_update` → `cec_s_phys_addr`) and follows it as a
  hot-plug. Without a usable DDC bus each look is a probe (one kernel log line each; said
  once in the journal). The journal has one line when looking starts and the display's
  lines when it finds the TV; none per look. The player reads the mode list and UI mode in one call
  (`mode_list`).
- `tern-media`: `backend` (traits: `Demuxer`, `VideoDecoder`, `AudioSink`,
  `SubtitleDecoder`, `Backend`), `subs` (subtitles: above), `text` (the text thread),
  `player` (the threads below), `beside` (the subtitle files beside a film), `choose` (the HDR decision), `soft` (software video's
  logic: pixel format to plane format, the copy, colour, field rate, the catch-up governor,
  decode times), `formats` (the demuxers a file may reach, "Read-only media"), `fflog` (FFmpeg's log lines
  rate-limited: each kind, its text with the numbers masked, at most 3 times a minute, then
  one count per minute; 50 lines a minute in all; the counts are flushed when a file
  closes; the caps hold at `warning` and quieter, a more verbose `TERN_FFMPEG_LOG` shows
  every line), `queue`
  (bounded queue with timeouts), `outbox` (what an audio sink packed and wrote, as units
  cut only at a burst's start, for the keep-alive's rewinds), `fake` (a backend without devices: numbered frames, HEVC
  in hardware or any codec in software into a `scanout` pool, a decode cost per frame, the
  catch-up levers, interlaced frames deinterlaced two for one, HEVC the hardware refuses,
  damaged packets on demand, subtitle streams of timed cues (pictures through tern-core's
  palette path, clears, text events), and optionally an audio stream with gaps or late
  packets, passed through or decoded (a channel map to read back, an ELD), played by a sink
  into a virtual PCM that runs dry like ALSA's), `hw` (the Pi's
  backend); binding modules `ff` (FFmpeg), `alsa` (alsa-lib) and `ass` (libass), Pi only.
- FFmpeg's log goes through the shim's callback (`tern_ff_log_to`, the level checked there
  as FFmpeg's default does) to `fflog`, then to stderr as `ffmpeg: ...`. The `spdif` muxer
  gets each packet with a counter for pts and dts (`tern_ff_packet_for_muxer`): it packs
  from the data alone, and Matroska's millisecond TrueHD timestamps repeat every sixth
  packet, which libavformat logged as an error 200 times a second; the player's clock keeps
  the demuxer's timestamps, read before.
- Bindings: FFmpeg's structs are touched only in `tern-media/csrc/ffshim.c`, compiled by
  build.rs with the target's compiler against the sysroot's headers (no Rust declaration of
  an FFmpeg struct exists); libdrm and alsa-lib are declared by hand, their layouts, values
  and (libdrm) prototypes checked by `_Static_assert`s and typed pointers compiled the same
  way. Both build scripts rerun when a header the C file included changes (the compiler's
  `-MD` list), or `TERN_SYSROOT`, `CC` or `CFLAGS`. `cfg(tern_hw)` (aarch64 Linux, or
  `TERN_HW=1`) builds them; the host builds the logic and the fakes.
- The binary: `--play <file>` and `--probe` (`core/tern-host/src/play.rs`, `tern_host::play`
  and `tern_host::probe`); with no argument it runs the normal mode (`shell-dev`'s).

## shell-dev's crates

- `tern-core` (shell-dev's modules): `key` (the keys, remote first) and `event` (keys with
  pressed, repeated and released; the TV's `TvStandby`, `TvOn`, `SourceSelected`,
  `SourceLost`).
- `tern-input`: keyboards and the TV's remote as one pollable source. `Input::open
  (InputConfig)` opens every evdev keyboard (picked by capabilities; non-blocking, grabbed)
  and the CEC adapter whose `CEC_ADAP_G_CAPS` name is HDMI0's (`vc4-hdmi-0`), and watches
  `/dev` and `/dev/input` with inotify for devices coming and going. `Input` is `AsFd` (one
  epoll fd); `next_event()` never blocks. CEC: initiator and exclusive follower (the kernel
  answers the core messages), a Playback device's logical address (4, 8 or 11, the first
  free one) with OSD name "Tern" (settings `TERN_CEC_DEVICE_TYPE`, `TERN_CEC_ADAPTER`,
  `TERN_CEC_VERSION`), remote keys decoded by the program (`CONFIG_MEDIA_CEC_RC` is off). It
  follows the TV: it answers what it is asked (power status, deck status, menu status,
  Active Source on the TV's Set Stream Path to its address, Feature Abort for the rest, a
  recorder's messages included) and never sends Image/Text View On or an unprompted Active
  Source. Play and Deck Control become a key's press and release (play, pause, stop, skip,
  fast forward and rewind); `set_player_state` feeds Deck Status. The TV's source: the box
  becomes it (`SourceSelected`) at the TV's Set Stream Path or Routing Change to its address,
  a switch's Routing Information or Routing Change to it, or the first remote key that isn't
  a power key, and answers Request Active Source only then. Once it has been the source, it
  loses it (`SourceLost`, which stops a film once settled: "Sessions" above) at the TV's
  standby (just before `TvStandby`), the TV's own route elsewhere (its Set Stream Path or
  Routing Change to an address neither the box's nor above it), a switch the box is behind
  routing to another of its inputs (its Routing Change or Routing Information; a switch is the
  address one level up from the route, `cec::msg::parent`), another device's Active Source at
  an address neither the box's nor above it, and the TV's own Active Source at 0.0.0.0 (its
  tuner, its apps). Never: before it was ever the source (a film started with the TV never
  having selected the box is never stopped by the bus); at a route to a switch above the box
  (a receiver between box and TV: its Routing Information then says), or to the TV itself
  (0.0.0.0: what TVs mean by it isn't known, so only the TV's Active Source counts); at a
  switch on another of the TV's inputs (an audio system announcing its route as it wakes); at
  a Set Stream Path not from the TV (which, to the box's own address, selects nothing and
  isn't answered either), a 0.0.0.0 Active Source not from the TV, an Active Source with no
  address or from a switch above the box naming itself; at its own messages heard back (from
  its logical address); at its physical address going or changing (the kernel drops it at
  each hot-plug pulse, which a TV or a receiver may give at the mode change of a file's start:
  the box stays the source at the same address, placed by it while it's gone; back at another
  address it isn't the source, and nothing is told). Back at the same address within
  `cec::follower::HOTPLUG_PULSE` (5 s) of going, the box answers Request Active Source at once
  if it did before (or if the TV selected it while the address was gone); after a longer gap
  (a TV that drops hot-plug in standby and sent no Standby) it answers only once selected
  again, so a TV coming on to its own picture doesn't have its input taken. The follower
  doesn't depend on the type: `recording` (what the box claimed under Kodi) behaves the same
  at address 1. The policy (`cec::follower`) and the decoders are pure and tested with
  message bytes; the adapter's calls go through `cec::adapter::CecDevice` (the node, or
  `cec::fake`, which keeps and makes claims as the kernel does); `sys` is the crate's
  binding module. The claim is made at start whether or not the TV is on: with no physical
  address (the TV in standby, no EDID) the kernel stores it and claims by itself when the
  address arrives (`__cec_s_phys_addr`), loses the address when it goes, and claims again
  on its return; each change is a state event, which `Input`'s epoll hears from the start
  (`EPOLLPRI`) and the journal shows ("logical address 4 (Playback 1) claimed at
  1.0.0.0"). The claim stays on the adapter after the program ends (`tern-sleep`'s wake
  reads it, and waits for it); a keyboard's grab ends with its descriptor.
  The subtitle key is the remote's subtitle key (CEC "Sub Picture" 0x51; evdev
  `KEY_SUBTITLE`) or `T`; the audio key the evdev `KEY_LANGUAGE` or `A` (CEC has no audio-track
  command). During playback yellow also steps the subtitles and green the audio tracks
  (`tern_text_ui::App`), for TVs that don't pass Sub Picture over CEC; the overlay opens to show
  the Subtitles row.
- `tern-text-ui`: the barebones UI, drawn by the CPU, on `tern-api` alone (since step 9; its
  examples and tests too since step 10: its demo, `examples/ui_demo.rs`, runs the front end
  over the real link against tern-api's fake core, keys from stdin or a script, a plane in
  memory). Model (`App`: the pages Files, Library, Playback, Settings and Power, focus; the
  library's (`library::Shelves`, step 1b of ADR-0013): Films and TV, each with "Resume",
  "Recently added" and "All" (sorted by title, year or date added), an item played by its id
  and its actions (play, mark watched or unwatched, clear the resume point), the pages
  asked again when the core says they changed; Power's "Update library" with the scan's
  counts; the
  API's events in, its requests out, `App::handle_event`; the settings as the core's last
  snapshot, changed by requests only; a session's facts as told; the skips on their way and
  where they go), view (`View`: a frame's content, compared to redraw only on change; the
  overlay and the thin bar show the progress asked for once a second, or where the skips go,
  every row worded by `format` from the API's data), drawing (`Canvas` over an ARGB8888
  premultiplied buffer of any size and stride; grey only, mapped by `Transfer` so white sits at
  203 cd/m² on PQ and 75 % on HLG; a public-domain 8×18 bitmap font at ×2 for 1080p, ×4 for
  2160p). The places, listings and their failures come from the core (`tern_core::browse`,
  listed by `tern-host`'s lister, as the API's `Root`, `Listing` and `ListError`); `media` words
  them (the places' names, "Not set up", "Not available …"). It runs as a front end
  (`front::TextUi`, "The front end" below): its own loop on the `ui` thread reads the core's
  events, sends the model's requests, keeps the model's timers (the overlay's 5 s, the bar's
  3 s and their clock, the progress asked again a second later) and draws on the plane it is
  lent (the
  `Painter`: a `Shadow` copied into the lent buffer, only when the view, the curve or the size
  changed; no buffer free: again in 20 ms; a refused commit: again after 1 s, backing off).
  Its journal lines carry its own name (since step 10): `text-ui: page: …` for a change of
  page, `text-ui: screen: …` for the drawing (they were `tern-shell: page: …` and
  `tern-shell: screen: …`).
  Tested without a display:
  navigation as a state machine, formatting, every page at 1080p and 2160p against small
  reference images (the scenes, `tests/samples/mod.rs`, made with the fake core;
  `examples/render_screens.rs` writes them as PNG to `.work/text-ui/`;
  `TERN_BLESS_SCREENS=1` writes new references). The
  third page, Settings (`tern_text_ui::settings`), is below.
- `tern-host`, the core's runtime, run by the binary (`tern-shell` with no argument:
  `tern_host::normal(stop, ui)`, `ui` the front end the binary names): `shell` (the main loop),
  `api` (the core's types turned into the API's and back, matched without a wildcard so a new
  key, kind or failure in the core stops the build until the API has it), `front` (the front
  end's thread, the core's end of its link, the UI's end or hang found), `plane` (the UI's
  plane as the front end gets it: the display's UI surface, lent), `screen` (the screen
  thread: the display opened, the player made, the TV followed, the UI mode set), `wake` (the
  loop's wake-up pipe), `lister` (folders listed on a thread each, with a 10 s deadline, at
  most 4 at once; past them a folder is not available, and why, as a typed failure),
  `settings` (the settings' keeper: it owns `Prefs`, carries out a UI's requests and the
  TV's detection, and says what each change saves, gives the display and tells the UI),
  `persist` (the settings store's writer thread), `panic_guard`;
  `signals` is its binding module (signalfd, sigtimedwait), and the binary has no `unsafe`.
  Its public surface is what the binary calls: `StopSignals::block`, `normal`, `play`,
  `probe`.

## The API (`tern-api`)

The boundary between the core and its UIs (ADR-0011, points 1, 3 and 6): the one Tern crate a
UI depends on. `shell-dev` keeps it; its playback, track, display and plane parts are
`media-dev`'s contract with every UI; the main session settles every change, and a change a
UI needs is made first, and goes in with its round's commit (`docs/README.md`). Its rules:

- It depends on no Tern crate (the layering test). The core's runtime turns the core's own
  types into the API's and back (`tern_host`'s `api`), so the core keeps its own types, its
  log words included, and an API change shows as an edit to `tern-api` alone. The converter
  matches the core's enums without a wildcard, so a variant the core adds stops the host's
  build there. Its tests take every core value from one table per type (`pattern =>
  values` rows), which is both their list and a wildcard-free match: a new variant stops
  the tests' build until it has a row, a row can't be without a value of its pattern, and
  each value is converted and checked to land on an API value of its own.
- What crosses is owned plain data: `Clone`, `Debug`, `Eq`, `Hash`, `Send + Sync + 'static`
  (times are whole milliseconds or a `Duration`, never a float); no reference into the core,
  no closure, no lock or device, none of the core's state types.
- Nothing is worded: no `Display`, no label, no sentence. A UI words everything; a key's
  name (`Key::name`, `from_name`: `play-pause`, `7`) is an identifier for key maps and logs.
- Every enum is exhaustive, `Request`, `CoreEvent` and their areas' as much as the values in
  them (`Key`, `KeyState`, `RootKind`, `EntryKind`, `Place`, `ListErrorKind`,
  `ChapterStep`). A UI is compiled with the core, baked in at build time, so it matches each
  variant by name, with no catch-all arm: a new variant stops every UI's build until the UI
  handles it or names it as ignored. Adding a variant is an API change, made first and on
  its own; every UI then names it. Clippy holds it (since step 10): every front end's
  manifest forbids `wildcard_enum_match_arm` (`[lints.clippy]`), and so does the host's
  converter (`#![forbid]` in `tern-host`'s `api`), forbidden so no `allow` in the sources can
  undo it; the layering test fails either missing or merely denied, and the text UI's
  `tests/wildcards.rs` runs clippy on a planted wildcard, and on an `allow` of the lint, to
  show both failing. The lint doesn't see a wildcard inside a pattern
  (`Request::Playback(_)`), `if let`, `let … else` or `matches!` (which clippy itself
  suggests for a two-arm `match`): the reviewer's. The text UI has four such, kept because
  they fail safe (a variant added later is taken as neither a list nor an unlocked or fixed
  setting): `let Value::List(..) = … else` (`src/settings.rs`, the allowed modes),
  `s.lock == Lock::Open` twice (`src/settings.rs`, whether a setting can be changed), and
  `matches!(&s.lock, Lock::Fixed { .. } if …)` (`src/settings/page.rs`); the converter has
  none outside its tests.
- Ids are minted by the UI, so a request and its answers can be matched before the core has
  said anything (and over a channel). A listing request carries a `ListId`; its answers
  carry it back, and a UI matches them by id, never by folder. Per id (`tern_api::browse`'s
  comment): one final answer, a listing or any failure but `TimedOut`; `TimedOut` is the
  one answer that may be followed by another, the late result; a folder asked again while
  its listing is on its way shares that listing's answers (each under its own id); asked
  again after a timeout, `StillWaiting` at once, final. The host's lister keeps this.
- A key's event is a struct (`InputEvent::Key(KeyEvent { key, state })`), so the key's
  source, its raw code and its time can come later as fields that a UI not using them never
  sees.
- A path crosses as a `PathBuf`, its bytes kept; a name to show is lossy UTF-8. A digit key
  holds a `Digit` (0 to 9, checked when made). A listing holds at most `MAX_ENTRIES`
  (10 000) entries: the core stops reading a folder at the one after them (folders and
  videos counted; `tern_core::browse::MAX_ENTRIES`, held equal), so the memory a listing
  takes is bounded where it is read, and the listing says it was cut (`truncated`). The
  time is not: a folder of a great many other files is still read through; the lister's
  deadline bounds what a UI waits. A folder is read in the file system's order, so a cut
  listing is an arbitrary subset of it, then put in order; the text UI says "only 10000
  shown".
- Playback is in sessions (step 7). The UI mints a `SessionId` with each `Open`; every
  other playback request names one, and every playback event names the session it is about.
  The core (`tern-host`'s `session::Sessions`) keeps which session is current and answers:

  | Request | Current session | Answer, in order |
  |---|---|---|
  | `Open { session, path }` | none, or another | the other's `Ended { Replaced }`, then `Opening`; later `Started` (or the end) |
  | `Open` | this one | `Refused { InUse }` |
  | `Play`, `Pause` | this one (opening or started) | `Resumed` / `Paused` once the player does it (each time asked; asked while opening: after `Started`) |
  | `SeekBy`, `Chapter` | this one | `Seeking`, then `Seeked` (or the end, `Failed`, if the seek fails the file) |
  | `Stop` | this one | `Ended { Stopped }` once the player has taken it: at once, or, with its queue full, when the core's retry gets it in (never refused `Busy`, nor `Backlog` by the link, never lost: a UI may rely on a `Stop` it sent for the current session ending that session); an `Open` that comes first ends it `Stopped`, not `Replaced`; nothing more about it |
  | `CycleSubtitles`, `CycleAudio`, `SelectAudio { track }`, `SelectSubtitles { track }`, `SetSubtitles { mode }` | this one | once the player has done it, `Audio` or `Subtitles` with the state it left (`chosen_by: Request`; told even when nothing changed), or `Refused { NoSuchTrack }` (no such track in this file, or another kind's id) or `Refused { NotPlayable }` (the track can't play or show here); the stand-in: `Refused { NoPlayer }` |
  | `Progress` | this one | `Progress { progress }` at once, from the player's status (not journaled) |
  | any but `Open` | not this one (ended, replaced, never opened) | `Refused { NotCurrent }` |
  | any but `Stop` | the player's queue full | `Refused { Busy }`, and nothing done |
  | any but `Stop` | the link's queue full (`ui::REQUESTS` waiting for the core) | `Refused { Backlog }` from the link, at once: the core never saw it (step 8) |
  | any | the player gone | `Refused { NoPlayer }`, then the current session's `Ended { Failed(NoPlayer) }`; the stand-in fails every file after |
  | `Open`, with changed settings | the player's queue takes the settings but not the open, or neither | `Refused { Busy }` (or `NoPlayer`) and no session: a file never opens with stale settings; settings not taken go with the next open |

  The core's own events about the current session: `Started`, `Paused` (the TV's standby,
  under a policy that pauses), `Fallback { fallback, errno }` (the fallback says what failed:
  `Silent` the audio sink, `Sdr` and `UiMode` the mode), and `Ended { end }` with `End`
  `Finished`, `Stopped`, `Replaced`, `TvStandby`, `SourceLost` (the TV policies' stops, their
  defaults), `ModeGone` (a hot-plug took the file's mode) or `Failed(Failure { kind, errno })`.
  Before the player exists, the stand-in answers an `Open` with `Opening` and
  `Ended { Failed(NoDisplay) }` (or `NoPlayer`) at once. Every session ends exactly once,
  on every path: the player gone ends it `Failed(NoPlayer)`, and the program quitting ends
  the current one `Stopped` before the UI goes (every playback request after that is
  refused `NoPlayer`, so none begins). After a session's `Ended`, nothing names it but the
  refusal of a request that does, and a UI may mint its id again: the core matches the
  player's reports to sessions by its own count of opens, not by the UI's ids.
  The TV's policies are the core's (`session::TvPolicy`), by the user's word (2026-12-14):
  the TV's standby stops the current file at once, playing, paused or opening
  (`Ended { TvStandby }`), and so does the TV switching to another source once it has
  stayed there for `shell::SOURCE_SETTLE`, 3 s (`Ended { SourceLost }`). The stop closes the
  player's audio as any stop does, kept alive or not, so the sound system may sleep. The UI
  hears what the TV did first (`TvEvent::Standby`, `TvEvent::SourceLost`), then the end. The
  settling time: the TV back on the box sooner (`TvEvent::SourceSelected`: a receiver
  re-routing, the TV passing over the box's input) leaves the file alone; the TV's standby
  meanwhile stops it at once for the standby (the CEC follower tells the source lost just
  before the standby); a loss whose file ended or was replaced meanwhile comes to nothing.
  3 s holds two CEC answers at the required maximum response time of 1 s (`linux/cec.h`) and
  the bus's own time; a film switched away from plays on unseen that long. What counts as
  another source is the follower's (`cec::follower`; "shell-dev's crates" above). They are
  core defaults with no setting; a UI may later pin one through the API (ADR-0011, points 2
  and 6), as `OnTv::Pause` and `OnTv::Nothing` are there for (the earlier defaults: standby
  paused a playing file, another source did nothing). Under a policy that leaves a file
  paused at the standby (by its pause, or by the person before), the standby also lets the
  sound system sleep: after the pause the core gives the player
  `PlayerControl::release_audio`, which closes the HDMI audio kept alive through the pause
  ("Audio at a pause and a seek: keep-alive"); the next play opens it again. A file such a
  policy leaves playing keeps its sound, and another source releases nothing. No event says
  it: the session stays paused.
  What the core does on the person's or the TV's behalf without a UI's request (a TV
  policy's stop, or under a pausing policy the standby's pause and release, the stop of a
  file whose mode is gone), and a UI's `Stop`, are never lost to a full queue (a source
  loss's stop is kept from the end of its settling): kept pending and tried again on every pass
  of the loop (every 50 ms) until the player takes them or the session ends (they are kept
  by the session's open, not its id, and go with its `Ended`, before the UI can answer it
  with a file under the same id; the release only after its pause is taken); a pending
  pause also gives way to the UI's own play, pause or stop of that file once taken, and a
  pending release to the UI's play or stop (its pause keeps it), and both to the TV coming
  on again. The settings a new player didn't take go with the next open. Any other
  request of a UI's that the queue drops is refused, not retried.
  The text UI holds only the id it minted and what the events said (opening, started,
  paused); a refused `Open` takes it back to the list ("Could not play <name>: the player
  is busy; try again").
- The status and the tracks are data (step 9, `tern_api::playback::status` and `tracks`): a
  UI can draw every part of a player screen and its track menus from them, wording
  everything itself. What changes rarely is told on change, as session events (the host's
  `Shell::facts` compares the player's status with what it told, after each player event and
  each pass of the loop); what moves all the time is asked for:

  | Part | How | When |
  |---|---|---|
  | `Media { duration, video, chapters, audio, subtitles }`: the video stream (codec, size, bit depth, frame rate as a `Rational`, `Dynamic` SDR/HDR10/HLG, Dolby Vision profile, `VideoColour { tagged, assumed }`: the colour tags as the file gives them, `ColourTags { primaries, transfer, matrix, range }` by H.273's code points with `Unspecified` apart and `Other(code)` for the rest, and what the core assumes where the tags don't say, `tern_core::colour::ColourTags::assumed`: BT.2020 for HDR and above-8-bit UHD, BT.709 for HD, BT.601 for SD, limited range, the rule the software path gives the plane, whose matrix is the assumed one for any matrix tag but BT.709, BT.601 and BT.2020), the chapters (start, title as the file has it), the audio tracks (`AudioTrack`: `TrackId`, codec, `Bitstream` with Atmos and DTS-HD MA/HRA, channels, `Layout`, rate (none when the file doesn't say), the language tag as the file gives it and beside it its ISO 639-2/T code as the core's settings match it (`language_code`, `tern_core::language::canonical`; none when the tag names no language), title, `TrackFlags` default/forced/hearing or visually impaired/commentary/descriptions (commentary and descriptions by the core's own rule, `AudioStream::is_commentary`/`is_descriptions`, the one its choice passes such tracks over by), `Playable` `Passthrough { format, not_whole }` / `Decoded { not_passed }` / `No { not_passed, not_decoded }` with the typed reasons, as of the file's open) and subtitle tracks (`SubtitleTrack`: id, codec, pictures, forced pictures, language and its code, title, flags, external, playable) | event | once, once the player has read the file, before `Started` |
  | `Decoding`: `Hardware`, or `Software { decoder, threads, threading, conversion, deinterlacing }` | event | when first known and on change (the hardware giving way to software) |
  | `Output`: the mode on screen and asked (`OutputMode { width, height, refresh: Rational, interlaced }`), `ModeMatch { rate: Exact/Multiple(n)/None, size: Ui/Content/Other, adjusting }`, the dynamic set and asked, `max_bpc`, colorimetry, pixel encoding, `HdrMetadata` (EOTF, primaries, white point, luminances, MaxCLL, MaxFALL), `SdrReason` when HDR content plays as SDR | event | when set and on change (a fallback, a mode change) |
  | `AudioState { track, delivery, failed, chosen_by }`: `Delivery::Passthrough { format, rate, channels, hbr }` or `Decoded { rate, channels, downmix }`; `failed` the output's failure with its number | event | at the start, on a change and as a track request's answer |
  | `SubtitleState { selection, failed, chosen_by }`: `SubtitleSelection::Off`, `Forced(Option<ForcedTrack>)`, `Track(TrackId)`; `failed` `Opening` or `Change` | event | likewise |
  | `Progress { state, position, at, advancing, chapter, counters, av_offset_micros }`: the session's state, the position (the playback clock's, as the presenter took it at its last publish, every 200 ms), `at` when it was taken (`Monotonic`, `CLOCK_MONOTONIC` nanoseconds, the display's clock and the loop's `now`; the time of the answer before anything was taken), `advancing` whether the clock ran then and the session plays (false paused, opening, seeking, refilling after an underrun), the current chapter's index, the frame counters (shown, dropped and of those in jumps and decoding, repeated, late, corrupt, decode errors, audio underruns), the A/V offset | asked (`PlaybackRequest::Progress`) | answered at once |

  A track's id is its stream index in the file, stable for the session. `Rational` has private
  parts, never zero (`Rational::new` refuses a zero; the converter gives a file's `x/0` rate as
  none). To keep a clock ticking, a UI asks for the progress while it shows one and
  interpolates between answers (`Progress::position_at(now, duration)`: `position` plus the
  time since `at` while `advancing`, within the duration and never below `position`), so a
  seek bar may move at 60 Hz on a few answers a second. The player takes the position every
  `POSITION_GRAIN` (200 ms, the presenter's publish interval), so the answer right after an
  event may predate it (the position before a seek, a little short of a pause): a UI asks
  again after each session event, once more a little over a grain later, and about once a
  second (a stall the player hasn't met yet goes on moving until then; with no audio the
  clock runs on through a stalled source, so `advancing` stays true). The text UI doesn't
  interpolate what it shows (only where a skip starts from, `position_at` on its last
  answer): it asks once a second while its overlay or its thin bar shows the file playing
  (`STATUS_SAMPLE`), once after a key or a session's event whatever shows, and once more
  `STATUS_SETTLE` (the grain and 50 ms) after an event that moved the clock (started,
  resumed, paused, seeked), also while paused, so a seek while paused shows its position
  without a key; the loop wakes once more for each such event and otherwise no more often
  than when it sampled the status itself; a hidden overlay, or a paused one once settled,
  asks nothing (`App::update`, `App::next_deadline`). Nothing in it is worded: the text UI's
  `format` words every row, the overlay and its notes reading as before step 9 (it shows no
  colour tags), a failure's message from its kind and number (the player's own words stay in
  the journal).
  Left for media-dev, with the discard-to-key-frame work: a separate lag figure for a
  decoder without catch-up levers (libdav1d, vp9). There is none today; such a decoder
  falling behind shows as `dropped_decoding` and the A/V offset, both in `Progress`.
  Open: an audio track's `playable` is as of the file's open and isn't told again when the
  settings or the sink (its ELD, read as a file opens) change while the file plays; a
  selection is then answered by what happens (`Refused` `NotPlayable`, or an `AudioState`
  whose delivery or failure differs), and a UI's track menu may show a track as playable that
  no longer is, until the next file. Re-telling the list on such a change (an event, or
  `Media` again) waits until the core notices the change mid-file.
  A track request taken is always answered once, as the state it left (`AudioState` or
  `SubtitleState`, also when nothing changed) or a `Refused`; `Shell::facts` holds a change of
  that kind back while such a request waits, so it is told once, as the answer.
- The transport (step 8): the core runs the front end on a thread of its own and talks to it
  through two bounded queues (`ui`: "The front end" below), the events and requests in these
  shapes unchanged; the UI starts with the places and the settings' snapshot (`ui::Start`) and
  draws on the one handle that isn't data, its plane (`plane::Plane`). `fake::FakeCore` stands
  in for the core in a UI's tests (requests kept, listings answered, failed or timed out by the
  core's contract, capped; the box's places; settings requests answered at once by
  `FakeSettings`, which follows the core's rules and a test TV, `FakeTv`, and which
  `tern-host`'s tests hold to the core: the same requests give the same snapshots and answers;
  playback requests answered by `FakeSessions`, by the session rules above and as a player of
  its own: `advance(dt)` opens a file after `OPEN_TIME` (fails one whose name says "fail"),
  plays it to its end (`DEFAULT_DURATION`), moves its position, chapter and counters; it tells
  sample facts (a 4K HDR10 TrueHD Atmos film with chapters, else a 1080p file with passthrough,
  decoded and unplayable audio tracks and subtitles), answers `Progress` and the track requests
  with the core's refusals; `set_counters`, `set_av_offset` set what a test shows, `set_clock`
  sets its clock (`Progress::at`, the position always taken at it) where the test's own reads;
  the test may also play the player (`started`, `finished`, `failed`, `fallback`) and the TV
  (`tv_standby`, `mode_gone`). `tern-host`'s tests hold it to the core with the real player on
  its fake backend: the same news in the same order, the same kinds of facts per session, its
  media before its start). The fakes are behind tern-api's feature `fake` (since step 10), which
  a crate enables only under `[dev-dependencies]` (the text UI and `tern-host` do, for their
  tests, examples and reference screens): none is compiled into the program, and the layering
  test fails a normal or build dependency, or any crate's feature, that enables it.

| Area | Now (step 9) | Added later |
|---|---|---|
| Input | `CoreEvent::Input(InputEvent::Key(KeyEvent { key, state }))`; `Key` (remote first; `Number(Digit)`), `KeyState` | the raw key and a key-map request (ADR-0011's open point 6) |
| TV (CEC) | `CoreEvent::Tv(TvEvent::Standby, On, SourceSelected, SourceLost)`; the policies (standby stops the file, another source stops it once settled, 3 s) are the core's defaults, their effect told as the session's events | a UI pinning a policy through the API (ADR-0011, points 2 and 6): when a UI needs it |
| Browse | `Request::Browse(BrowseRequest::List { id, dir })`; `CoreEvent::Browse(BrowseEvent::Listed { id, dir, listing })`, `id` a `ListId` the UI minted; the listing a `Listing` (`Entry { name, path, kind }`, `truncated`) or a `ListError { place, kind }`; `Root`, `RootKind` (the places in `ui::Start`); `Place::of` | cancelling a listing: when needed |
| Playback | `Request::Playback(PlaybackRequest::Open { session, path }, Play { session }, Pause { session }, SeekBy { session, millis }, Chapter { session, step }, Stop { session }, CycleSubtitles { session }, CycleAudio { session }, SelectAudio { session, track }, SelectSubtitles { session, track }, SetSubtitles { session, mode }, Progress { session })`; `CoreEvent::Playback(PlaybackEvent::Opening, Started, Paused, Resumed, Seeking, Seeked, Fallback { fallback, errno }, Ended { end }, Media { media }, Decoding { decoding }, Output { output }, Audio { audio }, Subtitles { subtitles }, Progress { progress }, each with its session; Refused { request, refusal })`; `End`, `Failure { kind: FailureKind, errno }`, `Fallback`, `Refusal` (with `NoSuchTrack`, `NotPlayable`); the status and track types (above) | a seek's target, a file's-end policy: when needed |
| Display | `Mode` (its settings text, `3840x2160@23.976`), `UiModeOutcome` (in the settings' snapshot); the file's mode and HDR state as the session's `Output` events (step 9); a file whose mode the TV no longer takes ends its session, `End::ModeGone`; the UI's plane (`plane::Plane`: `info`, `present` of a CPU-drawn `Frame` answered by `Presented`, `hide`; `PlaneEvent::Ready`, `Redraw`; `PlaneError`; step 8); its GPU path (`Plane::gpu`, `plane::gpu::GpuPlane`: `lend` a `BufferSet` of `LentBuffer { info: BufferInfo { id: BufferId { set, index }, width, height, format, modifier, offset, pitch }, fd }`, `submit(Submit { buffer, fence, target: Target::Next / Flip { sequence } })` refused by `SubmitError` (`NotReady`, `Revoked`, `Unknown`, `InUse`), `next` a `GpuEvent` (`Shown { buffer, flip: Flip { sequence, at, period }, late_by }`, `Released { buffer, why: Release }`, `Output(Output { mode, period, transfer })`, `Revoked { set, why: Revoke }`), `output`, `last_flip`, `counters`; ADR-0012 points 2 and 3: the host offers it, `tern-display`'s `display::gpu` under it); the video tap (`plane::tap`, ADR-0012 point 4: `GpuPlane::set_tap`, `tap` a `TapFrame { tap, picture, fourcc, modifier, width, height, crop, pixel_aspect, objects: [TapObject { fd, size }], planes: [TapPlane { object, offset, pitch }], colour: TapColour { tags, hdr }, shown }` refused by `TapError` (`Off`, `NoPicture`, `Unavailable(Software / NoRoom)`, `Limit`, `NotReady`, `Failed`), `untap(tap, fence)`; `GpuEvent::Video(TapEvent)`: `Picture { picture, flip }`, `Stopped`, `Unavailable`, `Revoked { tap }`; at most `MAX_TAPS` held; `tern-display`'s `display::tap` under it) | |
| Settings | `Request::Settings(SettingsRequest::Set { id, key, value }, Auto { id, group, on }, Reset { id, key })`; `CoreEvent::Settings(SettingsEvent::Changed { by, changes, settings }, Unchanged { id }, Refused { id, refusal })`, `id` a `SettingsId` the UI minted; the `Snapshot` (below) (the start's in `ui::Start`) | the policies' settings (standby, a file's end): with their steps; a key map: ADR-0011's open point 6 |
| Power | `Request::Power(PowerRequest::Reboot / ShutDown)`; `CoreEvent::Power(PowerEvent::Accepted { request }, Refused { request, refusal })`, `PowerRefusal` (`Backlog`, `Busy`, `Unavailable { errno }`, `Failed { status }`): only on a UI's request, the current file stopped first as a `Stop` (no file opens after), then `/usr/bin/systemctl --no-block reboot` or `poweroff` (no shell; `tern-host`'s `power`; no D-Bus client in the core yet) | a UI can't ask for a sleep: the box sleeps with the TV by the core's policy ([0024](../decisions/0024-suspend-with-the-tv.md)), without logind's events (`PrepareForSleep`): the clocks show a wake |
| Library | `Request::Library(LibraryRequest::Row { id, row: Row (Resume / RecentlyAdded / TopOfYear / Continue / TopRated(Window), Row::ALL), kind, limit }, All { id, kind, sort }, Play { session, item }, SetWatched { item, watched }, ClearResume { item }, Scan, Places { id }, SetPlace { place, setting }, Picture { id, picture, max_width, max_height }, Episodes { id, show }, Details { id, item })`; `CoreEvent::Library(LibraryEvent::Row { id, row, kind, items }, All { id, kind, sort, list }, Places { id, places }, Place { place }, Item { item }, RowChanged { row, kind }, ListChanged { kind }, Scanning { counts }, Scanned { counts }, Refused { request, refusal }, Picture { id, picture, image: Result<Image, LibraryError> }, PictureReady { picture }, Episodes { id, show, episodes: Result<Box<ShowEpisodes { item (the show's own, which its whole-show requests take), seasons }>, LibraryError> }, Details { id, item, details }, ItemChanged { item }, Matching { progress: MatchProgress })`; `MatchProgress { activity: MatchActivity (Running / Done / NoKey / KeyRefused / Offline { retry_in }), films, shows: MatchCounts { total, matched, unmatched, to_do }, pictures, pictures_to_fetch }`; `Item { id, title: Title::Film / Episode / Show { name, episodes, seasons } / Unknown, year, state: UserState { resume, duration, watched }, artwork: Option<Box<Artwork { poster, backdrop, logo, still }>>, show: Option<ShowId>, matched: MatchState (Pending / Matched / Unmatched / NotAsked), details: Option<Box<Details>>, show_details: Option<Box<Details>> }`; `Details { title, original_title, year, overview, runtime, genres, certification, cast: Vec<CastMember { name, character, profile: Option<PictureId> }> (MAX_CAST 20), directors, writers, creators (MAX_CREW 10 each), date, tmdb_id, imdb_id, versions: Vec<Version { item, label, edition, tags, runtime, state }>, collection: Option<Box<Collection { tmdb_id, name, overview, films, parts, members }>>, in_collection: Option<ItemId> }` (a film's versions and its collection's entry in its films' place, `Item::versions()`, `Item::collection()`: [ADR-0018](../decisions/0018-versions-and-collections.md)); a file's information: `LibraryRequest::FileInfo { id, item }` → `LibraryEvent::FileInfo { id, item, info: Result<Box<FileInfo { name, container, size, duration, video: Option<VideoInfo { codec, profile, width, height, frame_rate, bit_depth, dynamic, dolby_vision: Option<DolbyVisionInfo { profile, level, compatibility, base }>, hdr10_plus, max_luminance, max_cll, max_fall }>, audio: Vec<AudioInfo { id, codec, format, atmos, dts_x, channels, layout, rate, language, language_code, title, flags }>, subtitles: Vec<SubtitleInfo> }>, LibraryError> }` (`LibraryError::Probe(ProbeError: NotFound / Unreadable / NotMedia / TimedOut / NoProbe)`, `PROBE_WITHIN`); arrivals: `LibraryEvent::Arrived { arrival: Arrival { kind, tmdb_id, title, year, episode, count, item, requested } }` (`REQUESTED_FOR`, ADR-0016, 9); `Season { number, name, poster, episodes }`; `Image { width, height, rgba: Arc<Vec<u8>> }` (RGBA, premultiplied, rows packed); `TMDB_NOTICE`; ratings: `Details::ratings: Ratings { imdb, rt_critics, rt_audience: Option<Score { value: u8 (of 100), votes }> }`, `Item::ratings()`, `RatingSource`, `FRESH` (60), `MDBLIST_NOTICE`, `LibraryEvent::RatingsChanged { kind }`; Explore: `LibraryRequest::Explore { id, list: ExploreList (Popular / TopRated(Window)) }`, `ExploreDetails { id, tmdb_id }`, `LibraryEvent::Explore { id, list, explore: Result<Explore { items: Vec<ExploreItem { tmdb_id, title, year, overview, poster, backdrop, ratings, rank, in_library }>, by, refreshing }, ExploreError (Loading / NoKey / KeyRefused / Unreachable / Library(_))> }`, `ExploreChanged { list, error }`, `ExploreDetails { id, tmdb_id, details }`; `LibraryError` (`NotYet(Ratings / Details / Episodes / Picture)`, `NoLibrary`, `Store { code }`, `Busy`, `NoSuchItem`, `Missing`, `Playback(Refusal)`, `Backlog`, `NoPicture`); requests to Radarr and Sonarr (ADR-0015, ADR-0016): `LibraryRequest::RequestTitle { id, kind, tmdb_id }` (`LibraryEvent::TitleRequested`), `RequestSeasons { id, tmdb_id, seasons: SeasonPick (All / Only(Vec<u16>)) }` (`TitleRequested`, kind `Shows`; seasons monitored, never unmonitored), `ArrTitleState { id, kind, tmdb_id }` (`LibraryEvent::ArrTitleState { id, kind, tmdb_id, state: Result<TitleState, RequestError>, seasons: Vec<ArrSeason { number, special, episodes, total, files, monitored, downloading, complete }> }`, `MAX_SEASONS`), `ArrStatus { id }` (`LibraryEvent::ArrStatus`, an `ArrState` for each `ArrApp` and the `HookState` of Tern's notification entry), and the entry's own requests `ArrHookPreview { id, app }`, `ArrHookInstall { id, app }`, `ArrHookRemove { id, app }` (`LibraryEvent::ArrHookPreview`, `ArrHookDone`, a failure a `HookFailure`): nothing is written to an instance unless the user confirms the preview; a `Play` opens the item's file as a session at its resume point less 5 s (a UI never sees a library path; a show's item plays its next episode); the recording rules (`Recording::of`) and their constants; `tern_api::library`'s top comment is the contract (steps 1b, 2 and 3 of [ADR-0013](../decisions/0013-the-library.md)) | `TopOfYear` and `Continue` rows, the `Rating` sort (`NotYet`) |
| Setup | `Request::Setup(SetupRequest::Start { id }, End { id }, Finish { id }, Again { id }, SshStatus { id }, SshSwitch { id, on }, SshPassword { id, password: SecretText })`; `CoreEvent::Setup(SetupEvent::Started { id, session: SetupSession }, Ended { by, reason }, Section { section, result }, Done { id, done }, Ssh { id, status: Result<SshStatus, SshError> }, Refused { id, error: SetupError })`, `id` a `SetupId` the UI minted (ADR-0017): a `Start` opens one setup session (the page's address with its code, the code, a QR matrix, the time left; `Busy` while one is open) that ends on `End`, its time (`SESSION_FOR`), `WRONG_CODES` wrong codes or a server failure; each section the phone saves is told with no value; `setup.done` (`SETUP_DONE`) is the wizard's setting, `Finish` and `Again` switch it; `check_ssh_password` | |
| Subtitles online | ([ADR-0021](../decisions/0021-subtitles-found-online.md); `tern_api::subtitles`' top comment is the contract) `Request::Subtitles(SubtitlesRequest::Offer { id }, Find { id, session, language: Language { code, region }, content: Content (Full / ForcedOnly) }, Cancel { id })`; `CoreEvent::Subtitles(SubtitlesEvent::Offer { id, offer: Offer { key: KeyState (Missing / Set / Refused), account: AccountState (None / Set / Refused), languages, preferred } }, Step { id, step (Searching / Downloading / Checking) }, Found { id, session, result: Result<Shown { track, matched: Match (Likely / SameRelease / ThisFile), timing: Timing (NotCompared / InTime / Corrected { shift_millis, rate }), left_today }, FindError (NoKey, KeyRefused, AccountNeeded, NoNetwork, NothingFound, AllTried, DailyLimit { resets_in }, Service, NoneFits, Unreadable, Failed, Cancelled, SessionOver)> }, Refused { request, refusal })`; `LANGUAGES`, `languages(preferred)`; the track got joins the session's list (`PlaybackEvent::SubtitleTracks { session, tracks }`, in place of `Media::subtitles`) and shows; `SubtitleTrack::origin` (`Stream`, `Beside`, `Online`) | |
| Backups | ([ADR-0023](../decisions/0023-weekly-backup.md); `tern_api::backup`'s top comment is the contract) `Request::Backup(BackupRequest::List { id }, Look { id, backup: BackupAt }, Restore { id, backup, parts: Vec<Part> (Watched / Settings / Sources / WireGuard / Library) }, Make { id })`; `CoreEvent::Backup(BackupEvent::Listed { id, backups: Result<Backups { kept: Vec<Backup { at, parts: Vec<(Part, PartState (Ready { entries } / Empty / Damaged))> }>, held: Option<Held (StoreDamaged / NoMarks / Failed)> }, BackupError (Busy, NotThere, Store, Unavailable, Backlog, Held(Held), Scanning, NoClock)> }, Looked { id, marks: Result<Marks { changed, gone, since }, _> }, Restored { id, done: Result<Restored { parts: Vec<(Part, PartDone (Restored / AtNextStart / Failed))>, marks }, _> }, Made { id, made: Result<BackupAt, _> }, Changed)` | |
| Lifecycle | `ui::Ui` (`name`, `run(start, core, plane)`), `ui::Start { roots, settings }`, `ui::Next` (`Event`, `Plane`, `Stop`), `ui::channel` (`Link`, the core's end; `Core`, the UI's: `next`, `ask`, `catch_up`, `now`), the bounds `EVENTS`, `REQUESTS`, `STOPS_BEYOND`, `STOP_WITHIN`, `HANG_AFTER` (step 8) | a UI's tie-offs at start (ADR-0011, point 2): when a UI pins something |

The settings' surface (`tern_api::settings`, step 6). The core sends what a UI needs to show
and change every setting without knowing a key in advance, and no word:

| Type | Holds |
|---|---|
| `Snapshot` | `settings: Vec<Setting>` in the core's order (each Auto group's members together); `groups: Vec<GroupState { group, auto }>`; `detection` (`Detection::Live { sink }`, `Cached { sink }`: the last one, no TV now, `Nothing`; the sink's name may be empty); `ui_mode: Option<Mode>` (the mode the settings ask for; none: Auto's, the TV's best up to 1080p60); `ui_mode_outcome: Option<UiModeOutcome>` (what the display made of it) |
| `Setting` | `key: SettingKey` (the store's key, stable: `audio.dts`); `kind`; `group: Option<AutoGroup>` (`Video`, `Audio`); `value: Value`, as stored; `auto: Option<Value>` (a member's value as Auto has it: the detection's, else Tern's default; kept while Auto is off, so a UI can show both); `lock`; `applies: Option<Applies>` (`Now`, `NextFile`, `NextStart`; none for information). Every setting in it is one Tern acts on: the inactive rows of what Tern lacks are a UI's own content, not the core's |
| `Kind` | `Switch`; `Choice { options }` (values as stored; the resolution's and rate's from the TV, empty with none detected); `Number { min, max, step, unit }` (`Unit::Milliseconds`, `Percent`, `Megabytes`); `Text { rule, suggestions }` (`TextRule::Languages`: ISO 639 codes, comma-separated, kept in their ISO 639-2/T form, `any` for none; the codes offered; `TextRule::Locale`: a TMDB language, `en` or `en-US`); `List { items }` (a switch each: the allowed modes, as `Mode` text; the skips' steps, whole seconds with their sign); `Info` (read from the TV); `Secret` (a key: its value is `Value::Secret { set, last4 }`, the last 4 characters from 12 on, never the key; set with `Value::Text`, empty for none) |
| `Value` | `Switch(bool)`, `Choice(String)`, `Number(i64)`, `Text(String)`, `List(Vec<ListItem { item, on }>)`, `Info(Option<i64>)` (none: nothing ever detected) |
| `Lock` | `Open`; `Auto` (the group's Auto governs it); `Fixed { variable, value }` (a `TERN_*` variable and its value); `ReadOnly` (information) |
| `SettingsRequest` | `Set { id, key, value }` (a List's value names the items to switch; the others keep their state); `Auto { id, group, on }` (off copies the values shown into the store, on removes them); `Reset { id, key }` (the user's value removed: the image's, else the default or Auto's, governs) |
| `SettingsEvent` | `Changed { by: Option<SettingsId>, changes, settings }` (by a request, or by the core: a TV, the display); `Unchanged { id }`; `Refused { id, refusal }` |
| `Change` | `Value(key)`, `Lock(key)`, `Options(key)` (kind, group, when it applies, a setting added or gone), `Auto(group)`, `Detection` (where values come from, or any Auto value), `UiMode` (the mode asked for or its outcome); in that order (`tern_api::settings::changes`) |
| `Refusal` | `UnknownKey` (an Auto switch's key included: those are `Auto` requests), `WrongKind`, `OutOfRange { min, max }`, `NotAnOption` (a choice's option or a list's item), `Invalid` (a text its rule doesn't take), `Fixed { variable }`, `Auto { group }`, `ReadOnly`, `Backlog` (the link refused it: `REQUESTS` of the UI's requests were already waiting for the core) |

Every request gets one answer under its id: `Changed` when anything a UI sees changed,
`Unchanged` when it held already (a store written with the same value is no change),
`Refused` with the reason when nothing was done. The core's own changes (a TV connecting or
going, the display's answer) come as `Changed { by: None }`. An Auto group shows as
ADR-0010 says from the snapshot alone: while `auto` is on, its members' `lock` is `Auto`,
`value` equals `auto` (greyed with the detected values, `detection` saying from where); off,
`lock` is `Open` and `value` the same values, now the user's, editable, with `auto` still
beside them. A member fixed by configuration is the exception, Auto on or off: `lock` is
`Fixed` (it wins over `Auto`), `value` the variable's, `auto` still what Auto would give
(it may differ), and the group's switch changes neither.

Decided, for later steps:

- **Step 9 before step 8** (decided 2026-12-13). The status's API shape must exist before a
  transport carries it, else step 8 (the UI's thread and channels) would carry the core's
  own status, sentences and all; step 7 (the sessions) left the status as it was. So what
  is left goes: step 9 (the status as data, track lists, what a cycle chose, the output's
  facts, a seek's target), then step 8 (the `Ui` trait, its thread and channels, the start
  snapshot), then steps 10 and 11.
- **A request the core drops is answered.** Done for listings (step 5), the settings (step 6)
  and playback (step 7: `Refused` under the session, `Busy` or `NoPlayer` when the player's
  queue couldn't take it, and an `Open` whose settings couldn't go first).

## The front end (`tern_api::ui`, step 8)

The core starts the front end the binary names on a thread of its own, `ui`, and calls
`Ui::run(start, core, plane)` there. `tern-host` depends on no front end. A build has exactly
one front end, a Cargo feature of `tern-shell` (Cargo's default is `text`, for development; an
image's is `home`: for it the package's `TERN_UI` passes `--no-default-features --features
<name>`, one name): the binary declares its front
ends in one list (`front_ends!` in `src/main.rs`), and a build with none, or with two, stops
with a compile error that says so. The contract:

| What | The UI | The core |
|---|---|---|
| Start | gets `Start { roots, settings }` (the places, the settings' snapshot with the UI mode and the display's outcome) and its plane, not ready until `Ready` | starts it after the screen thread, the saver and the keeper, before its first pass; logs `front end: <name>` after the places |
| Events | reads `Core::next(timeout)`: `Next::Event(CoreEvent)` in the order sent, `Next::Plane(Ready / Redraw)`, then `Stop` (again at every call after it) | `Link::send` on its passes, never waiting |
| Requests | `Core::ask(Request)`: queued, the core's loop woken; never waits; the answer is an event | takes them all on each pass, in order, carries them out, then `Link::answered` |
| Catching up | `Core::catch_up(within)`: waits until the core has carried out what was asked, so a frame shows the answer (the text UI: 100 ms at most) | `answered` after each pass's requests |
| Drawing | `Plane::present(draw)`: a free buffer of `PlaneInfo`'s size lent to `draw` (ARGB8888 premultiplied, stride given), shown with the next commit, answered by `Presented` (shown or not, and when on the link's clock); `hide()`; `info()` (size, curve); may wait on the display's lock or a flip | sets the plane's display when it opens (`Ready`), says `Redraw` when the output changed (a mode set, HDR on or off, the player's state); takes the display back before closing it |
| Stop | returns from `run` within `STOP_WITHIN` (2 s) of reading `Stop` | at a stop signal: the current session ends (`Ended { Stopped }` sent), then `Stop`, then waits 2 s at most, then the player, screen, display |
| Its end | returning before `Stop`, or panicking, ends the program | exit 3 (`UI_ENDED`); the release build aborts on any panic (the hook puts the display back in SDR first) |
| A hang | an event unread for `HANG_AFTER` (10 s), its queue full, or no return within 2 s of `Stop` | exit 4 (`UI_HUNG`); a thread that doesn't stop is left to end with the process |

Both exits are failures: systemd starts the program again 2 s later (`Restart=on-failure`;
5 starts in 300 s at most), with playback stopped (ADR-0011, point 4).

The user's repair of the library's database ends it so too, exit 6 (`REPAIR_THE_STORE`,
`shell.rs`), 2 s after the UI was told (`StoreRepairing`); the library's worker does the repair
at the next start, before anything opens the database (`tern-library`'s `store::repair`, whose
comment has the files, the marker and what a power cut leaves).

The player getting stuck ends the program the same way, exit 5 (`PLAYER_LEFT_BEHIND`,
`shell.rs`): a thread of a file left behind ("Threads" below) holds the decoder and its
memory until the process ends, so later files may not play. On the player's
`PlayerEvent::LeftBehind` the core tells the session's end as it is (`Failed(LeftBehind)` for
a file that ended by its end or a failure; after the UI's `Stop` or `Open` that end was told
already, `Stopped` or `Replaced`), stops a file opened since at once, typed
(`Failed(LeftBehind)`, through the pending stop as any of its stops: a UI's stop already
waiting for it stays its cause), and refuses an `Open` meanwhile (`NoPlayer`, quitting). Once
no session is current it waits `RESTART_AFTER` (3 s) for the UI to show why (the text UI: "The
player got stuck: Tern is restarting"), then ends as at a stop signal (the UI stopped, the
player dropped, the settings that wait written) with 5, and systemd starts it 2 s later. The
file whose thread was left behind gets `RESTART_AFTER` for its end to come from the player
before the core stops it, and a stop the player never takes holds the restart up
`RESTART_AT_THE_LATEST` (10 s) at most. Only the player's event leads there, once per start,
so a start without one doesn't restart again; the unit's start limit (`StartLimitBurst=5` in
`StartLimitIntervalSec=300`) counts these starts as it counts a crash's, so a decoder that
stuck at five files within 5 minutes leaves the unit failed, the box up with SSH. A hang is found only
as far as the queues show it: an event of an earlier pass still unread (the loop arms a
deadline for it only while one waits, so an idle program doesn't wake for it), a full queue,
or no return at the stop. A UI that hangs while nothing is sent to it shows at the next event;
one that loops but reads its events isn't found (that takes a watchdog it answers).

Queues, both bounded, with no silent loss:

| Queue | Bound | Merged while waiting | When full |
|---|---|---|---|
| events to the UI | `EVENTS` (256) | a plane's news covers the same news waiting; a session's `Progress` its progress waiting; a key's `Repeated` the same key's repeat when that is the last key event waiting. The one covered is taken out and the new one goes at the back, so nothing is read before what was sent ahead of it; it keeps the first send's time for the hang check | the send fails: the UI hangs (exit 4) |
| | | never: a session's other events (its end included), refusals, listings, the settings, the TV, a key's press and release, the stop | |
| requests to the core | `REQUESTS` (64) | a `Progress` with the same session's waiting (one answer) | refused at once with its area's typed refusal, `Backlog` in each, as an event: `PlaybackEvent::Refused { Backlog }`, `SettingsEvent::Refused { Backlog }`, `Listed` with `ListErrorKind::Backlog`; also while the core's loop is well, for a burst of more than it takes between two passes (the text UI: "too much asked at once; try again"). Never a `Stop`: it is taken past the bound, one per session (a `Stop` for a session whose `Stop` waits is the same request), up to `STOPS_BEYOND` (64) more, which a UI with one session at a time never reaches |

Keys: the core's map (`tern_core::key`, keyboards and CEC) is the default and the only one
now; a UI replacing it (ADR-0011, open point 6) is an API addition for when one needs it.

What wakes each thread at idle (the file list, a paused file, a hidden overlay): nothing. The
main loop wakes for input, a signal, a hot-plug, the wake pipe (the screen thread's news, the
player's events, a listing, the UI's requests and its end) and its deadlines (a listing's,
a pending pause or stop's 50 ms, the hang check while an older event waits unread). The `ui`
thread wakes for the core's events and its own deadlines: the overlay's and the thin bar's
timeouts and their once-a-second clock while a file plays with either up (then two wake-ups a
second: the clock, and the progress it asked for), a message's timeout, a buffer's retry.

The plane (`tern-host`'s `plane`): the display's UI surface lent through a slot the main loop
fills when the display opens and empties at the end. The core keeps its rules: the video plane
below, the subtitles above it, the UI on top; a mode set refits the UI plane in its own
commit (the buffers keep their size, `TERN_UI_SIZE`); a UI never draws during a modeset (its
call waits on the display's lock, on its own thread). Pacing is the plane's, not the link's:
the link carries what changes rarely (`Ready`, `Redraw`), and what came of a frame is the
answer to its own call (`Presented`), on the UI's thread, so a UI drawing at the screen's
rate never wakes the core's loop.

The GPU path (`tern_api::plane::gpu`, ADR-0012 points 2 and 3; the host's `HostPlane` offers
it over `tern-display`'s `display::gpu`): beside `present`, a
plane that offers it lends its whole buffer set at once (`lend`: three linear ARGB8888
buffers of the plane's size, each a dma-buf fd the UI owns and closes after importing it),
takes a rendered buffer back with the GPU's sync_file fence and the flip it is meant for
(`submit`, never waiting; the fence the core's from the call), and tells on the UI's thread,
in order, what came of it (`next`): `Shown` with the flip's sequence, time (the link's clock)
and the refresh period and how many refreshes late; `Released` when a buffer is the UI's
again (off screen, replaced while waiting, hidden, its commit refused); `Output` when the
mode, refresh or curve changed (the core keeps the set through modes: the plane scales the
1080p buffers); `Revoked` when the set is gone (the display closed) and every import of it
must be dropped. A buffer is the core's from its submission
to its `Released` (or its set's `Revoked`); a second submission of it is refused `InUse`, a
revoked set's `Revoked`. The core shows a buffer only once its fence has signalled, so a
late UI frame keeps the previous one on screen and is counted (`counters().late`), never a
video fault. While a set is lent, `present` is refused `Busy`. The fake (`fake::FakeDisplay`
and its `FakePlane`, behind `fake`) keeps this contract on a clock the test moves, with pipe
descriptors standing in for the dma-bufs and fences the test signals. `present`, `hide`,
`info` and the two `PlaneEvent`s stay as they are.

The core's side: the display lends the same three dumb buffers the CPU path draws into, each
exported once (PRIME, close-on-exec, read-write) and lent as a duplicate. A submitted buffer
waits until its fence and the buffer's own dma-buf (the GPU's implicit fences, which the
kernel would wait for in the commit) are done, looked at with a zero-timeout `poll` each time
a commit's request is built, never passed as `IN_FENCE_FD`: the commit that carries a video
frame never waits on the UI. A refused commit is made again without the UI frame first (then
without the subtitle), the frame given back only when that went through. With no file
playing the next flip's sequence is reckoned by time from the last event, so a frame after an
idle gap is on time. While a file plays the presenter's commits carry the UI's frames; otherwise the
front end's own `submit` and `next` make a non-blocking commit with a flip event, and `next`
waits on the fence and the DRM fd (or for the presenter's news) without the display's lock.
Flips are counted into a sequence that never goes back: the kernel's vblank count between
modesets, the events' times across one; the host adds what earlier displays reached, so set
ids rise and sequences never go back across a display's reopening, and revokes the set when
the display it was lent from goes. The plane's end gives the buffers back to the CPU path.
Without a lent set every new branch is skipped: the commits and their timing are as before.

The video tap (`tern_api::plane::tap`, ADR-0012 point 4; `tern-display`'s `display::tap`):
off by default, asked for with a set lent (`set_tap`) and ending with it. On, the UI hears of
each video picture flipped on (`Video(Picture)`, with the flip), and may `tap` the one on
screen: duplicates of the decoder frame's dma-bufs (the UI's to close), its DRM fourcc and
modifier (P030 or NV12 in SAND128 on the box), planes and crop as its framebuffer was made,
the matrix and range the video plane converts it with, the stream's primaries, transfer and
HDR metadata (the player gives them, `Display::set_video_colour`, the file's tags or the
assumed ones). The screen's hold and the taps share the frame (`Held::Shared`, made so on
the first tap of it; untapped frames stay `Own`, as before); a tapped frame goes back to the
decoder when the last of them lets go: `untap` with the UI's fence, polled with a zero
timeout at each refresh, or a revoke (the decoder closing or reopening, the plane off, the
tap off, the display closing). At most `TAP_HOLD` (2) held, given-back ones still fenced
counted; a hardware decoder opened while the tap is on has as many `extra_hw_frames` more
(rpi-ffmpeg's V4L2 request decoder makes reordering + threads + `extra_hw_frames` capture
slots), about 33 MB of CMA at 2160p P030, 6 MB at 1080p NV12; a decoder opened before has no
room, and its frames are `Unavailable(NoRoom)` until the next one opens (the next file or a
decoder reopening). Software-decoded frames (the scanout pool's few buffers) are
`Unavailable(Software)`. With the tap off nothing changes on the commit path: the pictures
are counted and their flips noted, nothing more.

## The normal mode

One main loop on the program's first thread (`shell::Shell::run`). It polls four
descriptors with a deadline:

- `Input`'s epoll fd (keyboards, CEC, input devices coming and going, key-release timers);
- a signalfd for SIGTERM and SIGINT (blocked in every thread from the start);
- the display's hot-plug events (`tern_display::HotplugMonitor`, behind the `HotplugSource`
  trait): each is logged and handed to the screen thread; a source that fails is dropped
  (the display then keeps what it has);
- a wake-up pipe: other threads put news on one bounded channel (32), then write a byte: the
  screen thread (display open, player made), the player events' forwarder, a finished
  listing; the UI writes one after each request (its own bounded queue) and as its thread
  ends;
- the deadline: a listing's deadline, 50 ms while the core's own pause or stop waits for
  room in the player's queue, and the UI's hang check while an event of an earlier pass waits
  unread. The player's events (pause, play, seek, stop, the end) wake the loop; it doesn't
  look at the player's state on a timer.

Each pass takes the news, the input events (to the UI as the API's `CoreEvent`s; the core's
TV policy after the UI has been sent the TV's event), the UI's requests (carried out in
order: the player's through the sessions to the player, a file's settings first when they
changed, folders to the lister, the settings' to the keeper, whose answer goes to the UI as
an event; a progress answered at once from the status), the finished listings, the player's
events as the session's, the session's facts from the player's status, told on change
(`Shell::facts`), the player's state to `Input::set_player_state` for Deck Status and, when
it changed, `PlaneEvent::Redraw` to the UI; then it looks whether the UI is still there
(`front`). Nothing in a pass waits: player commands go on the player's queue (`try_send`),
listings run on their own threads, events go on the UI's queue, and the loop never calls
the display (its lock is held through the player's modesets). A still list wakes nothing.

| Thread | Does | Waits on |
|---|---|---|
| main | the loop above; CEC answers (in `Input`) | poll: input, signalfd, hot-plug, wake pipe, deadline |
| `screen` | opens the display (retries: 1, 2, 3, 5, 10, then every 30 s; at once on a key, the TV coming on or a hot-plug, at most once a second), makes the player; on a hot-plug for its connector, `Display::hotplug` (a file whose mode is gone goes to the loop as `Note::Display`, which stops the file and ends its session with `End::ModeGone`; the text UI says "Stopped <name>: the TV no longer takes its mode"); while the connector has no EDID and no file plays, `Display::recheck` every `TERN_EDID_RECHECK_MS`; the settings' UI mode to `Display::set_ui_mode` (kept until the display opens), and `Note::UiMode` when its outcome changes | a mailbox holding only the latest of each (retry, hot-plugs, the UI mode, quit), or the next look |
| `ui` | the front end's loop (the text UI: the model, its timers, the drawing through the plane: `ui_transfer`, `ui_surface` (none free: again in 20 ms), draw into a `Shadow`, copy, `submit_ui`; an empty view is `hide_ui`) | its queue of the core's events, or its next deadline |
| `player-events` | forwards each `PlayerEvent` as news plus a wake-up; ends with the player | the player's `mpsc` channel |
| `lister` (one per listing) | `tern_core::browse::list_dir` (`d_type`; a `stat` for links and kinds the file system doesn't give; in the shares folder no kind is asked at all; reading stops past 10 000 folders and videos) | the file system |
| player threads | as below | |
| `library-probe`, `library-ffprobe` | a file's information, for a UI or for the versions' lengths: the queue and the cache; FFmpeg's probe, one file at a time | a job, or the end (told on the same channels); while a file is probed, its answer, the request's wait or the end |
| `library-hook` | Radarr's and Sonarr's calls, one at a time; runs only while an entry is installed or being installed | poll: the socket, its end (a wake pipe), and only with refusals counted, the minute until they are said |
| `subtitles-online` | one search for subtitles online at a time (below, "Subtitles found online") | the next search or the end; the provider's answer, 15 s at most |
| `backups` | the weekly backup, and a UI's requests about them (below, "Backups") | a request, or the next look (5 minutes after the start, then every 10); the loop's answer; `tern-wireguard` |
| the rest of the library's, the saver and the helpers' | steps 1 to 3 below; the settings' file; the setup page, SSH, WireGuard, the time zone | their queues and what is due next; `setup-page` looks at its socket every 50 ms while the page is open, `ssh-helper`, `wireguard-helper` and `time-zone` at their tool every 10, 10 and 50 ms while it runs |

`library-probe`, `library-hook` and the wait for a version's length don't wake with nothing
to do: their tests read the kernel's own count of the thread's sleeps
(`threads::probe::sleeps`).

**Priorities** (`tern-host`'s `nice::tier`, one table by thread name, applied by
`threads::spawn` before a thread's work begins): work beside the `ui` thread and playback
takes only the CPU time they leave. A thread without a line in the table stops a debug build.

| Nice | Threads | Why |
|---|---|---|
| 0 (the program's) | main, `ui`, `screen`, `player-events`, and the player's threads (they start from `screen`) | drawing, keys, the display, playback: never lowered |
| 5 | `library` (the worker), `library-pictures`, `lister` | the screen has a gap until they answer; the `ui` draws on meanwhile |
| 10 | `library-tmdb` (the versions' lengths asked on it too), `library-search`, `library-search-tmdb`, `library-arr`, `library-probe`, `setup-page`, `ssh-helper`, `wireguard-helper`, `time-zone`, `backups` | the user asked and is told when it is done, mostly the network's or a helper's time |
| 15 | `library-hook`, `settings-saver` | nobody waits |
| 19 | `library-scan`, `library-told`, `library-ffprobe`, `library-warm`, `subtitles-online` | long work through many files; a search for subtitles, always beside a film playing |

A thread and a child process start at the priority of the thread that starts them:
`library-hook` from `library-arr`, `library-search-tmdb` from `library-search`,
`tern-timezone`, `tern-ssh` and `tern-wireguard` from their threads, none meant to run above its starter;
`panic-sdr` from whichever thread panics. A priority is only ever lowered, which needs no
privilege; a failure is logged once and the thread runs on.

Behaviour (the text UI's): the list redrawn only when it changes; during playback the UI
plane is off unless something below shows (milestone 0 has no pause screen). The skips
(Left, Right, Up, Down and the seek keys) act at every press, a held key's repeats too (a
TV's, every 400 to 500 ms, each; a keyboard's at most every 300 ms), whatever shows, and
bring up only the thin bar: the times and a progress bar where the overlay has them (the
chapter after a chapter step), no key of its own, gone 3 s after the last skip or the last of
its seeks landing. The position it (and the overlay) shows is where the skips go, at once:
the last answer's position moved on to now, plus each skip (a chapter step by the core's
rule), until an answer taken `STATUS_SETTLE` after the last `Seeked`; a refused seek is taken
back, and skips with no answer in 12 s are given up. The overlay (the status rows, the
progress, a legend of the keys) comes with a pause and stays while paused; resumed, it goes
5 s later, skips not keeping it; Info shows it without pausing. It has no focus: until
2026-12-13 its buttons took Left and Right from the skips once it showed (the user's
complaint after the first test on the Pi), and every one of them is a key. The bar and the
overlay are redrawn once a second while the file plays, drawn through `ui_transfer` (PQ or
HLG over HDR video). The keys on the playback screen, as the text UI's test
`the_key_table_in_the_docs_is_the_code_s` (in `app.rs`) makes this table, pressing each key
in each place on the fake core, and fails when it differs: "bar", "overlay", "video only" and
"list" are what shows after the key; the overlay was brought up by Info in the third column,
by a pause in the fourth, and hidden by Back in the fifth; a file opening shows the overlay
for its 5 s.

| Key | Playing | Bar up | Overlay up (Info) | Paused (overlay up) | Paused, overlay hidden |
|---|---|---|---|---|---|
| Left | −10 s · bar | −10 s · bar | −10 s · overlay | −10 s · overlay | −10 s · bar |
| Right | +10 s · bar | +10 s · bar | +10 s · overlay | +10 s · overlay | +10 s · bar |
| Up | next chapter · bar | next chapter · bar | next chapter · overlay | next chapter · overlay | next chapter · bar |
| Down | previous chapter · bar | previous chapter · bar | previous chapter · overlay | previous chapter · overlay | previous chapter · bar |
| Rewind | −10 s · bar | −10 s · bar | −10 s · overlay | −10 s · overlay | −10 s · bar |
| Fast forward | +10 s · bar | +10 s · bar | +10 s · overlay | +10 s · overlay | +10 s · bar |
| Skip back | −60 s · bar | −60 s · bar | −60 s · overlay | −60 s · overlay | −60 s · bar |
| Skip forward | +60 s · bar | +60 s · bar | +60 s · overlay | +60 s · overlay | +60 s · bar |
| OK | pause · overlay | pause · overlay | pause · overlay | play · overlay | play · overlay |
| Play/Pause | pause · overlay | pause · overlay | pause · overlay | play · overlay | play · overlay |
| Pause | pause · overlay | pause · overlay | pause · overlay | pause · overlay | pause · overlay |
| Play | play · video only | play · bar | play · overlay | play · overlay | play · overlay |
| Back, Exit | stop · list | stop · list | video only | video only | stop · list |
| Stop | stop · list | stop · list | stop · list | stop · list | stop · list |
| Info, Menu | overlay | overlay | video only | video only | overlay |
| Subtitle, yellow | next subtitles · overlay | next subtitles · overlay | next subtitles · overlay | next subtitles · overlay | next subtitles · overlay |
| Audio, green | next audio · overlay | next audio · overlay | next audio · overlay | next audio · overlay | next audio · overlay |
| Blue | subtitles' list | subtitles' list | subtitles' list | subtitles' list | subtitles' list |
| Red, digits, Channel, Page, Power | — | — | — | — | — |

Blue lists the subtitles over the darkened video (`tern_text_ui::subtitles`): off, forced
only, "Get more subs…", then each track. "Get more subs…" opens the languages one can be got
in online (the user's own first; its first row asks for the forced ones only) and then says
the search's step, and how it ended in a line below. In the list Up and Down move, OK chooses or
stops the search, Back stops it, else goes back; Blue and Exit close the list and stop it. The
play keys and Stop work as without it.

Up goes to the next chapter's start, Down to this one's (or the one before's, in its first
5 s; the file's start from the first one's), the setting `player.skip_without_chapters` each way in
a file without chapters. Up stays in the last chapter, or with less than a step left. Every player state
change also redraws (the curve may have changed; a UI change the stopped presenter didn't
commit goes out). The end of a file's session (its end, a stop, a failure, the core's stop)
returns to the list at the same entry; a failure says "Could not play <name>: <reason>" over
it (the failure's kind and number in the text UI's words; the player's own words are in the
journal), a core's stop "Stopped <name>: <why>". The TV's standby stops the file (the core's
policy: "Stopped <name>: the TV went to standby"), and so does the TV staying on another
input for 3 s ("Stopped <name>: the TV switched to another input"); the stop closes the audio,
so the sound system is let go.

Sleep with the TV ([0024](../decisions/0024-suspend-with-the-tv.md); setting
`power.suspend_with_cec`, on by default): 10 s after the TV's standby the box suspends to memory
(`systemctl --no-block suspend`), and the bootloader wakes it over CEC or a hot plug.
`tern-host`'s `sleep` has the rules, with no clock, process or device of its own: what holds a
sleep back, the weekly backup made first, the second try, and a wake with the TV still off. The
loop tells it how long the box has slept (`tern_input::slept`, CLOCK_BOOTTIME less
CLOCK_MONOTONIC), and the kernel's count of suspends (`/sys/power/suspend_stats/success`): either
grown, it woke, whoever put it to sleep, once for both. In that pass, before anything else is
taken, `Shell::look_for_a_sleep` has the CEC claim made anew (`CecPort::woke`: vc4 comes back
with "unregistered" as the hardware's address, while the claim looks whole and no event says
otherwise), the connector probed as after a hot plug (the kernel reads the EDID again only then)
and the UI told `Redraw`. The TV is asked its power (Give Device Power Status) 2 s later: the
answer is a message to the box, so it needs the claim. Once the box is to stay awake, each share
is listed, again every 5 s while it can't be, and then the library looks at everything
(`LibraryHost::woke`), after 3 min at the latest. Every deadline in the program is on
CLOCK_MONOTONIC, which stands still in a sleep, so none runs out because of one; the UI's time
to read an event counts from the wake (`Front::woke`), as that clock runs while the kernel stops
the devices and starts them.

Start-up and failure: the display is opened on the screen thread and retried while it can't
be (no TV, HDMI not up), each attempt logged; the program stays up meanwhile, answering CEC,
so systemd's start limit isn't spent. Until the player exists a stand-in fails each file
with the reason. A part of the normal mode that can't start (the wake-up pipe, or a thread
the system won't give: the player events' forwarder, the screen, the settings' saver, the
front end's `ui`) ends the start: what started before it is stopped again (the news dropped,
a player already made with them, the saver, the screen thread and the display it opened, then
the forwarder, every thread joined), and the journal says which part, with the system's
number (`can't start the normal mode: the ui thread: … (os error 11)`); exit 1. SIGTERM
or SIGINT: the loop ends, the current session ends (`Stopped`, sent
to the UI), the UI is stopped (`Stop`; its thread joined, or left after 2 s, then exit 4) and
its plane taken back, the player is dropped (its teardown puts the display back in the UI
mode in SDR), the screen thread and the forwarder are joined (the forwarder left after 1 s
while a thread the player left behind holds its channel), the display is closed (SDR
again if anything differs), finished listings joined (one stuck on a dead share is left to
the process's end), the input closed (grabs released); exit 0. The UI's end or hang ends the
loop the same way, exit 3 or 4, and so do the restarts after a thread left behind, exit 5,
and for a repair of the library's database, exit 6
("The front end" above). A UI left running inside `present`
keeps the display it was lent: the display's own close (its second SDR check, its "closed"
line) then doesn't run, the player's teardown having put it in SDR already, and the process
ends. A
panic aborts (release profile): the hook prints the message, then asks the display for SDR
on a helper thread for at most 1.5 s (`panic_guard`); the kernel closes the descriptors
(grabs and DRM master released), and systemd restarts the program 2 s later, whose display
takes over in SDR.

## Threads (one file)

| Thread | Does | Waits on |
|---|---|---|
| `player` | commands, open (first frame, modeset, settle), seek (seeks queued behind one fold into it; at most one every 500 ms), pause, end | commands, and nothing else at idle: a session's threads wake it only when its outcome may change (a failure, the video's or the audio's end: a `Wake` on the command channel, at most one on its way); a seek's first frame (10 s), watching for a stop or an open meanwhile |
| `demux` | `av_read_frame`, routes packets (drops the audio's when no sink reads them), seeks; decodes the subtitle stream's packets and makes their buffers | room in the packet queues (96 video, 4096 audio; 512 in tests) |
| `decode` | HEVC to DRM PRIME frames, or software decoding into scanout buffers (with bwdif, and dropping late frames); reopens the HEVC decoder (or flushes) on a seek, flushes a software one | packets; room in the frame queue (`TERN_FRAME_QUEUE`); a free scanout buffer (2 s) |
| `audio` | `spdif` muxer (or the decoder and libswresample) to ALSA, the clock from `snd_pcm_status` | the PCM (`snd_pcm_wait`, at most a period) |
| `present` | one non-blocking commit per refresh, the frame the clock asks for, with the subtitle picture for its pts | DRM flip and vblank events |
| `text` | text subtitles: libass renders ahead of the picture, the images blended into a buffer, into the cue list | its message queue (10 ms steps); room in the cue list's budget |

Every queue item carries a generation; a seek starts a new one and each thread drops older
items. While a seek primes, the audio thread drops the packets before the target, so the
demuxer can read on to the video it needs.

What a thread survives (each logged with its reason): the decoder skips a packet it refuses
(counted in `decode_errors`; 30 in a row fail the file); a hardware decoder out of frame
memory (`ENOMEM`: CMA full; logged once with the CMA left) goes on, its pictures held back
until the next key frame (they would be damaged): without the packet when it took it (the
error came from `avcodec_send_packet`), with the packet sent again when it was full and didn't
(the error came from `avcodec_receive_frame`, a frame thread's stored one), so a key frame that
ends the hold isn't lost; after 8 such errors in a row (counted again from a picture decoded
past the hold) it is closed (the queued frames released first) and opened anew, fed from the
next key frame, and if that one runs out too the file fails (`Decoder`, errno `ENOMEM`); the
presenter keeps a frame the display can't take this refresh (a flip still pending, or
`EBUSY`) for the next one (counted `late`), gives up on an event after a second, and fails
the file only after 50 display
errors in a row or 3 s without any event. The audio is the clock while it plays; when it
can't be (no packet or no data for 1 s, a gap over 2 s, a resume after a pause that dropped
the buffer (keep-alive off, or past its limit), the sink failing) the video goes on by the system clock from where it is and the
audio joins it at its next packet with silence before it. Shorter gaps in the audio's
timestamps (over 100 ms) are filled with silence. After an underrun the PCM is prepared and
started again only once data is in it. A failed sink turns the audio off for the file (the
demuxer drops its packets); a sink that can't open plays the file silent. Frames held: the frame queue, the one on screen and the one in a pending commit,
which is what `TERN_EXTRA_HW_FRAMES` (queue + 2) adds to the decoder's fixed pool.
Teardown: stop flag, queues closed and frames released, threads joined (present, audio,
decode, demux), then the screen back to the UI mode in SDR (the PCM is closed before that
modeset). The joins wait 3 s in all (`JOIN_PATIENCE`): a thread still running then is left
behind ("the decode thread didn't stop within 3 s: left behind"), the screen comes back all the
same (the video plane off) and the next file can open. A demuxer late in a read (a slow share)
holds only the read-only file and ends by itself once the read returns: logged, nothing more.
A decoder stuck inside FFmpeg (as the Pi's was once CMA ran out) holds its device and CMA: a
failure's text then ends "its decode thread didn't stop and was left behind". Should the
thread come back later, it sees the file stopped and ends without touching the display's
imports, the status or a decoder (after it closes a decoder, before it opens one or shows a
picture). What it holds stays held until tern-shell restarts, so it is typed for the core
(the decode thread only): `PlayerEvent::LeftBehind` comes before the
event that ends that file (`Stopped`, `Ended`, `Failed`, or the next file's `Opening`), and a
file that ends by its end or a failure then ends `Failed` with `FailureKind::LeftBehind`
(the text says what failed first); in `tern-api` that is
`End::Failed(Failure { kind: FailureKind::LeftBehind, .. })` (the fake core's
`FakeSessions::left_behind`). After a `Stop` or an `Open` the session's end was told already;
the core hears it from the player only. The core's answer is a restart of the program, exit 5
("The front end" above).

Seeks (`seek`, `chapter`): the control thread folds the seeks and chapter steps queued behind
one (a held key's repeats) into one seek, each counting from the target of the one before, so
the last one's target wins; a seek starts at most every 500 ms after the last one started
(`SEEK_SPACING`), and the steps that come meanwhile fold in too. Each command still gets its
`Seeking`, and its `Seeked` when the seek is done; a stop or an open queued behind them gives
the seek up (no `Seeked`; the file ends with `Stopped` or the next file's events), and so does
one that comes while a seek waits for its first frame. Seeks and steps are taken off the
channel however many come (they fold), the other commands up to 16 (`QUEUE`), so a stop behind
a held key's repeats is seen at once even while a seek is stuck. A packet or a frame a thread was
waiting to queue when a seek emptied the queues is checked again under the queue's lock
(`Queue::push_while`), so nothing stale lands after the emptying.

### Frame timing and A/V sync

The presenter decides each commit just after the vblank event before the one it lands on,
against the clock's media time at that vblank (`tern_core::sync::Scheduler`). With a mode that
matches the frame rate (or a whole multiple), and with one within 0.3 % of it that the mode
choice didn't call a match (23.976 fps on 24 Hz, 59.94 on 60: `sync::near_cadence`), it shows
one frame per frame period and corrects the smoothed error (30 frames,
`TERN_SYNC_WINDOW`) past half a frame (`TERN_SYNC_THRESHOLD_PCT`) by one drop or one repeat.
A correction moves the error by a whole frame, so one made at the threshold lands on the other
one: the opposite correction (a repeat after a drop, a drop after a repeat) waits until the
error has gone a quarter of a frame past where the last one left it (`max(T, F - T) + F/4`,
`SchedulerConfig::hysteresis_us`: 31.3 ms at 23.976; a lower `TERN_SYNC_THRESHOLD_PCT` can't
bring the alternation back). The price: when the drift turns after a correction, an error up
to three quarters of a frame (31.3 ms at 23.976) can stay uncorrected, the sound late after a
drop and early after a repeat, inside the usual lip-sync tolerance. Without that, a clock that sat half a frame off flipped drop and repeat for minutes
(the Pi, 2026-12-13: 38 pairs in 95 s at -20.8 ms against 20.9 ms). An error that sits near the
threshold without passing it does nothing, however long (at most half a frame off, or the
three quarters above after a correction); the next restart of the clock places it again. Drift corrects one way:
23.976 fps on 24 Hz repeats a frame every 41.7 s, the error going from -20.9 to +20.9 ms
between. Other ratios pick frames by time.

Where the clock (re)starts, it is placed on the vblanks (`sync::VblankGrid`, from the
presenter's last event; the presenter asks for a vblank event each refresh while a seek
primes and from its own start, so the grid is never older than a refresh or two), by the
frame the presenter last showed (`Shared::anchor`), not the generation's first: frames are
a fraction of a µs longer than the grid's whole-µs period, which counted from the start put
the frames half a refresh off after 44 minutes at 23.976 (7 at 59.94):
- a system clock set where playback stands (a resume after a pause that dropped the audio, a
  file without audio, the audio given up after a stall) is shifted by at most half a refresh
  so that frames fall due on vblanks; the audio that joins it starts to the sleep's precision
  when that clock reaches its first frame, so the shift is absorbed in the join and audio and
  video stay in step (no offset);
- a cold start of the PCM (a file's start, a seek's, a refill after an underrun, an audio track
  switch) publishes the clock it will give, then waits less than a refresh (at most 41.7 ms at
  23.976) and starts the PCM when that clock puts the frames on vblanks. The wait is the cost:
  the audio and video stay in step, and the presenter sees the clock before it runs, so the
  frame after the start goes up at the vblank it is due at. Before, the decision for that
  vblank was made before the clock existed, every frame went up 0 to 1 frame late, and half
  the starts dropped a frame 16 frames in (0.64 s at 25 fps, 0.667 s at 23.976), when the
  scheduler may first correct;
- a hardware pause (other hardware; the Pi 5 has none) is released when its clock puts the
  frames on vblanks.
The first decision after a clock (re)starts picks by time (the frame due at that vblank, not
the one after the frame on screen); its history and last correction are forgotten. Frames
due on a vblank stay half a refresh from both thresholds, more than the clock's jitter (±2 ms
in tests, ±1.25 ms seen on the Pi): `sync::replay` replays two minutes at every millisecond of
the refresh at 23.976, 24, 25, 50, 59.94 and 60 Hz with no correction, and the session's
alternation on the rule before the fix.

### Audio at a pause and a seek: keep-alive

The Pi 5's HDMI audio has no hardware pause, and each prepare of the PCM resets it: the sink
(receiver, TV) loses the bitstream and has to find it again (TrueHD longest: a MAT frame and
a major sync), so after a resume the sound came 200 to 280 ms late. With keep-alive
(`Settings::audio_keep_alive`: the setting Keep audio device alive, `audio.keep_alive`, from
the next file, "Settings" below; `TERN_AUDIO_KEEPALIVE`; default Always) the PCM runs on
through a pause and a seek, fed with idle fill in the stream's own format (the sink makes it,
`AudioSink::idle`):
- LPCM: low-level noise, or zeros (`Settings::audio_idle_pcm`, `tern_core::noise::PcmIdle`:
  `Noise` by default since 2026-12-14, what the user's sound system had before and they asked
  for, or `Zeros`; the setting Idle signal for PCM, `audio.idle_pcm`, "Settings" below;
  `TERN_AUDIO_IDLE_PCM`): Gaussian-like white noise at
  -100 dBFS RMS (sigma 1e-5 of full scale: 21,475 LSB in the S32 the sink opens decoded audio
  in, 84 LSB in the 24 bits HDMI carries; in S16 it would be 0.33 LSB, rounded so that about
  one sample in eight is +-1), from Tern's own seeded generator (SplitMix64; four 16-bit parts
  of a draw summed, Irwin-Hall, so it stops at 3.46 sigma), a draw per sample, so the channels
  are uncorrelated; no sample is above -89 dBFS (74,390 LSB in S32, 1 in S16). It is written
  in the sample format the PCM opened with (`NoiseFormat`, from `alsa::Format`); a format
  without an exact scaling here (24 bits in 4 bytes, say) gets none: zeros, and a journal line
  once (`backend::pcm_noise`). It replaces only silence the sink makes up, whenever
  keep-alive is set on, playing or not: the idle fill, a lead-in, a gap's fill, the decoder's
  priming; never added to decoded audio, never on an IEC 61937 wire, and zeros as before with
  keep-alive Off. Some sound systems mute or sleep on long digital silence; the long-used
  player sends such noise on its PCM output only (its passthrough pauses carry zeros);
- AC3, E-AC3, DTS: IEC 61937 pause bursts (`iec61937::idle_fill`: the pause data-burst of
  IEC 61937-1, Pa, Pb, Pc 3, Pd 32 bits, the gap's length and a reserved word, then zeros to
  the end of the repetition period: 3 IEC 60958 frames for AC3 and DTS (as the kernel's
  uniphier driver has them), 4 for E-AC3 (IEC 61937-3 through a secondary source); each
  burst's gap is its own period counted in the stream's sample periods, 3 for AC3 and DTS, 1
  for E-AC3, whose wire runs at four times the rate), or zeros (`TERN_AUDIO_IDLE=zeros`, to
  compare on a receiver);
- TrueHD (MAT on HBR, 192 kHz x 8): pause bursts, one every four 8-channel frames (16 IEC
  60958 frames, a gap of one 48 kHz sample period each: what a long-used player sends, as
  nothing found gives MAT's own period), or zeros
  (what other players send at HBR), or empty MAT frames (below, the default), by the setting
  Idle signal for TrueHD (`audio.idle_truehd`, "Settings" below; `TERN_AUDIO_IDLE_TRUEHD`), so
  the three can be compared on a sound system from the sofa. Zeros were the default until
  2026-12-14: on the Pi the sound then came about a second late after every resume and skip of
  a TrueHD film while the box put the first MAT frame on the wire 32 to 71 ms after the key,
  so the sound system seems to lose its lock on zeros; whether it keeps it on pause bursts is
  for that comparison to show (nothing found says what a MAT decoder expects while paused). A
  third choice, empty MAT frames (`IdleFill::EmptyMat`, `TERN_AUDIO_IDLE_TRUEHD=mat`; the
  default since pause bursts too were heard late on the user's system, 2026-12-14; untried
  there), keeps the MAT carrier itself running: whole IEC 61937 TrueHD bursts back to back at
  the stream's cadence (one per 3,840 frames, 20 ms), each a MAT frame with its start, middle
  and end codes where FFmpeg's `spdif` muxer puts them and zeros where access units would be
  (`iec61937::empty_mat_burst`; the layout is in its comment, FFmpeg's `spdifenc.c` the
  source). The link stays "TrueHD" and the receiver's decoder starves. Its idle unit is a
  whole burst (`WireFormat::idle_unit`), so rewinds and the switches between the stream's MAT
  frames and empty ones fall on a frame's boundary, never inside one (3,840 is 60 runs of
  64); a lead-in is whole empty frames too (rounded up; the clock's base takes the difference,
  so the stream's first frame still lands where its time says), a gap's fill inside a stream
  the nearest whole frames (the sound after it up to 10 ms off), and a resume's or a seek's
  idle ahead the whole frames nearest the vblank placement (within 10 ms of it; never below
  the keep). Not known: whether a receiver takes a MAT frame with no access unit for a valid
  one (the muxer makes frames that are mostly padding, never one with none), and whether its
  decoder, starved, needs a major sync to go on: after a seek Tern's first MAT frame starts on
  one (the muxer refuses packets until one), after a pause it doesn't (the stream goes on from
  the burst the pause took back, mid-stream, as with the other fills). On any other wire
  `EmptyMat` means pause bursts.
The choices are fields of the player's settings, which the core passes with each open
(`Settings::audio_idle` for AC3, E-AC3 and DTS and `Settings::audio_idle_truehd` for TrueHD,
each a `tern_core::iec61937::IdleFill`: `Zeros`, `PauseBursts`, or for TrueHD `EmptyMat`;
`Settings::audio_idle_pcm` for decoded audio, a `tern_core::noise::PcmIdle`); the
environment variables override what the core sets, as for the other settings. A change of
Idle signal for PCM or Idle signal for TrueHD applies from the next file, not the next
pause: the sink takes its idle fill when it opens, and a file keeps the settings it opened
with (the player's `Configure` reaches the next open only); taking it at a pause would need
the player to accept settings during a file.
The idle fill goes through the `hdmi:` device like the stream (the iec958 plugin keeps the
channel status); the kernel's own silence fill (`silence_size`) is never relied on: it writes
subframes without channel status.
On HBR (TrueHD and DTS-HD MA, 8 channels) a rewind takes back a multiple of 64 frames, and
writes, idle fill and silence come in such runs, so the write position stays on one:
alsa-lib's iec958 plugin moves its channel-status position on by four IEC 60958 frames per
PCM frame written but back by one per frame rewound, so a rewind of n frames would shift the
192-frame channel-status block by 3n frames, none when n is a multiple of 64
(`WireFormat::rewind_align`, `WireFormat::idle_step`; a MAT burst is 60 such runs). A lead-in
before a stream is rounded up to a run (at most 0.33 ms later).

The sink keeps what it packed and wrote as units that each start on a boundary the stream
may be cut at (a burst; any LPCM frame; an idle period: `tern-media/src/outbox.rs`), and
takes written frames back with `snd_pcm_rewind` (never `snd_pcm_forward`: on the iec958
plugin it rewinds), short of a margin the hardware may already hold (4 ms, or a period when
alsa reports a batch device whose position moves in periods; the "audio sink:" line says
which) and never below 10 ms queued at a pause and a resume (`REWIND_KEEP_US`: the audio
thread may be that late before its next write, preempted or held up by a log line, without
the PCM running dry; with only the margin left it ran dry under load) or 40 ms at a seek
(`SEEK_KEEP_US`, below), to a boundary. A unit is never torn: when the PCM takes back less
than asked, the cut unit stays first, partly written, and goes out whole before any idle
fill. A sink writes at most 10 ms at once (`outbox::WRITE_MAX_US`): alsa-lib's iec958 plugin
converts all of a write (a parity loop per subframe) before the hardware sees any of it, so
a buffer of HBR written at once, about 6 ms of work on the Pi, left the PCM that long on what
was queued before it. A burst still goes out in one write (a TrueHD burst is 20 ms, about
0.9 ms to convert on the Pi; an AC3 burst 32 ms of two channels), and waits while the PCM
has room for less of it (`Outbox::write_frames`): a write that lands on a PCM already dry is
lost whole, so half a burst never reaches the wire without its other half. The journal's
keep-alive lines come after the idle fill is written,
not between a rewind and the next write (a log line may wait on the journal):
- a pause: the stream's audio still in the PCM goes back into the sink, to play at the resume; what
  can't come back plays out: what a rewind keeps (the larger of 10 ms and the hardware's margin:
  4 ms, or a period on a batch device) and the rest of a burst begun, so at most 10 ms + a burst
  (32 ms AC3, 20 ms TrueHD) with the 4 ms margin, and the rest of a burst the PCM cut by taking back
  less than asked, written at once. The clock stands where that ends, so the picture and the sound
  stop together (the audio thread sees the pause within its wait for the PCM, up to a period:
  40 ms). Idle fill follows, at least two periods queued (80 ms) in whole idle units (each
  top-up rounded up: rounded down, a 20 ms burst of empty MAT frames let the level sag to
  60 ms), topped up each 20 ms.
- a resume: the idle the PCM may give back goes; a little idle is added so that the first
  real frame plays when the clock puts the frames on vblanks, with at least 10 ms queued
  (whole refreshes are added below that), the clock is published from the idle the PCM then
  holds (it plays before the first real frame, so idle fill is never media time), the
  stream's audio is written behind it at once, and the clock published again from all the
  PCM then holds: the sound is in step from its first frame (the error is the PCM's delay
  report, as in any playback). The clock goes out before the stream's audio is written: on
  the Pi it came after the vblank the first real frame played at when the writing took longer
  than the idle ahead (a buffer of HBR, a busy thread), and the presenter, deciding that
  vblank without it, dropped the frame due there one vblank later (after about half the seeks
  to a key frame, 2026-12-14). When the PCM runs dry on the way, the clock stands again and
  the presenter places the frames afresh on the next one. From the play key to the
  stream's sound at the output: the thread's look (up to 4 ms while paused) and the idle
  ahead (10 ms to 10 ms + a refresh), so 10 to 72 ms at 23.976, about 41 ms on average (it
  was 195 to 280 ms with the PCM dropped). The position reported steps back by the idle
  ahead for that time. The journal gives it per resume: "resume timing: the play command
  X ago; the stream's first
  frame on the wire Y after it; the PCM ran on idle fill through the pause". On the Pi
  (2026-12-14, TrueHD on zeros) Y was about 32 to 71 ms while the user still heard the sound
  late: what is left is the sound system locking onto the MAT stream again after the zeros
  (open; pause bursts, the default since, are the other half of the A/B: Idle signal for
  TrueHD).
- a seek (playing or paused): the old position's audio goes (taken back and dropped, 40 ms
  kept), the packer starts afresh (TrueHD: a new MAT frame), idle fill runs while the seek
  primes and the new position's audio gathers (a buffer's worth), then it goes on as at a
  resume, with at least 40 ms of idle ahead (`SEEK_KEEP_US`, a period of the Pi's PCM) instead
  of 10: at a seek the audio thread is held up longest (the decoder reopens, the demuxer reads
  ahead, the UI draws, all at normal priority), and with 10 ms the PCM ran dry at 5 of 91
  seeks on the Pi (2026-12-14), the picture then dropping three frames to follow the sound
  that skipped what the PCM took after it ran dry. The new position starts moving up to 30 ms
  later for it.
The keep-alive ends, the PCM dropped and prepared as a pause without it (so a receiver may sleep):
at the limit while paused (a limit in minutes: Always has none), at `PlayerControl::release_audio`
(the TV's standby: the host gives it after the standby's pause, or to a file paused already; until
the next play no pause keeps the audio alive), when the stream ends, and when the audio gives way to
the system clock. Stop, the file's end and the session's end close the PCM as before (by the core's
default the TV's standby stops the file: the release above is a pausing policy's, "Sessions"). An
underrun while kept alive is counted and the idle
fill starts again (one prepare); one as the stream's audio goes on after the idle fill (a resume, a
seek's end) tries once more from the idle fill, and a second in a row ends the keep-alive there, the
audio starting cold as without it ("keep-alive stops: the stream's audio can't go on after the idle
fill"); the count starts afresh at each pause, seek and end of the keep-alive. An underrun between
the pause key and the audio thread taking the pause (up to a period) is one while playing: the PCM
is prepared and refilled but not started, so that pause goes without keep-alive (the receiver may
lose the stream; the resume is cold and in step), and the next pause keeps it alive again. A lost
device turns the audio off as any sink failure. An audio track switch still reopens the sink. Off
(`TERN_AUDIO_KEEPALIVE=off`) a pause and a seek go exactly as before: `TERN_AUDIO_PAUSE`, the PCM
dropped, the audio joining the clock at the resume. The journal says when it starts and ends and why
("keep-alive starts: paused; ...", "keep-alive ends: resumed; the stream's audio follows N ms of
idle fill", "keep-alive stops: paused for N min, the limit; the PCM is dropped"), no line per
period. While paused the audio thread wakes every 20 ms as before, now to write 40 ms of idle:
0.4 MB/s for AC3, 3 MB/s for TrueHD's HBR into the iec958 plugin, about 1 to 3 % of one core
(estimated; the box's idle figure without a file is unchanged).

## Settings

A person's settings are kept on the box and changed on the Settings page; the environment's
`TERN_*` variables (the table below) stay as test overrides (ADR-0010). They are the core's
(ADR-0011, step 6): `tern-host` loads them, owns them (`settings::Keeper`, holding
`tern_core::prefs::Prefs`), saves them, gives the player its settings before each file,
detects again at each TV connection and gives the display a changed UI mode at once. A UI
learns of them from the API's snapshots and events and changes them only by requests
(`tern_api::settings`, "The API" above). The core keeps keys, kinds, ranges, stored values,
groups, locks, detection and when a change applies; every label, place, note and value's
wording, and the catalogue of Kodi's and LibreELEC's rows, are the text UI's
(`tern_text_ui::settings::page`, `settings::catalogue`). The one sentence the core keeps is
its journal line at start and at each TV (`Prefs::describe`, `prefs/journal.rs`: each key,
its value and where it comes from). Layers, lowest first (`tern_core::prefs::Prefs`):

1. Tern's defaults (`Settings::default()`) and what the TV and the sound system say
   (below).
2. The image's starting values, `/usr/share/tern-shell/defaults.conf` and, for the keys,
   `keys.conf`, read-only, optional; a build fills them from its options
   (docs/workflows/build.md, "Personal images"), else the image has none.
3. The box's store, `/storage/.config/tern-shell/settings.conf` (`tern_core::store`), mode
   `0600` (it holds keys): the box's own card, a fixed path, never under `/storage/network`.
4. A `TERN_*` variable that is set and valid: it wins (`Lock::Fixed`), and the page shows
   the setting as "Fixed by configuration: <variable>", not changeable.

**Kept through updates** (ADR-0010; `tern-host`'s `start`, `tern_core::prefs::Prefs::tidy`): at each
start, once whether the box is set up is decided (`setup.done`), the store's lines of renamed
settings get their new names, lines this version doesn't use (`prefs::known` says which it does)
or whose value the setting can never take are removed, and the image's values the box has no line
for are written into it. A member of an Auto group is taken only with its Auto off. Then the
image's media sources become the box's own list, if it has none (`SourcesConfig::adopt`). So a
later image changes no setting. The store is written once, if it changed; the journal names the
settings, never a value. A renamed or removed setting needs its line in `RENAMED`
(`prefs/tidy.rs`) or is pruned. A store last put in order by a newer set of settings
(`settings.version`) isn't pruned, and one that can't be read is left alone.

The store and the image's files are `key=value` text, one a line, `#` comments; comments are
kept, bad lines (not `key=value`, not UTF-8, a key or value out of bounds) are
skipped with one warning (a count and the first line's number, never its text); only a regular
file is read, never through a symbolic link, and one over 256 KiB reads as empty; the last of a
repeated key wins. The program writes the store only through `store::save_store` (a `<name>.tmp`
beside it, `fsync`, `rename`, the directory `fsync`). It refuses any path under
`/storage/network`, a directory whose real path is not the expected one, and a store or
temporary file that is a symbolic link (the temporary file is created with `O_EXCL|O_NOFOLLOW`).
The existing part of the directory is checked before anything is created, and every write goes
through that one opened directory, so swapping it afterwards changes nothing. The main loop
hands the text to `persist::Saver`, a thread with a one-deep, latest-wins slot, written out
before the program ends. A write that fails is logged; the setting holds until the program
stops.

Auto groups (the user's design): Video and Audio each have an **Auto** switch, on by default.

| Group | Member | Auto value | Feeds |
|---|---|---|---|
| Video | Resolution, Refresh rate | the TV's best up to 1080p60 (`mode::auto_ui_key`; the display picks the same, `auto_ui_index`) | `Prefs::ui_mode()`, `Settings::ui_mode`: the display's UI mode, at once |
| Video | Allowed modes, one switch per progressive resolution@rate the TV lists | all on | `Settings::modes_off`, `ModePolicy::excluded` |
| Video | HDR10 (PQ), HLG output | on exactly when the EDID lists the EOTF | `Settings::hdr10_output`, `hlg_output` (off: SDR for that video) |
| Video | Adjust refresh rate to the video | on | `Settings::mode_switch` |
| Video | Match resolution to the video | on | `Settings::match_resolution` (with the refresh rate not adjusted: at the screen's rate) |
| Audio | Passthrough | on when the sink takes any of the formats below | `Settings::passthrough` empty when off: every track decoded to PCM |
| Audio | Dolby Digital, Dolby Digital Plus, Dolby TrueHD, DTS, DTS-HD | on exactly for the formats the sink's Short Audio Descriptors list | `Settings::passthrough`; off: that format decoded to PCM. DTS-HD off with DTS on: MA is decoded where the sink takes multichannel LPCM (lossless decoded ranks above the lossy core), else its DTS core is passed through, as HRA always is |
| Audio | Channels | the sink's most channels (information only) | |

The audio formats are read from the EDID's Short Audio Descriptors, the first 15, the ones the
kernel copies into the ELD (drm_edid.c, `drm_edid_to_eld`), so the shell needs no ALSA call; the
player still checks the ELD itself at each file (`TERN_ELD_CHECK`), and the ELD wins: the
settings can only narrow what it lists. The two can differ when the detection is the cached one
of another TV, Auto is off with a format switched on by hand, or the TV is in standby (ELD
empty: the player then sends what the settings allow). A sound system behind the TV over ARC or
eARC is not in either: both show the TV's EDID (an eARC TV rewrites it with the receiver's
formats and pulses hot plug; plain ARC can't carry TrueHD anyway). While Auto is on, the members
are shown greyed with the detected values, re-detected at every connection (the screen thread
sends `Note::Sink` after the display opens and after every hot-plug or look that finds a TV).
Turning Auto off copies the values shown into the store, where they are edited one by one;
turning it on removes them (the next off copies afresh). The last detection is cached in the
store (`cache.*` keys); with no TV, the page shows it marked "last detected from <TV> · no TV
now". Not in a group but used: Delay after change of refresh rate (`TERN_SETTLE_MS`), Audio
offset (`TERN_AUDIO_OFFSET_MS`), Keep audio device alive (`audio.keep_alive`: Off, 1, 5, 15,
30 or 60 minutes, Always; Always by default; `TERN_AUDIO_KEEPALIVE`; "Audio at a pause and a
seek: keep-alive" above: what the sink lists doesn't bear on it, so it stays open while the
Audio group's Auto is on, its row after the group's), Idle signal for PCM (`audio.idle_pcm`:
Low-volume noise or Silence, stored `noise` or `zeros`; Low-volume noise by default;
`TERN_AUDIO_IDLE_PCM`; what kept-alive decoded audio carries while paused or seeking, and the
silence its sink makes up; its line: "noise: a hiss too quiet to hear, so the sound system
never sees silence"), Idle signal for TrueHD (`audio.idle_truehd`: Empty TrueHD frames, Pause
bursts or Silence, stored `mat`, `pause` or `zeros`, a store of an image before `mat` loading
as it was; Empty TrueHD frames by default; `TERN_AUDIO_IDLE_TRUEHD`; what a kept-alive TrueHD
stream carries while paused or seeking, the other formats' idle fill staying
`TERN_AUDIO_IDLE`'s; its line: "what the link carries while TrueHD is paused or seeking"); the
two open under Auto as keep-alive, their rows right after it (PCM's, then TrueHD's), their line
saying they are unused while keep-alive is Off; from the next file, not the next pause),
Preferred audio language (`TERN_AUDIO_LANG`; one of 36 languages or Any, a list from the
image's file shown as is), Subtitles (`player.subtitles`: Off (the default, ADR-0021), Forced only, On;
`TERN_SUBTITLES`) and Preferred subtitle language (`player.subtitle_language`, the same 36 or
"None (the audio's)"; `TERN_SUB_LANG`), both under Player › Language where Kodi had its
subtitle language, Skip without chapters
(`player.skip_without_chapters`: 1, 2, 5, 10, 15 or 30 minutes, 5 by default, other minutes up
to 120 written by hand; `Settings::step_without_chapters`, told with the file as
`Media::step_without_chapters`; no variable), Skip steps (`player.skip_steps`: a switch for
each of 26 steps, 5 s to an hour back and on, `tern_api::settings::SKIP_STEPS`; 10 s each way by
default; stored as those that are on, `-10,10`, or `none`, and a line with anything else in it
isn't used) and Skip delay (`player.skip_delay`: 0 to 3000 ms by 250, 750 by default, 0 for
none), both with no variable, applying at once and read by nothing in the core (the skipping is
a UI's, which adds the presses up and asks for the seek, `PlaybackRequest::SeekBy`; the text UI
shows the two, its own skips staying as they are), CEC device type (`TERN_CEC_DEVICE_TYPE`, used
at the next start).
A UI's look: Frosted glass (`ui.glass_frost`, `Settings::ui_glass_frost`: a percentage 0 to 100
by 10, 100 the most frosted, 30 by default; `TERN_UI_GLASS_FROST`; `Unit::Percent`, applies at
once: a UI that draws glass reads it from `Start::settings` and follows
`SettingsEvent::Changed`; the text UI shows it under Interface › Skin, its line saying it has
no effect there), Background blur (`ui.glass_blur`, `Settings::ui_glass_blur`: a switch, on by
default; off, glass is drawn with no blur of what is behind it; `TERN_UI_GLASS_BLUR`) and Debug
overlay (`ui.debug_overlay`, `Settings::ui_debug_overlay`: a switch, off by default; what it
shows is the front end's; `TERN_UI_DEBUG_OVERLAY`), both applying at once and shown by the text
UI beside Frosted glass with the same note.

When they apply: the player's settings at the next file. `PlayerControl::configure`
(default: nothing) takes the effective `Settings`; the host's main loop gives them before an
`Open` request when they changed since the player last had them (`Keeper::for_open`), and
again to a player that replaces the stand-in; `tern-media`'s control thread keeps them for
the next `open`. A change is saved once, when the store changed (`Keeper`'s outcome carries
the store's text to `persist::Saver`). The UI mode (Resolution, Refresh rate) applies at
once: `Prefs::ui_mode()` (none while Auto is on) goes to the display through the screen
thread when it changes; the display's answer (`Note::UiMode`) comes back to
`Prefs::ui_mode_applied`, the UI is told (`Snapshot::ui_mode_outcome`), and the rows' line
says when the TV doesn't offer the mode or the switch failed (media-dev's crates, "The UI
mode").

The page (`tern_text_ui::settings`, from the top list's last row, "Settings"): sections, then
categories, then one view per category, as Kodi's and LibreELEC's settings had them (the
catalogue `tern-text-ui/data/settings-catalogue.txt`: 364 rows, labels and places only, the
user's exception to ADR-0008's rule on Kodi's concepts, and none for optical discs, music or
pictures (the user, 2026-12-31); the text UI's own content, of which
the core knows nothing). The core's settings are placed and worded by `settings::page`; one
it doesn't name shows under its key in "Tern › Other". Each Auto group's switch heads its
members (the group's state in the snapshot, not a setting). A view lists Tern's settings under
"Active", then the catalogue's other rows under "Inactive" (dimmed, their old default, not
changeable); a row Tern covers is shown once, among the active. Up and Down move, OK
toggles a switch or opens a choice (or a list of switches: the allowed modes, the skips' steps), Left and Right step a choice, a
language among the core's suggestions or a number, Back goes up a level and, at the top,
back to the file list. Each change is a request to the core; the page shows the snapshot
the core answers with. A greyed row (Auto, fixed, information, inactive) can be focused, and
asks nothing of the core; the line above the keys says why it can't be changed, or when a
change applies.

## Settings for the Pi tests

Read once at start from the environment (`tern_core::settings`); bad values are logged and the
default kept. `tern-shell --probe` and `--play` log them all. A variable set here fixes the
matching setting of the Settings page (above): `TERN_MODE_SWITCH`, `TERN_MATCH_RESOLUTION`,
`TERN_SETTLE_MS`, `TERN_HDR` (both HDR10 and HLG), `TERN_PASSTHROUGH` (passthrough and the five
formats), `TERN_AUDIO_OFFSET_MS`, `TERN_AUDIO_KEEPALIVE`, `TERN_AUDIO_IDLE_PCM`,
`TERN_AUDIO_IDLE_TRUEHD`, `TERN_AUDIO_LANG`, `TERN_SUBTITLES`, `TERN_SUB_LANG`,
`TERN_CEC_DEVICE_TYPE`, `TERN_UI_GLASS_FROST`, `TERN_UI_GLASS_BLUR`, `TERN_UI_DEBUG_OVERLAY`;
the others are test knobs with no place on the
page.

| Variable | Default | What it changes |
|---|---|---|
| `TERN_DRM_DEVICE` | scan for vc4 | the DRM card |
| `TERN_CONNECTOR` | `HDMI-A-1` | the connector (HDMI0) |
| `TERN_VIDEO_PLANE` | `primary` | `overlay` puts the video on an overlay below the UI |
| `TERN_UI_SIZE` | `1920x1080` | the UI buffers' size (scaled by the plane) |
| `TERN_UI_GLASS_FROST` | `30` | how frosted a UI's glass is, 0 (almost clear) to 100 (the setting Frosted glass) |
| `TERN_UI_GLASS_BLUR` | `1` | `0`: a UI's glass is drawn with no blur of what is behind it (the setting Background blur) |
| `TERN_UI_DEBUG_OVERLAY` | `0` | `1`: a UI draws its debug overlay (the setting Debug overlay) |
| `TERN_MODE_SWITCH` | `1` | `0` keeps the UI mode for every file |
| `TERN_MODE_MAX_MULTIPLE` | `4` | the highest refresh multiple of the frame rate accepted |
| `TERN_MODE_OTHER_SIZE` | `1` | a mode of another size may be taken for an exact rate |
| `TERN_MODE_TOLERANCE_PPM` | `500` | how close a refresh must be (23.976 and 24 differ by 1000) |
| `TERN_MATCH_RESOLUTION` | `1` | the mode takes the content's resolution (720p, 1080p, 2160p; 4096x2160 for content wider than 3840) when the sink has it at the rate; `0` keeps the UI mode's size (with Auto on, up to 1080p) |
| `TERN_SETTLE_MS` | `2000` | wait after a modeset before the clock starts |
| `TERN_EDID_RECHECK_MS` | `5000` | while the connector has no EDID (and no file plays), how often to look for the TV; `0` relies on hot-plug events only |
| `TERN_HDR` | `auto` | `force` ignores the EDID, `off` keeps SDR |
| `TERN_HDR_COLORSPACE` / `TERN_SDR_COLORSPACE` | `BT2020_RGB` / `Default` | the connector's `Colorspace` |
| `TERN_HDR_MAX_BPC` / `TERN_SDR_MAX_BPC` | `12` / `8` | `max bpc` (HDR, or video above 8 bits / SDR) |
| `TERN_DECODE_THREADS` | `3` | the decoder's `thread_count` (brief: 1 against 3) |
| `TERN_FRAME_QUEUE` | `4` | decoded frames queued for the presenter |
| `TERN_EXTRA_HW_FRAMES` | queue + 2 | `extra_hw_frames` (fixed pool) |
| `TERN_HW_DEVICE` | none | the DRM node for FFmpeg's hw device context |
| `TERN_SEEK` | `reopen` | `flush` tries `avcodec_flush_buffers` instead |
| `TERN_SHOW_CORRUPT` | `1` | `0` drops frames the decoder flags corrupt |
| `TERN_VIDEO_DECODER` | `auto` | `software` decodes HEVC on the CPU too (other codecs always are) |
| `TERN_SOFT_THREADS` | `4` | a software decoder's threads (1 to 16), and bwdif's |
| `TERN_DEINTERLACE` | `1` | `0` shows interlaced software frames woven at the frame rate instead of bwdif at the field rate |
| `TERN_DMA_HEAP` | `system` | the DMA heap tried first for software frames' buffers (then `system`, `linux,cma`, `reserved`) |
| `TERN_CATCH_UP` | `1` | `0` queues every software frame however late, with no decoder levers (the drift shows) |
| `TERN_ALSA_DEVICE` | `hdmi:CARD=vc4hdmi0,DEV=0` | the PCM (channel status appended) |
| `TERN_ALSA_CARD` | `vc4hdmi0` | the card the ELD is read from |
| `TERN_AUDIO_BUFFER_MS` / `TERN_AUDIO_PERIODS` | `160` / `4` | the PCM buffer |
| `TERN_PASSTHROUGH` | `ac3,eac3,truehd` | codecs passed through (`dts`, `dtshd` also known); others decoded to PCM |
| `TERN_AUDIO_LANG` | `any` | audio languages wanted, earliest first, comma-separated: ISO 639-2 (`ger` or `deu`) or 639-1 (`de`), any case; empty or `any`: no preference (the best format wins). The program assumes no language; a build presets one with the build option of the same name, as the image's default `player.audio_language` (docs/workflows/build.md, "Personal images"), which the Settings page changes; set here (a box's own `tern-shell.conf`), it fixes the setting |
| `TERN_SUBTITLES` | `off` | `off`: nothing shows, forced subtitles included; `forced`: only forced subtitles in the audio's language (a forced track, else a PGS or VobSub track's forced pictures); `on`: a full track in the earliest `TERN_SUB_LANG` language that has one, else the audio's |
| `TERN_SUB_LANG` | `any` | subtitle languages wanted with `on`, as `TERN_AUDIO_LANG`; empty or `any`: the audio's language |
| `TERN_ELD_CHECK` | `1` | `0` sends a codec the ELD doesn't list (decoded audio follows the ELD regardless) |
| `TERN_AUDIO_DRC` | `0` | `1` lets decoded AC-3 and E-AC-3 compress their dynamic range (FFmpeg's default, `drc_scale` 1); `0` opens them with `drc_scale` 0, the track as mastered |
| `TERN_AUDIO_PAUSE` | `auto` | `drop` always drops on pause instead of `snd_pcm_pause` |
| `TERN_AUDIO_KEEPALIVE` | `always` | `off`, `always`, or the most minutes one pause keeps the HDMI audio running on idle fill (1 to 600); off, `TERN_AUDIO_PAUSE` applies |
| `TERN_AUDIO_IDLE` | `pause` | the kept-alive idle fill for AC3, E-AC3 and DTS: IEC 61937 pause bursts, or `zeros` |
| `TERN_AUDIO_IDLE_TRUEHD` | `mat` | the same for TrueHD: empty MAT frames, `pause` for pause bursts, or `zeros` (the setting Idle signal for TrueHD; zeros were the default until 2026-12-14, then pause bursts) |
| `TERN_AUDIO_IDLE_PCM` | `noise` | the idle fill for decoded audio with keep-alive on (and the silence its sink makes up then, playing or not): low-level noise at -100 dBFS, or `zeros` (the setting Idle signal for PCM; zeros were the default until 2026-12-14) |
| `TERN_AUDIO_OFFSET_MS` | `0` | positive shows the video later (a receiver's audio delay) |
| `TERN_SYNC_WINDOW` / `TERN_SYNC_THRESHOLD_PCT` | `30` / `50` | the scheduler's averaging and correction threshold |
| `TERN_IDLE_VBLANK` | `sequence` | `recommit` re-commits the frame instead of `CRTC_QUEUE_SEQUENCE` |
| `TERN_FFMPEG_LOG` | `warning` | FFmpeg's log level (`quiet`, `error`, `warning`, `info`, `verbose`, `debug`); up to `warning` its lines are rate-limited (`fflog`), above it every line reaches the journal |
| `TERN_TRACE_FRAMES` | `0` | `1` logs every frame and commit |
| `TERN_CEC_DEVICE_TYPE` | `playback` | the CEC device type claimed: `playback` (logical address 4, 8 or 11) or `recording` (1, 2 or 9, as under Kodi); read by `tern-input`, logged in the "claiming a logical address" line |
| `TERN_CEC_ADAPTER` | `vc4-hdmi-0` | the CEC adapter, by its `CEC_ADAP_G_CAPS` name (HDMI0) |
| `TERN_CEC_VERSION` | `1.4` | the CEC version claimed (`2.0` also) |
| `TERN_TRACE_KEYS` | `0` | `1` names each key in the log (keyboard events, the remote's CEC messages); off, a key is logged by its kind only (`key pressed`, operands `xx`), since the keys in order spell out what is typed on screen, a secret's too: a debugging session only; read by `tern-input` |

## Read-only media

Tern never writes to a network share (CLAUDE.md, "Working rules"). The OS mounts shares
read-only; the program, too, opens media and folders for reading only, so it would not write
even to a share mounted read-write. State that belongs to a file (resume points, watched
marks, artwork, subtitles) is kept on the box, never next to the media.

- `tern_core::readonly` is the one way to touch media: `MediaFile::open` (`O_RDONLY |
  O_CLOEXEC | O_NOCTTY | O_NONBLOCK`, regular files only; no `Write`; no `O_NOATIME`, which
  fails with `EPERM` on files the process doesn't own), `read_dir`, `metadata` and
  `is_mount_point`. `tern_core::browse::list_dir` and `tern-media`'s `ff::Input::open` use it.
  Rust's `metadata`/`symlink_metadata` (`statx` without `AT_NO_AUTOMOUNT`) mount an autofs
  mount point they look at; `getdents` touches nothing. `DirEntry::file_type` answers from
  `d_type`, but `stat`s (so mounts) an entry whose kind the file system doesn't give
  (`DT_UNKNOWN`).
- FFmpeg opens nothing by path. The demuxer reads the `MediaFile`'s descriptor through its
  `fd` protocol (a dup sharing the read-only open file description), as custom I/O, so
  `avformat_open_input` opens no file (the path is passed only as the name to probe by);
  the protocol whitelist is `fd`, and the context's `io_open` refuses every other open a
  demuxer asks for (HLS/DASH segments, MOV external references, image sequences, a crafted
  playlist's URLs): csrc/ffshim.c, `tern_ff_open_input_fd`. Only the demuxers on Tern's
  list open (`tern-media`'s `formats::DEMUXERS`: the video containers and raw streams the
  browser lists, the subtitle files read beside the media; no files of sound alone (the user,
  2026-12-31: Tern plays no music), playlists, image sequences or MXF; the list is checked
  against the file's container only, so a video's sound plays whatever its codec): the shim probes the file itself and refuses a
  format outside the list before its demuxer reads anything (`AVERROR_DEMUXER_NOT_FOUND`,
  a `NotMedia` failure naming the format), and sets the list as the context's
  `format_whitelist` too. A subtitle file beside the
  media is read whole through `MediaFile` and demuxed from memory
  (`tern_ff_open_input_mem`, by a demuxer on the same list, `io_open` refused the same way). The `spdif` muxer writes to
  memory through a write callback and refuses `io_open` too.
- Subtitle files beside the media are found by listing the media's folder and the subtitle
  folders in it (`readonly::read_dir`) and opened with `MediaFile`; nothing is written or cached next to
  the media.
- Network shares: `/storage/network` is a local folder holding one automount point per share
  (`/storage/network/<name>`, also with one share), each mounted read-only by itself on
  first access (the units `tern-sources` writes from the media sources list, ADR-0014). Its listing (the "Network share" place) reads only the
  names (`getdents`) and lists every visible entry as a share without asking its kind (not
  even `file_type`, see above), so on any file system it mounts nothing and can't wait on a
  dead server; a stray file there would show as a share ("Not a directory" when entered);
  missing or empty, it is "Not set up". Entering a share
  mounts it: an open or `read_dir` that fails with `ENODEV` (systemd's answer to the kernel
  for a failed mount) or `EHOSTDOWN` (the automount unit stopped), `ENOENT` on the share
  itself (a catatonic autofs), or a listing that isn't mounted after all (same device as its
  parent), is "Not available (the share isn't mounted)"; other errors (`EIO`, `ETIMEDOUT`,
  `EHOSTUNREACH`) are "Not available: <the error>"; the lister's 10 s deadline is "Not
  available (no answer within 10 s)".
  The list stays usable, and the next entry tries again (`tern_core::browse`: `Place`,
  `list_in`, `listing_error`). The core says why as data, `ListError { place, kind }`: the
  place (the shares' folder, a share's, one inside a share, a local one) and the kind (the
  file system's `NoShares`, `NotFound`, `NotMounted`, `Unreachable`, `Permission`,
  `NotADirectory`, `Other`; the lister's `TimedOut`, `StillWaiting`, `Busy`, `NoThread`; the
  link's `Backlog`; `errno()` gives the system's number where there is one), no sentence; the
  text UI words it (`tern_text_ui::media`).
- NFS shares mount with the version the server offers, v4 or v3, never below v3 (the user,
  2026-12-12): the units carry no `vers=`, `mount.nfs` falls back from v4 to v3 only, and
  the kernel has no NFSv2 client (docs/workflows/build.md, "Test media"). Nothing in the
  program asks for a version.
- The guard: `core/tern-core/tests/no_writes.rs` scans the program's sources (comments,
  strings and test code left out) for file-system writes and fails `cargo test` on any not on
  its allow-list, exactly: the DRM, evdev and CEC device nodes (read-write by necessity), the
  read-only opener, the library's SQLite database (`tern-library`: the binding's opener and
  its read-write and create flags, and the store's one call, which refuses `/storage/network`
  by the path's text and its folder's real path and a database that is a link), the
  examples' PNG writer (`tern-text-ui` `snapshot::write_png`), the shim's two
  FFmpeg I/O contexts, and the settings store (`tern-core` `store.rs`, one entry per call: its
  directory, its temporary file, the rename; a fixed path on the box's card that refuses
  `/storage/network` and follows no symbolic link). A new writer that can't reach a share goes
  on the list with its reason; its limits are in the file's top comment.

## The library

`core/tern-library` ([ADR-0013](../decisions/0013-the-library.md), step 1: the library from
names alone), put to work by `tern-host`'s `library` (step 1b) and offered to a UI by
`tern_api::library` ("The API" above). Their top comments hold the details. Step 2 (TMDB:
matching, details, pictures) is under "Step 2" at the end of this section.

- `recognise`: pure rules from a path relative to its place to `Film { title, year, edition,
  part, ids }`, `Episode { show, year, season, episodes, title_hint, date, ids }` or `Unknown
  { name }`; the folder layout first (season folders, a film's own folder, part folders),
  then the name; ids in names (`[tmdbid-680]`, `{tmdb-680}`, `(tmdb-680)`, `[tmdb=680]`, imdb
  and tvdb alike); extras, samples, disc structures and NAS housekeeping kept out. No
  three-digit or absolute numbering is guessed. A list or track number leading a name (`1. `,
  `01 - `, `03) `: at most 3 digits, a separator, a space) is an index: a film's folder then
  names it (unless the file's own name carries a year), and in a season folder, or a show's
  folder in a place of shows, it is the episode's number; a title's own number stays (`10
  Cloverfield Way`, `3-Iron Gate`, `1898`). A place's kind (`Auto`, `Films`, `Shows`) is
  the per-place setting. `RULES` (2 since the index rule) versions the rules: files
  recognised by older ones are recognised again at the next scan.
- `store`: one SQLite file on the box, `/storage/.config/tern-shell/library.sqlite` (the
  host's to pass; beside the settings store), WAL, versioned schema with migrations
  (`places`, `files`, `recognised`, `user_state`), Tern's `application_id`, every statement
  prepared once. The user's state hangs on a file's row, which the scanner keeps through a
  rescan, a change of size or time, a move or rename within the place (matched by size and
  modified time), and a time missing; rows go only through `drop_missing`. Queries: in
  progress, recently added, films by title, shows with their episodes, the unrecognised.
- `scan`: walks a place through `tern_core::browse::list_in` and `readonly::metadata` (a
  `Source` trait; tests use a fake), compares with the store (unchanged files cost no write),
  writes in batches of 500 per transaction, cancellable; a place whose folder can't be
  listed changes nothing, and nothing below a folder that couldn't be listed is marked
  missing.
- `sqlite`: the binding module (the crate's only `unsafe`), the system's `libsqlite3` (the
  image's 3.54; the build script links it, and on a build machine without it the binding's
  stand-ins refuse to open and the tests that need a database skip). A connection moves
  between threads, so `open_writable` refuses one SQLite didn't open in its serialized mode.
- The scanner's rules beyond step 1 (step 1b): a folder reached twice (a link back up the
  tree) is listed once, by its device and inode; a listing cut short or failing part way
  marks its folder incomplete (nothing below it missing); a place's first scan dates files
  by their modified time until a whole, uncancelled scan marks the place scanned (schema
  v2); a move is paired by size and time, by name when several match, either way round; a
  file whose size changed in place loses its resume point (its watched mark stays); `sample`
  marks a sample only as a separate word of a file under 5 % of the folder's largest video
  (a folder named `sample` is kept out whole), so "The Sample Collector" is a film; a
  place's majority (films or episodes, after a whole scan) files its unrecognised files,
  unless the place's setting says outright (`auto`, `films`, `shows`); a place's root is
  kept normalised (`/x/` is `/x`).

`tern-host`'s `library` (step 1b): two threads, so the main loop never waits on the store or
a share.

- The worker (`library`) opens the store at `/storage/.config/tern-shell/library.sqlite`
  (its folder made through `tern_core::store::make_dir`, refused under the shares and through
  a link), then carries out the UI's library requests and the loop's records in order, from a
  bounded queue (64; past it `Busy`). Without a store, every request is answered
  `NoLibrary` and nothing is recorded; the program goes on.
- The scanner (`library-scan`, its own connection: WAL) finds the places in the core's
  roots: the SD card's videos, each share in the shares' folder (listed without mounting
  one; listing a share's folder mounts it), each USB drive. Each is scanned at start, at a
  UI's `Scan` (every place), and a day after its last scan; one that can't be listed (a
  share offline) again after 1, 2, 5, 15, 30, then every 60 minutes. In the first 3 minutes
  after the program's start (a boot: the shares come up about a minute after the program), a
  share that can't be listed yet, or a source whose folder isn't there yet, is looked at
  again every 10 s, quietly, and isn't counted or said offline; it is scanned once it lists.
  A place that can't be listed changes nothing in the store. While a file plays (or
  opens) the scan waits between folders and between batches. After each round the files
  missing for 30 days are dropped. Its counts go to the UI at most once a second while it
  runs, and the rows it changed are said changed.
- The loop keeps the files and resume points of the items it has told the UI of, so a
  `Play` opens at once (then seeks to the resume point less 5 s; the refusal of the `Open`
  is the `Play`'s); an item it hasn't seen in this run is looked up by the worker first, the
  session's playback requests meanwhile kept (16 at most) and carried out after it.
- An episode's marks (ADR-0022: the title sequence, the end credits, the episode that
  follows): as an episode opens from the library, the worker reads its show's times from
  IntroDB's data kept in `/storage/.cache/tern-shell/introdb/` (`tern_library::introdb`; the
  fetcher gets the whole export at most weekly, never while a file plays) and finds what
  follows (`Library::following`); `library::marks::Gathering` waits for that and for the
  session's `Media`, `tern_core::marks::find` decides, and `LibraryEvent::Marks` is said
  once. The next one's file is then known to the loop, so its `Play` opens at once.
- Where a file stopped (any file played, through the library or the browser): the recorder
  (`library::recorder`, a state machine over the session's events and the player's position
  as the loop reads it) records at a pause, at the session's end (the position read just
  before the stop or the next open, recorded as the next one begins), every 30 s of
  playback, and at the end (watched); a file is watched past 90 % (or, longer than 20
  minutes, in its last 3 minutes if that comes first), an episode also from its end credits
  on; a file shorter than 5 minutes has no
  resume point, and a position in the first minute takes one away only at a stop the user
  asked (a `Stop`, another file opened: a failure, the TV's policies or a pause there keep
  the one it had); a new resume point takes a watched mark away (watched again); nothing is
  recorded before the file has started or while the core's seek to the resume point is on
  its way. A file played from the browser that no scan has found yet is added to its place
  then (a file moved or renamed in its place since: its old row, as a scan pairs it). File
  ids are never used again (`AUTOINCREMENT`, schema 3). The program's end waits 5 s for the
  worker and 2 s for the scanner, then leaves one a share holds.

### Step 2: TMDB (details and pictures)

`tern-library` (ADR-0013 sections 2, 3, 5, 6, 7; no crate added):

- `tmdb::http`: HTTPS GET to `api.themoviedb.org` and `image.tmdb.org` only, behind a
  `Transport` trait (a fake in every test; never a real request there). HTTP/1.1 written and
  read in Rust (one request per connection, no compression, the body by its length, its
  chunks or the end, 8 MiB at most, 20 s for the whole exchange, the status and
  `Retry-After` read) over a TLS stream a `Connector` opens. Later steps added MDBList's
  host, OpenSubtitles' three and IntroDB's; the list is `HOSTS`. Redirects only over HTTPS and within
  one service's hosts (3 at most); a token or a key header only to the host it is for. A
  request's text for a log is `Request::redacted` (keys, a search's text and a film's
  fingerprint left out).
- `ff` (the Pi's build only, `cfg(tern_hw)`) with `csrc/ffpic.c`: the `Connector` through
  FFmpeg's `tls` protocol (OpenSSL in the image): `protocol_whitelist=tls,tcp`, `tls_verify=1`,
  the host name checked, `ca_file` `/run/libreelec/cacert.pem` (a parameter), `rw_timeout`
  and an interrupt callback on the exchange's deadline; and the pictures' `Decoder` (FFmpeg's
  `mjpeg`, `png`, `webp` from memory, `max_pixels` 8192², libswscale to straight RGBA at the
  size asked). A build without FFmpeg (this machine's) has neither: the library asks nothing
  of TMDB and decodes nothing.
- `tmdb::api`: the key by its shape (32 hex digits: v3 `api_key`; else a v4 bearer token);
  the requests (search by title and `primary_release_year`/`first_air_date_year`, then without
  the year; `/find` by an IMDb id; a film's details with
  `append_to_response=release_dates,credits,images,external_ids`, a show's with
  `content_ratings,credits,images,external_ids`, both with `include_image_language=<lang>,en,null`;
  a season); the answers read through `tern_core::json` into the store's records: the cast
  (10, billing order) and directors (a show's creators), the pictures (the language, then
  English, then without text, the best voted; fetched at w342 poster, w500 logo, w300 still,
  and the backdrop at `library.backdrop_size`'s: `w1280`, `w1920` (default), `w3840_and_h2160_bestv2`
  or `original`, the two undocumented ones falling back to `original` where the image server
  answers `400`), the certification for the language's country (else the US; a film's
  theatrical release first). Only a parsed title or show name, a year, an id, the language and
  the adult switch leave the box: never a path or a file's name (tested on the requests).
- `tmdb::matcher`: titles compared normalised (case, accents, punctuation, `&`, a leading
  article); the title (or original title) and year, unless one of that title a year off is at
  least 10 times as popular (`FAR_AHEAD`; the search of the year alone leaves it out, so an
  answer less popular than `WELL_KNOWN` is looked at beside a search without the year); else a
  year off; else, without a year, the
  title; else the top result only if its title holds the name's (or the other way), its year
  within one, and it is the only result or 3× as popular as the next. Otherwise unmatched:
  never a guess. An id TMDB has no title under any more is matched by the name.
- `arr::rematch`: at each reading of an instance's title list (`library-told`, ADR-0016), a
  file matched by its name to another title than the one Radarr (or Sonarr, when it gives a
  TMDB id) keeps its folder under is recognised again with the instance's id, kept as an
  import's hint is, and matched by it in the round that follows. Only a file the instance
  names itself, or one named as its folder is (a year apart at most), with the files matched
  as one with it; never one with an id in its name. **Not a show whose name or folder gives a
  year and finds a title that began in that very year:** TheTVDB, which Sonarr goes by, keeps a
  show and its revival as one where TMDB has two, so Sonarr's TMDB id may be the other one's;
  files that took such an id go back at the next reading. Marks and resume points stay; a
  poster or backdrop picked stays with the old title.
- `tmdb::fetch`: a round: the pictures a UI asked for, the groups to match, the seasons new
  episodes need, then the matched titles' posters, backdrops and logos (stills only when
  asked); with at most `FEW_NEW` (10) groups never tried (new arrivals, not a first scan) a
  new title's poster, backdrop, logo and ratings come right after its match; paced at one request per 250 ms; a `429` waits its `Retry-After` (else 10 s,
  doubling, 5 tries); a 5xx or a network failure ends the round (`Offline`); a `401` is a bad
  key; while a file plays it waits before each request.
- `store` (schema 4): `groups` (what is matched as one: a film's files, a show's episodes; keyed
  by a TMDB or IMDb id in the name, else the title and year; the migration groups what step 1
  recognised by the same key in SQL), `titles`, `seasons`, `episodes`, `people`, `credits`,
  `pictures` (TMDB's path and size, the cache's file, bytes, last use, failures, wanted). A
  group never tried is matched first; an unmatched one is tried again after 7 days; a matched
  one is fetched again after 150 days (TMDB's 6-month rule) or when the language changes, a
  season still airing (an episode to come, or out in the last 14 days) daily.
- **A show waiting for its next episode** (`rows::continue_row`, `Item::awaited`): TV's
  Continue keeps a show whose episodes on the box are watched while its season's next has a
  day to come, or had one up to 7 days ago; never for a new season's first. The day is
  TMDB's (where the show is from); the time is Sonarr's when it has one within 2 days of it
  (`air_times`, schema 18, ADR-0016).
- A logo TMDB has as `.svg` is asked as the `.png` its image server makes of it.
- `pictures`: the cache at `/storage/.cache/tern-shell/pictures` (a parameter): files named by
  FNV-1a of the TMDB path and size (`ab/ab…`), written through `tern_core::store::save_bytes`
  and removed through `tern_core::store::remove` (both refuse the shares), read through
  `readonly::MediaFile`; the format from the first bytes (JPEG, PNG, WebP); held under
  `library.picture_cache_mb` (2 GB by default) by dropping the least recently used, those of
  the titles there and the collections shown last, their posters, backdrops and logos only for
  what these alone take past the limit (`evict_pictures`). One of theirs dropped is fetched
  again by itself, any other only when asked.

`tern-host`'s `library` adds three threads, each on its own connection:

- `library-tmdb` (`fetcher`): rounds once the store is open, after each scan, when the
  library's settings change (a change ends the round under way between two requests), and at
  the latest a day after the last. A round goes through the whole library without a UI
  asking: the pictures a UI asked for first, then each group to match followed by its
  title's poster, the seasons, then the other posters, backdrops and logos; a request starts
  at most every 250 ms (from the last one's start: a slow answer isn't waited for twice).
  TMDB unreachable: tried again after `FETCH_RETRY` (2, 4, 8, 15, 30 s, then 1, 2, 5, 15, 30,
  60 min: the network comes up after the program at boot); a share listed by a scan (its
  mount worked), new settings, or a round that had an answer before failing start the waits
  again, the first two with a round at once. Its news go to the loop as they come:
  `ItemChanged` for each item of a group matched or not (and the show's item),
  `PictureReady`, and `Matching { progress: MatchProgress { activity, films, shows,
  pictures, pictures_to_fetch } }` (counts; `MatchActivity::Running`, `Done`, `NoKey`,
  `KeyRefused`, `Offline { retry_in }`) at most once a second while a round runs and at its
  end. The journal gets counts only, never a title: a line a minute while a round runs and at
  the end of one that matched or failed ("library: TMDB: films … matched, … unmatched, … to
  do of …; shows …; pictures … cached, … to fetch; … requests, … failed this round; next
  round …"). No key: nothing asked, said once in the log.
- `library-pictures` (`pictures`): the UI's `Picture` requests from a bounded queue (32; past
  it `Busy`): a cached picture read and decoded at the size asked, premultiplied, answered
  `Picture { image: Ok(Image) }`; one not cached yet `NotYet(Picture)` (marked wanted, the TMDB
  thread woken, `PictureReady` follows); unknown or failed 3 times `NoPicture`. Answered
  before anything is written: what is wanted, gone or bad goes to the store once no request
  waits, a picture's use (at most once a day) once nothing was asked for 10 s.
- `library-warm` (`warm`): the kept pictures of the titles there and the collections shown read
  through once, into a buffer thrown away, so that the kernel has them in memory and
  `library-pictures` seldom waits on the card: posters, backdrops, logos, then the rest; at
  most a quarter of `MemAvailable` and 512 MB. At the start and again 5 s after each file
  played; not while one plays, nor while a UI waits for a picture. A journal line a pass, in
  counts.
- The worker answers `All { kind: Shows }` with one item per show (`Title::Show`, its id
  `1 << 62 | group`, never a file's) then the shelf's unrecognised files; `Episodes { show }`
  the seasons and their episodes; `Details { item }` the item as it is. A show's item plays
  its next episode (the one in progress, else the first not watched, else the first) and its
  marks apply to every episode. `Sort::Runtime` sorts by length.
- Films' versions and collections (ADR-0018; schema step 16: `titles.collection`,
  `collections`): `tern-library`'s `versions` (labels and order from file names) and
  `store::films` fold the films' rows, list and a search's library half: each film once as its
  version played last (else the first), with its versions when it has two or more; a
  collection with two or more films on the box in their place (an item `1 << 61 | collection`,
  never a file's or a show's), at its first film's place in the order, at its own name by
  title; the films in progress stay films. `Details` of an entry answers its films in release
  order; its `Play` is looked up each time (`collection_pick`). The TMDB thread asks a shown
  collection's `/collection/{id}` and its images after the seasons (`News::Collection`: every
  row and the list of films said changed, as after a version played first or a film matched
  into a version or a shown collection). After each of its rounds it reads the length of
  every version of a film with two or more not read yet (`tern-host`'s `library::runtimes`:
  the file's probe, one file at a time at nice 19, in the queue a UI's `FileInfo` waits in;
  schema step 17: `runtimes`, each length kept with the file's size and time), stepping back
  while a file plays or a round would start (woken by either while it waits for an answer, the
  probe left to end), and going on once the file stops.
- The settings: `library.tmdb_key`, `library.mdblist_key` and `library.opensubtitles_key`
  (a `Secret`: a UI sees only whether it is set and its last 4 characters, from 12 characters
  on; never logged, never in `describe`; `library.opensubtitles_password` shows nothing but
  that it is set, and `library.opensubtitles_user` is in no journal), their starting values from `/usr/share/tern-shell/keys.conf` (os-dev writes it
  at build time) under the user's store; `library.language` (`en-US`), `library.adult` (off),
  `library.backdrop_size` (`1080p`; a change moves every title's backdrop to the new size, kept
  in the store's `state` table, and fetches them again, a pick kept), `library.picture_cache_mb`
  (2048), `explore.top_rated_by` (`imdb`, `rt_critics`, `rt_audience`) and
  `ui.ratings.icons` (`colour`, `mono`; a UI's look).

Step 3 (MDBList's ratings, Explore's lists; ADR-0013 section 9; no crate added) runs on
`library-tmdb` too. `tern-library`'s `mdblist` (requests and tolerant readers), `explore`
(lists, windows, vote floors), `store::ratings` (schema step 9: `ratings`, `explore_lists`,
`explore_items`; MDBList's daily count in `state`) and `tmdb::fetch`'s `ratings` and `explore`
parts: the matched titles' ratings after TMDB's work in each round, a few new titles' right
after their pictures (batches of 200, 250 requests a UTC day at most, 6-day refresh, 7-day
drop), Explore's lists and a film's details
when a UI waits for them (taken first, as artwork). The worker answers `Explore` at once from
the store and queues the fetch; the TMDB thread says `ExploreChanged` (or why it failed) and
answers `ExploreDetails`; `RatingsChanged { kind }` with the kind's rows after each batch; a
change of `explore.top_rated_by` is `ExploreChanged` for each window. The text UI's library
menu has an "Explore" page; items' details show their ratings in words.

## Subtitles found online

ADR-0021; the UI's side is `tern_api::subtitles` (the table above). Nothing is asked of the
provider (OpenSubtitles) until a UI sends a `Find`, and an `Offer` asks it nothing either. No
crate added, no `unsafe`.

- **`tern-library`'s `subtitles`** has no thread and knows no UI: `hash` (the film's
  fingerprint: its size and its first and last 64 KiB), `api` (requests and tolerant readers),
  `lang` (the provider's codes for our languages), `release` and `rank` (which one fits best),
  `srt`, `check` (is it this film's, and in time), `keep` (the files on the box) and `find`,
  one search from start to end behind two traits, the `Transport` and the `World` (steps, the
  clock, whether it is over, the film's own cue times).
- **What is sent:** the fingerprint, the TMDB id with season and episode (a title and year
  only without an id), the language, forced or not. Never a file's name or path.
- **At most two downloads a search**, the second only when the first doesn't fit or can't be
  told to. The same language again gives the next best, never one tried before
  (a list in the film's folder).
- **The check** compares cue starts with the film's own full track when its index gives them
  cheaply (`tern_core::cuetimes`), and shifts or stretches (23.976, 24, 25 fps) only on strong
  agreement; without a track to compare with it has only the film's length, and says so
  (`Timing::NotCompared`).
- **Kept** in `/storage/.cache/tern-shell/subtitles/<film>/` (`tern_core::kept`: the film by its
  size and time, as resume points are kept), 32 MiB in all, the film longest unused out first,
  each file written whole and then named. The player lists them at the next open.
- **`tern-host`'s `subtitles`:** the thread `subtitles-online` (nice 19, its own read-only
  handle on the film, the newest search only) and the loop's side, which tells each `Find`'s
  end once. A cancel, another `Find` and the session's end are told at once; the thread stops
  at its next step. A subtitle got goes to `PlayerControl::add_subtitle`; the track's events
  come before `Found`.
- **The account** is logged into only before a download, its token kept in memory; refused, the
  search goes on without it and `Offer` says so until it changes.

## Backups

ADR-0023; the UI's side is `tern_api::backup`, whose top comment is the contract. No crate
added, no `unsafe`.

- **Where:** `/storage/.config/tern-shell/backups/tern-backup-<when made, in seconds since
  1970>.txt`, the folder `0700` and the files `0600`: they hold keys, passwords and WireGuard's
  private key. Text, tab-separated (`tern-host`'s `backup/format.rs` describes it): a format
  version, then five parts, each between two marks of its own with its own CRC-32, so that wrong
  data from the card costs the part it is in. About 0.5 MB for 1500 files.
- **What is in one:** the marks of every file, those not watched too, with what tells the title
  (path, size, TMDB's id, season and episode or date, name and year), and the marks that wait;
  the settings but `setup.done` and `cache.*`, only lines this version uses; `tern-sources.conf`
  and `tern-sources.secrets` as they are; WireGuard's config (read from the file `tern-wireguard` keeps: the helper shows it to
  nobody) and whether it was on; the artwork picked, the dates added, the folders' kinds and the
  titles asked for. Nothing that is fetched again, nothing of SSH's.
- **When:** the newest is 7 days old or there is none, no file plays, no scan runs and the clock
  is set: not before 2026, and not before the last thing the library did or the newest backup
  (a clock behind them is believed once timesyncd says it is set, or after an hour). The
  database's check comes first. Written, read back from the card past the page cache and only then
  named (`tern_core::store::save_checked`); then the oldest go, down to two. One that can't be
  made (`Held`) changes nothing and is tried again an hour later. `Make` makes one at once by the
  same path, whatever the newest's age; refused `Busy` by the loop while a file is open or another
  request of the kind, a repair or the end is under way (never made after another: two in a row
  would push the older one out), `Scanning`, `NoClock` or `Held` by the thread. It holds the sleep
  with the TV back (`Hold::Backup`).
- **Which is the newest** goes by the names; one from the future was made while the clock was
  wrong and is placed by the number each file has inside.
- **A restore** goes part by part, each whole or as it was: the marks in one transaction, the
  library's choices in one, the settings and the sources by their keepers on the loop, WireGuard by
  `tern-wireguard`. `tern-library`'s `store/backup.rs` has one plan of the marks that both
  `Look` and `Restore` go by. A title is found by its file's path, else by TMDB's id, else by its
  name and year; several versions of a film each keep their own.
- **What waits:** marks and choices of files that aren't there stay in the tables `waiting_marks`
  and `waiting_choices` (step 20), and are put on a file when a scan finds it, or when its group
  is matched, unless it has marks of its own by then. A source removed by a restore leaves what
  its files had there too.

**Copying them off the box** (they are on its own card, no help when that fails whole): switch SSH
on in Settings, then from a PC

```
scp -r root@<the box>:/storage/.config/tern-shell/backups .
```

and keep the copy as you would a password. **Onto a new box:** set it up, copy the files into the
same folder (made if it isn't there), and restore from Settings, System, Backup, with no restart: the
folder is read at each look. All of them are listed until the box makes a backup of its own,
which leaves the newest two; it makes none while nothing is marked in its library. Restore the
sources first or together with the rest: marks whose files the box doesn't have yet wait for
the scan that finds them, also when the shares' folders have other names (then by title).

## Rules

- `unsafe` only in each crate's binding modules (the ones that wrap a C library or system
  calls, named as such in the crate's top comment), behind safe wrappers, each block with
  a `// SAFETY:` comment.
- Bounded queues between threads; nothing blocks the display or audio thread.
- Milestone 0 choices, open to change after the first tests on the Pi: video on the primary
  plane, the UI on an overlay plane above it; audio is the master clock, video corrects by
  dropping or repeating a frame; FFmpeg's `spdif` muxer packs the audio, FFmpeg's decoders
  and libswresample make LPCM of what can't pass; the CEC device type
  is "playback" (the user, 2026-12-12; "recording", what the box claimed under Kodi, stays
  selectable). The logical address moves with it (1 to 4, or 8 or 11 with other players on
  the bus), and `tern-cec-wake` writes each new one into the bootloader's wake settings.
- Private values (share addresses) never appear in the source; test media comes from the
  three directories [build.md](../workflows/build.md) names.
