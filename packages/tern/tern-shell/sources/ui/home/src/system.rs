// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The box's load for the debug overlay (`crate::overlay`): a small sampler on a thread of
//! its own, reading the kernel's files twice a second, off the frame's path; Home only takes
//! its latest reading. Read-only std I/O of `/proc` and `/sys`, nothing opened that is the
//! core's (no device: the GPU's figures are the kernel's own text files). A file that isn't
//! there (another kernel, the build machine) leaves its figure out: "n/a" on screen.
//!
//! - CPU: the box's (`/proc/stat`, every core) and this process's, the core's threads with
//!   Home's (`/proc/self/stat`), as a share of the whole box over the last reading.
//! - GPU: V3D's own busy time per queue (`/sys/class/drm/card*/device/gpu_stats`, the whole
//!   GPU), else this process's (`drm-engine-*` in `/proc/self/fdinfo/*` of its DRM
//!   descriptors, Mesa's render node), as a share of the time between readings.
//! - The SoC's temperature (`/sys/class/thermal/thermal_zone0/temp`), the CPU's clock now and
//!   at most (cpufreq: lower under load means it is throttled), under-voltage (the Pi's
//!   `rpi_volt` hardware monitor); the firmware's own throttling flags have no file (only its
//!   mailbox), so they are "n/a".
//! - Memory available and in all (`/proc/meminfo`).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often the sampler reads.
pub const EVERY: Duration = Duration::from_millis(500);

/// What the GPU did between two readings.
#[derive(Clone, Debug, PartialEq)]
pub enum GpuUse {
    /// The whole GPU, per queue (`gpu_stats`): percent busy.
    Whole(Vec<(String, f32)>),
    /// This process's work, per engine (fdinfo): percent busy.
    Ours(Vec<(String, f32)>),
    /// The kernel offers neither.
    NotOffered,
}

/// One reading of the box, figures the kernel didn't give left out.
#[derive(Clone, Debug, PartialEq)]
pub struct System {
    /// Percent of the whole box busy, and of it this process's.
    pub cpu_box: Option<f32>,
    pub cpu_ours: Option<f32>,
    pub cores: Option<u32>,
    pub gpu: GpuUse,
    pub temp_c: Option<f32>,
    /// The CPU's clock now and at most, MHz.
    pub mhz: Option<(u32, u32)>,
    pub under_voltage: Option<bool>,
    /// Memory available and in all, MB.
    pub mem_free_mb: Option<u64>,
    pub mem_total_mb: Option<u64>,
}

/// `/proc/stat`'s first line: (idle, total) jiffies of every core together, and the cores.
pub fn parse_stat(text: &str) -> Option<(u64, u64, u32)> {
    let mut lines = text.lines();
    let first = lines.next()?;
    let mut f = first.split_whitespace();
    if f.next()? != "cpu" {
        return None;
    }
    // user nice system idle iowait irq softirq steal (guest is within user)
    let v: Vec<u64> = f.take(8).map(|x| x.parse().unwrap_or(0)).collect();
    if v.len() < 4 {
        return None;
    }
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    let total = v.iter().sum();
    let cores = lines
        .filter(|l| {
            l.strip_prefix("cpu")
                .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        })
        .count() as u32;
    Some((idle, total, cores))
}

/// `/proc/self/stat`: the process's user and system jiffies.
pub fn parse_self_stat(text: &str) -> Option<u64> {
    // the name may hold spaces: the fields after its closing parenthesis
    let rest = &text[text.rfind(')')? + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    // state is field 3; utime 14 and stime 15
    let utime: u64 = f.get(11)?.parse().ok()?;
    let stime: u64 = f.get(12)?.parse().ok()?;
    Some(utime + stime)
}

/// V3D's `gpu_stats`: each queue's (name, timestamp ns, busy ns).
pub fn parse_gpu_stats(text: &str) -> Vec<(String, u64, u64)> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.as_slice() {
                [name, ts, _jobs, runtime] => {
                    Some((name.to_string(), ts.parse().ok()?, runtime.parse().ok()?))
                }
                _ => None,
            }
        })
        .collect()
}

/// A DRM descriptor's fdinfo: its client id and each engine's busy ns.
pub fn parse_fdinfo(text: &str) -> Option<(u64, Vec<(String, u64)>)> {
    let mut client = None;
    let mut engines = Vec::new();
    for l in text.lines() {
        let Some((k, v)) = l.split_once(':') else {
            continue;
        };
        let v = v.trim();
        if k == "drm-client-id" {
            client = v.parse().ok();
        } else if let Some(name) = k.strip_prefix("drm-engine-") {
            let ns = v.strip_suffix("ns").unwrap_or(v).trim();
            if let Ok(ns) = ns.parse() {
                engines.push((name.to_string(), ns));
            }
        }
    }
    if engines.is_empty() {
        return None;
    }
    Some((client.unwrap_or(0), engines))
}

/// `/proc/meminfo`: available and total, kB.
pub fn parse_meminfo(text: &str) -> (Option<u64>, Option<u64>) {
    let field = |name: &str| {
        text.lines().find_map(|l| {
            let v = l.strip_prefix(name)?.strip_prefix(':')?;
            v.split_whitespace().next()?.parse().ok()
        })
    };
    (field("MemAvailable"), field("MemTotal"))
}

/// Busy shares between two readings of named counters (`(name, ns)`), over `span_ns`.
fn shares(before: &[(String, u64)], after: &[(String, u64)], span_ns: u64) -> Vec<(String, f32)> {
    if span_ns == 0 {
        return Vec::new();
    }
    after
        .iter()
        .filter_map(|(name, ns)| {
            let was = before.iter().find(|(n, _)| n == name)?.1;
            let busy = ns.saturating_sub(was) as f64 / span_ns as f64 * 100.0;
            Some((name.clone(), busy.min(100.0) as f32))
        })
        .collect()
}

/// Where the sampler reads, found once.
#[derive(Clone, Debug, Default)]
struct Places {
    gpu_stats: Option<PathBuf>,
    under_voltage: Option<PathBuf>,
}

impl Places {
    fn find() -> Places {
        let mut p = Places::default();
        if let Ok(dir) = std::fs::read_dir("/sys/class/drm") {
            let mut cards: Vec<PathBuf> = dir
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("card") && !n.contains('-'))
                })
                .collect();
            cards.sort();
            p.gpu_stats = cards
                .into_iter()
                .map(|c| c.join("device/gpu_stats"))
                .find(|f| f.is_file());
        }
        if let Ok(dir) = std::fs::read_dir("/sys/class/hwmon") {
            p.under_voltage = dir.flatten().map(|e| e.path()).find_map(|h| {
                let name = std::fs::read_to_string(h.join("name")).ok()?;
                (name.trim() == "rpi_volt").then(|| h.join("in0_lcrit_alarm"))
            });
        }
        p
    }
}

/// The raw counters of one reading.
#[derive(Clone, Debug, Default)]
struct Raw {
    stat: Option<(u64, u64, u32)>,
    ours: Option<u64>,
    gpu_whole: Option<(u64, Vec<(String, u64)>)>,
    gpu_ours: Option<(Instant, Vec<(String, u64)>)>,
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// This process's DRM descriptors' engines, each client once.
fn our_engines() -> Option<Vec<(String, u64)>> {
    let mut clients: Vec<u64> = Vec::new();
    let mut sum: Vec<(String, u64)> = Vec::new();
    for e in std::fs::read_dir("/proc/self/fd").ok()?.flatten() {
        let Ok(target) = std::fs::read_link(e.path()) else {
            continue;
        };
        if !target.starts_with("/dev/dri") {
            continue;
        }
        let info = Path::new("/proc/self/fdinfo").join(e.file_name());
        let Some((client, engines)) = read(&info).and_then(|t| parse_fdinfo(&t)) else {
            continue;
        };
        if clients.contains(&client) {
            continue;
        }
        clients.push(client);
        for (name, ns) in engines {
            match sum.iter_mut().find(|(n, _)| *n == name) {
                Some(s) => s.1 += ns,
                None => sum.push((name, ns)),
            }
        }
    }
    (!sum.is_empty()).then_some(sum)
}

impl Raw {
    fn take(places: &Places) -> Raw {
        let gpu_whole = places
            .gpu_stats
            .as_deref()
            .and_then(read)
            .map(|t| parse_gpu_stats(&t))
            .filter(|q| !q.is_empty())
            .map(|q| {
                let ts = q.first().map_or(0, |e| e.1);
                (ts, q.into_iter().map(|(n, _, ns)| (n, ns)).collect())
            });
        let gpu_ours = if gpu_whole.is_none() {
            our_engines().map(|e| (Instant::now(), e))
        } else {
            None
        };
        Raw {
            stat: read(Path::new("/proc/stat")).and_then(|t| parse_stat(&t)),
            ours: read(Path::new("/proc/self/stat")).and_then(|t| parse_self_stat(&t)),
            gpu_whole,
            gpu_ours,
        }
    }
}

/// The figures between two readings, and those of the moment.
fn system(before: &Raw, now: &Raw, places: &Places) -> System {
    let (cpu_box, cpu_ours, cores) = match (before.stat, now.stat) {
        (Some((i0, t0, _)), Some((i1, t1, cores))) if t1 > t0 => {
            let total = (t1 - t0) as f64;
            let busy = total - i1.saturating_sub(i0) as f64;
            let ours = match (before.ours, now.ours) {
                (Some(a), Some(b)) => Some((b.saturating_sub(a) as f64 / total * 100.0) as f32),
                _ => None,
            };
            (Some((busy / total * 100.0) as f32), ours, Some(cores))
        }
        _ => (None, None, now.stat.map(|s| s.2)),
    };
    let gpu = match (
        &before.gpu_whole,
        &now.gpu_whole,
        &before.gpu_ours,
        &now.gpu_ours,
    ) {
        (Some((t0, a)), Some((t1, b)), _, _) => GpuUse::Whole(shares(a, b, t1.saturating_sub(*t0))),
        (_, _, Some((t0, a)), Some((t1, b))) => GpuUse::Ours(shares(
            a,
            b,
            t1.saturating_duration_since(*t0).as_nanos() as u64,
        )),
        _ => GpuUse::NotOffered,
    };
    let num = |p: &str| -> Option<u64> { read(Path::new(p))?.trim().parse().ok() };
    let mhz = match (
        num("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq"),
        num("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq"),
    ) {
        (Some(c), Some(m)) => Some(((c / 1000) as u32, (m / 1000) as u32)),
        _ => None,
    };
    let (free, total) =
        read(Path::new("/proc/meminfo")).map_or((None, None), |t| parse_meminfo(&t));
    System {
        cpu_box,
        cpu_ours,
        cores,
        gpu,
        temp_c: num("/sys/class/thermal/thermal_zone0/temp").map(|m| m as f32 / 1000.0),
        mhz,
        under_voltage: places
            .under_voltage
            .as_deref()
            .and_then(read)
            .map(|v| v.trim() != "0"),
        mem_free_mb: free.map(|k| k / 1024),
        mem_total_mb: total.map(|k| k / 1024),
    }
}

/// The sampler's thread, reading every [`EVERY`] until it is dropped (then joined).
pub struct Sampler {
    stop: Option<Sender<()>>,
    readings: Receiver<System>,
    thread: Option<JoinHandle<()>>,
}

impl Sampler {
    /// Starts the thread; why not, where the system wouldn't.
    pub fn start() -> Result<Sampler, String> {
        let (stop, stopped) = mpsc::channel::<()>();
        let (tx, readings) = mpsc::sync_channel::<System>(2);
        let thread = std::thread::Builder::new()
            .name("home-sampler".to_string())
            .spawn(move || run(&stopped, &tx))
            .map_err(|e| format!("the overlay's sampler couldn't start: {e}"))?;
        Ok(Sampler {
            stop: Some(stop),
            readings,
            thread: Some(thread),
        })
    }

    /// The latest reading since the last call, if one came.
    pub fn latest(&self) -> Option<System> {
        let mut last = None;
        while let Ok(s) = self.readings.try_recv() {
            last = Some(s);
        }
        last
    }
}

fn run(stopped: &Receiver<()>, tx: &SyncSender<System>) {
    let places = Places::find();
    let mut before = Raw::take(&places);
    loop {
        match stopped.recv_timeout(EVERY) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
        let now = Raw::take(&places);
        // a full queue: Home hasn't looked; this reading is dropped, never waited on
        let _ = tx.try_send(system(&before, &now, &places));
        before = now;
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        // the thread sees its stop channel closed within a reading's wait, and ends
        drop(self.stop.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_the_kernels_cpu_counts() {
        let stat = "cpu  100 5 50 800 20 3 2 0 0 0\ncpu0 50 2 25 400 10 1 1 0 0 0\n\
                    cpu1 50 3 25 400 10 2 1 0 0 0\nintr 1 2 3\nctxt 9\n";
        assert_eq!(parse_stat(stat), Some((820, 980, 2)));
        assert_eq!(parse_stat("intr 1\n"), None);
        let me = "698 (tern shell) S 1 698 698 0 -1 4194560 2000 0 0 0 150 40 0 0 20 0 9 0 \
                  400 1000000 3000 18446744073709551615";
        assert_eq!(parse_self_stat(me), Some(190));
        assert_eq!(parse_self_stat("garbage"), None);
    }

    #[test]
    fn it_reads_v3ds_stats_and_a_clients_engines() {
        let stats = "queue\ttimestamp\tjobs\truntime\nbin\t2000000000\t10\t300000000\n\
                     render\t2000000000\t10\t900000000\ntfu\t2000000000\t0\t0\n";
        assert_eq!(
            parse_gpu_stats(stats),
            vec![
                ("bin".to_string(), 2_000_000_000, 300_000_000),
                ("render".to_string(), 2_000_000_000, 900_000_000),
                ("tfu".to_string(), 2_000_000_000, 0),
            ]
        );
        let fdinfo = "pos:\t0\nflags:\t02100002\ndrm-driver:\tv3d\ndrm-client-id:\t7\n\
                      drm-engine-bin: \t1200 ns\nv3d-jobs-bin: \t3 jobs\n\
                      drm-engine-render: \t5000 ns\n";
        assert_eq!(
            parse_fdinfo(fdinfo),
            Some((
                7,
                vec![("bin".to_string(), 1200), ("render".to_string(), 5000)]
            ))
        );
        assert_eq!(parse_fdinfo("pos:\t0\ndrm-driver:\tvc4\n"), None);
    }

    #[test]
    fn busy_shares_are_over_the_time_between_readings() {
        let a = vec![("render".to_string(), 1_000), ("bin".to_string(), 0)];
        let b = vec![("render".to_string(), 6_000), ("bin".to_string(), 30_000)];
        assert_eq!(
            shares(&a, &b, 10_000),
            vec![("render".to_string(), 50.0), ("bin".to_string(), 100.0)]
        );
        assert!(shares(&a, &b, 0).is_empty());
    }

    #[test]
    fn it_reads_memory_and_works_out_the_cpu() {
        let m = "MemTotal:        8000000 kB\nMemFree:  100 kB\nMemAvailable:    4096000 kB\n";
        assert_eq!(parse_meminfo(m), (Some(4_096_000), Some(8_000_000)));
        assert_eq!(parse_meminfo(""), (None, None));
        let before = Raw {
            stat: Some((800, 1000, 4)),
            ours: Some(100),
            ..Raw::default()
        };
        let now = Raw {
            stat: Some((1100, 1400, 4)),
            ours: Some(120),
            ..Raw::default()
        };
        let s = system(&before, &now, &Places::default());
        assert_eq!(s.cpu_box, Some(25.0));
        assert_eq!(s.cpu_ours, Some(5.0));
        assert_eq!(s.cores, Some(4));
        assert_eq!(s.gpu, GpuUse::NotOffered);
        assert_eq!(s.under_voltage, None);
    }

    #[test]
    fn the_sampler_reads_and_stops() {
        // on the build machine: /proc is there, V3D's files may not be; it never fails
        let s = match Sampler::start() {
            Ok(s) => s,
            Err(e) => panic!("{e}"),
        };
        let t0 = Instant::now();
        let mut got = None;
        while got.is_none() && t0.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(50));
            got = s.latest();
        }
        drop(s);
        let got = got.expect("a reading within three seconds");
        assert!(got.cores.is_some_and(|c| c > 0));
        assert!(got.mem_total_mb.is_some());
    }
}
