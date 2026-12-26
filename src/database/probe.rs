//! Single fixed-stride sorted-slice point lookup primitive (`probe_sorted_slice`) and
//! lock-free point-probe index-access statistics (`IndexStats`).
//!
//! Architecture invariant (master plan §3.3-1):
//! All online sorted point queries funnel through `probe_sorted_slice` on a byte slice.
//! `mmap` (memmap2) and `pread` (or a preloaded in-memory `Vec<u8>`) merely supply `bytes`.

use std::sync::atomic::{AtomicU64, Ordering};

/// Byte order of the `key_bytes` big/little-endian unsigned integer key at the start of each record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyByteOrder {
    LittleEndian,
    BigEndian,
}

/// Binary search `target` over a contiguous slice of fixed-stride records.
///
/// - `bytes` holds fixed-stride records with no embedded headers.
/// - `stride` is the full record byte width (`>= key_bytes`); `key_bytes` in `1..=16` is the key width.
/// - The key occupies the first `key_bytes` bytes of each record in `order` byte order.
///
/// Returns `Some(byte_offset_of_record_start)` (relative to `bytes`) on exact match, `None` otherwise.
/// Pure safe Rust slice `.get()` access: arbitrary or truncated byte slices never panic.
pub fn probe_sorted_slice(
    bytes: &[u8],
    stride: usize,
    key_bytes: usize,
    order: KeyByteOrder,
    target: u128,
) -> Option<usize> {
    if stride == 0 || key_bytes == 0 || key_bytes > 16 || stride < key_bytes {
        return None;
    }
    let n = bytes.len() / stride;
    if n == 0 {
        return None;
    }

    let read_key = |idx: usize| -> Option<u128> {
        let start = idx.checked_mul(stride)?;
        let end = start.checked_add(key_bytes)?;
        let kb = bytes.get(start..end)?;
        let mut buf = [0u8; 16];
        match order {
            KeyByteOrder::BigEndian => {
                buf[16 - key_bytes..].copy_from_slice(kb);
                Some(u128::from_be_bytes(buf))
            }
            KeyByteOrder::LittleEndian => {
                buf[..key_bytes].copy_from_slice(kb);
                Some(u128::from_le_bytes(buf))
            }
        }
    };

    let mut lo: usize = 0;
    let mut hi: usize = n;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let k = read_key(mid)?;
        if k < target {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo < n {
        let first = read_key(lo)?;
        if first == target {
            return lo.checked_mul(stride);
        }
    }
    None
}

/// Plain `u64` snapshot of index/point-lookup access counters (for index-access unit tests and diagnostics).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexStats {
    pub probe_calls: u64,
    pub bucket_comparisons: u64,
    pub block_offset_lookups: u64,
    pub block_header_reads: u64,
    pub sequential_block_scans: u64,
    pub probe_sorted_slice_calls: u64,
}

/// Lock-free atomic counter holder stored inside readers so `&self` probes stay `Send + Sync`.
#[derive(Debug, Default)]
pub(crate) struct IndexStatsAtomic {
    probe_calls: AtomicU64,
    bucket_comparisons: AtomicU64,
    block_offset_lookups: AtomicU64,
    block_header_reads: AtomicU64,
    sequential_block_scans: AtomicU64,
    probe_sorted_slice_calls: AtomicU64,
}

impl IndexStatsAtomic {
    #[inline]
    pub(crate) fn inc_probe_calls(&self) {
        self.probe_calls.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn inc_bucket_comparisons(&self) {
        self.bucket_comparisons.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn inc_block_offset_lookups(&self) {
        self.block_offset_lookups.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn inc_block_header_reads(&self) {
        self.block_header_reads.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn inc_probe_sorted_slice_calls(&self) {
        self.probe_sorted_slice_calls
            .fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn snapshot(&self) -> IndexStats {
        IndexStats {
            probe_calls: self.probe_calls.load(Ordering::Relaxed),
            bucket_comparisons: self.bucket_comparisons.load(Ordering::Relaxed),
            block_offset_lookups: self.block_offset_lookups.load(Ordering::Relaxed),
            block_header_reads: self.block_header_reads.load(Ordering::Relaxed),
            sequential_block_scans: self.sequential_block_scans.load(Ordering::Relaxed),
            probe_sorted_slice_calls: self.probe_sorted_slice_calls.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn reset(&self) {
        self.probe_calls.store(0, Ordering::Relaxed);
        self.bucket_comparisons.store(0, Ordering::Relaxed);
        self.block_offset_lookups.store(0, Ordering::Relaxed);
        self.block_header_reads.store(0, Ordering::Relaxed);
        self.sequential_block_scans.store(0, Ordering::Relaxed);
        self.probe_sorted_slice_calls.store(0, Ordering::Relaxed);
    }
}
