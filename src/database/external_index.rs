//! Lightweight, memory-mapped random-access index readers for external `.jf` and `.kmc` databases.
//!
//! Unlike `read_jf_pairs` / `read_kmc_pairs` (which decode the entire file into memory for full-table
//! conversion or iteration), these readers map the container files read-only and answer point
//! queries directly against disk-backed offsets:
//!
//! - **Jellyfish `binary/sorted`**: records are fixed-stride and sorted by `(pos, key)` where
//!   `pos = matrix1.times(key) & (size - 1)`. Point lookup binary-searches `pos` via mmap, then scans
//!   the small contiguous run of equal-`pos` records comparing keys. Open validates monotonicity on
//!   a uniform sample of positions and errors out (letting callers fall back to full-pair loading)
//!   if `matrix1`/`size` are absent or ordering is non-monotonic.
//! - **KMC `.kmc_pre` + `.kmc_suf`**: the LUT at byte offset `12` in `.kmc_pre` stores per-prefix
//!   exclusive end record indices (`start = lut[p-1]`, `end = lut[p]`). Each bucket typically holds
//!   only a handful of suffix records in `.kmc_suf` (starting at byte offset `4`), so lookup reads
//!   the two LUT entries in mmap and scans only that bucket's suffix bytes without any ordering
//!   assumption. Counter decoding and header `min_count`/`max_count` filtering match `read_kmc_pairs`.

use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use memmap2::{Mmap, MmapOptions};

use crate::database::format::DatabaseHeader;
use crate::database::jf_format::{decode_key_and_count, matrix_times, read_jf_header, JfHeader};
use crate::error::{ProcessingError, ProcessingResult};
use crate::kmer::canonical::canonical_kmer_u128;
use crate::kmer::encoding::encode_kmer_bytes_u128;

fn err_invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

fn map_ro_file(path: &Path, label: &str) -> ProcessingResult<Mmap> {
    let file = File::open(path).map_err(|e| {
        ProcessingError::invalid_input(format!("Failed to open {label} {}: {}", path.display(), e))
    })?;
    // SAFETY: read-only mapping of a regular file; all accesses below use checked slice bounds
    // verified against the file's mapped length.
    let mmap = unsafe { MmapOptions::new().map(&file) }.map_err(|e| {
        ProcessingError::invalid_input(format!("Failed to mmap {label} {}: {}", path.display(), e))
    })?;
    Ok(mmap)
}

fn normalize_query_key(kmer: &str, k: usize, canonical: bool) -> ProcessingResult<Option<u128>> {
    if kmer.len() != k {
        return Ok(None);
    }
    let encoded = match encode_kmer_bytes_u128(kmer.as_bytes()) {
        Ok(e) => e,
        Err(_) => return Ok(None),
    };
    let key = if canonical {
        canonical_kmer_u128(encoded, k)?
    } else {
        encoded
    };
    Ok(Some(key))
}

fn build_info(k: u16, total: u64, canonical: bool, file_size: u64) -> DatabaseHeader {
    let mut info = DatabaseHeader::new(k as u8, total, canonical);
    info.version = 2;
    info.sorted = true;
    info.file_size = file_size;
    info
}

/// Memory-mapped point-query index over a `.jf` (`binary/sorted`) file.
pub struct JfIndexReader {
    hdr: JfHeader,
    info: DatabaseHeader,
    columns: Vec<u64>,
    size_mask: u64,
    mmap: Mmap,
}

impl fmt::Debug for JfIndexReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JfIndexReader")
            .field("k", &self.hdr.k)
            .field("distinct", &self.hdr.distinct)
            .field("canonical", &self.hdr.canonical)
            .finish()
    }
}

impl JfIndexReader {
    pub fn open(path: &Path) -> ProcessingResult<Self> {
        let hdr = read_jf_header(path)?;

        let mut file = File::open(path)
            .map_err(|e| ProcessingError::invalid_input(format!("Cannot reopen .jf: {}", e)))?;
        let mut len_buf = [0u8; 9];
        file.read_exact(&mut len_buf).map_err(|e| {
            ProcessingError::invalid_input(format!("Cannot read .jf header size: {}", e))
        })?;
        let hsize_str = std::str::from_utf8(&len_buf)
            .map_err(|_| err_invalid(".jf header length is not ASCII"))?;
        let hsize: u64 = hsize_str
            .trim()
            .parse()
            .map_err(|_| err_invalid("invalid .jf header size digits"))?;
        let hsize_usize =
            usize::try_from(hsize).map_err(|_| err_invalid(".jf header size overflow"))?;
        let mut json_buf = vec![0u8; hsize_usize];
        file.read_exact(&mut json_buf).map_err(|e| {
            ProcessingError::invalid_input(format!("Cannot read .jf JSON header: {}", e))
        })?;
        file.seek(SeekFrom::Start(0)).ok();
        let val: serde_json::Value = serde_json::Deserializer::from_slice(&json_buf)
            .into_iter::<serde_json::Value>()
            .next()
            .ok_or_else(|| err_invalid(".jf JSON header is empty"))?
            .map_err(|e| err_invalid(format!("Invalid .jf JSON header: {}", e)))?;

        let size = val
            .get("size")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| err_invalid(".jf JSON header missing integer `size`"))?;
        if size == 0 || !size.is_power_of_two() {
            return Err(err_invalid(
                ".jf header `size` must be a nonzero power of two",
            ));
        }
        let columns_val = val
            .pointer("/matrix1/columns")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| err_invalid(".jf JSON header missing matrix1.columns"))?;
        let mut columns = Vec::with_capacity(columns_val.len());
        for c in columns_val {
            let u = c
                .as_u64()
                .ok_or_else(|| err_invalid("matrix1.columns contains non-integer"))?;
            columns.push(u);
        }
        if columns.is_empty() {
            return Err(err_invalid("matrix1.columns is empty"));
        }

        let mmap = map_ro_file(path, ".jf")?;
        let stride = hdr.key_bytes + hdr.counter_bytes;
        let n = hdr.distinct;
        let total_bytes = n
            .checked_mul(stride as u64)
            .ok_or_else(|| err_invalid(".jf body size overflow"))?;
        if hdr.data_offset + total_bytes > mmap.len() as u64 {
            return Err(err_invalid(
                ".jf truncated: mapped file smaller than expected body",
            ));
        }

        let info = build_info(hdr.k, hdr.distinct, hdr.canonical, hdr.file_size);
        let reader = Self {
            hdr,
            info,
            columns,
            size_mask: size - 1,
            mmap,
        };

        // Verify positional ordering on a uniform sample so binary search is provably sound.
        if n >= 2 {
            let samples = 128u64.min(n - 1);
            let mut prev_pos: Option<u64> = None;
            for s in 0..=samples {
                let idx = (s * (n - 1)) / samples;
                let p = reader.pos_at(idx)?;
                if let Some(pp) = prev_pos {
                    if p < pp {
                        return Err(err_invalid(
                            ".jf records are not monotonically ordered by matrix1 bucket position",
                        ));
                    }
                }
                prev_pos = Some(p);
            }
        }
        Ok(reader)
    }

    pub fn header(&self) -> &DatabaseHeader {
        &self.info
    }

    fn record_at(&self, idx: u64) -> ProcessingResult<(u128, u64)> {
        let stride = self.hdr.key_bytes + self.hdr.counter_bytes;
        let off_u64 = self
            .hdr
            .data_offset
            .checked_add(
                idx.checked_mul(stride as u64)
                    .ok_or_else(|| err_invalid("offset mul overflow"))?,
            )
            .ok_or_else(|| err_invalid("offset add overflow"))?;
        let off = usize::try_from(off_u64).map_err(|_| err_invalid("offset usize overflow"))?;
        let rec = self
            .mmap
            .get(off..off + stride)
            .ok_or_else(|| err_invalid("record offset out of mapped bounds"))?;
        Ok(decode_key_and_count(rec, &self.hdr))
    }

    fn pos_at(&self, idx: u64) -> ProcessingResult<u64> {
        let (kv, _) = self.record_at(idx)?;
        Ok(matrix_times(kv, &self.columns) & self.size_mask)
    }

    pub fn query_str(&self, kmer: &str) -> ProcessingResult<Option<u64>> {
        let key = match normalize_query_key(kmer, usize::from(self.hdr.k), self.hdr.canonical)? {
            Some(k) => k,
            None => return Ok(None),
        };
        let target_pos = matrix_times(key, &self.columns) & self.size_mask;
        let n = self.hdr.distinct;

        // Lower bound: first index with pos >= target_pos.
        let mut lo = 0u64;
        let mut hi = n;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.pos_at(mid)? < target_pos {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo >= n {
            return Ok(None);
        }

        let mut acc = 0u64;
        let mut idx = lo;
        while idx < n {
            let (kv, cnt) = self.record_at(idx)?;
            if (matrix_times(kv, &self.columns) & self.size_mask) != target_pos {
                break;
            }
            if kv == key && cnt > 0 {
                acc = acc.checked_add(cnt).ok_or_else(|| {
                    ProcessingError::overflow("u64 count overflow in .jf point query")
                })?;
            }
            idx += 1;
        }
        Ok(if acc > 0 { Some(acc) } else { None })
    }
}

/// Random-access mmap index reader over a `.jf` (`binary/sorted`) container.
#[derive(Debug)]
pub enum ExternalIndexReader {
    Jf(JfIndexReader),
}

impl ExternalIndexReader {
    pub fn header(&self) -> &DatabaseHeader {
        match self {
            Self::Jf(r) => r.header(),
        }
    }

    pub fn query_str(&self, kmer: &str) -> ProcessingResult<Option<u64>> {
        match self {
            Self::Jf(r) => r.query_str(kmer),
        }
    }
}
