//! Self-describing mmap binary-searchable large-k database container.
//!
//! Layout:
//! - Header (24 bytes):
//!   `[magic 8B = b"RKDBK1\0\0"][k u16 LE][canonical u8][flags u8][reserved u32][record_count u64 LE]`
//!   Byte `12` (first byte of `reserved`) is `count_width`: `0` (legacy default) or
//!   `8` mean an 8-byte `u64 LE` count; `1`, `2`, `4` select `u8`, `u16 LE`, `u32 LE`.
//! - Body: `record_count` fixed-stride records sorted strictly ascending by key
//!   (no duplicates, all counts >= 1), stride = `kb + count_width` where `kb = ceil(2*k/8)`:
//!   `key` as `kb` big-endian bytes of low `2k` bits, `count` as little-endian integer.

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

const PREFIX_LUT_BITS: usize = 12;
const PREFIX_LUT_SIZE: usize = 1 << PREFIX_LUT_BITS;

#[inline]
pub const fn key_bytes_for_k(k: usize) -> usize {
    (2 * k).div_ceil(8)
}

/// Decode the header `count_width` byte (`0` means legacy 8-byte counts).
pub fn count_width_from_header(byte12: u8) -> ProcessingResult<usize> {
    match byte12 {
        0 => Ok(8),
        1 | 2 | 4 | 8 => Ok(usize::from(byte12)),
        other => Err(ProcessingError::invalid_input(format!(
            "Invalid large-k count_width byte {other} (expected 0, 1, 2, 4, or 8)"
        ))),
    }
}

/// Choose the smallest count byte width that represents every count in `0..=max_count`.
pub fn count_width_for_max(max_count: u64) -> usize {
    if max_count <= u64::from(u8::MAX) {
        1
    } else if max_count <= u64::from(u16::MAX) {
        2
    } else if max_count <= u64::from(u32::MAX) {
        4
    } else {
        8
    }
}

#[inline]
fn encode_count(dst: &mut [u8], count: u64) {
    match dst.len() {
        1 => dst[0] = count as u8,
        2 => dst.copy_from_slice(&(count as u16).to_le_bytes()),
        4 => dst.copy_from_slice(&(count as u32).to_le_bytes()),
        _ => dst.copy_from_slice(&count.to_le_bytes()),
    }
}

#[inline]
fn decode_count(src: &[u8]) -> u64 {
    match src.len() {
        1 => u64::from(src[0]),
        2 => u64::from(u16::from_le_bytes([src[0], src[1]])),
        4 => u64::from(u32::from_le_bytes(src.try_into().expect("4-byte count"))),
        _ => u64::from_le_bytes(src.try_into().expect("8-byte count")),
    }
}

fn largek_header(
    k: usize,
    canonical: bool,
    count_bytes: usize,
    record_count: u64,
) -> [u8; LARGEK_HEADER_LEN] {
    let mut header = [0u8; LARGEK_HEADER_LEN];
    header[0..8].copy_from_slice(&LARGEK_MAGIC);
    header[8..10].copy_from_slice(&(k as u16).to_le_bytes());
    header[10] = u8::from(canonical);
    header[11] = 1; // flag bit 0: records sorted ascending
    header[12] = count_bytes as u8;
    header[16..24].copy_from_slice(&record_count.to_le_bytes());
    header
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

    let max_count = records.iter().map(|(_, c)| *c).max().unwrap_or(8);
    let cw = count_width_for_max(max_count);
    let kb = key_bytes_for_k(k);
    let stride = kb + cw;

    let mut body = Vec::with_capacity(records.len() * stride);
    for (key, count) in records {
        body.extend_from_slice(&key.to_be_bytes_compact(kb));
        let start = body.len();
        body.resize(start + cw, 0);
        encode_count(&mut body[start..start + cw], *count);
    }

    write_largek_db_bodies(
        path,
        k,
        canonical,
        cw,
        records.len() as u64,
        &[body],
        policy,
    )
}

/// Write pre-encoded, bucket-ordered record body blocks with the given count width.
pub fn write_largek_db_bodies(
    path: &Path,
    k: usize,
    canonical: bool,
    count_bytes: usize,
    record_count: u64,
    bodies: &[Vec<u8>],
    policy: OverwritePolicy,
) -> ProcessingResult<()> {
    if !matches!(count_bytes, 1 | 2 | 4 | 8) {
        return Err(ProcessingError::invalid_input(format!(
            "Unsupported large-k count_bytes {count_bytes}"
        )));
    }
    let mut writer = AtomicFileWriter::with_capacity(path, policy, LARGE_BUFFER_CAPACITY)?;
    let header = largek_header(k, canonical, count_bytes, record_count);
    writer
        .write_all(&header)
        .map_err(|e| ProcessingError::with_context("Failed to write large-k header", e))?;
    for body in bodies {
        writer
            .write_all(body)
            .map_err(|e| ProcessingError::with_context("Failed to write large-k body", e))?;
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
    count_bytes: usize,
    file_size: u64,
    info: DatabaseHeader,
    prefix_lut: Vec<u64>,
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
        let count_bytes = count_width_from_header(mmap[12])?;
        let record_count = u64::from_le_bytes(mmap[16..24].try_into().expect("8-byte slice"));
        let kb = key_bytes_for_k(k);
        let stride = kb + count_bytes;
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

        let mut prefix_lut = Vec::new();
        if kb >= 2 && record_count > 0 {
            prefix_lut.resize(PREFIX_LUT_SIZE + 1, record_count);
            for (p, slot) in prefix_lut.iter_mut().take(PREFIX_LUT_SIZE).enumerate() {
                let mut lo = 0u64;
                let mut hi = record_count;
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    let off = LARGEK_HEADER_LEN + (mid as usize) * stride;
                    let pref = (usize::from(mmap[off]) << 4) | (usize::from(mmap[off + 1]) >> 4);
                    if pref < p {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                *slot = lo;
            }
            prefix_lut[PREFIX_LUT_SIZE] = record_count;
        }

        Ok(Self {
            mmap,
            k,
            canonical,
            record_count,
            stride,
            kb,
            count_bytes,
            file_size,
            info,
            prefix_lut,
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

    pub fn count_bytes(&self) -> usize {
        self.count_bytes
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
        let (mut lo, mut hi) = if self.kb >= 2 && !self.prefix_lut.is_empty() {
            let p = ((usize::from(needle[0]) << 4) | (usize::from(needle[1]) >> 4)) & 0xfff;
            (self.prefix_lut[p], self.prefix_lut[p + 1])
        } else {
            (0, self.record_count)
        };
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let rec = self.record_slice(mid);
            match rec[..self.kb].cmp(needle.as_slice()) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    return Some(decode_count(&rec[self.kb..self.kb + self.count_bytes]))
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
            let count = decode_count(&rec[self.kb..self.kb + self.count_bytes]);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn write_temp(raw: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.rkdb");
        let mut f = File::create(&path).unwrap();
        f.write_all(raw).unwrap();
        drop(f);
        (dir, path)
    }

    fn build_legacy_8b_file(k: usize, entries: &[(BigKmer, u64)]) -> Vec<u8> {
        let kb = key_bytes_for_k(k);
        let mut raw = Vec::new();
        raw.extend_from_slice(&LARGEK_MAGIC);
        raw.extend_from_slice(&(k as u16).to_le_bytes());
        raw.push(1);
        raw.push(1);
        raw.extend_from_slice(&0u32.to_le_bytes()); // byte 12 = 0 (legacy)
        raw.extend_from_slice(&(entries.len() as u64).to_le_bytes());
        for (key, c) in entries {
            raw.extend_from_slice(&key.to_be_bytes_compact(kb));
            raw.extend_from_slice(&c.to_le_bytes());
        }
        raw
    }

    #[test]
    fn legacy_byte12_zero_reads_8byte_counts() {
        let entries = vec![
            (BigKmer::from_dna(&"A".repeat(70)).unwrap(), 1),
            (BigKmer::from_dna(&"C".repeat(70)).unwrap(), u64::MAX - 1),
        ];
        let (_dir, path) = write_temp(&build_legacy_8b_file(70, &entries));
        let r = LargeKReader::open(&path).unwrap();
        assert_eq!(r.count_bytes(), 8);
        assert_eq!(r.record_count(), 2);
        assert_eq!(r.query_key(&entries[0].0), Some(1));
        assert_eq!(r.query_key(&entries[1].0), Some(u64::MAX - 1));
        assert_eq!(r.to_sorted_pairs().unwrap(), entries);

        let mut bad = build_legacy_8b_file(70, &entries);
        bad[12] = 3;
        let (_dir2, bad_path) = write_temp(&bad);
        let err = LargeKReader::open(&bad_path).unwrap_err();
        assert_eq!(err.exit_code(), Some(4));
    }

    #[test]
    fn all_count_widths_roundtrip_and_boundaries() {
        let cases = [
            (1usize, vec![1u64, 255]),
            (2usize, vec![1u64, 256, 65535]),
            (4usize, vec![1u64, 65536, 4_294_967_295]),
            (8usize, vec![1u64, 4_294_967_296, u64::MAX]),
        ];
        for (expected_cw, counts) in cases {
            assert_eq!(count_width_for_max(*counts.last().unwrap()), expected_cw);
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("out.rkdb");
            let mut entries = Vec::new();
            for (i, c) in counts.iter().enumerate() {
                let mut dna = String::new();
                dna.push(['A', 'C', 'G', 'T'][i % 4]);
                dna.push_str(&"C".repeat(99));
                let key = BigKmer::from_dna(&dna).unwrap();
                entries.push((key, *c));
            }
            entries.sort_by_key(|e| e.0);
            write_largek_db(&path, 100, true, &entries, OverwritePolicy::AllowOverwrite).unwrap();
            let r = LargeKReader::open(&path).unwrap();
            assert_eq!(r.count_bytes(), expected_cw);
            assert_eq!(r.to_sorted_pairs().unwrap(), entries);
            for (k, c) in &entries {
                assert_eq!(r.query_key(k), Some(*c));
            }
            // Truncated body must be rejected.
            let mut raw = std::fs::read(&path).unwrap();
            raw.pop();
            let (_d2, p2) = write_temp(&raw);
            assert!(LargeKReader::open(&p2).is_err());
        }
    }
}
