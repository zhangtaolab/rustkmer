//! Pure-Rust system memory and disk space helpers built on `sysinfo`.
//!
//! All returned memory and disk values are in **bytes** (`sysinfo` native unit).
//! Replaces the unmaintained `sys-info` crate, which compiled C code via `cc`
//! and reported `/proc/meminfo` values in KiB on Linux.

use sysinfo::{Disks, System};

/// Snapshot of physical memory totals in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryInfoBytes {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

/// Return current `(total, available)` physical memory in bytes, or `None`
/// if the platform reports zero total memory.
pub fn memory_info_bytes() -> Option<MemoryInfoBytes> {
    let mut sys = System::new().ok()?;
    sys.refresh_memory();
    let total_bytes = sys.total_memory();
    let available_bytes = sys.available_memory();
    if total_bytes == 0 {
        None
    } else {
        Some(MemoryInfoBytes {
            total_bytes,
            available_bytes,
        })
    }
}

/// Aggregate free disk space in bytes across all enumerated local filesystems.
///
/// Preserves the legacy aggregate precheck semantics of `sys-info::disk_info()`
/// while reading `available_space()` directly in bytes (no KB scaling guesswork).
/// Returns `None` when no filesystems are enumerated so callers skip the
/// precheck rather than failing closed on an unavailable estimate.
pub fn aggregate_free_disk_bytes() -> Option<u64> {
    let disks = Disks::new_with_refreshed_list().ok()?;
    if disks.is_empty() {
        return None;
    }
    Some(disks.iter().map(|d| d.available_space()).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_info_returns_bytes_consistent_with_proc_meminfo() {
        let info = memory_info_bytes().expect("system must report physical memory");
        assert!(info.total_bytes > 0);
        assert!(info.available_bytes <= info.total_bytes);

        #[cfg(target_os = "linux")]
        {
            // Cross-check MemAvailable (kB in /proc/meminfo) converted to bytes
            // within a generous 25% runtime fluctuation bound.
            let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap();
            let avail_kb: u64 = meminfo
                .lines()
                .find(|l| l.starts_with("MemAvailable:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
                .unwrap();
            let expected_bytes = avail_kb * 1024;
            let diff = info.available_bytes.abs_diff(expected_bytes);
            assert!(
                diff * 4 <= expected_bytes,
                "sysinfo available bytes {} diverges from /proc/meminfo bytes {}",
                info.available_bytes,
                expected_bytes
            );
        }
    }

    #[test]
    fn aggregate_free_disk_bytes_returns_positive_bytes() {
        let free = aggregate_free_disk_bytes().expect("disks must be enumerable on CI host");
        assert!(
            free > 1024 * 1024,
            "expected more than 1 MiB free disk, got {}",
            free
        );
    }
}
