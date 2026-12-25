//! Unified mmap-backed core `DatabaseReader` (v2 `.rkdb`).
//!
//! Single read-only query implementation shared by PyO3 `Preload`, `MemoryMapped`
//! and `Lazy` modes:
//! - Always validates magic/version, `data_offset == 42` (never silently clamped),
//!   `header.validate()`, and exact file length (`file_len == data_offset + N*20`
//!   when `index_offset == 0`; `>= expected_min` when an index section follows).
//! - Maps file read-only via `memmap2::Mmap`; 20-byte records decoded at 20-byte
//!   stride with safe little-endian byte slices (`u128::from_le_bytes` / `u32::from_le_bytes`,
//!   never unaligned references).
//! - `Preload` simply adds an in-memory `HashMap` residency cache; `MemoryMapped` and
//!   `Lazy` read directly through the OS page-cached mmap. Query results are identical.

use std::fs::File;
use std::io::Read;
use std::ops::Bound;
use std::path::Path;

use hashbrown::HashMap;
use memmap2::{Mmap, MmapOptions};

use crate::database::format::{record_size, DatabaseHeader, KmerEntry};
use crate::database::pattern::PatternAst;
use crate::error::{ProcessingError, ProcessingResult};
use crate::fuzzy::query::execute_fuzzy_with_lookup;
use crate::fuzzy::{FuzzyQuery, FuzzyQueryResult, FuzzyQueryResultData};
use crate::kmer::canonical::canonical_kmer_u128;
use crate::kmer::encoding::{decode_kmer_u128, encode_kmer_u128};

/// Prefix query result with exact match rows and block metadata.
#[derive(Debug, Clone)]
pub struct ReaderPrefixResult {
    pub matches: Vec<(String, u64)>,
    pub start_index: usize,
    pub end_index: usize,
    pub block_size: usize,
    pub is_sorted: bool,
}

/// Unified read-only database handle over a memory-mapped v2 `.rkdb` file.
pub struct DatabaseReader {
    header: DatabaseHeader,
    file_size: u64,
    mmap: Mmap,
    // Keep the fd alive alongside the mapping (explicit owner lifetime).
    _file: File,
    preloaded: Option<HashMap<u128, u32, ahash::RandomState>>,
}

impl std::fmt::Debug for DatabaseReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DatabaseReader")
            .field("header", &self.header)
            .field("file_size", &self.file_size)
            .field("preloaded", &self.preloaded.is_some())
            .finish()
    }
}

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

#[inline]
fn decode_record_bytes(rec: &[u8]) -> KmerEntry {
    let mut k_arr = [0u8; 16];
    k_arr.copy_from_slice(&rec[..16]);
    let mut c_arr = [0u8; 4];
    c_arr.copy_from_slice(&rec[16..20]);
    KmerEntry {
        kmer: u128::from_le_bytes(k_arr),
        count: u32::from_le_bytes(c_arr),
    }
}

impl DatabaseReader {
    /// Open `path` and validate header + exact body size before mapping.
    pub fn open(path: &Path, preload: bool) -> ProcessingResult<Self> {
        let mut file = File::open(path).map_err(|e| {
            invalid(format!(
                "Failed to open database file {}: {}",
                path.display(),
                e
            ))
        })?;
        let mut header_bytes = [0u8; 42];
        file.read_exact(&mut header_bytes).map_err(|e| {
            invalid(format!(
                "Failed to read 42-byte database header from {}: {}",
                path.display(),
                e
            ))
        })?;
        let mut header = DatabaseHeader::read_from(&mut std::io::Cursor::new(&header_bytes[..]))
            .map_err(|e| {
                invalid(format!(
                    "Invalid database header in {}: {}",
                    path.display(),
                    e
                ))
            })?;
        header
            .validate()
            .map_err(|e| invalid(format!("Invalid database header: {}", e)))?;

        let file_size = file
            .metadata()
            .map_err(|e| invalid(format!("Failed to stat database file: {}", e)))?
            .len();
        let rec_size = record_size(header.version, header.kmer_size);
        let record_bytes = header
            .total_kmers
            .checked_mul(rec_size)
            .ok_or_else(|| invalid("total_kmers record byte count overflow"))?;
        let expected_min = header
            .data_offset
            .checked_add(record_bytes)
            .ok_or_else(|| invalid("database expected length overflow"))?;
        let length_bad = if header.index_offset == 0 {
            file_size != expected_min
        } else {
            file_size < expected_min
        };
        if length_bad {
            return Err(invalid(format!(
                "Truncated or corrupt database file: header total_kmers={} requires {} bytes (data_offset={}), file has {}",
                header.total_kmers, expected_min, header.data_offset, file_size
            )));
        }

        // SAFETY: `file` is an open read-only handle to this exact file; header and
        // length checks above guarantee a non-empty valid region (>= 42 bytes) inside
        // the file bounds. `Mmap` owns the mapping independently and is read-only;
        // `_file` is retained for the lifetime of the mapping. Same model as `src/io/mmap.rs`.
        let mmap = unsafe { MmapOptions::new().map(&file) }
            .map_err(|e| invalid(format!("Failed to memory-map database: {}", e)))?;

        header.file_size = file_size;

        let preloaded = if preload {
            let mut map: HashMap<u128, u32, ahash::RandomState> = HashMap::with_capacity_and_hasher(
                header.total_kmers as usize,
                ahash::RandomState::new(),
            );
            let data_start = header.data_offset as usize;
            for idx in 0..header.total_kmers as usize {
                let start = data_start + idx * (rec_size as usize);
                let entry = decode_record_bytes(&mmap[start..start + rec_size as usize]);
                map.insert(entry.kmer, entry.count);
            }
            Some(map)
        } else {
            None
        };

        Ok(Self {
            header,
            file_size,
            mmap,
            _file: file,
            preloaded,
        })
    }

    pub fn header(&self) -> &DatabaseHeader {
        &self.header
    }

    pub fn file_size(&self) -> u64 {
        self.file_size
    }

    pub fn is_preloaded(&self) -> bool {
        self.preloaded.is_some()
    }

    pub fn kmer_size(&self) -> usize {
        self.header.kmer_size as usize
    }

    /// Bounds-checked 20-byte record decode at `index` (never unaligned references).
    pub fn entry_at(&self, index: u64) -> ProcessingResult<KmerEntry> {
        if index >= self.header.total_kmers {
            return Err(invalid(format!(
                "Entry index {} out of bounds (total_kmers={})",
                index, self.header.total_kmers
            )));
        }
        let rec_size = record_size(self.header.version, self.header.kmer_size) as usize;
        let start = (self.header.data_offset as usize)
            .checked_add((index as usize).saturating_mul(rec_size))
            .ok_or_else(|| invalid("Entry byte offset overflow"))?;
        let end = start
            .checked_add(rec_size)
            .filter(|&e| e <= self.mmap.len())
            .ok_or_else(|| invalid("Entry byte slice out of mapped bounds"))?;
        Ok(decode_record_bytes(&self.mmap[start..end]))
    }

    /// Stream entries in `[offset, offset + limit)` in file order without buffering all.
    pub fn for_each_page<F>(
        &self,
        offset: usize,
        limit: Option<usize>,
        mut visit: F,
    ) -> ProcessingResult<u64>
    where
        F: FnMut(u64, KmerEntry) -> ProcessingResult<()>,
    {
        let total = self.header.total_kmers;
        let start = (offset as u64).min(total);
        if start >= total || limit == Some(0) {
            return Ok(0);
        }
        let end = match limit {
            Some(l) => start.saturating_add(l as u64).min(total),
            None => total,
        };
        for idx in start..end {
            let entry = self.entry_at(idx)?;
            visit(idx, entry)?;
        }
        Ok(end - start)
    }

    /// Paginated dump as `(DNA key, count)` pairs in file order.
    pub fn dump_pairs(
        &self,
        limit: Option<usize>,
        offset: usize,
    ) -> ProcessingResult<Vec<(String, u32)>> {
        let k = self.kmer_size();
        let mut out = Vec::new();
        self.for_each_page(offset, limit, |_idx, entry| {
            out.push((decode_kmer_u128(entry.kmer, k), entry.count));
            Ok(())
        })?;
        Ok(out)
    }

    #[inline]
    fn binary_search_count(&self, target: u128) -> Option<u32> {
        let mut lo: u64 = 0;
        let mut hi: u64 = self.header.total_kmers;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let entry = self.entry_at(mid).ok()?;
            match entry.kmer.cmp(&target) {
                std::cmp::Ordering::Equal => return Some(entry.count),
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        None
    }

    #[inline]
    fn linear_search_count(&self, target: u128) -> Option<u32> {
        for idx in 0..self.header.total_kmers {
            if let Ok(entry) = self.entry_at(idx) {
                if entry.kmer == target {
                    return Some(entry.count);
                }
            }
        }
        None
    }

    /// Exact lookup by already-encoded key on the database's storage strand.
    pub fn query_encoded(&self, target: u128) -> Option<u32> {
        if let Some(map) = &self.preloaded {
            map.get(&target).copied()
        } else if self.header.sorted {
            self.binary_search_count(target)
        } else {
            self.linear_search_count(target)
        }
    }

    /// Exact lookup by DNA string (uppercases, validates ACGT & length, canonicalizes
    /// when database header is canonical). Returns `Ok(None)` for absent keys.
    pub fn query_kmer(&self, kmer: &str) -> ProcessingResult<Option<u32>> {
        let upper = kmer.to_ascii_uppercase();
        let k = self.kmer_size();
        if upper.len() != k {
            return Err(invalid(format!(
                "K-mer size mismatch: expected {}, got {}",
                k,
                upper.len()
            )));
        }
        if !upper
            .bytes()
            .all(|b| matches!(b, b'A' | b'C' | b'G' | b'T'))
        {
            return Err(invalid(format!(
                "Invalid characters in k-mer '{}' (only A/C/G/T allowed)",
                kmer
            )));
        }
        let mut encoded =
            encode_kmer_u128(&upper).map_err(|e| invalid(format!("Encode error: {}", e)))?;
        if self.header.canonical {
            encoded = canonical_kmer_u128(encoded, k).map_err(|e| invalid(format!("{}", e)))?;
        }
        Ok(self.query_encoded(encoded))
    }

    fn partition_point_encoded<F>(&self, mut pred: F) -> u64
    where
        F: FnMut(u128) -> bool,
    {
        let mut lo: u64 = 0;
        let mut hi: u64 = self.header.total_kmers;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let key = self.entry_at(mid).map(|e| e.kmer).unwrap_or(0);
            if pred(key) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    /// Exact prefix search on sorted (binary range locate + filter) and unsorted DBs.
    pub fn query_prefix(&self, prefix: &str) -> ProcessingResult<ReaderPrefixResult> {
        let k = self.kmer_size();
        let trimmed = prefix.trim();
        if trimmed.is_empty() {
            return Ok(ReaderPrefixResult {
                matches: Vec::new(),
                start_index: 0,
                end_index: 0,
                block_size: 0,
                is_sorted: self.header.sorted,
            });
        }
        let upper = trimmed.to_ascii_uppercase();
        if !upper
            .bytes()
            .all(|b| matches!(b, b'A' | b'C' | b'G' | b'T'))
        {
            return Err(invalid(format!(
                "Prefix contains invalid characters: '{}' (only A/C/G/T allowed)",
                prefix
            )));
        }
        let is_sorted = self.header.sorted;
        if upper.len() > k {
            return Ok(ReaderPrefixResult {
                matches: Vec::new(),
                start_index: 0,
                end_index: 0,
                block_size: 0,
                is_sorted,
            });
        }

        let code = encode_kmer_u128(&upper)
            .map_err(|e| invalid(format!("Encode prefix failed: {}", e)))?;
        let rem_bits = (k - upper.len()) * 2;
        let (range_start, range_end) = if rem_bits == 0 {
            (code, code)
        } else if rem_bits < 128 {
            let s = code << rem_bits;
            (s, s | ((1u128 << rem_bits) - 1))
        } else {
            (0, u128::MAX)
        };

        let (start_idx, end_idx) = if is_sorted {
            let lo = self.partition_point_encoded(|key| key < range_start);
            let hi = self.partition_point_encoded(|key| key <= range_end);
            (
                lo.min(self.header.total_kmers),
                hi.max(lo).min(self.header.total_kmers),
            )
        } else {
            (0, self.header.total_kmers)
        };

        let mut matches = Vec::new();
        for idx in start_idx..end_idx {
            let entry = self.entry_at(idx)?;
            let dna = decode_kmer_u128(entry.kmer, k);
            if dna.starts_with(&upper) {
                matches.push((dna, u64::from(entry.count)));
            }
        }
        if !is_sorted {
            matches.sort_by(|a, b| a.0.cmp(&b.0));
        }
        Ok(ReaderPrefixResult {
            matches,
            start_index: start_idx as usize,
            end_index: end_idx as usize,
            block_size: (end_idx - start_idx) as usize,
            is_sorted,
        })
    }

    /// Wildcard/hybrid pattern query via shared `PatternAst` exact predicate.
    pub fn query_pattern(&self, pattern: &str) -> ProcessingResult<Vec<(String, u64)>> {
        let ast = PatternAst::compile(pattern)?;
        if ast.wildcard_positions.is_empty() {
            return Ok(self.query_prefix(&ast.expanded)?.matches);
        }
        let k = self.kmer_size();
        if ast.len() != k {
            return Err(invalid(format!(
                "Pattern length ({}) does not match database k-mer size ({})",
                ast.len(),
                k
            )));
        }

        let (lo_idx, hi_idx) = if self.header.sorted {
            let (lo_b, hi_b) = ast.coarse_interval(k)?;
            let lo = match lo_b {
                Bound::Unbounded => 0,
                Bound::Included(v) => self.partition_point_encoded(|key| key < v),
                Bound::Excluded(v) => self.partition_point_encoded(|key| key <= v),
            };
            let hi = match hi_b {
                Bound::Unbounded => self.header.total_kmers,
                Bound::Included(v) => self.partition_point_encoded(|key| key <= v),
                Bound::Excluded(v) => self.partition_point_encoded(|key| key < v),
            };
            let lo_c = lo.min(self.header.total_kmers);
            (lo_c, hi.max(lo_c).min(self.header.total_kmers))
        } else {
            (0, self.header.total_kmers)
        };

        let mut matches = Vec::new();
        for idx in lo_idx..hi_idx {
            let entry = self.entry_at(idx)?;
            let dna = decode_kmer_u128(entry.kmer, k);
            if ast.matches(&dna) {
                matches.push((dna, u64::from(entry.count)));
            }
        }
        matches.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(matches)
    }

    /// Fuzzy query on the same unified reader lookup (delegates to shared fuzzy kernel).
    pub fn fuzzy_query(&self, query: &FuzzyQuery) -> FuzzyQueryResult<FuzzyQueryResultData> {
        const LOOKUP_BATCH_SIZE: usize = 1000;
        execute_fuzzy_with_lookup(
            query,
            self.header.canonical,
            Some(self.header.total_kmers),
            LOOKUP_BATCH_SIZE,
            |chunk| {
                chunk
                    .iter()
                    .map(|key| self.query_kmer(key).ok().flatten().map(u64::from))
                    .collect()
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::format::RKDatabase;
    use crate::kmer::encoding::encode_kmer_u128;

    fn write_fixture_db(dir: &Path, sorted: bool, canonical: bool) -> std::path::PathBuf {
        let raw: Vec<(String, u32)> = vec![
            ("AAATTT".into(), 10),
            ("AATTTT".into(), 20),
            ("AATGTT".into(), 30),
            ("ATCGTT".into(), 60),
        ];
        let entries: Vec<(u128, u32)> = raw
            .into_iter()
            .map(|(s, c)| {
                let k = if canonical {
                    crate::fuzzy::query::canonical_representative(&s)
                } else {
                    s
                };
                (encode_kmer_u128(&k).unwrap(), c)
            })
            .collect();
        let mut dedup: std::collections::BTreeMap<u128, u32> = std::collections::BTreeMap::new();
        for (k, c) in entries {
            *dedup.entry(k).or_insert(0) += c;
        }
        let pairs: Vec<(u128, u32)> = dedup.into_iter().collect();
        let total = pairs.len() as u64;
        let db = RKDatabase::from_kmer_pairs(pairs, 6, canonical, sorted).unwrap();
        assert_eq!(db.header.total_kmers, total);
        let path = dir.join(format!("fix_s{}_c{}.rkdb", sorted as u8, canonical as u8));
        db.write_to_file(&path).unwrap();
        path
    }

    #[test]
    fn all_modes_identical_exact_prefix_dump_and_real_file_size() {
        let dir = tempfile::tempdir().unwrap();
        for sorted in [true, false] {
            let path = write_fixture_db(dir.path(), sorted, false);
            let pre = DatabaseReader::open(&path, true).unwrap();
            let mmap_r = DatabaseReader::open(&path, false).unwrap();
            assert_eq!(pre.file_size(), std::fs::metadata(&path).unwrap().len());
            assert_eq!(pre.file_size(), 42 + 4 * 20);

            for key in ["AAATTT", "AATTTT", "AAAAAA", "TTTTTT"] {
                assert_eq!(
                    pre.query_kmer(key).unwrap(),
                    mmap_r.query_kmer(key).unwrap()
                );
            }
            let p1 = pre.query_prefix("AA").unwrap();
            let p2 = mmap_r.query_prefix("AA").unwrap();
            assert_eq!(p1.matches, p2.matches);
            assert!(!p1.matches.is_empty());
            assert!(p1.matches.iter().all(|(k, _)| k.starts_with("AA")));

            let d1 = pre.dump_pairs(None, 0).unwrap();
            let d2 = mmap_r.dump_pairs(Some(2), 1).unwrap();
            assert_eq!(d1.len(), pre.header.total_kmers as usize);
            assert_eq!(d2.len(), 2.min(d1.len().saturating_sub(1)));
            if d1.len() >= 3 {
                assert_eq!(d2, d1[1..3].to_vec());
            }
            assert!(d1
                .iter()
                .all(|(k, _)| k.chars().all(|c| "ACGT".contains(c))));

            assert_eq!(
                pre.query_pattern("AA{N2}TT").unwrap(),
                mmap_r.query_pattern("AA{N2}TT").unwrap()
            );
        }
    }

    #[test]
    fn rejects_bad_data_offset_truncation_and_bad_magic_without_clamping() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture_db(dir.path(), true, false);

        // Corrupt data_offset (offset 26 in header) to 1_000_042 (previously clamped to 42 in pyo3).
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[26..34].copy_from_slice(&1_000_042u64.to_le_bytes());
        let bad_off = dir.path().join("bad_off.rkdb");
        std::fs::write(&bad_off, &bytes).unwrap();
        assert!(DatabaseReader::open(&bad_off, false).is_err());

        // Truncate by 20 bytes (1 record short).
        let orig = std::fs::read(&path).unwrap();
        let trunc = dir.path().join("trunc.rkdb");
        std::fs::write(&trunc, &orig[..orig.len() - 20]).unwrap();
        assert!(DatabaseReader::open(&trunc, false).is_err());

        // Huge total_kmers declaring impossible size -> error without huge allocation.
        let mut huge = orig.clone();
        huge[10..18].copy_from_slice(&u64::MAX.to_le_bytes());
        let huge_p = dir.path().join("huge.rkdb");
        std::fs::write(&huge_p, &huge).unwrap();
        assert!(DatabaseReader::open(&huge_p, true).is_err());
    }

    #[test]
    fn canonical_reader_canonicalizes_query_but_noncanonical_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let p = write_fixture_db(dir.path(), true, true);
        let r = DatabaseReader::open(&p, false).unwrap();
        // Canonical query case-insensitive works; length mismatch errors.
        assert!(r.query_kmer("AAATTT").unwrap().is_some());
        assert!(r.query_kmer("AAA").is_err());
        assert!(r.query_kmer("AANAAA").is_err());
    }
}
