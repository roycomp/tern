// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The playback settings, as the player and the display take them. Each has the brief's
//! best value as its default (docs/logs/2026-12-12-m0-playback-recipe.md); the table is in
//! docs/tern-shell/architecture.md. Read here from the environment (`TERN_*`, test overrides:
//! `TERN_SETTLE_MS=4000 tern-shell --play f.mkv`, or `/storage/.config/tern-shell.conf`);
//! the settings a person sets (the store, the image's defaults, the TV's detection) are laid
//! over them by `tern_core::prefs`, which leaves alone every one a variable sets.

use std::path::PathBuf;
use std::time::Duration;

pub use crate::iec61937::IdleFill;
use crate::language;
use crate::mode::ModeKey;
pub use crate::noise::PcmIdle;
use crate::subtitle::SubtitleMode;

/// Which plane shows the video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoPlane {
    /// The CRTC's primary plane (zpos 0 on vc4, nothing can go below it), the UI on an overlay.
    Primary,
    /// An overlay plane, in case the primary can't take the decoder's format.
    Overlay,
}

/// Whether HDR content switches the TV into HDR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrPolicy {
    /// When the sink's EDID lists the EOTF and static metadata type 1.
    Auto,
    /// Whatever the EDID says.
    Force,
    /// Never: HDR content goes out as SDR signalling.
    Off,
}

/// How a seek resets the decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekMode {
    /// Free the codec context and open a new one (rpi-ffmpeg's flush is reported broken).
    Reopen,
    /// `avcodec_flush_buffers`.
    Flush,
}

/// Which decoder a video stream gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoDecoder {
    /// HEVC in hardware (software when the hardware refuses its format or profile), every
    /// other codec in software.
    Auto,
    /// Every codec in software, HEVC too (a test of the software path).
    Software,
}

/// How audio pauses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioPause {
    /// `snd_pcm_pause` where the device can pause, else drop and refill.
    Auto,
    /// Always drop and refill.
    Drop,
}

/// Whether the HDMI audio keeps running, fed with idle in the stream's own format, while a
/// file is paused or seeks (`TERN_AUDIO_KEEPALIVE`): the sound system then never loses the
/// stream and the sound comes back with the picture. Stop, the file's end, the session's end
/// and the TV's standby close it as before; so does a limit in minutes while paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepAlive {
    /// The PCM stops at a pause (or pauses in the hardware) and restarts cold.
    Off,
    /// Kept alive, at most this many minutes in one pause.
    Minutes(u32),
    /// Kept alive however long a pause lasts: no limit (the default).
    Always,
}

impl KeepAlive {
    pub const DEFAULT: KeepAlive = KeepAlive::Always;

    pub fn is_on(self) -> bool {
        self != KeepAlive::Off
    }

    /// How long one pause keeps it alive; `None`: as long as it lasts.
    pub fn limit(self) -> Option<Duration> {
        match self {
            KeepAlive::Off => Some(Duration::ZERO),
            KeepAlive::Minutes(m) => Some(Duration::from_secs(u64::from(m) * 60)),
            KeepAlive::Always => None,
        }
    }

    /// `off`, `always`, or minutes (1 to 600).
    pub fn parse(v: &str) -> Option<KeepAlive> {
        match v.trim().to_ascii_lowercase().as_str() {
            "off" | "0" => Some(KeepAlive::Off),
            "always" => Some(KeepAlive::Always),
            n => n
                .parse::<u32>()
                .ok()
                .filter(|m| (1..=600).contains(m))
                .map(KeepAlive::Minutes),
        }
    }

    pub fn name(self) -> String {
        match self {
            KeepAlive::Off => "off".into(),
            KeepAlive::Minutes(m) => format!("{m} min"),
            KeepAlive::Always => "always".into(),
        }
    }
}

/// What the presenter does on a refresh without a new frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleVblank {
    /// Ask for a vblank event (`DRM_IOCTL_CRTC_QUEUE_SEQUENCE`).
    Sequence,
    /// Commit the same framebuffer again.
    Recommit,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub drm_device: Option<PathBuf>,
    pub connector: String,
    pub video_plane: VideoPlane,
    pub ui_size: (u32, u32),
    /// The UI mode the settings ask for (`prefs::Prefs::ui_mode`; no variable sets it): the
    /// display takes it at open. `None`: the mode the screen is in at open, the TV's
    /// preferred mode at a new connection.
    pub ui_mode: Option<ModeKey>,
    pub mode_switch: bool,
    pub mode_max_multiple: u32,
    pub mode_other_size: bool,
    pub mode_tolerance_ppm: u32,
    /// The mode takes the smallest of 720p, 1080p, 2160p (4096x2160 for content wider than
    /// 3840) that covers the video, when the sink has it at the right rate.
    pub match_resolution: bool,
    pub settle: Duration,
    /// While the connector has no EDID (the TV off or in standby, keeping its hot-plug line
    /// up), how often to look for one; zero: never (only hot-plug events).
    pub edid_recheck: Duration,
    pub hdr: HdrPolicy,
    /// HDR10 and HLG content may switch the output to HDR (as `hdr` allows); off, that
    /// content goes out as SDR (the settings' HDR10 and HLG output switches).
    pub hdr10_output: bool,
    pub hlg_output: bool,
    /// Modes the settings switched off: the mode choice never takes them
    /// (`tern_core::mode::ModePolicy::excluded`).
    pub modes_off: Vec<ModeKey>,
    pub hdr_colorspace: String,
    pub sdr_colorspace: String,
    pub hdr_max_bpc: u8,
    pub sdr_max_bpc: u8,
    pub decode_threads: u32,
    pub frame_queue: usize,
    pub extra_hw_frames: u32,
    pub hw_device: Option<String>,
    pub seek: SeekMode,
    pub show_corrupt: bool,
    /// Hardware where there is some (HEVC), or software for everything.
    pub video_decoder: VideoDecoder,
    /// A software decoder's threads (`thread_count`; frame and slice threads, dav1d's own).
    pub soft_threads: u32,
    /// Interlaced frames from a software decoder go through `bwdif` at field rate; off, they
    /// are shown woven.
    pub deinterlace: bool,
    /// The DMA heap software frames are copied into first (then `system`, `linux,cma`).
    pub dma_heap: String,
    /// A software decoder that falls behind the clock drops late frames and, while it
    /// stays behind, skips work (`skip_loop_filter`, then `skip_frame`, then key frames
    /// only).
    pub catch_up: bool,
    pub alsa_device: String,
    pub alsa_card: String,
    pub audio_buffer: Duration,
    pub audio_periods: u32,
    /// The formats passed through as bitstreams (`TERN_PASSTHROUGH`); a track in another
    /// format is decoded and sent as LPCM (`tern_core::audio`).
    pub passthrough: Vec<String>,
    /// The audio languages wanted, earliest first, as ISO 639-2/T codes
    /// (`tern_core::language`); empty: no preference.
    pub audio_languages: Vec<String>,
    /// What subtitles show (`TERN_SUBTITLES`: off, forced, on; `tern_core::subtitle`).
    pub subtitle_mode: SubtitleMode,
    /// The subtitle languages wanted with the mode on, earliest first (`TERN_SUB_LANG`, as
    /// `audio_languages`); empty: the audio's language.
    pub subtitle_languages: Vec<String>,
    /// Passthrough only of what the sink's ELD lists (`TERN_ELD_CHECK`). Decoded audio is
    /// laid out from the ELD whatever this says: the kernel refuses a layout it doesn't fit.
    pub eld_check: bool,
    /// Dynamic range compression in the decoders that apply it by default (AC-3, E-AC-3;
    /// `TERN_AUDIO_DRC`, a test variable): off, the track as mastered.
    pub audio_drc: bool,
    /// How far a chapter step goes in a file with fewer than two chapters (the setting
    /// `player.skip_without_chapters`).
    pub step_without_chapters: Duration,
    pub audio_pause: AudioPause,
    /// The HDMI audio kept running through pauses and seeks (`KeepAlive`); off, `audio_pause`
    /// says what a pause does.
    pub audio_keep_alive: KeepAlive,
    /// What a kept-alive AC3, E-AC3 or DTS stream carries meanwhile (`TERN_AUDIO_IDLE`).
    pub audio_idle: IdleFill,
    /// What a kept-alive TrueHD (MAT, HBR) stream carries meanwhile (the setting Idle signal
    /// for TrueHD, `audio.idle_truehd`; `TERN_AUDIO_IDLE_TRUEHD`): empty MAT frames (`mat`,
    /// the MAT carrier kept running with no audio in it) by default, since on the Pi
    /// (2026-12-14) the sound came late after each resume and skip both with zeros (about a
    /// second; the sound system seems to take them for the stream's end) and with pause
    /// bursts (the default between); zeros, what other players send at HBR, or pause bursts
    /// to compare on a receiver.
    pub audio_idle_truehd: IdleFill,
    /// What decoded audio (LPCM) idles on with keep-alive set on, and the silence its sink
    /// makes up then, playing or not (a lead-in, a gap's fill, the decoder's priming) (the
    /// setting Idle signal for PCM, `audio.idle_pcm`; `TERN_AUDIO_IDLE_PCM`): low-level
    /// noise at -100 dBFS (`tern_core::noise`) by default, what the user's sound system had
    /// before and they asked for (2026-12-14), or zeros. Off keep-alive, zeros.
    pub audio_idle_pcm: PcmIdle,
    /// How frosted a UI's glass is, in percent (the setting Frosted glass,
    /// `ui.glass_frost`; `TERN_UI_GLASS_FROST`): 0 almost clear, 100 the most frosted, 30 by
    /// default. A look for the front ends that draw glass; the core and the player don't use
    /// it.
    pub ui_glass_frost: u8,
    /// Whether a UI's glass blurs what is behind it (the setting Background blur,
    /// `ui.glass_blur`; `TERN_UI_GLASS_BLUR`): on by default; off, glass is drawn with no blur
    /// of what is behind it. A look for the front ends that draw glass.
    pub ui_glass_blur: bool,
    /// Whether a UI draws its debug overlay (the setting Debug overlay, `ui.debug_overlay`;
    /// `TERN_UI_DEBUG_OVERLAY`): off by default. The front end decides what it shows.
    pub ui_debug_overlay: bool,
    pub audio_offset_us: i64,
    pub sync_window: usize,
    pub sync_threshold_pct: u32,
    pub idle_vblank: IdleVblank,
    pub ffmpeg_log: String,
    pub trace_frames: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            drm_device: None,
            connector: "HDMI-A-1".into(),
            video_plane: VideoPlane::Primary,
            ui_size: (1920, 1080),
            ui_mode: None,
            mode_switch: true,
            mode_max_multiple: 4,
            mode_other_size: true,
            mode_tolerance_ppm: 500,
            match_resolution: true,
            settle: Duration::from_millis(2000),
            edid_recheck: Duration::from_millis(5000),
            hdr: HdrPolicy::Auto,
            hdr10_output: true,
            hlg_output: true,
            modes_off: Vec::new(),
            hdr_colorspace: "BT2020_RGB".into(),
            sdr_colorspace: "Default".into(),
            hdr_max_bpc: 12,
            sdr_max_bpc: 8,
            decode_threads: 3,
            frame_queue: 4,
            extra_hw_frames: 6,
            hw_device: None,
            seek: SeekMode::Reopen,
            show_corrupt: true,
            video_decoder: VideoDecoder::Auto,
            soft_threads: 4,
            deinterlace: true,
            dma_heap: "system".into(),
            catch_up: true,
            alsa_device: "hdmi:CARD=vc4hdmi0,DEV=0".into(),
            alsa_card: "vc4hdmi0".into(),
            audio_buffer: Duration::from_millis(160),
            audio_periods: 4,
            passthrough: vec!["ac3".into(), "eac3".into(), "truehd".into()],
            audio_languages: Vec::new(),
            subtitle_mode: SubtitleMode::Off,
            subtitle_languages: Vec::new(),
            eld_check: true,
            audio_drc: false,
            step_without_chapters: crate::chapters::DEFAULT_STEP_WITHOUT,
            audio_pause: AudioPause::Auto,
            audio_keep_alive: KeepAlive::DEFAULT,
            audio_idle: IdleFill::PauseBursts,
            audio_idle_truehd: IdleFill::EmptyMat,
            audio_idle_pcm: PcmIdle::Noise,
            ui_glass_frost: 30,
            ui_glass_blur: true,
            ui_debug_overlay: false,
            audio_offset_us: 0,
            sync_window: 30,
            sync_threshold_pct: 50,
            idle_vblank: IdleVblank::Sequence,
            ffmpeg_log: "warning".into(),
            trace_frames: false,
        }
    }
}

/// Every variable [`Settings::from_lookup`] reads, for the log and the docs.
pub const VARIABLES: [&str; 51] = [
    "TERN_DRM_DEVICE",
    "TERN_CONNECTOR",
    "TERN_VIDEO_PLANE",
    "TERN_UI_SIZE",
    "TERN_MODE_SWITCH",
    "TERN_MODE_MAX_MULTIPLE",
    "TERN_MODE_OTHER_SIZE",
    "TERN_MODE_TOLERANCE_PPM",
    "TERN_MATCH_RESOLUTION",
    "TERN_SETTLE_MS",
    "TERN_EDID_RECHECK_MS",
    "TERN_HDR",
    "TERN_HDR_COLORSPACE",
    "TERN_SDR_COLORSPACE",
    "TERN_HDR_MAX_BPC",
    "TERN_SDR_MAX_BPC",
    "TERN_DECODE_THREADS",
    "TERN_FRAME_QUEUE",
    "TERN_EXTRA_HW_FRAMES",
    "TERN_HW_DEVICE",
    "TERN_SEEK",
    "TERN_SHOW_CORRUPT",
    "TERN_VIDEO_DECODER",
    "TERN_SOFT_THREADS",
    "TERN_DEINTERLACE",
    "TERN_DMA_HEAP",
    "TERN_CATCH_UP",
    "TERN_ALSA_DEVICE",
    "TERN_ALSA_CARD",
    "TERN_AUDIO_BUFFER_MS",
    "TERN_AUDIO_PERIODS",
    "TERN_PASSTHROUGH",
    "TERN_AUDIO_LANG",
    "TERN_SUBTITLES",
    "TERN_SUB_LANG",
    "TERN_ELD_CHECK",
    "TERN_AUDIO_DRC",
    "TERN_AUDIO_PAUSE",
    "TERN_AUDIO_KEEPALIVE",
    "TERN_AUDIO_IDLE",
    "TERN_AUDIO_IDLE_TRUEHD",
    "TERN_AUDIO_IDLE_PCM",
    "TERN_UI_GLASS_FROST",
    "TERN_UI_GLASS_BLUR",
    "TERN_UI_DEBUG_OVERLAY",
    "TERN_AUDIO_OFFSET_MS",
    "TERN_SYNC_WINDOW",
    "TERN_SYNC_THRESHOLD_PCT",
    "TERN_IDLE_VBLANK",
    "TERN_FFMPEG_LOG",
    "TERN_TRACE_FRAMES",
];

struct Reader<'a, F: Fn(&str) -> Option<String>> {
    get: &'a F,
    warnings: Vec<String>,
}

impl<F: Fn(&str) -> Option<String>> Reader<'_, F> {
    fn raw(&self, name: &str) -> Option<String> {
        (self.get)(name)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }

    fn string(&mut self, name: &str, into: &mut String) {
        if let Some(v) = self.raw(name) {
            *into = v;
        }
    }

    fn number<T: std::str::FromStr + PartialOrd + Copy>(
        &mut self,
        name: &str,
        into: &mut T,
        min: T,
        max: T,
    ) {
        if let Some(v) = self.raw(name) {
            match v.parse::<T>() {
                Ok(n) if n >= min && n <= max => *into = n,
                _ => self.warnings.push(format!(
                    "{name}={v}: not a number in range, kept the default"
                )),
            }
        }
    }

    fn flag(&mut self, name: &str, into: &mut bool) {
        if let Some(v) = self.raw(name) {
            match v.to_ascii_lowercase().as_str() {
                "1" | "yes" | "on" | "true" => *into = true,
                "0" | "no" | "off" | "false" => *into = false,
                _ => self
                    .warnings
                    .push(format!("{name}={v}: not 0 or 1, kept the default")),
            }
        }
    }

    fn choice<T: Copy>(&mut self, name: &str, into: &mut T, options: &[(&str, T)]) {
        if let Some(v) = self.raw(name) {
            let lower = v.to_ascii_lowercase();
            match options.iter().find(|(n, _)| *n == lower) {
                Some((_, t)) => *into = *t,
                None => {
                    let names: Vec<&str> = options.iter().map(|(n, _)| *n).collect();
                    self.warnings.push(format!(
                        "{name}={v}: not one of {}, kept the default",
                        names.join(", ")
                    ));
                }
            }
        }
    }
}

impl Settings {
    /// Reads the settings from the process environment. Returns warnings for values that
    /// didn't parse (the default is kept), for the log.
    pub fn from_env() -> (Settings, Vec<String>) {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads the settings through `get` (the environment, or a map in tests).
    pub fn from_lookup<F: Fn(&str) -> Option<String>>(get: F) -> (Settings, Vec<String>) {
        let mut s = Settings::default();
        let mut r = Reader {
            get: &get,
            warnings: Vec::new(),
        };
        if let Some(v) = r.raw("TERN_DRM_DEVICE") {
            s.drm_device = Some(PathBuf::from(v));
        }
        r.string("TERN_CONNECTOR", &mut s.connector);
        r.choice(
            "TERN_VIDEO_PLANE",
            &mut s.video_plane,
            &[
                ("primary", VideoPlane::Primary),
                ("overlay", VideoPlane::Overlay),
            ],
        );
        if let Some(v) = r.raw("TERN_UI_SIZE") {
            let parsed = v
                .split_once('x')
                .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
                .filter(|&(w, h)| (64..=8192).contains(&w) && (64..=8192).contains(&h));
            match parsed {
                Some(size) => s.ui_size = size,
                None => r
                    .warnings
                    .push(format!("TERN_UI_SIZE={v}: not WxH, kept the default")),
            }
        }
        r.flag("TERN_MODE_SWITCH", &mut s.mode_switch);
        r.number("TERN_MODE_MAX_MULTIPLE", &mut s.mode_max_multiple, 1, 8);
        r.flag("TERN_MODE_OTHER_SIZE", &mut s.mode_other_size);
        r.number(
            "TERN_MODE_TOLERANCE_PPM",
            &mut s.mode_tolerance_ppm,
            1,
            5000,
        );
        r.flag("TERN_MATCH_RESOLUTION", &mut s.match_resolution);
        let mut settle_ms = s.settle.as_millis() as u64;
        r.number("TERN_SETTLE_MS", &mut settle_ms, 0, 30_000);
        s.settle = Duration::from_millis(settle_ms);
        let mut recheck_ms = s.edid_recheck.as_millis() as u64;
        r.number("TERN_EDID_RECHECK_MS", &mut recheck_ms, 0, 600_000);
        s.edid_recheck = Duration::from_millis(recheck_ms);
        r.choice(
            "TERN_HDR",
            &mut s.hdr,
            &[
                ("auto", HdrPolicy::Auto),
                ("force", HdrPolicy::Force),
                ("off", HdrPolicy::Off),
            ],
        );
        r.string("TERN_HDR_COLORSPACE", &mut s.hdr_colorspace);
        r.string("TERN_SDR_COLORSPACE", &mut s.sdr_colorspace);
        r.number("TERN_HDR_MAX_BPC", &mut s.hdr_max_bpc, 8, 16);
        r.number("TERN_SDR_MAX_BPC", &mut s.sdr_max_bpc, 6, 16);
        r.number("TERN_DECODE_THREADS", &mut s.decode_threads, 1, 8);
        r.number("TERN_FRAME_QUEUE", &mut s.frame_queue, 3, 16);
        s.extra_hw_frames = s.frame_queue as u32 + 2;
        r.number("TERN_EXTRA_HW_FRAMES", &mut s.extra_hw_frames, 0, 32);
        if let Some(v) = r.raw("TERN_HW_DEVICE") {
            s.hw_device = Some(v);
        }
        r.choice(
            "TERN_SEEK",
            &mut s.seek,
            &[("reopen", SeekMode::Reopen), ("flush", SeekMode::Flush)],
        );
        r.flag("TERN_SHOW_CORRUPT", &mut s.show_corrupt);
        r.choice(
            "TERN_VIDEO_DECODER",
            &mut s.video_decoder,
            &[
                ("auto", VideoDecoder::Auto),
                ("software", VideoDecoder::Software),
            ],
        );
        r.number("TERN_SOFT_THREADS", &mut s.soft_threads, 1, 16);
        r.flag("TERN_DEINTERLACE", &mut s.deinterlace);
        if let Some(v) = r.raw("TERN_DMA_HEAP") {
            if v.is_empty() || v.contains('/') || v.chars().any(char::is_whitespace) {
                r.warnings.push(format!(
                    "TERN_DMA_HEAP={v}: not a heap name, kept the default"
                ));
            } else {
                s.dma_heap = v;
            }
        }
        r.flag("TERN_CATCH_UP", &mut s.catch_up);
        r.string("TERN_ALSA_DEVICE", &mut s.alsa_device);
        r.string("TERN_ALSA_CARD", &mut s.alsa_card);
        let mut buffer_ms = s.audio_buffer.as_millis() as u64;
        r.number("TERN_AUDIO_BUFFER_MS", &mut buffer_ms, 40, 2000);
        s.audio_buffer = Duration::from_millis(buffer_ms);
        r.number("TERN_AUDIO_PERIODS", &mut s.audio_periods, 2, 16);
        if let Some(v) = r.raw("TERN_PASSTHROUGH") {
            let known = ["ac3", "eac3", "truehd", "dts", "dtshd"];
            let list: Vec<String> = v
                .split(',')
                .map(|c| c.trim().to_ascii_lowercase())
                .filter(|c| !c.is_empty())
                .collect();
            if let Some(bad) = list
                .iter()
                .find(|c| !known.contains(&c.as_str()) && *c != "none")
            {
                r.warnings.push(format!(
                    "TERN_PASSTHROUGH: {bad} is not one of {}, kept the default",
                    known.join(",")
                ));
            } else {
                s.passthrough = list.into_iter().filter(|c| c != "none").collect();
            }
        }
        // set but empty, or `any`: no language preference (also the default)
        if let Some(v) = get("TERN_AUDIO_LANG") {
            match language::parse_preferences(&v) {
                Ok(list) => s.audio_languages = list,
                Err(bad) => r.warnings.push(format!(
                    "TERN_AUDIO_LANG={}: {bad} is not an ISO 639 language code, kept the default",
                    v.trim()
                )),
            }
        }
        if let Some(v) = r.raw("TERN_SUBTITLES") {
            match SubtitleMode::parse(&v) {
                Some(m) => s.subtitle_mode = m,
                None => r.warnings.push(format!(
                    "TERN_SUBTITLES={v}: not one of off, forced, on, kept the default"
                )),
            }
        }
        if let Some(v) = get("TERN_SUB_LANG") {
            match language::parse_preferences(&v) {
                Ok(list) => s.subtitle_languages = list,
                Err(bad) => r.warnings.push(format!(
                    "TERN_SUB_LANG={}: {bad} is not an ISO 639 language code, kept the default",
                    v.trim()
                )),
            }
        }
        r.flag("TERN_ELD_CHECK", &mut s.eld_check);
        r.flag("TERN_AUDIO_DRC", &mut s.audio_drc);
        r.choice(
            "TERN_AUDIO_PAUSE",
            &mut s.audio_pause,
            &[("auto", AudioPause::Auto), ("drop", AudioPause::Drop)],
        );
        if let Some(v) = r.raw("TERN_AUDIO_KEEPALIVE") {
            match KeepAlive::parse(&v) {
                Some(k) => s.audio_keep_alive = k,
                None => r.warnings.push(format!(
                    "TERN_AUDIO_KEEPALIVE={v}: not off, always or minutes (1 to 600), kept the default"
                )),
            }
        }
        let idle = [("pause", IdleFill::PauseBursts), ("zeros", IdleFill::Zeros)];
        r.choice("TERN_AUDIO_IDLE", &mut s.audio_idle, &idle);
        let truehd = [
            ("pause", IdleFill::PauseBursts),
            ("zeros", IdleFill::Zeros),
            ("mat", IdleFill::EmptyMat),
        ];
        r.choice("TERN_AUDIO_IDLE_TRUEHD", &mut s.audio_idle_truehd, &truehd);
        r.choice(
            "TERN_AUDIO_IDLE_PCM",
            &mut s.audio_idle_pcm,
            &[("zeros", PcmIdle::Zeros), ("noise", PcmIdle::Noise)],
        );
        r.number("TERN_UI_GLASS_FROST", &mut s.ui_glass_frost, 0, 100);
        r.flag("TERN_UI_GLASS_BLUR", &mut s.ui_glass_blur);
        r.flag("TERN_UI_DEBUG_OVERLAY", &mut s.ui_debug_overlay);
        let mut offset_ms = 0i64;
        r.number("TERN_AUDIO_OFFSET_MS", &mut offset_ms, -1000, 1000);
        s.audio_offset_us = offset_ms * 1000;
        r.number("TERN_SYNC_WINDOW", &mut s.sync_window, 2, 600);
        r.number(
            "TERN_SYNC_THRESHOLD_PCT",
            &mut s.sync_threshold_pct,
            10,
            200,
        );
        r.choice(
            "TERN_IDLE_VBLANK",
            &mut s.idle_vblank,
            &[
                ("sequence", IdleVblank::Sequence),
                ("recommit", IdleVblank::Recommit),
            ],
        );
        if let Some(v) = r.raw("TERN_FFMPEG_LOG") {
            let levels = ["quiet", "error", "warning", "info", "verbose", "debug"];
            let lower = v.to_ascii_lowercase();
            if levels.contains(&lower.as_str()) {
                s.ffmpeg_log = lower;
            } else {
                r.warnings.push(format!(
                    "TERN_FFMPEG_LOG={v}: not one of {}, kept the default",
                    levels.join(", ")
                ));
            }
        }
        r.flag("TERN_TRACE_FRAMES", &mut s.trace_frames);
        (s, r.warnings)
    }

    /// One line for the log: every setting and its value.
    pub fn describe(&self) -> String {
        format!(
            "drm_device={} connector={} video_plane={:?} ui_size={}x{} ui_mode={} mode_switch={} \
             mode_max_multiple={} mode_other_size={} mode_tolerance_ppm={} match_resolution={} settle_ms={} \
             edid_recheck_ms={} hdr={:?} hdr10_output={} hlg_output={} modes_off={} \
             hdr_colorspace={} sdr_colorspace={} hdr_max_bpc={} sdr_max_bpc={} decode_threads={} \
             frame_queue={} extra_hw_frames={} hw_device={} seek={:?} show_corrupt={} \
             video_decoder={:?} soft_threads={} deinterlace={} dma_heap={} catch_up={} \
             alsa_device={} alsa_card={} audio_buffer_ms={} audio_periods={} passthrough={} \
             audio_lang={} subtitles={} sub_lang={} eld_check={} audio_drc={} audio_pause={:?} audio_keepalive={} audio_idle={} audio_idle_truehd={} audio_idle_pcm={} ui_glass_frost={} ui_glass_blur={} ui_debug_overlay={} audio_offset_ms={} step_without_chapters_s={} sync_window={} \
             sync_threshold_pct={} idle_vblank={:?} ffmpeg_log={} trace_frames={}",
            self.drm_device
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "scan".into()),
            self.connector,
            self.video_plane,
            self.ui_size.0,
            self.ui_size.1,
            self.ui_mode.map_or("auto".to_string(), |k| k.to_string()),
            self.mode_switch,
            self.mode_max_multiple,
            self.mode_other_size,
            self.mode_tolerance_ppm,
            self.match_resolution,
            self.settle.as_millis(),
            self.edid_recheck.as_millis(),
            self.hdr,
            self.hdr10_output,
            self.hlg_output,
            if self.modes_off.is_empty() {
                "none".to_string()
            } else {
                self.modes_off
                    .iter()
                    .map(|k| k.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            },
            self.hdr_colorspace,
            self.sdr_colorspace,
            self.hdr_max_bpc,
            self.sdr_max_bpc,
            self.decode_threads,
            self.frame_queue,
            self.extra_hw_frames,
            self.hw_device.as_deref().unwrap_or("none"),
            self.seek,
            self.show_corrupt,
            self.video_decoder,
            self.soft_threads,
            self.deinterlace,
            self.dma_heap,
            self.catch_up,
            self.alsa_device,
            self.alsa_card,
            self.audio_buffer.as_millis(),
            self.audio_periods,
            if self.passthrough.is_empty() {
                "none".to_string()
            } else {
                self.passthrough.join(",")
            },
            if self.audio_languages.is_empty() {
                "any".to_string()
            } else {
                self.audio_languages.join(",")
            },
            self.subtitle_mode.name(),
            if self.subtitle_languages.is_empty() {
                "any".to_string()
            } else {
                self.subtitle_languages.join(",")
            },
            self.eld_check,
            self.audio_drc,
            self.audio_pause,
            self.audio_keep_alive.name(),
            self.audio_idle.name(),
            self.audio_idle_truehd.name(),
            self.audio_idle_pcm.name(),
            self.ui_glass_frost,
            self.ui_glass_blur,
            self.ui_debug_overlay,
            self.audio_offset_us / 1000,
            self.step_without_chapters.as_secs(),
            self.sync_window,
            self.sync_threshold_pct,
            self.idle_vblank,
            self.ffmpeg_log,
            self.trace_frames,
        )
    }

    /// Whether passthrough of the codec named as in `TERN_PASSTHROUGH` is on.
    pub fn passes(&self, name: &str) -> bool {
        self.passthrough.iter().any(|c| c == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn keep_alive_is_off_always_or_minutes_and_always_by_default() {
        let get = |vars: &[(&str, &str)]| {
            let m: HashMap<String, String> = vars
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            Settings::from_lookup(|k| m.get(k).cloned())
        };
        let (s, w) = get(&[]);
        assert_eq!(s.audio_keep_alive, KeepAlive::Always);
        assert_eq!(
            (s.audio_idle, s.audio_idle_truehd, s.audio_idle_pcm),
            (IdleFill::PauseBursts, IdleFill::EmptyMat, PcmIdle::Noise)
        );
        assert!(w.is_empty());
        for (v, k) in [
            ("off", KeepAlive::Off),
            ("always", KeepAlive::Always),
            ("30", KeepAlive::Minutes(30)),
        ] {
            assert_eq!(get(&[("TERN_AUDIO_KEEPALIVE", v)]).0.audio_keep_alive, k);
        }
        let (s, w) = get(&[
            ("TERN_AUDIO_KEEPALIVE", "9999"),
            ("TERN_AUDIO_IDLE", "zeros"),
            ("TERN_AUDIO_IDLE_TRUEHD", "zeros"),
        ]);
        assert_eq!(s.audio_keep_alive, KeepAlive::Always);
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(
            (s.audio_idle, s.audio_idle_truehd),
            (IdleFill::Zeros, IdleFill::Zeros)
        );
        let (s, w) = get(&[("TERN_AUDIO_IDLE_TRUEHD", "Pause")]);
        assert_eq!((s.audio_idle_truehd, w.len()), (IdleFill::PauseBursts, 0));
        // empty MAT frames for TrueHD only; noise for decoded audio, by default
        assert_eq!(s.audio_idle_pcm, PcmIdle::Noise);
        let (s, w) = get(&[
            ("TERN_AUDIO_IDLE_TRUEHD", "mat"),
            ("TERN_AUDIO_IDLE", "mat"),
            ("TERN_AUDIO_IDLE_PCM", "noise"),
        ]);
        assert_eq!(
            (s.audio_idle_truehd, s.audio_idle, s.audio_idle_pcm),
            (IdleFill::EmptyMat, IdleFill::PauseBursts, PcmIdle::Noise)
        );
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("TERN_AUDIO_IDLE=mat"), "{w:?}");
        let (s, w) = get(&[("TERN_AUDIO_IDLE_PCM", "pink")]);
        assert_eq!((s.audio_idle_pcm, w.len()), (PcmIdle::Noise, 1));
        let (s, w) = get(&[("TERN_AUDIO_IDLE_PCM", "zeros")]);
        assert_eq!((s.audio_idle_pcm, w.len()), (PcmIdle::Zeros, 0));
        assert_eq!(KeepAlive::Off.limit(), Some(Duration::ZERO));
        assert_eq!(KeepAlive::Always.limit(), None);
        assert_eq!(
            KeepAlive::Minutes(15).limit(),
            Some(Duration::from_secs(15 * 60))
        );
    }

    fn read(pairs: &[(&str, &str)]) -> (Settings, Vec<String>) {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Settings::from_lookup(|name| map.get(name).cloned())
    }

    #[test]
    fn defaults_are_the_briefs() {
        let (s, w) = read(&[]);
        assert!(w.is_empty());
        assert_eq!(s, Settings::default());
        assert_eq!(s.extra_hw_frames, s.frame_queue as u32 + 2);
        assert!(s.passes("truehd") && !s.passes("dts"));
        assert!(s.describe().contains("settle_ms=2000"));
        assert!(s.describe().contains("edid_recheck_ms=5000"));
        // no language is baked in: the box's own conf sets one
        assert!(s.describe().contains("audio_lang=any "));
        assert!(s.describe().contains("match_resolution=true"));
        assert!(
            s.describe()
                .contains("soft_threads=4 deinterlace=true dma_heap=system")
        );
        assert!(s.audio_languages.is_empty());
        // every variable read is listed once
        let mut names = VARIABLES.to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), VARIABLES.len());
    }

    /// Frosted glass: 0 to 100 percent, 30 by default; anything else keeps the default.
    #[test]
    fn glass_frost_is_a_percentage_30_by_default() {
        let (s, w) = read(&[]);
        assert_eq!((s.ui_glass_frost, w.len()), (30, 0));
        assert!(s.describe().contains(" ui_glass_frost=30 "));
        for (v, n) in [("0", 0), ("100", 100), (" 40 ", 40)] {
            let (s, w) = read(&[("TERN_UI_GLASS_FROST", v)]);
            assert_eq!((s.ui_glass_frost, w.len()), (n, 0), "{v}");
        }
        for v in ["101", "-10", "half", "50%"] {
            let (s, w) = read(&[("TERN_UI_GLASS_FROST", v)]);
            assert_eq!((s.ui_glass_frost, w.len()), (30, 1), "{v}");
        }
    }

    /// Background blur on and the debug overlay off by default; each a switch.
    #[test]
    fn glass_blur_and_debug_overlay_are_switches() {
        let (s, w) = read(&[]);
        assert_eq!(
            (s.ui_glass_blur, s.ui_debug_overlay, w.len()),
            (true, false, 0)
        );
        assert!(
            s.describe()
                .contains(" ui_glass_blur=true ui_debug_overlay=false ")
        );
        let (s, w) = read(&[("TERN_UI_GLASS_BLUR", "0"), ("TERN_UI_DEBUG_OVERLAY", "on")]);
        assert_eq!(
            (s.ui_glass_blur, s.ui_debug_overlay, w.len()),
            (false, true, 0)
        );
        let (s, w) = read(&[
            ("TERN_UI_GLASS_BLUR", "blurry"),
            ("TERN_UI_DEBUG_OVERLAY", "2"),
        ]);
        assert_eq!(
            (s.ui_glass_blur, s.ui_debug_overlay, w.len()),
            (true, false, 2)
        );
    }

    #[test]
    fn software_video_settings() {
        let (s, w) = read(&[
            ("TERN_VIDEO_DECODER", "Software"),
            ("TERN_SOFT_THREADS", "2"),
            ("TERN_DEINTERLACE", "0"),
            ("TERN_DMA_HEAP", "linux,cma"),
            ("TERN_CATCH_UP", "off"),
        ]);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(s.video_decoder, VideoDecoder::Software);
        assert_eq!(s.soft_threads, 2);
        assert!(!s.deinterlace && !s.catch_up);
        assert_eq!(s.dma_heap, "linux,cma");
        // a path or nonsense keeps the defaults, with a warning each
        let (s, w) = read(&[
            ("TERN_DMA_HEAP", "../system"),
            ("TERN_SOFT_THREADS", "0"),
            ("TERN_VIDEO_DECODER", "gpu"),
        ]);
        assert_eq!(w.len(), 3, "{w:?}");
        assert_eq!(s.dma_heap, "system");
        assert_eq!(s.soft_threads, 4);
        assert_eq!(s.video_decoder, VideoDecoder::Auto);
    }

    #[test]
    fn subtitle_mode_and_languages() {
        let (s, w) = read(&[("TERN_SUBTITLES", " On "), ("TERN_SUB_LANG", "en,GER")]);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(s.subtitle_mode, SubtitleMode::On);
        assert_eq!(s.subtitle_languages, ["eng", "deu"]);
        assert!(s.describe().contains("subtitles=on sub_lang=eng,deu "));
        assert_eq!(Settings::default().subtitle_mode, SubtitleMode::Off);
        let (s, _) = read(&[("TERN_SUBTITLES", "forced")]);
        assert_eq!(s.subtitle_mode, SubtitleMode::ForcedOnly);
        let (s, w) = read(&[("TERN_SUBTITLES", "maybe"), ("TERN_SUB_LANG", "klingon")]);
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(s.subtitle_mode, SubtitleMode::Off);
        assert!(s.subtitle_languages.is_empty());
        let (s, _) = read(&[("TERN_SUBTITLES", "off"), ("TERN_SUB_LANG", "any")]);
        assert_eq!(s.subtitle_mode, SubtitleMode::Off);
        assert!(s.subtitle_languages.is_empty());
    }

    #[test]
    fn audio_languages_and_resolution_matching() {
        let (s, w) = read(&[
            ("TERN_AUDIO_LANG", "GER, en,fra"),
            ("TERN_MATCH_RESOLUTION", "0"),
        ]);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(s.audio_languages, ["deu", "eng", "fra"]);
        assert!(!s.match_resolution);
        // set but empty, or any: no preference
        for v in ["", "  ", "any", "Any"] {
            let (s, w) = read(&[("TERN_AUDIO_LANG", v)]);
            assert!(w.is_empty(), "{v:?}: {w:?}");
            assert!(s.audio_languages.is_empty(), "{v:?}");
            assert!(s.describe().contains("audio_lang=any "));
        }
        let (s, w) = read(&[("TERN_AUDIO_LANG", "eng,english")]);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("english"));
        assert!(s.audio_languages.is_empty(), "the default, no preference");
    }

    #[test]
    fn values_are_read_and_checked() {
        let (s, w) = read(&[
            ("TERN_SETTLE_MS", "4500"),
            ("TERN_VIDEO_PLANE", "Overlay"),
            ("TERN_UI_SIZE", "3840x2160"),
            ("TERN_HDR", "force"),
            ("TERN_FRAME_QUEUE", "6"),
            ("TERN_SEEK", "flush"),
            ("TERN_PASSTHROUGH", "ac3, dts"),
            ("TERN_AUDIO_OFFSET_MS", "-40"),
            ("TERN_MODE_SWITCH", "off"),
            ("TERN_FFMPEG_LOG", "INFO"),
            ("TERN_EDID_RECHECK_MS", "0"),
        ]);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(s.edid_recheck, Duration::ZERO, "off");
        assert_eq!(s.settle, Duration::from_millis(4500));
        assert_eq!(s.video_plane, VideoPlane::Overlay);
        assert_eq!(s.ui_size, (3840, 2160));
        assert_eq!(s.hdr, HdrPolicy::Force);
        assert_eq!((s.frame_queue, s.extra_hw_frames), (6, 8));
        assert_eq!(s.seek, SeekMode::Flush);
        assert_eq!(s.passthrough, vec!["ac3".to_string(), "dts".to_string()]);
        assert_eq!(s.audio_offset_us, -40_000);
        assert!(!s.mode_switch);
        assert_eq!(s.ffmpeg_log, "info");
    }

    #[test]
    fn bad_values_keep_the_default_and_warn() {
        let (s, w) = read(&[
            ("TERN_SETTLE_MS", "soon"),
            ("TERN_HDR_MAX_BPC", "99"),
            ("TERN_UI_SIZE", "big"),
            ("TERN_HDR", "maybe"),
            ("TERN_PASSTHROUGH", "ac3,mp3"),
            ("TERN_ELD_CHECK", "2"),
            ("TERN_EDID_RECHECK_MS", "-1"),
            ("TERN_AUDIO_DRC", "some"),
        ]);
        assert_eq!(w.len(), 8, "{w:?}");
        assert_eq!(s, Settings::default());
        let (s, _) = read(&[("TERN_PASSTHROUGH", "none")]);
        assert!(s.passthrough.is_empty());
        assert!(!Settings::default().audio_drc, "the track as mastered");
        let (s, _) = read(&[("TERN_AUDIO_DRC", "1")]);
        assert!(s.audio_drc);
    }
}
