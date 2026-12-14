// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! How much CMA (the kernel's contiguous memory, where the Pi's decoder puts its frames) is
//! free, for the journal's lines about the HEVC decoder. Kept apart from the Pi's backend so
//! the parsing is tested on any machine.

/// CMA's free and total KiB from `/proc/meminfo` (`CmaFree`, `CmaTotal`), where the kernel
/// has them.
pub(crate) fn kib() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    from_meminfo(&text)
}

/// [`kib`] from the text of `/proc/meminfo`: `None` unless both fields are there.
fn from_meminfo(text: &str) -> Option<(u64, u64)> {
    let field = |name: &str| {
        text.lines().find_map(|l| {
            l.strip_prefix(name)?
                .trim()
                .strip_suffix("kB")?
                .trim()
                .parse()
                .ok()
        })
    };
    Some((field("CmaFree:")?, field("CmaTotal:")?))
}

#[cfg(test)]
mod tests {
    use super::from_meminfo;

    #[test]
    fn cma_comes_from_meminfo_when_both_fields_are_there() {
        let text = "MemTotal:        8245632 kB\n\
                    MemFree:         7012345 kB\n\
                    CmaTotal:         524288 kB\n\
                    CmaFree:          492032 kB\n\
                    HugePages_Total:       0\n";
        assert_eq!(from_meminfo(text), Some((492_032, 524_288)));
        // without CmaTotal (a kernel without CMA), or a field that isn't a number
        assert_eq!(
            from_meminfo("MemTotal: 8245632 kB\nCmaFree: 492032 kB\n"),
            None
        );
        assert_eq!(
            from_meminfo("CmaTotal: 524288 kB\nCmaFree: lots kB\n"),
            None
        );
        assert_eq!(from_meminfo(""), None);
    }
}
