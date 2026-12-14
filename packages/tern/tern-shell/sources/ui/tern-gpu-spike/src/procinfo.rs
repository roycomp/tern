// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Memory and GPU use from /proc: the process's RSS (`/proc/self/status`), the CMA pool the
//! display's buffers come from (`/proc/meminfo`), and V3D's own account per DRM client
//! (`/proc/self/fdinfo`: v3d's busy time per queue and its memory, Linux 6.18
//! drivers/gpu/drm/v3d/v3d_drv.c `v3d_show_fdinfo`, drm_file.c `drm_show_memory_stats`).

use std::fs;

/// One DRM client's fdinfo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FdInfo {
    pub driver: Option<String>,
    pub client_id: Option<u64>,
    /// `drm-engine-<queue>`: busy time in ns per V3D queue (bin, render, tfu, csd, ...).
    pub engines: Vec<(String, u64)>,
    /// `drm-total-memory`, bytes.
    pub total_bytes: Option<u64>,
    /// `drm-resident-memory`, bytes.
    pub resident_bytes: Option<u64>,
}

fn size_bytes(v: &str) -> Option<u64> {
    let mut parts = v.split_whitespace();
    let n: u64 = parts.next()?.parse().ok()?;
    let unit = match parts.next() {
        None => 1,
        Some("KiB") => 1 << 10,
        Some("MiB") => 1 << 20,
        Some("GiB") => 1 << 30,
        Some(_) => return None,
    };
    n.checked_mul(unit)
}

pub fn parse_fdinfo(text: &str) -> FdInfo {
    let mut f = FdInfo::default();
    for l in text.lines() {
        let Some((key, value)) = l.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if key == "drm-driver" {
            f.driver = Some(value.to_string());
        } else if key == "drm-client-id" {
            f.client_id = value.parse().ok();
        } else if let Some(queue) = key.strip_prefix("drm-engine-") {
            let ns = value
                .strip_suffix("ns")
                .map(str::trim)
                .and_then(|n| n.parse().ok());
            if let Some(ns) = ns {
                f.engines.push((queue.to_string(), ns));
            }
        } else if key == "drm-total-memory" {
            f.total_bytes = size_bytes(value);
        } else if key == "drm-resident-memory" {
            f.resident_bytes = size_bytes(value);
        }
    }
    f
}

/// A `Name:   1234 kB` field of /proc/meminfo or /proc/self/status, in kB.
pub fn kb_field(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if k.trim() != name {
            return None;
        }
        v.split_whitespace().next()?.parse().ok()
    })
}

/// The v3d clients this process has open (Mesa's render-node fds among them), each once.
pub fn v3d_clients() -> Vec<FdInfo> {
    let mut out: Vec<FdInfo> = Vec::new();
    let Ok(dir) = fs::read_dir("/proc/self/fd") else {
        return out;
    };
    for e in dir.flatten() {
        let Ok(target) = fs::read_link(e.path()) else {
            continue;
        };
        if !target.to_string_lossy().starts_with("/dev/dri/") {
            continue;
        }
        let info_path = format!("/proc/self/fdinfo/{}", e.file_name().to_string_lossy());
        let Ok(text) = fs::read_to_string(info_path) else {
            continue;
        };
        let info = parse_fdinfo(&text);
        if info.driver.as_deref() != Some("v3d") {
            continue;
        }
        // a duplicated fd is the same client
        if info.client_id.is_some() && out.iter().any(|o| o.client_id == info.client_id) {
            continue;
        }
        out.push(info);
    }
    out
}

/// Summed busy ns of the queues named, over the clients.
pub fn engine_ns(clients: &[FdInfo], queue: &str) -> u64 {
    clients
        .iter()
        .flat_map(|c| c.engines.iter())
        .filter(|(q, _)| q == queue)
        .map(|(_, ns)| ns)
        .sum()
}

/// The memory line's numbers.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    pub rss_kb: Option<u64>,
    pub hwm_kb: Option<u64>,
    pub cma_free_kb: Option<u64>,
    pub cma_total_kb: Option<u64>,
    pub v3d_total: Option<u64>,
    pub v3d_resident: Option<u64>,
}

pub fn memory() -> Memory {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let clients = v3d_clients();
    let sum = |f: fn(&FdInfo) -> Option<u64>| -> Option<u64> {
        let v: Vec<u64> = clients.iter().filter_map(f).collect();
        (!v.is_empty()).then(|| v.iter().sum())
    };
    Memory {
        rss_kb: kb_field(&status, "VmRSS"),
        hwm_kb: kb_field(&status, "VmHWM"),
        cma_free_kb: kb_field(&meminfo, "CmaFree"),
        cma_total_kb: kb_field(&meminfo, "CmaTotal"),
        v3d_total: sum(|c| c.total_bytes),
        v3d_resident: sum(|c| c.resident_bytes),
    }
}

fn mib_kb(kb: Option<u64>) -> String {
    kb.map_or("n/a".to_string(), |v| {
        format!("{:.1} MiB", v as f64 / 1024.0)
    })
}

fn mib_b(b: Option<u64>) -> String {
    b.map_or("n/a".to_string(), |v| {
        format!("{:.1} MiB", v as f64 / (1024.0 * 1024.0))
    })
}

/// The body of a memory line.
pub fn memory_text(stage: &str, m: &Memory) -> String {
    format!(
        "memory {stage}: rss {} (peak {}), cma free {} of {}, v3d buffers {} ({} resident)",
        mib_kb(m.rss_kb),
        mib_kb(m.hwm_kb),
        mib_kb(m.cma_free_kb),
        mib_kb(m.cma_total_kb),
        mib_b(m.v3d_total),
        mib_b(m.v3d_resident),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // as v3d_show_fdinfo and drm_show_memory_stats print it
    const FDINFO: &str = "pos:\t0\nflags:\t02100002\nmnt_id:\t26\nino:\t123\n\
        drm-driver:\tv3d\ndrm-client-id:\t7\ndrm-engine-bin: \t1200345 ns\n\
        v3d-jobs-bin: \t12 jobs\ndrm-engine-render: \t98765432 ns\nv3d-jobs-render: \t12 jobs\n\
        drm-engine-tfu: \t0 ns\ndrm-engine-cpu: \t5000 ns\ndrm-total-memory:\t34 MiB\n\
        drm-shared-memory:\t24300 KiB\ndrm-resident-memory:\t30 MiB\n\
        drm-purgeable-memory:\t0\n";

    #[test]
    fn v3d_s_fdinfo() {
        let f = parse_fdinfo(FDINFO);
        assert_eq!(f.driver.as_deref(), Some("v3d"));
        assert_eq!(f.client_id, Some(7));
        assert_eq!(
            f.engines,
            vec![
                ("bin".to_string(), 1_200_345),
                ("render".to_string(), 98_765_432),
                ("tfu".to_string(), 0),
                ("cpu".to_string(), 5000),
            ]
        );
        assert_eq!(f.total_bytes, Some(34 << 20));
        assert_eq!(f.resident_bytes, Some(30 << 20));
        let two = [f.clone(), f];
        assert_eq!(engine_ns(&two, "render"), 2 * 98_765_432);
        assert_eq!(engine_ns(&two, "csd"), 0);
        assert_eq!(size_bytes("512"), Some(512));
        assert_eq!(size_bytes("2 KiB"), Some(2048));
        assert_eq!(size_bytes("2 TiB"), None);
        assert_eq!(parse_fdinfo("garbage\n:::\n"), FdInfo::default());
    }

    #[test]
    fn kb_fields() {
        let meminfo = "MemTotal:        4140560 kB\nCmaTotal:         524288 kB\n\
                       CmaFree:          512512 kB\n";
        assert_eq!(kb_field(meminfo, "CmaTotal"), Some(524_288));
        assert_eq!(kb_field(meminfo, "CmaFree"), Some(512_512));
        assert_eq!(kb_field(meminfo, "Cma"), None);
        let status = "Name:\ttern-gpu-spike\nVmHWM:\t   20480 kB\nVmRSS:\t   10240 kB\n";
        assert_eq!(kb_field(status, "VmRSS"), Some(10_240));
        let m = Memory {
            rss_kb: Some(10_240),
            hwm_kb: Some(20_480),
            cma_free_kb: Some(512_512),
            cma_total_kb: Some(524_288),
            v3d_total: Some(34 << 20),
            v3d_resident: None,
        };
        assert_eq!(
            memory_text("start", &m),
            "memory start: rss 10.0 MiB (peak 20.0 MiB), cma free 500.5 MiB of 512.0 MiB, \
             v3d buffers 34.0 MiB (n/a resident)"
        );
    }
}
