// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A frame of Home as a PNG, drawn with this machine's GL (EGL surfaceless): to look at the
//! look without a Pi. Stand-in titles and a made-up library.
//!
//! ```text
//! tools/tern/cargo.sh run -p tern-home-ui --example shot -- \
//!     [row|bar|power|player-overlay|player-audio|player-skip|browser|library-row|library-all|
//!      library-scanning|settings|settings-choice|settings-system|settings-adjust|
//!      settings-keyboard|settings-zones|settings-store[-damaged]|sources|sources-editor|glass-ref|glass-ref2|art-row|art-row-first|art-carets-both|art-top|art-detail-info|art-detail-info-short|art-detail-info-plot|notice-home|notice-home-requested|notice-player|notice-player-requested|art-hero|backdrop-late-0|backdrop-late-1|backdrop-late-2|backdrop-late-3|backdrop-late-4|backdrop-late-5|art-tv|art-show|art-show-bubble|art-show-episode|seasons-tv|seasons-tv-open|art-all|explore|explore-mono|
//!      explore-window|explore-nokey|explore-detail|explore-requested|explore-tv|explore-detail-show|search|
//!      search-nokey|settings-requests|settings-hook|settings-hook-on|settings-hook-failed|
//!      wizard-welcome|wizard-choice|wizard-phone|wizard-tv|wizard-ssh|wizard-change|
//!      wizard-password|wizard-summary|wizard-turn-<tv|back|part>-<percent>|
//!      settings-ssh|settings-network-<end|none>|
//!      settings-old-<network|services>|
//!      wireguard-<none|connecting|connected|failed|ignored|remove|phone|phone-saved|
//!      phone-refused|phone-closed>|
//!      backup-<list|making|saved|choose|held|none|parts|sure|damaged|restored>|
//!      slide-<movies|tile|recent|series|search|explore|title|show|poster|collection|member|
//!      six|long|endless|sixdetails|longdetails>-
//!      <open|close>-<percent>|
//!      hero-<movies|request|popular|popular-own|top|top-own|downloading|more|seasons|logo|
//!      waiting|waiting-tile|series|series-waiting|
//!      tv|tv-continue[-opened]|tv-recent[-opened]>|
//!      versions-<hero|detail>-<percent>|collection-card|collection-view|collection-view-<n>|
//!      collection-hero|collection-info|
//!      subs-<list|empty|languages|forced|searching|likely|nokey|limit|nothing|settings|
//!      many|scrolled>|
//!      scroll-<movies|episodes|browser|search|settings|zones|subtitles|languages|seasons|
//!      versions>[-<pages down>]|
//!      chapters-<overlay|thin>-<early|late>[-<how many>]|
//!      chapters-<setting|steps|delay>[-open]|
//!      skip-intro[-bar]|up-next[-nostill][-long][-bar]]
//!     [out.png] [frost percent]
//! ```
//!
//! `TERN_SHOT_SCALE=2` draws it at 3840x2160 instead of 1920x1080; `TERN_SHOT_VIDEO=dark`
//! makes the player's stand-in picture dark all over, `=light` light (its left half is light
//! otherwise); `TERN_SHOT_BACKDROP=bright` makes every backdrop a bright and busy one (a pale
//! sky over a town in full sun), `=plain` one flat light grey, to judge the shade behind a
//! hero's words by, `=white` plain white, to judge how the glass's words read by.
//!
//! By default the Movies tab with the focus on a tile, the glass at the setting's default
//! frost, written to the system's temporary folder as `tern-home-<scene>.png`. The settings
//! are the API's fake core's, with a made-up TV connected; the file the player shows is the
//! fake's made-up 4K HDR film, with the 1080p one's audio and subtitle tracks to choose from.
//! `glass-ref` and `glass-ref2` aren't Home: the set-ups the glass's look is drawn after
//! (`shot::glass_reference`, `glass_reference_2`). The `art-` scenes show the library's
//! pictures: the fake's generated ones, each backdrop given a few bright shapes so the glass
//! has something to bend.

use std::path::PathBuf;
use std::process::ExitCode;

use tern_api::display::Mode;
use tern_api::fake::FakeCore;
use tern_api::library::{Image, PictureId};
use tern_api::playback::fake::{sample_audio, sample_decoding, sample_media, sample_output};
use tern_api::playback::tracks::{ChosenBy, SubtitleSelection, SubtitleState};
use tern_api::playback::{PlaybackEvent, SessionId};
use tern_api::settings::fake::FakeTv;
use tern_api::settings::{Kind, Snapshot};
use tern_home_ui::shot::{Shot, TALL_LOGO, png};

/// The fake core's settings with a made-up TV connected.
fn settings() -> Snapshot {
    let m = |width, height, millihertz| Mode {
        width,
        height,
        millihertz,
    };
    let mut core = FakeCore::new();
    core.connect(FakeTv {
        sink: "Example TV".into(),
        modes: vec![
            m(3840, 2160, 60_000),
            m(3840, 2160, 23_976),
            m(1920, 1080, 60_000),
        ],
        preferred: Some(m(3840, 2160, 60_000)),
        pq: true,
        hlg: true,
        formats: vec!["ac3".into(), "eac3".into(), "truehd".into()],
        channels: 8,
    });
    let mut snap = core.settings();
    // the time zone's suggestions as a box lists them (the fake's core lists none)
    for s in &mut snap.settings {
        if s.key.as_str() == "interface.time_zone"
            && let Kind::Text { suggestions, .. } = &mut s.kind
        {
            suggestions.extend(ZONES.iter().map(|z| z.to_string()));
        }
    }
    snap
}

/// A sample of zones' names, sorted as the core sends them.
const ZONES: [&str; 24] = [
    "Africa/Cairo",
    "Africa/Johannesburg",
    "America/Argentina/Buenos_Aires",
    "America/Chicago",
    "America/New_York",
    "America/Sao_Paulo",
    "Asia/Kolkata",
    "Asia/Tokyo",
    "Atlantic/Reykjavik",
    "Australia/Sydney",
    "Europe/Amsterdam",
    "Europe/Athens",
    "Europe/Berlin",
    "Europe/Dublin",
    "Europe/Helsinki",
    "Europe/Lisbon",
    "Europe/Madrid",
    "Europe/Oslo",
    "Europe/Paris",
    "Europe/Rome",
    "Europe/Stockholm",
    "Europe/Warsaw",
    "Pacific/Auckland",
    "UTC",
];

/// The setup page's session as the API's fake opens it (an invented address, its code, its
/// QR code), for the wizard's phone screen.
fn setup_session() -> tern_api::setup::SetupSession {
    tern_api::setup::SetupSession {
        url: tern_api::setup::fake::FAKE_URL.to_string(),
        code: tern_api::setup::fake::FAKE_CODE.to_string(),
        qr: tern_api::setup::fake::fake_qr(),
        expires_in: tern_api::setup::SESSION_FOR,
    }
}

/// What the core tells of the file Home opens first (session 1).
fn playback() -> Vec<PlaybackEvent> {
    let film = "The Glass Harbour 2160p.mkv";
    let session = SessionId(1);
    let mut media = sample_media(film);
    let other = sample_media("The Glass Harbour.mkv");
    media.audio.extend(other.audio.into_iter().map(|mut t| {
        t.id.0 += 1;
        t
    }));
    media.subtitles = other
        .subtitles
        .into_iter()
        .map(|mut t| {
            t.id.0 += 2;
            t
        })
        .collect();
    vec![
        PlaybackEvent::Opening { session },
        PlaybackEvent::Media {
            session,
            media: Box::new(media),
        },
        PlaybackEvent::Decoding {
            session,
            decoding: sample_decoding(film),
        },
        PlaybackEvent::Output {
            session,
            output: Box::new(sample_output(film)),
        },
        PlaybackEvent::Audio {
            session,
            audio: sample_audio(film),
        },
        PlaybackEvent::Subtitles {
            session,
            subtitles: SubtitleState {
                selection: SubtitleSelection::Off,
                failed: None,
                chosen_by: ChosenBy::Core,
            },
        },
        PlaybackEvent::Started { session },
    ]
}

/// The fake's generated picture `id` at the size asked; a backdrop (16:9, wider than 600)
/// given light discs and a band, so what lies under the glass has edges to bend, a poster or
/// a still a disc and the band (a logo as it is).
fn picture(id: PictureId, max_w: u16, max_h: u16) -> Option<Image> {
    if id == TALL_LOGO {
        return Some(tall_logo());
    }
    let core = FakeCore::new();
    let img = core.library().picture(id, max_w, max_h).ok()?;
    let (w, h) = (img.width as usize, img.height as usize);
    // logos have see-through parts: left alone
    if img.rgba.as_chunks::<4>().0.iter().any(|p| p[3] < 255) {
        return Some(img);
    }
    let backdrop = w >= 600 && (w * 9).abs_diff(h * 16) <= 32;
    if backdrop && let Some(px) = judged_backdrop(w, h) {
        return Some(Image {
            width: img.width,
            height: img.height,
            rgba: std::sync::Arc::new(px),
        });
    }
    let mut px = img.rgba.as_ref().clone();
    let discs: &[(f32, f32, f32, [u8; 3])] = if backdrop {
        &[
            (0.72, 0.30, 0.11, [250, 214, 150]),
            (0.86, 0.62, 0.07, [170, 220, 255]),
            // under the bar and the hero's buttons
            (0.17, 0.06, 0.06, [255, 236, 200]),
            (0.13, 0.52, 0.05, [200, 240, 255]),
        ]
    } else {
        &[(0.62, 0.32, 0.22, [250, 226, 180])]
    };
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let i = (y * w + x) * 4;
            let mut put = |c: [u8; 3], a: f32| {
                for k in 0..3 {
                    let was = f32::from(px[i + k]);
                    px[i + k] = (was + (f32::from(c[k]) - was) * a).round() as u8;
                }
            };
            let aspect = w as f32 / h as f32;
            for &(cx, cy, r, c) in discs {
                let d = ((u - cx) * aspect).hypot(v - cy) / r;
                if d < 1.0 {
                    put(c, (1.0 - d * d).min(1.0) * 0.85);
                }
            }
            // a pale band across, like a horizon
            let band = (v - 0.58 - 0.12 * (u * 6.0).sin() * 0.3).abs();
            if band < 0.012 {
                put([235, 235, 240], 0.7);
            }
        }
    }
    Some(Image {
        width: img.width,
        height: img.height,
        rgba: std::sync::Arc::new(px),
    })
}

/// The backdrop `TERN_SHOT_BACKDROP` asks for, `w` by `h`: "bright", a made-up town in full sun
/// (a pale sky with clouds over rows of light fronts with dark windows, white awnings and a
/// striped square before them), as hard on the words over it as a picture gets; "plain", one
/// light grey, on which an edge or a band of the shade would show; "white", as light as what
/// is behind a piece of glass gets. None: as it is.
fn judged_backdrop(w: usize, h: usize) -> Option<Vec<u8>> {
    let (bright, flat) = match std::env::var("TERN_SHOT_BACKDROP").as_deref() {
        Ok("bright") => (true, 0.0),
        Ok("plain") => (false, 206.0),
        Ok("white") => (false, 255.0),
        Ok(_) | Err(_) => return None,
    };
    let mut px = Vec::with_capacity(w * h * 4);
    // a number of its own for each cell, 0 to 1
    let of = |a: i32, b: i32| {
        let n =
            (a.wrapping_mul(374_761_393) ^ b.wrapping_mul(668_265_263)).wrapping_mul(1_274_126_177);
        ((n ^ (n >> 13)) & 1023) as f32 / 1023.0
    };
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 * 1920.0 / w as f32, y as f32 * 1080.0 / h as f32);
            let c = if !bright {
                [flat; 3]
            } else {
                let house = (u / 148.0).floor() as i32;
                let roof = 380.0 + 150.0 * of(house, 7);
                if v < roof {
                    // the sky, paler toward the roofs, its clouds
                    let cloud = ((u * 0.011).sin()
                        + (u * 0.023 + v * 0.02).sin()
                        + (v * 0.031 - u * 0.004).cos())
                    .clamp(0.0, 1.6)
                        / 1.6;
                    let k = v / 530.0;
                    [
                        150.0 + 70.0 * k + 60.0 * cloud * (1.0 - k * 0.6),
                        196.0 + 34.0 * k + 38.0 * cloud * (1.0 - k * 0.6),
                        240.0 + 8.0 * cloud,
                    ]
                } else if v < 860.0 {
                    let wall = 205.0 + 45.0 * of(house, 3);
                    let warm = 26.0 * of(house, 11);
                    let (iu, iv) = (u.rem_euclid(37.0), (v - roof).rem_euclid(62.0));
                    let window = iu > 11.0 && iu < 28.0 && iv > 16.0 && iv < 48.0;
                    let lit = of((u / 37.0) as i32, ((v - roof) / 62.0) as i32);
                    if window && lit < 0.75 {
                        [60.0 + 40.0 * lit, 74.0 + 40.0 * lit, 92.0 + 50.0 * lit]
                    } else {
                        [wall, wall - warm * 0.5, wall - warm]
                    }
                } else if v < 905.0 {
                    // awnings
                    if (u / 24.0) as i32 % 2 == 0 {
                        [250.0, 248.0, 244.0]
                    } else {
                        [214.0, 96.0, 70.0]
                    }
                } else {
                    // the square, in stripes toward the middle
                    let k = (u - 960.0) / (v - 780.0);
                    if (k * 6.0).floor() as i32 % 2 == 0 {
                        [236.0, 230.0, 216.0]
                    } else {
                        [206.0, 198.0, 184.0]
                    }
                }
            };
            px.extend(c.map(|v: f32| v.clamp(0.0, 255.0) as u8));
            px.push(255);
        }
    }
    Some(px)
}

/// A made-up logo as high as a logo's box lets one be: three upright bars with a round head
/// each, light, over a foot, on nothing.
fn tall_logo() -> Image {
    let (w, h) = (640usize, 320usize);
    let mut px = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32, y as f32);
            let foot = fy >= 280.0;
            let bar = [70.0, 320.0, 570.0].iter().any(|c: &f32| {
                let dx = (fx - c).abs();
                dx.hypot((fy - 66.0).min(0.0)) <= 66.0 && fy <= 250.0
            });
            if foot || bar {
                let i = (y * w + x) * 4;
                px[i..i + 4].copy_from_slice(&[240, 232, 214, 255]);
            }
        }
    }
    Image {
        width: 640,
        height: 320,
        rgba: std::sync::Arc::new(px),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let name = args.first().map_or("row", String::as_str);
    let Some(shot) = Shot::parse(name) else {
        eprintln!(
            "usage: shot [row|bar|power|player-overlay|player-audio|player-skip|player-episode|player-info|browser|\
             library-row|library-all|library-scanning|settings|settings-choice|settings-system|\
             settings-adjust|settings-library|settings-store|settings-store-damaged|settings-suspend|settings-suspend-none|settings-cache-<MB held>-<MB given>[-adjust]|settings-requests|glass-ref|glass-ref2|art-row|art-row-first|art-carets-both|art-top|art-detail-info|art-detail-info-short|art-detail-info-plot|notice-home|notice-home-requested|notice-player|notice-player-requested|art-hero|backdrop-late-0|backdrop-late-1|backdrop-late-2|backdrop-late-3|backdrop-late-4|backdrop-late-5|art-tv|art-show|art-show-bubble|art-show-episode|seasons-tv|seasons-tv-open|art-all|\
             explore|explore-mono|explore-window|explore-nokey|explore-detail|explore-requested|explore-tv|\
             explore-downloading|explore-downloaded-show|seasons-new|seasons-explore|seasons-explore-open|settings-pick|settings-pick-failed|\
             explore-detail-show|wizard-welcome|wizard-choice|wizard-phone|wizard-tv|wizard-ssh|\
             wizard-change|wizard-password|wizard-summary|\
             wizard-turn-<tv|back|part>-<percent>|settings-ssh|\
             settings-network-<end|none>|settings-old-<network|services>|\
             wireguard-<none|connecting|connected|failed|ignored|remove|phone|phone-saved|\
             phone-refused|phone-closed>|\
             backup-<list|making|saved|choose|held|none|parts|sure|damaged|restored>|\
             hero-<movies|request|popular|popular-own|top|top-own|downloading|more|seasons>|\
             versions-hero-<pct>|versions-detail-<pct>|collection-card|collection-view|\
             collection-view-<n>|collection-hero|collection-info|\
             subs-<list|empty|languages|forced|searching|likely|nokey|limit|nothing|settings|\
             many|scrolled>|\
             scroll-<movies|episodes|browser|search|settings|zones|subtitles|languages|\
             seasons|versions>[-<pages down>]|\
             chapters-<overlay|thin>-<early|late>[-<how many>]|chapters-<setting|steps|delay>[-open]|\
             skip-intro[-bar]|up-next[-nostill][-long][-bar]] \
             [out.png] [frost percent]"
        );
        return ExitCode::from(2);
    };
    let frost = match args.get(2).map(|a| a.parse::<u8>()) {
        None => None,
        Some(Ok(p)) if p <= 100 => Some(p),
        Some(_) => {
            eprintln!("shot: the frost is a percent, 0 to 100");
            return ExitCode::from(2);
        }
    };
    let out = args
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("tern-home-{name}.png")));
    let written = png(
        shot,
        frost,
        settings(),
        &playback(),
        Some(&setup_session()),
        &picture,
    )
    .and_then(|(bytes, uploads)| {
        eprintln!("{uploads}");
        std::fs::write(&out, bytes).map_err(|e| format!("writing the picture: {e}"))
    });
    match written {
        Ok(()) => {
            println!("{}", out.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("shot: {e}");
            ExitCode::FAILURE
        }
    }
}
