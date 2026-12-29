//! Self-describing mmap binary-searchable large-k database container.
//!
//! Layout:
//! - Header (24 bytes):
//!   `[magic 8B = b"RKDBK1\0\0"][k u16 LE][canonical u8][flags u8][reserved u32 = 0][record_count u64 LE]`
//! - Body: `record_count` fixed-stride records sorted strictly ascending by key
//!   (no duplicates, all counts >= 1), stride = `kb + 8` where `kb = ceil(2*k/8)`:
//!   `key` as `kb` big-endian bytes of low `2k` bits, `count` as `u64` little-endian.

use std::fs::File;
use std::io::Write;
use std::path::Path;

use memmap2::{Mmap, MmapOptions};

use crate::database::format::DatabaseHeader;
use crate::error::{ProcessingError, ProcessingResult};
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy, LARGE_BUFFER_CAPACITY};
use crate::largek::kmer::BigKmer;

pub const LARGEK_MAGIC: [u8; 8] = *b"RKDBK1\0\0";
pub const LARGEK_HEADER_LEN: usize = 24;
pub const LARGEK_FORMAT_VERSION: u16 = 1;

#[inline]
pub const fn key_bytes_for_k(k: usize) -> usize {
    (2 * k).div_ceil(8)
}

/// Atomically write sorted unique `(key, count)` records to a large-k container.
pub fn write_largek_db(
    path: &Path,
    k: usize,
    canonical: bool,
    records: &[(BigKmer, u64)],
    policy: OverwritePolicy,
) -> ProcessingResult<()> {
    if !(1..=256).contains(&k) {
        return Err(ProcessingError::usage(format!(
            "large-k container requires k in 1..=256, got {k}"
        )));
    }
    for (i, (key, count)) in records.iter().enumerate() {
        if *count == 0 {
            return Err(ProcessingError::invalid_input(format!(
                "large-k record {i} has zero count; counts must be >= 1"
            )));
        }
        if i > 0 && records[i - 1].0 >= *key {
            return Err(ProcessingError::invalid_input(format!(
                "large-k records must be strictly ascending with no duplicates (index {i})"
            )));
        }
    }

    let kb = key_bytes_for_k(k);
    let stride = kb + 8;
    let mut writer = AtomicFileWriter::with_capacity(path, policy, LARGE_BUFFER_CAPACITY)?;

    let mut header = [0u8; LARGEK_HEADER_LEN];
    header[0..8].copy_from_slice(&LARGEK_MAGIC);
    header[8..10].copy_from_slice(&(k as u16).to_le_bytes());
    header[10] = u8::from(canonical);
    header[11] = 1; // flag bit 0: records sorted ascending
    header[16..24].copy_from_slice(&(records.len() as u64).to_le_bytes());
    writer
        .write_all(&header)
        .map_err(|e| ProcessingError::with_context("Failed to write large-k header", e))?;

    let mut rec_buf = vec![0u8; stride];
    for (key, count) in records {
        rec_buf[..kb].copy_from_slice(&key.to_be_bytes_compact(kb));
        rec_buf[kb..].copy_from_slice(&count.to_le_bytes());
        writer
            .write_all(&rec_buf)
            .map_err(|e| ProcessingError::with_context("Failed to write large-k record", e))?;
    }
    writer.commit()
}

/// Read-only memory-mapped large-k database with O(log N) binary search.
#[derive(Debug)]
pub struct LargeKReader {
    mmap: Mmap,
    k: usize,
    canonical: bool,
    record_count: u64,
    stride: usize,
    kb: usize,
    file_size: u64,
    info: DatabaseHeader,
}

impl LargeKReader {
    pub fn open(path: &Path) -> ProcessingResult<Self> {
        let file = File::open(path).map_err(|e| {
            ProcessingError::with_context(
                format!("Cannot open large-k database {}", path.display()),
                e,
            )
        })?;
        let file_size = file
            .metadata()
            .map_err(|e| ProcessingError::with_context("Cannot stat large-k database", e))?
            .len();
        if file_size < LARGEK_HEADER_LEN as u64 {
            return Err(ProcessingError::invalid_input(format!(
                "Truncated large-k database {}: {} bytes (< {LARGEK_HEADER_LEN})",
                path.display(),
                file_size
            )));
        }
        let mmap = unsafe { MmapOptions::new().map(&file) }.map_err(|e| {
            ProcessingError::with_context(
                format!("Cannot mmap large-k database {}", path.display()),
                e,
            )
        })?;
        if mmap[0..8] != LARGEK_MAGIC {
            return Err(ProcessingError::invalid_input(format!(
                "Invalid large-k magic in {}",
                path.display()
            )));
        }
        let k = usize::from(u16::from_le_bytes([mmap[8], mmap[9]]));
        if !(1..=256).contains(&k) {
            return Err(ProcessingError::invalid_input(format!(
                "Invalid k={k} in large-k database header {} (expected 1..=256)",
                path.display()
            )));
        }
        let canonical = match mmap[10] {
            0 => false,
            1 => true,
            other => {
                return Err(ProcessingError::invalid_input(format!(
                    "Invalid canonical flag {other} in large-k database {}",
                    path.display()
                )))
            }
        };
        let record_count = u64::from_le_bytes(mmap[16..24].try_into().expect("8-byte slice"));
        let kb = key_bytes_for_k(k);
        let stride = kb + 8;
        let body_bytes = record_count
            .checked_mul(stride as u64)
            .ok_or_else(|| ProcessingError::invalid_input("large-k record byte count overflow"))?;
        let expected_len = (LARGEK_HEADER_LEN as u64)
            .checked_add(body_bytes)
            .ok_or_else(|| {
                ProcessingError::invalid_input("large-k expected file length overflow")
            })?;
        if expected_len != file_size {
            return Err(ProcessingError::invalid_input(format!(
                "Corrupt large-k database {}: header declares {record_count} records requiring {expected_len} bytes, file has {file_size} bytes",
                path.display()
            )));
        }

        let mut info = DatabaseHeader::new(k as u8, record_count, canonical);
        info.version = LARGEK_FORMAT_VERSION;
        info.sorted = true;
        info.data_offset = LARGEK_HEADER_LEN as u64;
        info.unique_kmers = record_count;
        info.file_size = file_size;

        Ok(Self {
            mmap,
            k,
            canonical,
            record_count,
            stride,
            kb,
            file_size,
            info,
        })
    }

    pub fn k(&self) -> usize {
        self.k
    }

    pub fn canonical(&self) -> bool {
        self.canonical
    }

    pub fn record_count(&self) -> u64 {
        self.record_count
    }

    pub fn file_size(&self) -> u64 {
        self.file_size
    }

    pub fn info_header(&self) -> &DatabaseHeader {
        &self.info
    }

    #[inline]
    fn record_slice(&self, idx: u64) -> &[u8] {
        let start = LARGEK_HEADER_LEN + (idx as usize) * self.stride;
        &self.mmap[start..start + self.stride]
    }

    /// Binary-search a pre-encoded (and canonicalized if applicable) `BigKmer`.
    pub fn query_key(&self, key: &BigKmer) -> Option<u64> {
        let needle = key.to_be_bytes_compact(self.kb);
        let mut lo = 0u64;
        let mut hi = self.record_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let rec = self.record_slice(mid);
            match rec[..self.kb].cmp(needle.as_slice()) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    return Some(u64::from_le_bytes(rec[self.kb..].try_into().ok()?))
                }
            }
        }
        None
    }

    /// Stream records in sorted order. Rejects zero counts or unsorted/duplicate keys.
    pub fn for_each<F: FnMut(BigKmer, u64) -> ProcessingResult<()>>(
        &self,
        mut f: F,
    ) -> ProcessingResult<()> {
        let mut prev: Option<BigKmer> = None;
        for idx in 0..self.record_count {
            let rec = self.record_slice(idx);
            let key = BigKmer::from_be_bytes_compact(&rec[..self.kb], self.k);
            let count = u64::from_le_bytes(rec[self.kb..].try_into().expect("8-byte count"));
            if count == 0 {
                return Err(ProcessingError::invalid_input(format!(
                    "Large-k database record {idx} has zero count"
                )));
            }
            if let Some(p) = prev {
                if p >= key {
                    return Err(ProcessingError::invalid_input(format!(
                        "Large-k database keys are not strictly ascending at record {idx}"
                    )));
                }
            }
            prev = Some(key);
            f(key, count)?;
        }
        Ok(())
    }

    /// Collect sorted unique `(key, count)` records (validating sort order and positive counts).
    pub fn to_sorted_pairs(&self) -> ProcessingResult<Vec<(BigKmer, u64)>> {
        let mut out = Vec::with_capacity(self.record_count.min(10_000_000) as usize);
        self.for_each(|k, c| {
            out.push((k, c));
            Ok(())
        })?;
        Ok(out)
    }
}
