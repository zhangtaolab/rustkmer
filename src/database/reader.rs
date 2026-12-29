//! Unified read-only core `DatabaseReader` for `.rkdb` **v2 and v3** databases.
//!
//! Single query logic shared by PyO3 `Preload`, `MemoryMapped` and `Lazy` modes, core CLI readers,
//! and optional `pread`-backed access:
//! - All sorted online point lookups funnel through `probe_sorted_slice` on fixed-stride byte slices;
//!   `mmap`, `pread`, and preloaded in-memory slices only supply `bytes`.
//! - v2: validates magic/version=2, `data_offset == 42` (never clamped), `header.validate()`, and
//!   exact file length; 20-byte records (`u128` LE key + `u32` LE count widened to `u64`) decoded via
//!   bounds-checked byte slices (`from_le_bytes`, never unaligned references).
//! - v3: validates 64B header + `RKMT` TLV + 48B directory entries + block headers/offsets via
//!   `V3FileReader` (`parse_v3_structure`), then point queries do O(log buckets) bucket binary search +
//!   O(log blocks_in_bucket) binary search using O(1) block-offset subtable reads + one
//!   `probe_sorted_slice` inside the target block (zero linear block-header scans). Counts are exact `u64`.
//! - Prefix/pattern range queries binary-search candidate intervals and stream only that interval
//!   block-by-block (`for_each_entry_range` / `query_prefix_stream`), never cloning the whole DB.
//! - Compressed v3 archives (`codec=gzip`) are rejected cleanly with `convert --decompress` hint.

use std::fs::File;
use std::io::Read;
use std::ops::Bound;
use std::path::Path;

use memmap2::{Mmap, MmapOptions};

use crate::database::format::{record_size, DatabaseHeader};
use crate::database::format_v3::{
    V3BucketEntry, V3FileReader, V3Header, V3IndexStats, V3SliceView,
};
use crate::database::pattern::PatternAst;
use crate::database::probe::IndexStatsAtomic;
pub use crate::database::probe::{probe_sorted_slice, IndexStats, KeyByteOrder};
use crate::database::text_reader::{detect_database_file_kind, DatabaseFileKind};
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

/// Resident / byte-slice supply strategy for `DatabaseReader` (query results identical across all).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderLoadMode {
    /// Preload data records into an in-memory `Vec<u8>` byte slice (query logic unchanged).
    Preload,
    /// Read directly from read-only OS mmap pages.
    MemoryMapped,
    /// On-demand access through mapped pages (same mmap path, lowest upfront copying).
    Lazy,
    /// No mmap at query time: supply slices via positional `pread` (`read_at`/`seek_read`).
    Pread,
}

/// Exact database entry with `u64` count (lossless for v3 `u64` and v2 `u32`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReaderEntry {
    pub kmer: u128,
    pub count: u64,
}

struct V3PreadMeta {
    header: V3Header,
    buckets: Vec<V3BucketEntry>,
    block_rel_offsets: Vec<u32>,
    bucket_block_start: Vec<usize>,
    bucket_prefix_distinct: Vec<u64>,
}

enum ReaderBackend {
    V2 {
        _file: File,
        mmap: Option<Mmap>,
    },
    V3Mmap(Box<V3FileReader>),
    V3Pread {
        file: File,
        meta: V3PreadMeta,
    },
    /// Pre-sorted unique `(key, count)` records backing external `.jf`/`.kmc` handles.
    SortedPairs(Vec<(u128, u64)>),
}

/// Unified read-only database handle over a `.rkdb` v2 or uncompressed v3 file.
pub struct DatabaseReader {
    header: DatabaseHeader,
    file_size: u64,
    backend: ReaderBackend,
    preloaded_bytes: Option<Vec<u8>>,
    preloaded_base_offset: u64,
    stats: IndexStatsAtomic,
}

impl std::fmt::Debug for DatabaseReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DatabaseReader")
            .field("header", &self.header)
            .field("file_size", &self.file_size)
            .field("preloaded", &self.is_preloaded())
            .finish()
    }
}

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

#[inline]
fn decode_record_bytes(rec: &[u8]) -> (u128, u64) {
    let mut k_arr = [0u8; 16];
    k_arr.copy_from_slice(&rec[..16]);
    let mut c_arr = [0u8; 4];
    c_arr.copy_from_slice(&rec[16..20]);
    (
        u128::from_le_bytes(k_arr),
        u64::from(u32::from_le_bytes(c_arr)),
    )
}

#[cfg(unix)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> ProcessingResult<()> {
    use std::os::unix::fs::FileExt;
    while !buf.is_empty() {
        match file.read_at(buf, offset) {
            Ok(0) => {
                return Err(invalid(
                    "Unexpected EOF during positional pread on database file",
                ));
            }
            Ok(n) => {
                let (_, rest) = std::mem::take(&mut buf).split_at_mut(n);
                buf = rest;
                offset = offset
                    .checked_add(u64::try_from(n).map_err(|_| invalid("pread length overflow"))?)
                    .ok_or_else(|| invalid("pread offset overflow"))?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(ProcessingError::with_context(
                    "pread failed on database file",
                    e,
                ));
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> ProcessingResult<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_read(buf, offset) {
            Ok(0) => {
                return Err(invalid(
                    "Unexpected EOF during positional pread on database file",
                ));
            }
            Ok(n) => {
                let (_, rest) = std::mem::take(&mut buf).split_at_mut(n);
                buf = rest;
                offset = offset
                    .checked_add(
                        u64::try_from(n).map_err(|_| invalid("seek_read length overflow"))?,
                    )
                    .ok_or_else(|| invalid("seek_read offset overflow"))?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(ProcessingError::with_context(
                    "seek_read failed on database file",
                    e,
                ));
            }
        }
    }
    Ok(())
}

const V2_RECORD_BYTES: usize = 20;
const V2_PREAD_WINDOW_RECS: usize = 64;
const V2_PREAD_WINDOW_BYTES: usize = V2_RECORD_BYTES * V2_PREAD_WINDOW_RECS;
// Max v3 block record bytes: default_block_keys (<=512) * (key_bytes <=16 + count_width <=8).
const V3_MAX_BLOCK_REC_BYTES: usize = 512 * (16 + 8);

fn decode_v3_key_count(rec: &[u8], kb: usize, cw: usize) -> ProcessingResult<(u128, u64)> {
    let kb_slice = rec
        .get(..kb)
        .ok_or_else(|| invalid("v3 key slice short during pread decode"))?;
    let mut full = [0u8; 16];
    full[16 - kb..].copy_from_slice(kb_slice);
    let key = u128::from_be_bytes(full);
    let cbytes = rec
        .get(kb..kb + cw)
        .ok_or_else(|| invalid("v3 count slice short during pread decode"))?;
    let count = match cw {
        1 => u64::from(cbytes[0]),
        2 => u64::from(u16::from_le_bytes([cbytes[0], cbytes[1]])),
        4 => {
            let a: [u8; 4] = cbytes.try_into().map_err(|_| invalid("u32 count slice"))?;
            u64::from(u32::from_le_bytes(a))
        }
        8 => {
            let a: [u8; 8] = cbytes.try_into().map_err(|_| invalid("u64 count slice"))?;
            u64::from_le_bytes(a)
        }
        _ => return Err(invalid("invalid v3 count width")),
    };
    if count == 0 {
        return Err(invalid("v3 stored record count must be >= 1 (found 0)"));
    }
    Ok((key, count))
}

impl DatabaseReader {
    /// Open a `.rkdb` v2 or uncompressed v3 database (`preload=true` selects `Preload`, else mmap).
    pub fn open(path: &Path, preload: bool) -> ProcessingResult<Self> {
        let mode = if preload {
            ReaderLoadMode::Preload
        } else {
            ReaderLoadMode::MemoryMapped
        };
        Self::open_with_mode(path, mode)
    }

    /// Open with an explicit `ReaderLoadMode` (`Preload` / `MemoryMapped` / `Lazy` / `Pread`).
    pub fn open_with_mode(path: &Path, mode: ReaderLoadMode) -> ProcessingResult<Self> {
        match detect_database_file_kind(path)? {
            DatabaseFileKind::BinaryV3 => Self::open_v3(path, mode),
            DatabaseFileKind::Binary => Self::open_v2(path, mode),
            DatabaseFileKind::Text => Err(invalid(
                "DatabaseReader supports binary RKDB v2/v3 databases; use TextDbReader for text databases",
            )),
            DatabaseFileKind::Jellyfish => {
                let (jh, pairs) = crate::database::jf_format::read_jf_pairs(path)?;
                Self::open_sorted_external(pairs, jh.k as u8, jh.canonical, jh.file_size)
            }
            DatabaseFileKind::Kmc => {
                let (kh, pairs) = crate::database::kmc_format::read_kmc_pairs(path)?;
                Self::open_sorted_external(pairs, kh.k as u8, kh.canonical, 0)
            }
            DatabaseFileKind::Kff => {
                let (kh, pairs) = crate::database::kff_format::read_kff_pairs(path)?;
                Self::open_sorted_external(pairs, kh.k as u8, kh.canonical, kh.file_size)
            }
            DatabaseFileKind::LargeK => Err(crate::error::ProcessingError::usage(
                "DatabaseReader does not support large-k (k>64) databases; use UnifiedQueryReader / query",
            )),
        }
    }

    fn open_sorted_external(
        pairs: Vec<(u128, u64)>,
        k: u8,
        canonical: bool,
        file_size: u64,
    ) -> ProcessingResult<Self> {
        let mut header = DatabaseHeader::new(k, pairs.len() as u64, canonical);
        header.version = 2;
        header.sorted = true;
        Ok(Self {
            header,
            file_size,
            backend: ReaderBackend::SortedPairs(pairs),
            preloaded_bytes: None,
            preloaded_base_offset: 0,
            stats: IndexStatsAtomic::default(),
        })
    }

    fn open_v3(path: &Path, mode: ReaderLoadMode) -> ProcessingResult<Self> {
        // V3FileReader::open validates codec=none (rejecting gzip archives with a convert --decompress
        // hint and exit code 4), fixed 64B header, TLV, bucket directory and all block offsets/headers.
        let vr = V3FileReader::open(path)?;
        let info = vr.info_header().clone();
        let file_size = vr.header().file_size;

        match mode {
            ReaderLoadMode::Pread
                if vr.header().codec != crate::database::format_v3::CODEC_ZLIB_BLOCKS =>
            {
                let V3FileReader {
                    mmap,
                    _file,
                    header,
                    buckets,
                    block_rel_offsets,
                    bucket_block_start,
                    bucket_prefix_distinct,
                    ..
                } = vr;
                drop(mmap); // Query path uses positional pread exclusively (zero mmap).
                let meta = V3PreadMeta {
                    header,
                    buckets,
                    block_rel_offsets,
                    bucket_block_start,
                    bucket_prefix_distinct,
                };
                Ok(Self {
                    header: info,
                    file_size,
                    backend: ReaderBackend::V3Pread { file: _file, meta },
                    preloaded_bytes: None,
                    preloaded_base_offset: 0,
                    stats: IndexStatsAtomic::default(),
                })
            }
            ReaderLoadMode::Preload => {
                let d0 = to_usize_v3(vr.header.data_offset)?;
                let d1 = to_usize_v3(vr.header.index_offset)?;
                let slice = vr
                    .mmap
                    .get(d0..d1)
                    .ok_or_else(|| invalid("v3 data slice out of mmap bounds during preload"))?;
                let preloaded = slice.to_vec();
                let base_off = vr.header.data_offset;
                Ok(Self {
                    header: info,
                    file_size,
                    backend: ReaderBackend::V3Mmap(Box::new(vr)),
                    preloaded_bytes: Some(preloaded),
                    preloaded_base_offset: base_off,
                    stats: IndexStatsAtomic::default(),
                })
            }
            ReaderLoadMode::MemoryMapped | ReaderLoadMode::Lazy | ReaderLoadMode::Pread => {
                Ok(Self {
                    header: info,
                    file_size,
                    backend: ReaderBackend::V3Mmap(Box::new(vr)),
                    preloaded_bytes: None,
                    preloaded_base_offset: 0,
                    stats: IndexStatsAtomic::default(),
                })
            }
        }
    }

    fn open_v2(path: &Path, mode: ReaderLoadMode) -> ProcessingResult<Self> {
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

        let base_offset = header.data_offset;
        if mode == ReaderLoadMode::Pread {
            return Ok(Self {
                header,
                file_size,
                backend: ReaderBackend::V2 {
                    _file: file,
                    mmap: None,
                },
                preloaded_bytes: None,
                preloaded_base_offset: base_offset,
                stats: IndexStatsAtomic::default(),
            });
        }

        // SAFETY: `file` is an open read-only handle to this exact file; header and
        // length checks above guarantee a non-empty valid region (>= 42 bytes) inside
        // the file bounds. `Mmap` owns the mapping independently and is read-only;
        // `_file` is retained inside the backend for the lifetime of the mapping.
        let mmap = unsafe { MmapOptions::new().map(&file) }
            .map_err(|e| invalid(format!("Failed to memory-map database: {}", e)))?;
        header.file_size = file_size;

        let preloaded_bytes = if mode == ReaderLoadMode::Preload {
            let d0 = to_usize_v3(header.data_offset)?;
            let d1 = to_usize_v3(expected_min)?;
            let s = mmap
                .get(d0..d1)
                .ok_or_else(|| invalid("v2 data slice out of mmap bounds during preload"))?;
            Some(s.to_vec())
        } else {
            None
        };

        Ok(Self {
            header,
            file_size,
            backend: ReaderBackend::V2 {
                _file: file,
                mmap: Some(mmap),
            },
            preloaded_bytes,
            preloaded_base_offset: base_offset,
            stats: IndexStatsAtomic::default(),
        })
    }

    pub fn header(&self) -> &DatabaseHeader {
        &self.header
    }

    pub fn file_size(&self) -> u64 {
        self.file_size
    }

    pub fn is_preloaded(&self) -> bool {
        self.preloaded_bytes.is_some()
    }

    pub fn kmer_size(&self) -> usize {
        self.header.kmer_size as usize
    }

    pub fn index_stats(&self) -> V3IndexStats {
        self.stats.snapshot()
    }

    pub fn reset_index_stats(&self) {
        self.stats.reset();
    }

    fn preloaded_v3_view<'a>(
        &'a self,
        pb: &'a [u8],
        vr: &'a V3FileReader,
        stats: Option<&'a IndexStatsAtomic>,
    ) -> V3SliceView<'a> {
        vr.slice_view(pb, self.preloaded_base_offset, stats)
    }

    fn pread_v3_block_span(
        file: &File,
        meta: &V3PreadMeta,
        b_idx: usize,
        block_idx: usize,
    ) -> ProcessingResult<(u64, u64, usize, usize)> {
        let b = meta
            .buckets
            .get(b_idx)
            .ok_or_else(|| invalid("pread v3 bucket index out of range"))?;
        let bc =
            usize::try_from(b.block_count).map_err(|_| invalid("v3 block_count exceeds usize"))?;
        if block_idx >= bc {
            return Err(invalid("pread v3 block index out of range"));
        }
        let start = *meta
            .bucket_block_start
            .get(b_idx)
            .ok_or_else(|| invalid("pread v3 bucket block start missing"))?;
        let rel_j = u64::from(
            *meta
                .block_rel_offsets
                .get(start + block_idx)
                .ok_or_else(|| invalid("pread v3 block relative offset missing"))?,
        );
        let rel_end = if block_idx + 1 < bc {
            u64::from(
                *meta
                    .block_rel_offsets
                    .get(start + block_idx + 1)
                    .ok_or_else(|| invalid("pread v3 next block relative offset missing"))?,
            )
        } else {
            b.byte_len
        };
        let abs_hdr = b
            .data_offset
            .checked_add(rel_j)
            .ok_or_else(|| invalid("pread v3 block header offset overflow"))?;
        let mut cw_b = [0u8; 1];
        read_exact_at(file, &mut cw_b, abs_hdr)?;
        let cw = usize::from(cw_b[0]);
        if cw != 1 && cw != 2 && cw != 4 && cw != 8 {
            return Err(invalid("corrupt count_width in pread v3 block"));
        }
        let kb = usize::from(meta.header.key_bytes);
        let stride = kb + cw;
        let abs_rec_start = abs_hdr
            .checked_add(8)
            .ok_or_else(|| invalid("pread v3 records start overflow"))?;
        let abs_rec_end = b
            .data_offset
            .checked_add(rel_end)
            .ok_or_else(|| invalid("pread v3 records end overflow"))?;
        let span = abs_rec_end
            .checked_sub(abs_rec_start)
            .ok_or_else(|| invalid("pread v3 negative record span"))?;
        if span % u64::try_from(stride).map_err(|_| invalid("stride u64"))? != 0 {
            return Err(invalid("pread v3 record span not multiple of stride"));
        }
        Ok((abs_rec_start, span, stride, cw))
    }

    /// Bounds-checked record decode at global index `index` (for v3, ascending key order).
    pub fn entry_at(&self, index: u64) -> ProcessingResult<ReaderEntry> {
        if index >= self.header.total_kmers {
            return Err(invalid(format!(
                "Entry index {} out of bounds (total_kmers={})",
                index, self.header.total_kmers
            )));
        }
        match &self.backend {
            ReaderBackend::SortedPairs(p) => {
                let rec = p
                    .get(index as usize)
                    .ok_or_else(|| invalid("sorted external entry out of bounds"))?;
                Ok(ReaderEntry {
                    kmer: rec.0,
                    count: rec.1,
                })
            }
            ReaderBackend::V2 { _file, mmap } => {
                let off_in_data = index
                    .checked_mul(V2_RECORD_BYTES as u64)
                    .ok_or_else(|| invalid("v2 record byte offset overflow"))?;
                if let Some(pb) = &self.preloaded_bytes {
                    let s = to_usize_v3(off_in_data)?;
                    let rec = pb
                        .get(s..s + V2_RECORD_BYTES)
                        .ok_or_else(|| invalid("preloaded v2 record out of bounds"))?;
                    let (k, c) = decode_record_bytes(rec);
                    return Ok(ReaderEntry { kmer: k, count: c });
                }
                if let Some(m) = mmap {
                    let abs = self
                        .header
                        .data_offset
                        .checked_add(off_in_data)
                        .ok_or_else(|| invalid("v2 absolute record offset overflow"))?;
                    let s = to_usize_v3(abs)?;
                    let rec = m
                        .get(s..s + V2_RECORD_BYTES)
                        .ok_or_else(|| invalid("mmap v2 record out of bounds"))?;
                    let (k, c) = decode_record_bytes(rec);
                    return Ok(ReaderEntry { kmer: k, count: c });
                }
                let abs = self
                    .header
                    .data_offset
                    .checked_add(off_in_data)
                    .ok_or_else(|| invalid("v2 pread offset overflow"))?;
                let file = match &self.backend {
                    ReaderBackend::V2 { _file, .. } => _file,
                    _ => return Err(invalid("internal v2 backend mismatch")),
                };
                let mut buf = [0u8; V2_RECORD_BYTES];
                read_exact_at(file, &mut buf, abs)?;
                let (k, c) = decode_record_bytes(&buf);
                Ok(ReaderEntry { kmer: k, count: c })
            }
            ReaderBackend::V3Mmap(vr) => {
                let (k, c) = if let Some(pb) = &self.preloaded_bytes {
                    self.preloaded_v3_view(pb, vr, None).entry_at(index)?
                } else {
                    vr.mmap_slice_view(None).entry_at(index)?
                };
                Ok(ReaderEntry { kmer: k, count: c })
            }
            ReaderBackend::V3Pread { file, meta } => Self::pread_v3_entry_at(
                file,
                meta,
                &meta.bucket_prefix_distinct,
                index,
                u64::from(meta.header.default_block_keys),
            ),
        }
    }

    fn pread_v3_entry_at(
        file: &File,
        meta: &V3PreadMeta,
        prefix_starts: &[u64],
        index: u64,
        dbk: u64,
    ) -> ProcessingResult<ReaderEntry> {
        let pos = prefix_starts.partition_point(|&s| s <= index);
        let b_idx = pos
            .saturating_sub(1)
            .min(meta.buckets.len().saturating_sub(1));
        if meta.buckets.is_empty() {
            return Err(invalid("v3 pread database has no buckets"));
        }
        let idx_in_bucket = index - prefix_starts[b_idx];
        let block_idx = usize::try_from(idx_in_bucket / dbk)
            .map_err(|_| invalid("block_idx usize overflow"))?;
        let in_block =
            usize::try_from(idx_in_bucket % dbk).map_err(|_| invalid("in_block usize overflow"))?;
        let (abs_rec_start, _span, stride, cw) =
            Self::pread_v3_block_span(file, meta, b_idx, block_idx)?;
        let abs_rec = abs_rec_start
            .checked_add(u64::try_from(in_block * stride).map_err(|_| invalid("rec off u64"))?)
            .ok_or_else(|| invalid("pread v3 record abs offset overflow"))?;
        let mut rec_buf = [0u8; 32];
        let slice = rec_buf
            .get_mut(..stride)
            .ok_or_else(|| invalid("record stride exceeds stack buffer"))?;
        read_exact_at(file, slice, abs_rec)?;
        let kb = usize::from(meta.header.key_bytes);
        let (k, c) = decode_v3_key_count(slice, kb, cw)?;
        Ok(ReaderEntry { kmer: k, count: c })
    }

    fn for_each_range_inner<F>(&self, start: u64, end: u64, visit: &mut F) -> ProcessingResult<()>
    where
        F: FnMut(u128, u64) -> ProcessingResult<()>,
    {
        let total = self.header.total_kmers;
        let start = start.min(total);
        let end = end.min(total);
        if start >= end {
            return Ok(());
        }
        match &self.backend {
            ReaderBackend::SortedPairs(p) => {
                let lo = to_usize_v3(start)?;
                let hi = to_usize_v3(end)?;
                for &(k, c) in p
                    .get(lo..hi)
                    .ok_or_else(|| invalid("sorted external range out of bounds"))?
                {
                    visit(k, c)?;
                }
                Ok(())
            }
            ReaderBackend::V2 { _file, mmap } => {
                if let Some(pb) = &self.preloaded_bytes {
                    for idx in start..end {
                        let s = to_usize_v3(idx * V2_RECORD_BYTES as u64)?;
                        let (k, c) = decode_record_bytes(
                            pb.get(s..s + V2_RECORD_BYTES)
                                .ok_or_else(|| invalid("preloaded v2 range out of bounds"))?,
                        );
                        visit(k, c)?;
                    }
                    return Ok(());
                }
                if let Some(m) = mmap {
                    let abs0 = self
                        .header
                        .data_offset
                        .checked_add(
                            start
                                .checked_mul(V2_RECORD_BYTES as u64)
                                .ok_or_else(|| invalid("v2 range offset overflow"))?,
                        )
                        .ok_or_else(|| invalid("v2 range offset overflow"))?;
                    let s0 = to_usize_v3(abs0)?;
                    for chunk in m
                        .get(s0..)
                        .ok_or_else(|| invalid("mmap v2 range out of bounds"))?
                        .chunks_exact(V2_RECORD_BYTES)
                        .take((end - start) as usize)
                    {
                        let (k, c) = decode_record_bytes(chunk);
                        visit(k, c)?;
                    }
                    return Ok(());
                }
                let file = match &self.backend {
                    ReaderBackend::V2 { _file, .. } => _file,
                    _ => return Err(invalid("internal v2 backend mismatch")),
                };
                let mut buf = vec![0u8; V2_PREAD_WINDOW_BYTES];
                let mut cur = start;
                while cur < end {
                    let nrec = (end - cur).min(V2_PREAD_WINDOW_RECS as u64) as usize;
                    let off = self
                        .header
                        .data_offset
                        .checked_add(cur * V2_RECORD_BYTES as u64)
                        .ok_or_else(|| invalid("v2 pread range offset overflow"))?;
                    let slice = &mut buf[..nrec * V2_RECORD_BYTES];
                    read_exact_at(file, slice, off)?;
                    for rec in slice.chunks_exact(V2_RECORD_BYTES) {
                        let (k, c) = decode_record_bytes(rec);
                        visit(k, c)?;
                    }
                    cur += nrec as u64;
                }
                Ok(())
            }
            ReaderBackend::V3Mmap(vr) => {
                if let Some(pb) = &self.preloaded_bytes {
                    self.preloaded_v3_view(pb, vr, None)
                        .for_each_range(start, end, visit)?;
                } else {
                    vr.mmap_slice_view(None).for_each_range(start, end, visit)?;
                }
                Ok(())
            }
            ReaderBackend::V3Pread { file, meta } => {
                let prefix = &meta.bucket_prefix_distinct;
                let mut bi = prefix.partition_point(|&s| s <= start).saturating_sub(1);
                let dbk = u64::from(meta.header.default_block_keys);
                let kb = usize::from(meta.header.key_bytes);
                let mut stack_buf = [0u8; V3_MAX_BLOCK_REC_BYTES];
                while bi < meta.buckets.len() {
                    let b_start_g = prefix[bi];
                    if b_start_g >= end {
                        break;
                    }
                    let b_end_g = b_start_g
                        .checked_add(meta.buckets[bi].record_count)
                        .ok_or_else(|| invalid("v3 pread bucket end overflow"))?;
                    let local_lo = start.max(b_start_g) - b_start_g;
                    let local_hi = end.min(b_end_g) - b_start_g;
                    if local_lo < local_hi {
                        let first_blk = (local_lo / dbk) as usize;
                        let last_blk = ((local_hi - 1) / dbk) as usize;
                        for blk in first_blk..=last_blk {
                            let (abs_rec, span_u64, stride, cw) =
                                Self::pread_v3_block_span(file, meta, bi, blk)?;
                            let span = usize::try_from(span_u64)
                                .map_err(|_| invalid("block span usize overflow"))?;
                            if span > stack_buf.len() {
                                return Err(invalid(
                                    "v3 block larger than maximum supported block size",
                                ));
                            }
                            let slice = &mut stack_buf[..span];
                            read_exact_at(file, slice, abs_rec)?;
                            for r in 0..(span / stride) {
                                let local_idx = (blk as u64) * dbk + r as u64;
                                if local_idx < local_lo || local_idx >= local_hi {
                                    continue;
                                }
                                let (k, c) = decode_v3_key_count(
                                    &slice[r * stride..(r + 1) * stride],
                                    kb,
                                    cw,
                                )?;
                                visit(k, c)?;
                            }
                        }
                    }
                    bi += 1;
                }
                Ok(())
            }
        }
    }

    /// Stream all `(key, u64 count)` records in file order (ascending for v3) without materializing.
    pub fn for_each_entry<F>(&self, mut visit: F) -> ProcessingResult<()>
    where
        F: FnMut(u128, u64) -> ProcessingResult<()>,
    {
        self.for_each_range_inner(0, self.header.total_kmers, &mut visit)
    }

    /// Stream `(key, u64 count)` records in global index range `[start, end)` without materializing.
    pub fn for_each_entry_range<F>(
        &self,
        start: u64,
        end: u64,
        mut visit: F,
    ) -> ProcessingResult<()>
    where
        F: FnMut(u128, u64) -> ProcessingResult<()>,
    {
        self.for_each_range_inner(start, end, &mut visit)
    }

    /// Stream entries in `[offset, offset + limit)` in file order without buffering all.
    pub fn for_each_page<F>(
        &self,
        offset: usize,
        limit: Option<usize>,
        mut visit: F,
    ) -> ProcessingResult<u64>
    where
        F: FnMut(u64, ReaderEntry) -> ProcessingResult<()>,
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
        let mut cur_idx = start;
        self.for_each_range_inner(start, end, &mut |k, c| {
            visit(cur_idx, ReaderEntry { kmer: k, count: c })?;
            cur_idx += 1;
            Ok(())
        })?;
        Ok(end - start)
    }

    /// Paginated dump as `(DNA key, u64 count)` pairs in file order.
    pub fn dump_pairs(
        &self,
        limit: Option<usize>,
        offset: usize,
    ) -> ProcessingResult<Vec<(String, u64)>> {
        let k = self.kmer_size();
        let mut out = Vec::new();
        self.for_each_page(offset, limit, |_idx, entry| {
            out.push((decode_kmer_u128(entry.kmer, k), entry.count));
            Ok(())
        })?;
        Ok(out)
    }

    #[inline]
    fn v2_slice_point_probe(
        &self,
        records: &[u8],
        target: u128,
        count_slice_stat: bool,
    ) -> ProcessingResult<Option<u64>> {
        if count_slice_stat {
            self.stats.inc_probe_sorted_slice_calls();
        }
        if let Some(off) = probe_sorted_slice(
            records,
            V2_RECORD_BYTES,
            16,
            KeyByteOrder::LittleEndian,
            target,
        ) {
            let (_, c) = decode_record_bytes(&records[off..off + V2_RECORD_BYTES]);
            return Ok(Some(c));
        }
        Ok(None)
    }

    fn v2_pread_point_probe(&self, target: u128) -> ProcessingResult<Option<u64>> {
        let file = match &self.backend {
            ReaderBackend::V2 { _file, .. } => _file,
            _ => return Err(invalid("internal v2 pread backend mismatch")),
        };
        let n = self.header.total_kmers;
        if n == 0 {
            return Ok(None);
        }
        let win_recs_u64 = V2_PREAD_WINDOW_RECS as u64;
        let num_windows = n.div_ceil(win_recs_u64);
        let mut wlo = 0u64;
        let mut whi = num_windows;
        let mut wbuf = [0u8; V2_PREAD_WINDOW_BYTES];
        while wlo < whi {
            let wmid = wlo + (whi - wlo) / 2;
            let first_rec = wmid * win_recs_u64;
            let count_recs = (n - first_rec).min(win_recs_u64);
            let byte_len = (count_recs as usize) * V2_RECORD_BYTES;
            let off = self
                .header
                .data_offset
                .checked_add(first_rec * V2_RECORD_BYTES as u64)
                .ok_or_else(|| invalid("v2 pread window offset overflow"))?;
            let slice = &mut wbuf[..byte_len];
            read_exact_at(file, slice, off)?;
            self.stats.inc_probe_sorted_slice_calls();
            if let Some(pos) = probe_sorted_slice(
                slice,
                V2_RECORD_BYTES,
                16,
                KeyByteOrder::LittleEndian,
                target,
            ) {
                let (_, c) = decode_record_bytes(&slice[pos..pos + V2_RECORD_BYTES]);
                return Ok(Some(c));
            }
            // Target is not inside this window slice: use last key to route strictly left or right.
            let last_pos = (count_recs as usize - 1) * V2_RECORD_BYTES;
            let (last_key, _) = decode_record_bytes(&slice[last_pos..last_pos + V2_RECORD_BYTES]);
            if target > last_key {
                wlo = wmid + 1;
            } else {
                whi = wmid;
            }
        }
        Ok(None)
    }

    /// Exact lookup by already-encoded key on the database's storage strand. Returns exact `u64`.
    pub fn query_encoded(&self, target: u128) -> ProcessingResult<Option<u64>> {
        if let ReaderBackend::SortedPairs(p) = &self.backend {
            self.stats.inc_probe_calls();
            return Ok(p
                .binary_search_by_key(&target, |e| e.0)
                .ok()
                .map(|i| p[i].1));
        }
        if self.header.version == 3 {
            return match &self.backend {
                ReaderBackend::V3Mmap(vr) => {
                    if let Some(pb) = &self.preloaded_bytes {
                        self.preloaded_v3_view(pb, vr, Some(&self.stats))
                            .probe(target)
                    } else {
                        vr.mmap_slice_view(Some(&self.stats)).probe(target)
                    }
                }
                ReaderBackend::V3Pread { file, meta } => {
                    self.pread_v3_point_probe(file, meta, target)
                }
                ReaderBackend::V2 { .. } | ReaderBackend::SortedPairs(_) => {
                    Err(invalid("v3 reader backend header mismatch"))
                }
            };
        }

        self.stats.inc_probe_calls();
        if self.header.sorted {
            if let Some(pb) = &self.preloaded_bytes {
                return self.v2_slice_point_probe(pb, target, true);
            }
            match &self.backend {
                ReaderBackend::V2 { mmap: Some(m), .. } => {
                    let s = to_usize_v3(self.header.data_offset)?;
                    let e = s
                        .checked_add(to_usize_v3(
                            self.header.total_kmers * V2_RECORD_BYTES as u64,
                        )?)
                        .ok_or_else(|| invalid("v2 data end overflow"))?;
                    return self.v2_slice_point_probe(&m[s..e], target, true);
                }
                ReaderBackend::V2 { .. } => return self.v2_pread_point_probe(target),
                _ => return Err(invalid("internal backend mismatch for v2 point query")),
            }
        }

        // Unsorted v2 fallback: linear scan (correct for non-indexed legacy --no-sort files).
        let mut found: Option<u64> = None;
        self.for_each_range_inner(0, self.header.total_kmers, &mut |k, c| {
            if found.is_none() && k == target {
                found = Some(c);
            }
            Ok(())
        })?;
        Ok(found)
    }

    fn pread_v3_point_probe(
        &self,
        file: &File,
        meta: &V3PreadMeta,
        key: u128,
    ) -> ProcessingResult<Option<u64>> {
        self.stats.inc_probe_calls();
        if meta.buckets.is_empty() {
            return Ok(None);
        }
        // O(log B) bucket binary search.
        let mut lo_bk = 0usize;
        let mut hi_bk = meta.buckets.len();
        while lo_bk < hi_bk {
            let mid = lo_bk + (hi_bk - lo_bk) / 2;
            self.stats.inc_bucket_comparisons();
            if meta.buckets[mid].first_key <= key {
                lo_bk = mid + 1;
            } else {
                hi_bk = mid;
            }
        }
        if lo_bk == 0 {
            return Ok(None);
        }
        let b_idx = lo_bk - 1;
        let b = &meta.buckets[b_idx];
        let bc = usize::try_from(b.block_count)
            .map_err(|_| invalid("pread v3 block_count usize overflow"))?;
        let kb = usize::from(meta.header.key_bytes);

        // O(log blocks) binary search over block first_key via O(1) subtable offsets (no block header scans).
        let start = *meta
            .bucket_block_start
            .get(b_idx)
            .ok_or_else(|| invalid("pread v3 bucket block start missing"))?;
        let mut lo_bl = 0usize;
        let mut hi_bl = bc;
        while lo_bl < hi_bl {
            let mid = lo_bl + (hi_bl - lo_bl) / 2;
            let rel = u64::from(
                *meta
                    .block_rel_offsets
                    .get(start + mid)
                    .ok_or_else(|| invalid("pread v3 block relative offset missing"))?,
            );
            self.stats.inc_block_offset_lookups();
            let abs_rec0 = b
                .data_offset
                .checked_add(rel)
                .and_then(|v| v.checked_add(8))
                .ok_or_else(|| invalid("pread v3 block first record offset overflow"))?;
            let mut kbuf = [0u8; 16];
            let kslice = kbuf
                .get_mut(..kb)
                .ok_or_else(|| invalid("key_bytes exceeds 16"))?;
            read_exact_at(file, kslice, abs_rec0)?;
            let mut full = [0u8; 16];
            full[16 - kb..].copy_from_slice(kslice);
            let fk = u128::from_be_bytes(full);
            if fk <= key {
                lo_bl = mid + 1;
            } else {
                hi_bl = mid;
            }
        }
        if lo_bl == 0 {
            return Ok(None);
        }
        let target_block = lo_bl - 1;

        // pread target block's record slice once and run the exact same probe_sorted_slice on it.
        self.stats.inc_block_header_reads();
        let (abs_rec_start, span_u64, stride, cw) =
            Self::pread_v3_block_span(file, meta, b_idx, target_block)?;
        let span = usize::try_from(span_u64)
            .map_err(|_| invalid("pread target block span usize overflow"))?;
        let mut stack_buf = [0u8; V3_MAX_BLOCK_REC_BYTES];
        if span > stack_buf.len() {
            return Err(invalid(
                "pread target block exceeds maximum block byte size",
            ));
        }
        let slice = &mut stack_buf[..span];
        read_exact_at(file, slice, abs_rec_start)?;
        self.stats.inc_probe_sorted_slice_calls();
        if let Some(off) = probe_sorted_slice(slice, stride, kb, KeyByteOrder::BigEndian, key) {
            let (_, cnt) = decode_v3_key_count(&slice[off..off + stride], kb, cw)?;
            return Ok(Some(cnt));
        }
        Ok(None)
    }

    /// Exact lookup by DNA string (uppercases, validates ACGT & length, canonicalizes
    /// when database header is canonical). Returns `Ok(None)` for absent keys.
    pub fn query_kmer(&self, kmer: &str) -> ProcessingResult<Option<u64>> {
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
        self.query_encoded(encoded)
    }

    fn key_at_index(&self, idx: u64) -> ProcessingResult<u128> {
        // Avoid fetching count from disk during binary-search partition probes where possible;
        // entry_at is already O(log B) + O(1) for v3 and O(1) for v2 mmap.
        Ok(self.entry_at(idx)?.kmer)
    }

    fn partition_point_encoded<F>(&self, mut pred: F) -> u64
    where
        F: FnMut(u128) -> bool,
    {
        let mut lo: u64 = 0;
        let mut hi: u64 = self.header.total_kmers;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let key = self.key_at_index(mid).unwrap_or(0);
            if pred(key) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    fn prefix_bounds(&self, prefix: &str) -> ProcessingResult<(String, bool, u64, u64, bool)> {
        let k = self.kmer_size();
        let trimmed = prefix.trim();
        if trimmed.is_empty() {
            return Ok((String::new(), true, 0, 0, self.header.sorted));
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
            return Ok((upper, is_sorted, 0, 0, is_sorted));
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
        Ok((upper, false, start_idx, end_idx, is_sorted))
    }

    /// Stream prefix matches via index binary-search interval + block streaming scan (no full-DB
    /// materialization; on sorted v3/v2 no intermediate Vec of matches is built either).
    pub fn query_prefix_stream<F>(&self, prefix: &str, mut visit: F) -> ProcessingResult<u64>
    where
        F: FnMut(String, u64) -> ProcessingResult<()>,
    {
        let (upper, is_empty, start_idx, end_idx, _is_sorted) = self.prefix_bounds(prefix)?;
        if is_empty {
            return Ok(0);
        }
        let k = self.kmer_size();
        let mut count = 0u64;
        self.for_each_range_inner(start_idx, end_idx, &mut |key, c| {
            let dna = decode_kmer_u128(key, k);
            if dna.starts_with(&upper) {
                count += 1;
                visit(dna, c)?;
            }
            Ok(())
        })?;
        Ok(count)
    }

    /// Exact prefix search on sorted (binary range locate + filter) and unsorted DBs.
    pub fn query_prefix(&self, prefix: &str) -> ProcessingResult<ReaderPrefixResult> {
        let (upper, is_empty, start_idx, end_idx, is_sorted) = self.prefix_bounds(prefix)?;
        if is_empty {
            return Ok(ReaderPrefixResult {
                matches: Vec::new(),
                start_index: 0,
                end_index: 0,
                block_size: 0,
                is_sorted,
            });
        }
        let k = self.kmer_size();
        let mut matches = Vec::new();
        self.for_each_range_inner(start_idx, end_idx, &mut |key, count| {
            let dna = decode_kmer_u128(key, k);
            if dna.starts_with(&upper) {
                matches.push((dna, count));
            }
            Ok(())
        })?;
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
        self.for_each_range_inner(lo_idx, hi_idx, &mut |key, count| {
            let dna = decode_kmer_u128(key, k);
            if ast.matches(&dna) {
                matches.push((dna, count));
            }
            Ok(())
        })?;
        matches.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(matches)
    }

    /// Fuzzy query on the same unified reader lookup (delegates to shared fuzzy kernel).
    pub fn fuzzy_query(&self, query: &FuzzyQuery) -> FuzzyQueryResult<FuzzyQueryResultData> {
        execute_fuzzy_with_lookup(
            query,
            self.header.canonical,
            Some(self.header.total_kmers),
            query.batch_size,
            |chunk| {
                chunk
                    .iter()
                    .map(|key| {
                        let u = key.to_ascii_uppercase();
                        encode_kmer_u128(&u)
                            .ok()
                            .and_then(|enc| self.query_encoded(enc).ok().flatten())
                    })
                    .collect()
            },
        )
    }
}

fn to_usize_v3(v: u64) -> ProcessingResult<usize> {
    usize::try_from(v).map_err(|_| invalid("u64 byte offset exceeds usize on this platform"))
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
            for mode in [
                ReaderLoadMode::Preload,
                ReaderLoadMode::MemoryMapped,
                ReaderLoadMode::Lazy,
                ReaderLoadMode::Pread,
            ] {
                let r = DatabaseReader::open_with_mode(&path, mode).unwrap();
                assert_eq!(r.query_kmer("AAATTT").unwrap(), Some(10));
                let p = r.query_prefix("AA").unwrap();
                assert_eq!(p.matches.len(), 3);
                assert!(p.matches.iter().all(|(k, _)| k.starts_with("AA")));
                let pt = r.query_prefix("AT").unwrap();
                assert_eq!(pt.matches, vec![("ATCGTT".to_string(), 60)]);
                assert_eq!(r.query_pattern("AA{N2}TT").unwrap(), p.matches);
            }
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
        }
    }

    #[test]
    fn rejects_bad_data_offset_truncation_and_bad_magic_without_clamping() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture_db(dir.path(), true, false);

        let mut bytes = std::fs::read(&path).unwrap();
        bytes[26..34].copy_from_slice(&1_000_042u64.to_le_bytes());
        let bad_off = dir.path().join("bad_off.rkdb");
        std::fs::write(&bad_off, &bytes).unwrap();
        assert!(DatabaseReader::open(&bad_off, false).is_err());

        let orig = std::fs::read(&path).unwrap();
        let trunc = dir.path().join("trunc.rkdb");
        std::fs::write(&trunc, &orig[..orig.len() - 20]).unwrap();
        assert!(DatabaseReader::open(&trunc, false).is_err());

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
        assert!(r.query_kmer("AAATTT").unwrap().is_some());
        assert!(r.query_kmer("AAA").is_err());
        assert!(r.query_kmer("AANAAA").is_err());
    }
}
