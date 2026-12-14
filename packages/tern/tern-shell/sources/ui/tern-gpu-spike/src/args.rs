// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The command line. The unit gives none: the defaults are the boot run.

pub const USAGE: &str = "\
tern-gpu-spike: measures the Pi 5's GPU and display path once and writes the results as
lines starting \"gpu-spike:\" (docs/decisions/0012-gpu-prerequisites.md, point 6). Run at
boot by tern-gpu-spike.service before tern-shell; by hand only with tern-shell stopped, as
it takes the display. It always exits 0.

  tern-gpu-spike [--seconds S] [--budget S] [--only STEPS] [--no-display]

  --seconds S    each frame run lasts S seconds (1-30; 4)
  --budget S     no run starts after S seconds in all (10-170; 130); the program ends
                 itself 15 s after that, whatever it is doing
  --only STEPS   only these runs, comma-separated: fill, ui, glass, video, glass8, raster,
                 readback (phase 1); smaller, region, 4k (phase 2a: the blur from a smaller
                 backdrop, the blur only where the panels are, the frame scaled into a 4K
                 mode); bring-up, the display path and memory always run
  --no-display   leave the display alone: frames are paced by a 60 Hz clock, not shown
";

/// The runs `--only` chooses among.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Steps {
    pub fill: bool,
    pub ui: bool,
    pub glass: bool,
    pub video: bool,
    pub glass8: bool,
    pub raster: bool,
    pub readback: bool,
    pub smaller: bool,
    pub region: bool,
    pub four_k: bool,
}

impl Steps {
    pub const ALL: Steps = Steps {
        fill: true,
        ui: true,
        glass: true,
        video: true,
        glass8: true,
        raster: true,
        readback: true,
        smaller: true,
        region: true,
        four_k: true,
    };
    const NONE: Steps = Steps {
        fill: false,
        ui: false,
        glass: false,
        video: false,
        glass8: false,
        raster: false,
        readback: false,
        smaller: false,
        region: false,
        four_k: false,
    };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    pub seconds: u32,
    pub budget_s: u32,
    pub steps: Steps,
    pub display: bool,
}

impl Default for Args {
    fn default() -> Args {
        Args {
            seconds: 4,
            budget_s: 130,
            steps: Steps::ALL,
            display: true,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    Run(Args),
    Help,
}

fn number(flag: &str, value: Option<String>, min: u32, max: u32) -> Result<u32, String> {
    let v = value.ok_or_else(|| format!("{flag} needs a number"))?;
    let n: u32 = v
        .parse()
        .map_err(|_| format!("{flag} {v}: not a whole number"))?;
    if !(min..=max).contains(&n) {
        return Err(format!("{flag} {n}: between {min} and {max}"));
    }
    Ok(n)
}

fn steps(value: Option<String>) -> Result<Steps, String> {
    let v = value.ok_or("--only needs a list")?;
    let mut s = Steps::NONE;
    for name in v.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        let slot = match name {
            "fill" => &mut s.fill,
            "ui" => &mut s.ui,
            "glass" => &mut s.glass,
            "video" => &mut s.video,
            "glass8" => &mut s.glass8,
            "raster" => &mut s.raster,
            "readback" => &mut s.readback,
            "smaller" => &mut s.smaller,
            "region" => &mut s.region,
            "4k" => &mut s.four_k,
            other => return Err(format!("--only: no step {other:?}")),
        };
        *slot = true;
    }
    if s == Steps::NONE {
        return Err("--only: no step named".to_string());
    }
    Ok(s)
}

pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Parsed, String> {
    let mut a = Args::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--seconds" => a.seconds = number("--seconds", it.next(), 1, 30)?,
            "--budget" => a.budget_s = number("--budget", it.next(), 10, 170)?,
            "--only" => a.steps = steps(it.next())?,
            "--no-display" => a.display = false,
            "-h" | "--help" => return Ok(Parsed::Help),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(Parsed::Run(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Parsed, String> {
        parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn no_arguments_is_the_boot_run() {
        assert_eq!(p(&[]), Ok(Parsed::Run(Args::default())));
        let d = Args::default();
        assert_eq!((d.seconds, d.budget_s, d.display), (4, 130, true));
        assert_eq!(d.steps, Steps::ALL);
    }

    #[test]
    fn every_flag() {
        let Ok(Parsed::Run(a)) = p(&[
            "--seconds",
            "2",
            "--budget",
            "30",
            "--only",
            "glass, video",
            "--no-display",
        ]) else {
            panic!("parse failed");
        };
        assert_eq!((a.seconds, a.budget_s, a.display), (2, 30, false));
        assert!(a.steps.glass && a.steps.video);
        assert!(!a.steps.fill && !a.steps.ui && !a.steps.glass8 && !a.steps.raster);
        assert!(!a.steps.readback && !a.steps.smaller && !a.steps.region && !a.steps.four_k);
        let Ok(Parsed::Run(b)) = p(&["--only", "smaller,region,4k"]) else {
            panic!("parse failed");
        };
        assert!(b.steps.smaller && b.steps.region && b.steps.four_k);
        assert!(!b.steps.glass && !b.steps.video && !b.steps.glass8);
        assert_eq!(p(&["--help"]), Ok(Parsed::Help));
        assert_eq!(p(&["-h", "--bogus"]), Ok(Parsed::Help));
    }

    #[test]
    fn bad_arguments_are_refused_with_a_reason() {
        assert_eq!(
            p(&["--seconds"]),
            Err("--seconds needs a number".to_string())
        );
        assert_eq!(
            p(&["--seconds", "x"]),
            Err("--seconds x: not a whole number".to_string())
        );
        assert_eq!(
            p(&["--seconds", "0"]),
            Err("--seconds 0: between 1 and 30".to_string())
        );
        assert_eq!(
            p(&["--budget", "171"]),
            Err("--budget 171: between 10 and 170".to_string())
        );
        assert_eq!(
            p(&["--only", "glass,blur"]),
            Err("--only: no step \"blur\"".to_string())
        );
        assert_eq!(
            p(&["--only", ","]),
            Err("--only: no step named".to_string())
        );
        assert_eq!(
            p(&["--fast"]),
            Err("unknown argument \"--fast\"".to_string())
        );
    }
}
