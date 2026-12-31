//! Streaming k-way merge executor for algebra expressions (SPEC §8 and §9).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use memmap2::{Mmap, MmapOptions};
use rayon::prelude::*;

use crate::algebra::expr::{Expr, LabelOp, NaryOp, SimilarityMetric, UnaryOp, MAX_LABEL_SAMPLES};
use crate::algebra::kernel::{
    eval_label_nary_bits, eval_nary, eval_unary, ratio_for_metric, LabelBits, SimilarityRatio,
    SimilarityStats,
};
use crate::count::{CountEngine, EngineConfig};
use crate::database::format::{DatabaseHeader, KmerEntry};
use crate::database::format_v3::{
    read_v3_header_and_meta, sha256_and_size_of_files, V3BucketEntry, V3FileReader, V3Header,
    V3Metadata, V3SliceView, V3Writer,
};
use crate::database::pairs_io::read_db_pairs_u64;
use crate::database::text_reader::{
    detect_database_file_kind, resolve_db_kind, DatabaseFileKind, DbFormatArg,
};
use crate::error::{ProcessingError, ProcessingResult};
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy};

const LEAF_REFILL_CHUNK: u64 = 8192;
const V2_RECORD_BYTES: u64 = 20;
// v2 42-byte header layout: magic(4) + version(2) + kmer_size(1) + pad(1+2) = 10 bytes before total_kmers.
const V2_HEADER_TOTAL_KMERS_OFFSET: u64 = 10;

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

fn usage(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::usage(msg)
}

fn invalid_io(context: &str, err: ProcessingError) -> ProcessingError {
    match err.exit_code() {
        Some(3 | 5) => err,
        _ => invalid(format!("{context}: {err}")),
    }
}

/// Resolved k / canonical / default output format computed in Stage 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedMeta {
    pub k: u16,
    pub canonical: bool,
    pub target_format: u16,
}

/// Execution parameters for in-memory / streaming evaluation.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExecConfig {
    /// Explicit k for inline `count(...)` leaves (inferred from `db` leaves when `None`).
    pub k: Option<u16>,
    /// Explicit canonical flag for inline `count(...)` leaves (inherited from `db` leaves when `None`).
    pub canonical: Option<bool>,
    /// Threads for inline `count(...)` (`0` = available parallelism).
    pub threads: usize,
}

/// Output file configuration (format and overwrite policy).
#[derive(Debug, Clone, Copy)]
pub struct OutputConfig {
    pub format_version: Option<u16>,
    pub overwrite: OverwritePolicy,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            format_version: None,
            overwrite: OverwritePolicy::AllowOverwrite,
        }
    }
}

/// Summary of a completed `.rkdb` write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecSummary {
    pub distinct_keys: u64,
    pub k: u16,
    pub canonical: bool,
    pub format_version: u16,
}

// ---------------------------------------------------------------------------
// Pull-based sorted (key, count) streams (stored entries have count >= 1).
// ---------------------------------------------------------------------------

pub trait PairStream {
    fn next_pair(&mut self) -> ProcessingResult<Option<(u128, u64)>>;
}

struct SliceStream {
    pairs: Arc<Vec<(u128, u64)>>,
    idx: usize,
    end: usize,
}

impl PairStream for SliceStream {
    fn next_pair(&mut self) -> ProcessingResult<Option<(u128, u64)>> {
        if self.idx >= self.end || self.idx >= self.pairs.len() {
            return Ok(None);
        }
        let item = self.pairs[self.idx];
        self.idx += 1;
        Ok(Some(item))
    }
}

fn slice_range_bounds(pairs: &[(u128, u64)], lo: u128, hi: Option<u128>) -> (usize, usize) {
    let start = pairs.partition_point(|&(k, _)| k < lo);
    let end = match hi {
        Some(h) => pairs.partition_point(|&(k, _)| k < h),
        None => pairs.len(),
    };
    (start, end.max(start))
}

fn v2_mmap_key_at(d: &V2MmapData, idx: u64) -> ProcessingResult<u128> {
    let off = d
        .data_offset
        .checked_add(
            idx.checked_mul(V2_RECORD_BYTES)
                .ok_or_else(|| invalid("v2 index overflow"))?,
        )
        .ok_or_else(|| invalid("v2 offset overflow"))?;
    let off = usize::try_from(off).map_err(|_| invalid("v2 offset exceeds usize"))?;
    let rec = d
        .mmap
        .get(off..off + V2_RECORD_BYTES as usize)
        .ok_or_else(|| invalid("v2 mmap key out of bounds"))?;
    let mut karr = [0u8; 16];
    karr.copy_from_slice(&rec[..16]);
    Ok(u128::from_le_bytes(karr))
}

/// Wrapper that advances inner stream to first key `>= lo` and stops at `hi` (exclusive if `Some`).
struct RangedLeafCursor {
    inner: Box<dyn PairStream>,
    hi: Option<u128>,
    pending: Option<(u128, u64)>,
    lo: u128,
    sought: bool,
}

impl PairStream for RangedLeafCursor {
    fn next_pair(&mut self) -> ProcessingResult<Option<(u128, u64)>> {
        if !self.sought {
            self.sought = true;
            while let Some((k, c)) = self.inner.next_pair()? {
                if k >= self.lo {
                    self.pending = Some((k, c));
                    break;
                }
            }
        }
        if let Some(item) = self.pending.take() {
            if let Some(h) = self.hi {
                if item.0 >= h {
                    return Ok(None);
                }
            }
            return Ok(Some(item));
        }
        while let Some((k, c)) = self.inner.next_pair()? {
            if let Some(h) = self.hi {
                if k >= h {
                    return Ok(None);
                }
            }
            if c >= 1 {
                return Ok(Some((k, c)));
            }
        }
        Ok(None)
    }
}

struct V2MmapData {
    mmap: Mmap,
    data_offset: u64,
    total: u64,
}

struct V2MmapStream {
    data: Arc<V2MmapData>,
    pos: u64,
}

impl PairStream for V2MmapStream {
    fn next_pair(&mut self) -> ProcessingResult<Option<(u128, u64)>> {
        let bytes: &[u8] = self.data.mmap.as_ref();
        while self.pos < self.data.total {
            let off_u64 = self
                .data
                .data_offset
                .checked_add(
                    self.pos
                        .checked_mul(V2_RECORD_BYTES)
                        .ok_or_else(|| invalid("v2 offset overflow"))?,
                )
                .ok_or_else(|| invalid("v2 offset overflow"))?;
            self.pos += 1;
            let off = usize::try_from(off_u64).map_err(|_| invalid("v2 offset exceeds usize"))?;
            let end = off
                .checked_add(V2_RECORD_BYTES as usize)
                .ok_or_else(|| invalid("v2 record end overflow"))?;
            let rec = bytes
                .get(off..end)
                .ok_or_else(|| invalid("v2 mmap record out of bounds"))?;
            let mut karr = [0u8; 16];
            karr.copy_from_slice(&rec[..16]);
            let k = u128::from_le_bytes(karr);
            let c = u64::from(u32::from_le_bytes([rec[16], rec[17], rec[18], rec[19]]));
            if c >= 1 {
                return Ok(Some((k, c)));
            }
        }
        Ok(None)
    }
}

struct V3MmapData {
    mmap: Mmap,
    header: V3Header,
    buckets: Vec<V3BucketEntry>,
    block_rel_offsets: Vec<u32>,
    bucket_block_start: Vec<usize>,
    bucket_prefix_distinct: Vec<u64>,
    total: u64,
}

struct V3MmapStream {
    data: Arc<V3MmapData>,
    pos: u64,
    buf: Vec<(u128, u64)>,
    buf_idx: usize,
}

impl PairStream for V3MmapStream {
    fn next_pair(&mut self) -> ProcessingResult<Option<(u128, u64)>> {
        loop {
            if self.buf_idx < self.buf.len() {
                let item = self.buf[self.buf_idx];
                self.buf_idx += 1;
                if item.1 >= 1 {
                    return Ok(Some(item));
                }
                continue;
            }
            if self.pos >= self.data.total {
                return Ok(None);
            }
            let start = self.pos;
            let end = start.saturating_add(LEAF_REFILL_CHUNK).min(self.data.total);
            self.buf.clear();
            self.buf_idx = 0;
            let view = V3SliceView {
                data: self.data.mmap.as_ref(),
                data_base_offset: 0,
                header: &self.data.header,
                buckets: &self.data.buckets,
                block_rel_offsets: &self.data.block_rel_offsets,
                bucket_block_start: &self.data.bucket_block_start,
                bucket_prefix_distinct: &self.data.bucket_prefix_distinct,
                stats: None,
                cblock_cache: None,
            };
            let buf = &mut self.buf;
            view.for_each_range(start, end, &mut |k, c| {
                buf.push((k, c));
                Ok(())
            })
            .map_err(|e| invalid(format!("v3 stream block decode failed: {e}")))?;
            self.pos = end;
        }
    }
}

enum LeafSource {
    V2Mmap(Arc<V2MmapData>),
    V3Mmap(Arc<V3MmapData>),
    Vec(Arc<Vec<(u128, u64)>>),
}

impl LeafSource {
    fn stream(&self) -> Box<dyn PairStream> {
        match self {
            Self::V2Mmap(d) => Box::new(V2MmapStream {
                data: Arc::clone(d),
                pos: 0,
            }),
            Self::V3Mmap(d) => Box::new(V3MmapStream {
                data: Arc::clone(d),
                pos: 0,
                buf: Vec::new(),
                buf_idx: 0,
            }),
            Self::Vec(p) => Box::new(SliceStream {
                pairs: Arc::clone(p),
                idx: 0,
                end: p.len(),
            }),
        }
    }

    fn stream_ranged(&self, lo: u128, hi: Option<u128>) -> ProcessingResult<Box<dyn PairStream>> {
        match self {
            Self::V2Mmap(d) => {
                let mut l = 0u64;
                let mut r = d.total;
                while l < r {
                    let mid = l + (r - l) / 2;
                    if v2_mmap_key_at(d, mid)? < lo {
                        l = mid + 1;
                    } else {
                        r = mid;
                    }
                }
                Ok(Box::new(RangedLeafCursor {
                    inner: Box::new(V2MmapStream {
                        data: Arc::clone(d),
                        pos: l,
                    }),
                    hi,
                    pending: None,
                    lo,
                    sought: true, // V2 already binary-searched to exact first index >= lo
                }))
            }
            Self::V3Mmap(d) => {
                if d.buckets.is_empty() || d.total == 0 {
                    return Ok(Box::new(V3MmapStream {
                        data: Arc::clone(d),
                        pos: d.total,
                        buf: Vec::new(),
                        buf_idx: 0,
                    }));
                }
                // Locate the bucket whose key range contains `lo` using bucket first_key bounds.
                let upper = d.buckets.partition_point(|b| b.first_key <= lo);
                let b = upper.saturating_sub(1);
                let start_pos = if lo < d.buckets[0].first_key {
                    0
                } else {
                    d.bucket_prefix_distinct[b]
                };
                Ok(Box::new(RangedLeafCursor {
                    inner: Box::new(V3MmapStream {
                        data: Arc::clone(d),
                        pos: start_pos,
                        buf: Vec::new(),
                        buf_idx: 0,
                    }),
                    hi,
                    pending: None,
                    lo,
                    sought: false,
                }))
            }
            Self::Vec(p) => {
                let (s, e) = slice_range_bounds(p, lo, hi);
                Ok(Box::new(SliceStream {
                    pairs: Arc::clone(p),
                    idx: s,
                    end: e,
                }))
            }
        }
    }
}

#[derive(Clone)]
struct PreparedPlan {
    meta: ResolvedMeta,
    db_sources: HashMap<PathBuf, Arc<LeafSource>>,
    count_sources: HashMap<PathBuf, Arc<Vec<(u128, u64)>>>,
    distinct_db_paths: Vec<PathBuf>,
    label_active: bool,
    n_label_samples: usize,
    root_sample_meta: Vec<(&'static str, PathBuf)>,
    sample_index_by_canon: HashMap<PathBuf, usize>,
}

// ---------------------------------------------------------------------------
// Stage 2: leaf loading and k / canonical compatibility validation.
// ---------------------------------------------------------------------------

struct HeaderFacts {
    k: u16,
    canonical: bool,
    is_v3: bool,
    is_mmap_v2: bool,
    v2_data_offset: u64,
    v2_total: u64,
}

fn read_header_facts(path: &Path) -> ProcessingResult<HeaderFacts> {
    if !path.exists() && !crate::database::kmc_format::kmc_files_exist(path) {
        return Err(invalid(format!(
            "input database does not exist: {}",
            path.display()
        )));
    }
    let kind = detect_database_file_kind(path).map_err(|e| {
        invalid(format!(
            "cannot detect database kind {}: {e}",
            path.display()
        ))
    })?;
    match kind {
        DatabaseFileKind::Binary => {
            let mut f = File::open(path)
                .map_err(|e| invalid(format!("cannot open v2 database {}: {e}", path.display())))?;
            let h = DatabaseHeader::read_from(&mut f)
                .map_err(|e| invalid(format!("invalid v2 header {}: {e}", path.display())))?;
            h.validate()
                .map_err(|e| invalid(format!("invalid v2 header {}: {e}", path.display())))?;
            Ok(HeaderFacts {
                k: u16::from(h.kmer_size),
                canonical: h.canonical,
                is_v3: false,
                is_mmap_v2: h.sorted,
                v2_data_offset: h.data_offset,
                v2_total: h.total_kmers,
            })
        }
        DatabaseFileKind::BinaryV3 => {
            let (h, _) = read_v3_header_and_meta(path)
                .map_err(|e| invalid_io(&format!("invalid v3 header {}", path.display()), e))?;
            Ok(HeaderFacts {
                k: h.kmer_size,
                canonical: h.is_canonical(),
                is_v3: true,
                is_mmap_v2: false,
                v2_data_offset: 0,
                v2_total: 0,
            })
        }
        DatabaseFileKind::Text => {
            let summary = crate::database::pairs_io::read_db_summary_info(path)
                .map_err(|e| invalid_io(&format!("invalid text header {}", path.display()), e))?;
            Ok(HeaderFacts {
                k: u16::from(summary.kmer_size),
                canonical: summary.canonical,
                is_v3: false,
                is_mmap_v2: false,
                v2_data_offset: 0,
                v2_total: 0,
            })
        }
        DatabaseFileKind::Jellyfish | DatabaseFileKind::Kmc | DatabaseFileKind::Kff => {
            let summary = crate::database::pairs_io::read_db_summary_info(path).map_err(|e| {
                invalid_io(&format!("invalid external header {}", path.display()), e)
            })?;
            Ok(HeaderFacts {
                k: u16::from(summary.kmer_size),
                canonical: summary.canonical,
                is_v3: false,
                is_mmap_v2: false,
                v2_data_offset: 0,
                v2_total: 0,
            })
        }
        DatabaseFileKind::LargeK => Err(crate::error::ProcessingError::usage(
            "algebra / set-algebra operations are not supported on large-k (k>64) databases; only default sum merge is supported",
        )),
    }
}

fn open_leaf_source(path: &Path, facts: &HeaderFacts) -> ProcessingResult<LeafSource> {
    if facts.is_v3 {
        let vr = V3FileReader::open(path)
            .map_err(|e| invalid_io(&format!("cannot open v3 database {}", path.display()), e))?;
        let V3FileReader {
            mmap,
            header,
            buckets,
            block_rel_offsets,
            bucket_block_start,
            bucket_prefix_distinct,
            ..
        } = vr;
        let total = header.total_distinct;
        return Ok(LeafSource::V3Mmap(Arc::new(V3MmapData {
            mmap,
            header,
            buckets,
            block_rel_offsets,
            bucket_block_start,
            bucket_prefix_distinct,
            total,
        })));
    }

    if facts.is_mmap_v2 {
        let file = File::open(path)
            .map_err(|e| invalid(format!("cannot open v2 database {}: {e}", path.display())))?;
        let mmap = unsafe {
            // SAFETY: read-only mmap of an RKDB v2 file whose header was already validated;
            // the mapping stays alive in `V2MmapData` for every cursor reading it. `file` is
            // closed immediately after mapping, keeping zero persistent file descriptors.
            MmapOptions::new().map(&file)
        }
        .map_err(|e| invalid(format!("cannot mmap v2 database {}: {e}", path.display())))?;
        return Ok(LeafSource::V2Mmap(Arc::new(V2MmapData {
            mmap,
            data_offset: facts.v2_data_offset,
            total: facts.v2_total,
        })));
    }

    // Unsorted v2 or text databases: materialize sorted unique pairs in memory.
    let raw = read_db_pairs_u64(path)
        .map_err(|e| invalid_io(&format!("cannot read database {}", path.display()), e))?;
    let pairs: Vec<(u128, u64)> = raw.into_iter().filter(|(_, c)| *c >= 1).collect();
    Ok(LeafSource::Vec(Arc::new(pairs)))
}

fn compute_inline_count(
    path: &Path,
    k: u16,
    canonical: bool,
    threads: usize,
) -> ProcessingResult<Arc<Vec<(u128, u64)>>> {
    if !path.exists() {
        return Err(invalid(format!(
            "inline count(...) sequence file does not exist: {}",
            path.display()
        )));
    }
    let kind = crate::cli::commands::count::detect_sequence_kind(path).map_err(|e| {
        invalid_io(
            &format!("cannot detect sequence format of {}", path.display()),
            e,
        )
    })?;
    let resolved_threads = if threads == 0 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(64)
    } else {
        threads.min(64)
    };
    let mut engine = CountEngine::new(EngineConfig::new(
        usize::from(k),
        canonical,
        resolved_threads,
        1_000_000,
    ))?;
    engine
        .count_file(path, kind)
        .map_err(|e| invalid_io(&format!("inline count failed on {}", path.display()), e))?;
    let result = engine
        .finish()
        .map_err(|e| invalid_io("inline count finish failed", e))?;
    let mut pairs: Vec<(u128, u64)> = result
        .into_pairs()
        .into_iter()
        .filter(|(_, c)| *c >= 1)
        .map(|(k, c)| (k, u64::from(c)))
        .collect();
    pairs.sort_unstable_by_key(|p| p.0);
    let mut dedup: Vec<(u128, u64)> = Vec::with_capacity(pairs.len());
    for (key, c) in pairs {
        if let Some(last) = dedup.last_mut() {
            if last.0 == key {
                last.1 = last
                    .1
                    .checked_add(c)
                    .ok_or_else(|| ProcessingError::overflow("inline count sum overflow"))?;
                continue;
            }
        }
        dedup.push((key, c));
    }
    Ok(Arc::new(dedup))
}

fn prepare_plan(expr: &Expr, cfg: &ExecConfig) -> ProcessingResult<PreparedPlan> {
    prepare_plan_impl(expr, cfg, false, false)
}

fn canonical_path_key(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

type LabelRootPlan = (
    bool,
    usize,
    Vec<(&'static str, PathBuf)>,
    HashMap<PathBuf, usize>,
);

fn compute_label_samples(expr: &Expr, extra_active: bool) -> ProcessingResult<LabelRootPlan> {
    let active = extra_active || expr.contains_label_op();
    if !active {
        return Ok((false, 0, Vec::new(), HashMap::new()));
    }
    let mut sample_index_by_canon: HashMap<PathBuf, usize> = HashMap::new();
    let mut root_sample_meta: Vec<(&'static str, PathBuf)> = Vec::new();
    for leaf in expr.leaves() {
        let (kind, p) = match leaf {
            Expr::Db(p) => ("db", p.as_path()),
            Expr::Count(p) => ("count", p.as_path()),
            _ => continue,
        };
        let canon = canonical_path_key(p);
        if let std::collections::hash_map::Entry::Vacant(entry) =
            sample_index_by_canon.entry(canon.clone())
        {
            entry.insert(root_sample_meta.len());
            root_sample_meta.push((kind, canon));
        }
    }
    let n = root_sample_meta.len();
    if !(1..=MAX_LABEL_SAMPLES).contains(&n) {
        return Err(usage(format!(
            "label mode requires 1..={} distinct root sample leaves, got {}",
            MAX_LABEL_SAMPLES, n
        )));
    }
    Ok((true, n, root_sample_meta, sample_index_by_canon))
}

fn prepare_plan_impl(
    expr: &Expr,
    cfg: &ExecConfig,
    labels_flag: bool,
    labels_out: bool,
) -> ProcessingResult<PreparedPlan> {
    // Stage 1: static syntax and parameter checks (no input file reads).
    expr.validate_static()?;
    let (label_active, n_label_samples, root_sample_meta, sample_index_by_canon) =
        compute_label_samples(expr, labels_flag || labels_out)?;

    if let Some(k) = cfg.k {
        if !(1..=64).contains(&k) {
            return Err(usage(format!("-k must be in 1..=64, got {}", k)));
        }
    }

    let leaves = expr.leaves();
    let mut header_cache: HashMap<PathBuf, HeaderFacts> = HashMap::new();
    let mut distinct_db_paths: Vec<PathBuf> = Vec::new();
    let mut any_db_v3 = false;
    let mut db_k: Option<u16> = None;
    let mut db_canonical: Option<bool> = None;

    // Stage 2a: left-to-right header readability and cross-leaf k/canonical checks.
    for leaf in &leaves {
        if let Expr::Db(p) = leaf {
            if let std::collections::hash_map::Entry::Vacant(entry) = header_cache.entry(p.clone())
            {
                let facts = read_header_facts(p)?;
                if facts.is_v3 {
                    any_db_v3 = true;
                }
                if facts.k == 0 || facts.k > 64 {
                    return Err(invalid(format!(
                        "database {} has unsupported k={}",
                        p.display(),
                        facts.k
                    )));
                }
                entry.insert(facts);
                distinct_db_paths.push(p.clone());
            }
            let facts = &header_cache[p];
            let k = facts.k;
            match db_k {
                None => {
                    db_k = Some(k);
                    db_canonical = Some(facts.canonical);
                }
                Some(prev_k) => {
                    if prev_k != k {
                        return Err(invalid(format!(
                            "incompatible k-mer sizes across input leaves: {} vs {}",
                            prev_k, k
                        )));
                    }
                    if db_canonical != Some(facts.canonical) {
                        return Err(invalid(format!(
                            "incompatible canonical modes across input leaves: {} vs {}",
                            db_canonical.unwrap_or(false),
                            facts.canonical
                        )));
                    }
                }
            }
        }
    }

    let has_inline = leaves.iter().any(|l| matches!(l, Expr::Count(_)));
    let inline_k: Option<u16> = cfg.k.or(db_k);
    if has_inline && inline_k.is_none() {
        return Err(usage(
            "inline count(...) leaves require -k/--k when no database leaves provide k",
        ));
    }
    let inline_canonical = cfg.canonical.or(db_canonical).unwrap_or(false);

    if has_inline {
        if let (Some(dk), Some(ik)) = (db_k, inline_k) {
            if dk != ik {
                return Err(invalid(format!(
                    "inline count k={} does not match database leaf k={}",
                    ik, dk
                )));
            }
        }
        if let Some(dc) = db_canonical {
            if dc != inline_canonical {
                return Err(invalid(format!(
                    "inline count canonical={} does not match database leaf canonical={}",
                    inline_canonical, dc
                )));
            }
        }
    }

    // Stage 2b: open leaf mmaps (zero persistent fds) and compute cached inline count leaves.
    let mut db_sources: HashMap<PathBuf, Arc<LeafSource>> = HashMap::new();
    for p in &distinct_db_paths {
        let facts = &header_cache[p];
        let src = open_leaf_source(p, facts)?;
        db_sources.insert(p.clone(), Arc::new(src));
    }

    let mut count_sources: HashMap<PathBuf, Arc<Vec<(u128, u64)>>> = HashMap::new();
    if has_inline {
        for leaf in &leaves {
            if let Expr::Count(p) = leaf {
                let canon_key = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    count_sources.entry(canon_key)
                {
                    let computed = compute_inline_count(
                        p,
                        inline_k.unwrap_or(1),
                        inline_canonical,
                        cfg.threads,
                    )?;
                    entry.insert(computed);
                }
            }
        }
    }

    let resolved_k = db_k.or(inline_k).unwrap_or(1);
    let resolved_canonical = db_canonical.unwrap_or(inline_canonical);
    Ok(PreparedPlan {
        meta: ResolvedMeta {
            k: resolved_k,
            canonical: resolved_canonical,
            target_format: if any_db_v3 { 3 } else { 2 },
        },
        db_sources,
        count_sources,
        distinct_db_paths,
        label_active,
        n_label_samples,
        root_sample_meta,
        sample_index_by_canon,
    })
}

// ---------------------------------------------------------------------------
// Streaming k-way merge node using a BinaryHeap over (key, count, child_idx).
// ---------------------------------------------------------------------------

enum NodeOp {
    Nary {
        op: NaryOp,
        clamp_min: bool,
    },
    Unary {
        op: UnaryOp,
        param: u64,
        clamp_min: bool,
    },
}

struct MergeStream {
    node: NodeOp,
    children: Vec<Box<dyn PairStream>>,
    heap: BinaryHeap<Reverse<(u128, u64, usize)>>,
    counts: Vec<u64>,
    primed: bool,
}

impl MergeStream {
    fn new(node: NodeOp, children: Vec<Box<dyn PairStream>>) -> Self {
        let n = children.len();
        Self {
            node,
            children,
            heap: BinaryHeap::new(),
            counts: vec![0u64; n],
            primed: false,
        }
    }

    fn pull_child(
        &mut self,
        i: usize,
        prev_key: Option<u128>,
    ) -> ProcessingResult<Option<(u128, u64)>> {
        while let Some((k, c)) = self.children[i].next_pair()? {
            if c == 0 {
                continue;
            }
            if let Some(prev) = prev_key {
                if k <= prev {
                    return Err(invalid(
                        "input stream is not strictly increasing in key order",
                    ));
                }
            }
            return Ok(Some((k, c)));
        }
        Ok(None)
    }
}

impl PairStream for MergeStream {
    fn next_pair(&mut self) -> ProcessingResult<Option<(u128, u64)>> {
        if !self.primed {
            for i in 0..self.children.len() {
                if let Some((k, c)) = self.pull_child(i, None)? {
                    self.heap.push(Reverse((k, c, i)));
                }
            }
            self.primed = true;
        }

        while let Some(&Reverse((key, _, _))) = self.heap.peek() {
            for slot in self.counts.iter_mut() {
                *slot = 0;
            }
            while let Some(&Reverse((k, c, idx))) = self.heap.peek() {
                if k != key {
                    break;
                }
                self.heap.pop();
                self.counts[idx] = c;
            }
            // Advance contributing children left-to-right for deterministic child error priority.
            for i in 0..self.children.len() {
                if self.counts[i] != 0 {
                    if let Some((nk, nc)) = self.pull_child(i, Some(key))? {
                        self.heap.push(Reverse((nk, nc, i)));
                    }
                }
            }

            let out = match self.node {
                NodeOp::Nary { op, clamp_min } => eval_nary(op, &self.counts, clamp_min)?,
                NodeOp::Unary {
                    op,
                    param,
                    clamp_min,
                } => eval_unary(op, self.counts[0], param, clamp_min)?,
            };
            if let Some(v) = out {
                if v >= 1 {
                    return Ok(Some((key, v)));
                }
            }
        }
        Ok(None)
    }
}

/// Open a single database as a sorted ascending `(key, count)` stream along with its `k`.
///
/// Used by `pan-matrix` to stream each input database once without cross-leaf algebra
/// constraints. All open/read errors are tagged with exit code 4 (`INPUT_INVALID`).
pub(crate) fn open_leaf_pair_stream(
    path: &Path,
    db_format: DbFormatArg,
) -> ProcessingResult<(Box<dyn PairStream>, u16)> {
    let tag_input = |e: ProcessingError| e.with_exit_code(4, "INPUT_INVALID");
    let kind = resolve_db_kind(path, db_format).map_err(tag_input)?;
    if kind == DatabaseFileKind::LargeK {
        return Err(invalid(format!(
            "large-k (k>64) databases are not supported by pan-matrix: {}",
            path.display()
        ))
        .with_exit_code(4, "INPUT_INVALID"));
    }
    let facts = read_header_facts(path).map_err(tag_input)?;
    if facts.k == 0 || facts.k > 64 {
        return Err(invalid(format!(
            "database {} has unsupported k={}",
            path.display(),
            facts.k
        ))
        .with_exit_code(4, "INPUT_INVALID"));
    }
    if facts.is_v3 || facts.is_mmap_v2 {
        if let Ok(src) = open_leaf_source(path, &facts) {
            return Ok((src.stream(), facts.k));
        }
    }
    let pairs = crate::database::pairs_io::read_db_pairs_u64_with_format(path, db_format)
        .map_err(tag_input)?;
    let end = pairs.len();
    Ok((
        Box::new(SliceStream {
            pairs: Arc::new(pairs),
            idx: 0,
            end,
        }),
        facts.k,
    ))
}

fn build_stream(expr: &Expr, plan: &PreparedPlan) -> ProcessingResult<Box<dyn PairStream>> {
    match expr {
        Expr::Db(p) => plan
            .db_sources
            .get(p)
            .map(|s| s.stream())
            .ok_or_else(|| invalid(format!("internal missing leaf source {}", p.display()))),
        Expr::Count(p) => {
            let canon_key = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            plan.count_sources
                .get(&canon_key)
                .map(|v| {
                    Box::new(SliceStream {
                        pairs: Arc::clone(v),
                        idx: 0,
                        end: v.len(),
                    }) as Box<dyn PairStream>
                })
                .ok_or_else(|| invalid(format!("internal missing count source {}", p.display())))
        }
        Expr::Nary {
            op,
            args,
            clamp_min,
        } => {
            let mut children = Vec::with_capacity(args.len());
            for a in args {
                children.push(build_stream(a, plan)?);
            }
            Ok(Box::new(MergeStream::new(
                NodeOp::Nary {
                    op: *op,
                    clamp_min: *clamp_min,
                },
                children,
            )))
        }
        Expr::Unary {
            op,
            param,
            args,
            clamp_min,
        } => {
            let child = build_stream(&args[0], plan)?;
            Ok(Box::new(MergeStream::new(
                NodeOp::Unary {
                    op: *op,
                    param: *param,
                    clamp_min: *clamp_min,
                },
                vec![child],
            )))
        }
        Expr::Label { .. } => Err(usage(
            "label operator encountered in non-label stream builder",
        )),
        Expr::Similarity { .. } => Err(usage(
            "similarity nodes produce statistics, not .rkdb pair streams",
        )),
    }
}

// ---------------------------------------------------------------------------
// Public execution API (Stage 1 -> Stage 2 -> Stage 3, atomic commit only on success).
// ---------------------------------------------------------------------------

/// Evaluate an expression over caller-supplied sorted `(key, count)` vectors resolved by `loader`.
///
/// `loader(path)` returns `None` for missing/unreadable inputs (`rc=4 INPUT_INVALID`), or
/// `Some((k, canonical, pairs))` where `pairs` is sorted strictly ascending with `count >= 1`
/// (validated before use). Runs the exact same Stage 1 static checks, Stage 2 leaf compatibility
/// checks, `MergeStream` k-way merge and pure operator kernel as the on-disk executor.
fn prepare_loader_plan<F>(
    expr: &Expr,
    loader: &mut F,
    always_activate_labels: bool,
) -> ProcessingResult<PreparedPlan>
where
    F: FnMut(&Path) -> ProcessingResult<Option<(u16, bool, Vec<(u128, u64)>)>>,
{
    type LoadedLeaf = (u16, bool, Arc<Vec<(u128, u64)>>);
    // Stage 1 first: static AST and root sample count checks run before any loader call.
    expr.validate_static()?;
    let (label_active, n_label_samples, root_sample_meta, sample_index_by_canon) =
        compute_label_samples(expr, always_activate_labels)?;

    // Stage 2: left-to-right loader lookup and k/canonical compatibility.
    let mut sources: HashMap<PathBuf, LoadedLeaf> = HashMap::new();
    for leaf in expr.leaves() {
        let p = match leaf {
            Expr::Db(p) | Expr::Count(p) => p,
            _ => continue,
        };
        if let std::collections::hash_map::Entry::Vacant(entry) = sources.entry(p.clone()) {
            let (k, canonical, mut pairs) = loader(p)?.ok_or_else(|| {
                invalid(format!(
                    "input leaf does not exist or is unreadable: {}",
                    p.display()
                ))
            })?;
            pairs.sort_unstable_by_key(|x| x.0);
            for w in pairs.windows(2) {
                if w[0].0 >= w[1].0 {
                    return Err(invalid("loader supplied non-unique keys"));
                }
            }
            if pairs.iter().any(|&(_, c)| c == 0) {
                return Err(invalid("loader supplied count = 0 entry"));
            }
            entry.insert((k, canonical, Arc::new(pairs)));
        }
    }

    let mut first_meta: Option<(u16, bool)> = None;
    for leaf in expr.leaves() {
        let p = match leaf {
            Expr::Db(p) | Expr::Count(p) => p,
            _ => continue,
        };
        let &(k, canonical, _) = sources
            .get(p)
            .ok_or_else(|| invalid("internal missing loaded leaf source"))?;
        match first_meta {
            None => first_meta = Some((k, canonical)),
            Some((fk, fc)) => {
                if fk != k || fc != canonical {
                    return Err(invalid(format!(
                        "incompatible leaf k/canonical across inputs: ({fk},{fc}) vs ({k},{canonical})"
                    )));
                }
            }
        }
    }
    let (first_k, first_c) =
        first_meta.ok_or_else(|| usage("expression contains no input leaves"))?;

    let mut db_sources: HashMap<PathBuf, Arc<LeafSource>> = HashMap::new();
    for (p, (_, _, vec)) in &sources {
        db_sources.insert(p.clone(), Arc::new(LeafSource::Vec(Arc::clone(vec))));
    }
    let mut count_sources: HashMap<PathBuf, Arc<Vec<(u128, u64)>>> = HashMap::new();
    for leaf in expr.leaves() {
        if let Expr::Count(p) = leaf {
            if let Some((_, _, v)) = sources.get(p) {
                count_sources.insert(canonical_path_key(p), Arc::clone(v));
            }
        }
    }
    Ok(PreparedPlan {
        meta: ResolvedMeta {
            k: first_k,
            canonical: first_c,
            target_format: 3,
        },
        db_sources,
        count_sources,
        distinct_db_paths: Vec::new(),
        label_active,
        n_label_samples,
        root_sample_meta,
        sample_index_by_canon,
    })
}

pub fn evaluate_with_loader<F>(
    expr: &Expr,
    mut loader: F,
) -> ProcessingResult<(Vec<(u128, u64)>, ResolvedMeta)>
where
    F: FnMut(&Path) -> ProcessingResult<Option<(u16, bool, Vec<(u128, u64)>)>>,
{
    let plan = prepare_loader_plan(expr, &mut loader, false)?;
    let mut out = Vec::new();
    if plan.label_active {
        let mut lstream = build_label_stream(expr, &plan)?;
        while let Some((k, cv, _lbl)) = lstream.next_labeled()? {
            out.push((k, cv));
        }
    } else {
        let mut stream = build_stream(expr, &plan)?;
        while let Some(pair) = stream.next_pair()? {
            out.push(pair);
        }
    }
    Ok((out, plan.meta))
}

/// Evaluate an expression end-to-end into a sorted `Vec<(u128, u64)>` in memory.
pub fn evaluate_to_sorted_vec(
    expr: &Expr,
    cfg: &ExecConfig,
) -> ProcessingResult<(Vec<(u128, u64)>, ResolvedMeta)> {
    let plan = prepare_plan(expr, cfg)?;
    let mut out = Vec::new();
    if plan.label_active {
        let lstream = build_label_stream(expr, &plan)?;
        let mut outer = LabelRootStream {
            inner: lstream,
            labels_flag: false,
            sink: None,
            k: plan.meta.k,
            n_samples: plan.n_label_samples,
        };
        while let Some(pair) = outer.next_pair()? {
            out.push(pair);
        }
    } else {
        let mut stream = build_stream(expr, &plan)?;
        while let Some(pair) = stream.next_pair()? {
            out.push(pair);
        }
    }
    Ok((out, plan.meta))
}

/// Build the AST pair stream restricted to keys in `[lo, hi)` (`None` = unbounded above).
fn build_stream_ranged(
    expr: &Expr,
    plan: &PreparedPlan,
    lo: u128,
    hi: Option<u128>,
) -> ProcessingResult<Box<dyn PairStream>> {
    match expr {
        Expr::Db(p) => plan
            .db_sources
            .get(p)
            .ok_or_else(|| invalid(format!("internal missing leaf source {}", p.display())))?
            .stream_ranged(lo, hi),
        Expr::Count(p) => {
            let canon_key = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            plan.count_sources
                .get(&canon_key)
                .map(|v| {
                    let (s, e) = slice_range_bounds(v, lo, hi);
                    Box::new(SliceStream {
                        pairs: Arc::clone(v),
                        idx: s,
                        end: e,
                    }) as Box<dyn PairStream>
                })
                .ok_or_else(|| invalid(format!("internal missing count source {}", p.display())))
        }
        Expr::Nary {
            op,
            args,
            clamp_min,
        } => {
            let mut children = Vec::with_capacity(args.len());
            for a in args {
                children.push(build_stream_ranged(a, plan, lo, hi)?);
            }
            Ok(Box::new(MergeStream::new(
                NodeOp::Nary {
                    op: *op,
                    clamp_min: *clamp_min,
                },
                children,
            )))
        }
        Expr::Unary {
            op,
            param,
            args,
            clamp_min,
        } => {
            let child = build_stream_ranged(&args[0], plan, lo, hi)?;
            Ok(Box::new(MergeStream::new(
                NodeOp::Unary {
                    op: *op,
                    param: *param,
                    clamp_min: *clamp_min,
                },
                vec![child],
            )))
        }
        Expr::Label { .. } => Err(usage(
            "parallel ranged builder only used for non-label ASTs",
        )),
        Expr::Similarity { .. } => Err(usage(
            "similarity nodes produce statistics, not pair streams",
        )),
    }
}

/// Parallelize plain non-label large mmap-file merges (`>= 4M` total input records).
fn should_parallelize_plain(plan: &PreparedPlan) -> bool {
    if plan.label_active || !plan.count_sources.is_empty() || plan.db_sources.is_empty() {
        return false;
    }
    if !(1..=62).contains(&plan.meta.k) {
        return false;
    }
    let mut total_records: u64 = 0;
    for src in plan.db_sources.values() {
        match src.as_ref() {
            LeafSource::V2Mmap(d) => total_records = total_records.saturating_add(d.total),
            LeafSource::V3Mmap(d) => total_records = total_records.saturating_add(d.total),
            LeafSource::Vec(_) => return false,
        }
    }
    total_records >= 4_000_000
}

fn compute_one_interval(
    expr: &Expr,
    plan: &PreparedPlan,
    lo: u128,
    hi: Option<u128>,
) -> ProcessingResult<Vec<(u128, u64)>> {
    let mut s = build_stream_ranged(expr, plan, lo, hi)?;
    let mut out = Vec::new();
    while let Some(pair) = s.next_pair()? {
        out.push(pair);
    }
    Ok(out)
}

type IntervalItemResult = ProcessingResult<Vec<(u128, u64)>>;
type IntervalBatchResult = ProcessingResult<Vec<Vec<(u128, u64)>>>;

/// Streams intervals of disjoint key ranges `[lo_i, hi_i)` computed in parallel on the global rayon
/// pool, emitted strictly in ascending interval order (so output bytes and first error position in
/// ascending key order are identical to the single-thread `MergeStream`).
struct ParallelRangeBatchStream {
    batch_rx: Option<std::sync::mpsc::Receiver<IntervalBatchResult>>,
    producer_handle: Option<std::thread::JoinHandle<()>>,
    pending_batch: VecDeque<IntervalItemResult>,
    current_vec: Option<Vec<(u128, u64)>>,
    cur_pos: usize,
}

impl ParallelRangeBatchStream {
    fn new(expr: &Expr, plan: &PreparedPlan) -> ProcessingResult<Self> {
        let plan_arc = Arc::new(plan.clone());
        let expr_arc = std::sync::Arc::new(expr.clone());
        let k_bits = 2u32 * u32::from(plan.meta.k);
        let space: u128 = 1u128 << k_bits;
        let cpus = rayon::current_num_threads().max(1);
        let batch_size = cpus;
        let n_intervals = (cpus * 8).clamp(16, 512);
        let batch_size = batch_size.min(n_intervals);

        let (tx, rx) = std::sync::mpsc::sync_channel::<IntervalBatchResult>(1);
        let expr_for_thread = std::sync::Arc::clone(&expr_arc);
        let handle = std::thread::Builder::new()
            .name("rk-algebra-par-merge".to_string())
            .spawn(move || {
                let mut interval_start = 0usize;
                while interval_start < n_intervals {
                    let interval_end = (interval_start + batch_size).min(n_intervals);
                    let results: Vec<ProcessingResult<Vec<(u128, u64)>>> = (interval_start
                        ..interval_end)
                        .into_par_iter()
                        .map(|i| {
                            let lo = space * (i as u128) / (n_intervals as u128);
                            let hi = if i + 1 == n_intervals {
                                None
                            } else {
                                Some(space * ((i + 1) as u128) / (n_intervals as u128))
                            };
                            compute_one_interval(&expr_for_thread, &plan_arc, lo, hi)
                        })
                        .collect();
                    let res: IntervalBatchResult = results.into_iter().collect();
                    if tx.send(res).is_err() {
                        break; // Receiver dropped on early error/output completion.
                    }
                    interval_start = interval_end;
                }
            })
            .map_err(|e| invalid(format!("failed to spawn parallel merge coordinator: {e}")))?;

        Ok(Self {
            batch_rx: Some(rx),
            producer_handle: Some(handle),
            pending_batch: VecDeque::new(),
            current_vec: None,
            cur_pos: 0,
        })
    }

    fn pull_next_vec(&mut self) -> ProcessingResult<bool> {
        loop {
            if let Some(r) = self.pending_batch.pop_front() {
                let v = r?;
                self.current_vec = Some(v);
                self.cur_pos = 0;
                return Ok(true);
            }
            let Some(rx) = self.batch_rx.as_ref() else {
                return Ok(false);
            };
            match rx.recv() {
                Ok(batch_res) => {
                    let batch_vecs = batch_res?;
                    for v in batch_vecs {
                        self.pending_batch.push_back(Ok(v));
                    }
                    // Batch was non-empty by construction; loop to pop first vector.
                }
                Err(_) => {
                    self.batch_rx = None;
                    return Ok(false);
                }
            }
        }
    }
}

impl PairStream for ParallelRangeBatchStream {
    fn next_pair(&mut self) -> ProcessingResult<Option<(u128, u64)>> {
        loop {
            if let Some(ref v) = self.current_vec {
                if self.cur_pos < v.len() {
                    let item = v[self.cur_pos];
                    self.cur_pos += 1;
                    return Ok(Some(item));
                }
            }
            if !self.pull_next_vec()? {
                return Ok(None);
            }
        }
    }
}

impl Drop for ParallelRangeBatchStream {
    fn drop(&mut self) {
        // Drop receiver first so a blocked producer `send` unblocks, then join coordinator thread.
        self.batch_rx.take();
        self.pending_batch.clear();
        self.current_vec = None;
        if let Some(h) = self.producer_handle.take() {
            let _ = h.join();
        }
    }
}

/// Execute an expression and atomically write `.rkdb` v2 or v3 at `output_path`.
///
/// Never produces partial output: any error before `AtomicFileWriter::commit()` removes the
/// staging file and leaves any pre-existing destination byte-identical.
pub fn execute_to_path(
    expr: &Expr,
    output_path: &Path,
    cfg: &ExecConfig,
    out_cfg: &OutputConfig,
    producer: &str,
) -> ProcessingResult<(ExecSummary, ResolvedMeta)> {
    execute_to_path_with_labels(expr, output_path, cfg, out_cfg, producer, false, None)
}

fn execute_to_path_plain(
    expr: &Expr,
    output_path: &Path,
    cfg: &ExecConfig,
    out_cfg: &OutputConfig,
    producer: &str,
) -> ProcessingResult<(ExecSummary, ResolvedMeta)> {
    if matches!(expr, Expr::Similarity { .. }) {
        return Err(usage(
            "similarity(...) produces statistics, not an .rkdb database; omit .rkdb output",
        ));
    }
    if output_path.as_os_str() == "-" {
        return Err(usage(
            "writing binary .rkdb to stdout ('-') is not supported by algebra execution",
        ));
    }
    let plan = prepare_plan(expr, cfg)?;
    let format_version = out_cfg.format_version.unwrap_or(plan.meta.target_format);
    if format_version != 2 && format_version != 3 {
        return Err(usage(format!(
            "--format-version must be 2 or 3, got {}",
            format_version
        )));
    }
    let use_par = should_parallelize_plain(&plan);
    let mut stream: Box<dyn PairStream> = if use_par {
        Box::new(ParallelRangeBatchStream::new(expr, &plan)?)
    } else {
        build_stream(expr, &plan)?
    };
    let meta = plan.meta;

    if format_version == 3 {
        let mut v3_meta = V3Metadata::new(meta.k, meta.canonical)?;
        v3_meta.producer = producer.to_string();
        if !plan.distinct_db_paths.is_empty() {
            v3_meta.input_digests = sha256_and_size_of_files(&plan.distinct_db_paths)?;
        }
        let atomic = AtomicFileWriter::new(output_path, out_cfg.overwrite)?;
        write_v3_from_stream(
            atomic,
            meta.k,
            meta.canonical,
            v3_meta,
            stream.as_mut(),
            meta,
        )
        .map(|s| (s, meta))
    } else {
        write_v2_from_stream(
            output_path,
            out_cfg.overwrite,
            meta.k,
            meta.canonical,
            stream.as_mut(),
            meta,
        )
        .map(|s| (s, meta))
    }
}

fn write_v3_from_stream(
    mut atomic: AtomicFileWriter,
    k: u16,
    canonical: bool,
    meta: V3Metadata,
    stream: &mut dyn PairStream,
    resolved: ResolvedMeta,
) -> ProcessingResult<ExecSummary> {
    let fh = atomic.duplicate_file_handle()?;
    let buf = std::io::BufWriter::with_capacity(4 * 1024 * 1024, fh);
    let mut vw = V3Writer::new(buf, k, canonical, meta)?;
    let mut written: u64 = 0;
    while let Some((key, c)) = stream.next_pair()? {
        if c == 0 {
            continue;
        }
        vw.push(key, c)?;
        written += 1;
    }
    let (mut out_buf, _, _) = vw.finish()?;
    out_buf.flush()?;
    drop(out_buf); // Close duplicated OS handle before commit (Windows-safe rename).
    atomic.commit()?;
    Ok(ExecSummary {
        distinct_keys: written,
        k: resolved.k,
        canonical: resolved.canonical,
        format_version: 3,
    })
}

fn write_v2_from_stream(
    output_path: &Path,
    overwrite: OverwritePolicy,
    k: u16,
    canonical: bool,
    stream: &mut dyn PairStream,
    resolved: ResolvedMeta,
) -> ProcessingResult<ExecSummary> {
    let mut header = DatabaseHeader::new(k as u8, 0, canonical);
    header.sorted = true;
    let mut atomic = AtomicFileWriter::with_capacity(output_path, overwrite, 4 * 1024 * 1024)?;
    header.write_to(&mut atomic)?;
    let mut written: u64 = 0;
    while let Some((key, c)) = stream.next_pair()? {
        if c == 0 {
            continue;
        }
        let c_u32 = u32::try_from(c).map_err(|_| {
            ProcessingError::overflow(
                "k-mer count exceeds u32::MAX for RKDB v2 output; use --format-version 3",
            )
        })?;
        KmerEntry::new(key, c_u32).write_to(&mut atomic)?;
        written += 1;
    }
    // Backfill exact total_kmers at bytes 10..18 of the 42-byte header before commit.
    atomic.flush()?;
    let mut fh = atomic.duplicate_file_handle()?;
    fh.seek(SeekFrom::Start(V2_HEADER_TOTAL_KMERS_OFFSET))?;
    fh.write_all(&written.to_le_bytes())?;
    fh.flush()?;
    fh.sync_data()?;
    fh.seek(SeekFrom::End(0))?;
    drop(fh);
    atomic.commit()?;
    Ok(ExecSummary {
        distinct_keys: written,
        k: resolved.k,
        canonical: resolved.canonical,
        format_version: 2,
    })
}

/// Compute exact rational similarity between two expressions (SPEC §5), streaming in lockstep.
pub fn compute_similarity(
    left: &Expr,
    right: &Expr,
    metric: SimilarityMetric,
    cfg: &ExecConfig,
) -> ProcessingResult<SimilarityRatio> {
    // Validate combined plan so both sides are checked for k/canonical compatibility.
    let combined = Expr::nary(NaryOp::Sum, vec![left.clone(), right.clone()]);
    let plan = prepare_plan(&combined, cfg)?;
    let mut sa = build_stream(left, &plan)?;
    let mut sb = build_stream(right, &plan)?;
    let mut stats = SimilarityStats::default();
    let mut pa = sa.next_pair()?;
    let mut pb = sb.next_pair()?;
    loop {
        match (pa, pb) {
            (Some((ka, ca)), Some((kb, cb))) => {
                if ka < kb {
                    // Key only in A: min(c_A, 0) = 0, max(c_A, 0) = c_A.
                    stats.keys_a += 1;
                    stats.sum_max += u128::from(ca);
                    pa = sa.next_pair()?;
                } else if kb < ka {
                    // Key only in B: min(0, c_B) = 0, max(0, c_B) = c_B.
                    stats.keys_b += 1;
                    stats.sum_max += u128::from(cb);
                    pb = sb.next_pair()?;
                } else {
                    stats.keys_a += 1;
                    stats.keys_b += 1;
                    stats.intersection_keys += 1;
                    stats.sum_min += u128::from(ca.min(cb));
                    stats.sum_max += u128::from(ca.max(cb));
                    pa = sa.next_pair()?;
                    pb = sb.next_pair()?;
                }
            }
            (Some((_, ca)), None) => {
                stats.keys_a += 1;
                stats.sum_max += u128::from(ca);
                pa = sa.next_pair()?;
            }
            (None, Some((_, cb))) => {
                stats.keys_b += 1;
                stats.sum_max += u128::from(cb);
                pb = sb.next_pair()?;
            }
            (None, None) => break,
        }
    }
    Ok(ratio_for_metric(metric, &stats))
}

// ---------------------------------------------------------------------------
// Label-bitset streaming execution (SPEC §11). Only constructed when label mode is active.
// ---------------------------------------------------------------------------

trait LabelPairStream {
    fn next_labeled(&mut self) -> ProcessingResult<Option<(u128, u64, LabelBits)>>;
}

struct LeafLabelStream {
    inner: Box<dyn PairStream>,
    bit: LabelBits,
}

impl LabelPairStream for LeafLabelStream {
    fn next_labeled(&mut self) -> ProcessingResult<Option<(u128, u64, LabelBits)>> {
        while let Some((k, c)) = self.inner.next_pair()? {
            if c >= 1 {
                return Ok(Some((k, c, self.bit)));
            }
        }
        Ok(None)
    }
}

#[derive(Clone, Copy)]
enum LabelNodeKind {
    PlainNary {
        op: NaryOp,
        clamp_min: bool,
    },
    PlainUnary {
        op: UnaryOp,
        param: u64,
        clamp_min: bool,
    },
    Label {
        op: LabelOp,
        param: u64,
    },
}

type LabelHeapItem = Reverse<(u128, u64, usize, [u64; 4])>;

struct LabelMergeStream {
    kind: LabelNodeKind,
    children: Vec<Box<dyn LabelPairStream>>,
    heap: BinaryHeap<LabelHeapItem>,
    counts: Vec<u64>,
    labels: Vec<LabelBits>,
    full_mask: LabelBits,
    primed: bool,
}

impl LabelMergeStream {
    fn new(kind: LabelNodeKind, children: Vec<Box<dyn LabelPairStream>>, n_samples: usize) -> Self {
        let n = children.len();
        Self {
            kind,
            children,
            heap: BinaryHeap::new(),
            counts: vec![0u64; n],
            labels: vec![LabelBits::ZERO; n],
            full_mask: LabelBits::full_mask(n_samples),
            primed: false,
        }
    }

    fn pull_child(
        &mut self,
        i: usize,
        prev_key: Option<u128>,
    ) -> ProcessingResult<Option<(u128, u64, LabelBits)>> {
        while let Some((k, c, l)) = self.children[i].next_labeled()? {
            if c == 0 {
                continue;
            }
            if let Some(prev) = prev_key {
                if k <= prev {
                    return Err(invalid(
                        "label input stream is not strictly increasing in key order",
                    ));
                }
            }
            return Ok(Some((k, c, l)));
        }
        Ok(None)
    }
}

impl LabelPairStream for LabelMergeStream {
    fn next_labeled(&mut self) -> ProcessingResult<Option<(u128, u64, LabelBits)>> {
        if !self.primed {
            for i in 0..self.children.len() {
                if let Some((k, c, l)) = self.pull_child(i, None)? {
                    self.heap.push(Reverse((k, c, i, l.0)));
                }
            }
            self.primed = true;
        }

        while let Some(&Reverse((key, _, _, _))) = self.heap.peek() {
            self.counts.fill(0);
            self.labels.fill(LabelBits::ZERO);
            while let Some(&Reverse((k, _, _, _))) = self.heap.peek() {
                if k != key {
                    break;
                }
                if let Some(Reverse((_, c, idx, lw))) = self.heap.pop() {
                    self.counts[idx] = c;
                    self.labels[idx] = LabelBits(lw);
                }
            }
            // Advance contributing children left-to-right for deterministic child error priority.
            for i in 0..self.children.len() {
                if self.counts[i] != 0 {
                    if let Some((nk, nc, nl)) = self.pull_child(i, Some(key))? {
                        self.heap.push(Reverse((nk, nc, i, nl.0)));
                    }
                }
            }

            match self.kind {
                LabelNodeKind::PlainNary { op, clamp_min } => {
                    if let Some(v) = eval_nary(op, &self.counts, clamp_min)? {
                        if v >= 1 {
                            let mut l = LabelBits::ZERO;
                            for &s in &self.labels {
                                l = l | s;
                            }
                            return Ok(Some((key, v, l & self.full_mask)));
                        }
                    }
                }
                LabelNodeKind::PlainUnary {
                    op,
                    param,
                    clamp_min,
                } => {
                    if let Some(v) = eval_unary(op, self.counts[0], param, clamp_min)? {
                        if v >= 1 {
                            return Ok(Some((key, v, self.labels[0] & self.full_mask)));
                        }
                    }
                }
                LabelNodeKind::Label { op, param } => match op {
                    LabelOp::And | LabelOp::Or | LabelOp::Xor => {
                        let l = eval_label_nary_bits(op, &self.labels) & self.full_mask;
                        let pc = u64::from(l.count_ones());
                        if pc >= 1 {
                            return Ok(Some((key, pc, l)));
                        }
                    }
                    LabelOp::Not => {
                        let l = (self.full_mask ^ self.labels[0]) & self.full_mask;
                        let pc = u64::from(l.count_ones());
                        if pc >= 1 {
                            return Ok(Some((key, pc, l)));
                        }
                    }
                    LabelOp::Popcount => {
                        let l = self.labels[0] & self.full_mask;
                        if self.counts[0] >= 1 && u64::from(l.count_ones()) >= param {
                            return Ok(Some((key, self.counts[0], l)));
                        }
                    }
                },
            }
        }
        Ok(None)
    }
}

fn build_label_stream(
    expr: &Expr,
    plan: &PreparedPlan,
) -> ProcessingResult<Box<dyn LabelPairStream>> {
    let n_samples = plan.n_label_samples;
    match expr {
        Expr::Db(p) | Expr::Count(p) => {
            let base = build_stream(expr, plan)?;
            let canon = canonical_path_key(p);
            let idx = *plan
                .sample_index_by_canon
                .get(&canon)
                .ok_or_else(|| invalid("internal missing label sample index"))?;
            if idx >= n_samples {
                return Err(invalid("internal label sample index out of range"));
            }
            Ok(Box::new(LeafLabelStream {
                inner: base,
                bit: LabelBits::single_bit(idx),
            }))
        }
        Expr::Nary {
            op,
            args,
            clamp_min,
        } => {
            let mut children = Vec::with_capacity(args.len());
            for a in args {
                children.push(build_label_stream(a, plan)?);
            }
            Ok(Box::new(LabelMergeStream::new(
                LabelNodeKind::PlainNary {
                    op: *op,
                    clamp_min: *clamp_min,
                },
                children,
                n_samples,
            )))
        }
        Expr::Unary {
            op,
            param,
            args,
            clamp_min,
        } => {
            let child = build_label_stream(&args[0], plan)?;
            Ok(Box::new(LabelMergeStream::new(
                LabelNodeKind::PlainUnary {
                    op: *op,
                    param: *param,
                    clamp_min: *clamp_min,
                },
                vec![child],
                n_samples,
            )))
        }
        Expr::Label { op, param, args } => {
            let mut children = Vec::with_capacity(args.len());
            for a in args {
                children.push(build_label_stream(a, plan)?);
            }
            Ok(Box::new(LabelMergeStream::new(
                LabelNodeKind::Label {
                    op: *op,
                    param: *param,
                },
                children,
                n_samples,
            )))
        }
        Expr::Similarity { .. } => Err(usage(
            "similarity nodes cannot appear inside a label pair stream",
        )),
    }
}

struct TsvSink {
    buf: Option<BufWriter<File>>,
    atomic: Option<AtomicFileWriter>,
}

impl TsvSink {
    fn new(
        path: &Path,
        overwrite: OverwritePolicy,
        n_samples: usize,
        root_meta: &[(&'static str, PathBuf)],
    ) -> ProcessingResult<Self> {
        let mut atomic = AtomicFileWriter::with_capacity(path, overwrite, 256 * 1024)?;
        let fh = atomic.duplicate_file_handle()?;
        let mut buf = BufWriter::with_capacity(256 * 1024, fh);
        writeln!(buf, "# rustkmer-labels-v1 n_samples={}", n_samples)?;
        for (i, (kind, p)) in root_meta.iter().enumerate() {
            writeln!(buf, "# sample {}\t{}\t{}", i, kind, p.display())?;
        }
        Ok(Self {
            buf: Some(buf),
            atomic: Some(atomic),
        })
    }

    fn write_row(
        &mut self,
        key: u128,
        k: u16,
        count_out: u64,
        pc: u64,
        label_hex: &str,
    ) -> ProcessingResult<()> {
        let seq = crate::kmer::encoding::decode_kmer_u128(key, usize::from(k));
        if let Some(buf) = self.buf.as_mut() {
            writeln!(buf, "{}\t{}\t{}\t{}", seq, count_out, pc, label_hex)?;
        }
        Ok(())
    }

    fn commit(mut self) -> ProcessingResult<()> {
        if let Some(mut b) = self.buf.take() {
            b.flush()?;
            drop(b); // Close duplicated OS handle before commit (Windows-safe rename).
        }
        if let Some(a) = self.atomic.take() {
            a.commit()?;
        }
        Ok(())
    }
}

struct LabelRootStream {
    inner: Box<dyn LabelPairStream>,
    labels_flag: bool,
    sink: Option<TsvSink>,
    k: u16,
    n_samples: usize,
}

impl PairStream for LabelRootStream {
    fn next_pair(&mut self) -> ProcessingResult<Option<(u128, u64)>> {
        while let Some((key, cv, lbl)) = self.inner.next_labeled()? {
            let pc = u64::from(lbl.count_ones());
            let out_c = if self.labels_flag { pc } else { cv };
            if out_c == 0 {
                continue;
            }
            if let Some(sink) = self.sink.as_mut() {
                sink.write_row(key, self.k, out_c, pc, &lbl.to_le_hex(self.n_samples))?;
            }
            return Ok(Some((key, out_c)));
        }
        Ok(None)
    }
}

fn paths_same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// Label-aware in-memory evaluation result (SPEC §11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelEvalResult {
    /// Sorted `(key, count_out)` pairs (`.rkdb` `count` column values per §11.3 / `--labels` rule).
    pub pairs: Vec<(u128, u64)>,
    /// Whether the label channel was active (SPEC §11.2-1). When `false`, `labels` is empty.
    pub label_channel_active: bool,
    /// Parallel to `pairs` when `label_channel_active` is true: `(label_popcount, label_hex)` per output row.
    pub labels: Vec<(u64, String)>,
    pub n_samples: usize,
    pub meta: ResolvedMeta,
}

/// Evaluate an expression with the label channel active and return output pairs plus label metadata.
pub fn evaluate_labels_to_vec(
    expr: &Expr,
    cfg: &ExecConfig,
    labels_flag: bool,
    labels_out: bool,
) -> ProcessingResult<LabelEvalResult> {
    if matches!(expr, Expr::Similarity { .. }) {
        return Err(usage(
            "similarity(...) produces statistics, not label k-mer pairs",
        ));
    }
    evaluate_labels_with_plan(
        prepare_plan_impl(expr, cfg, labels_flag, labels_out)?,
        expr,
        labels_flag,
    )
}

type LabelDrainOut = (Vec<(u128, u64)>, Vec<(u64, String)>);

fn drain_label_result(
    lstream: &mut dyn LabelPairStream,
    n_samples: usize,
    labels_flag: bool,
) -> ProcessingResult<LabelDrainOut> {
    let mut pairs = Vec::new();
    let mut labels = Vec::new();
    while let Some((key, cv, lbl)) = lstream.next_labeled()? {
        let pc = u64::from(lbl.count_ones());
        let out_c = if labels_flag { pc } else { cv };
        if out_c == 0 {
            continue;
        }
        pairs.push((key, out_c));
        labels.push((pc, lbl.to_le_hex(n_samples)));
    }
    Ok((pairs, labels))
}

fn evaluate_labels_with_plan(
    plan: PreparedPlan,
    expr: &Expr,
    labels_flag: bool,
) -> ProcessingResult<LabelEvalResult> {
    let meta = plan.meta;
    if !plan.label_active {
        let mut stream = build_stream(expr, &plan)?;
        let mut pairs = Vec::new();
        while let Some((k, c)) = stream.next_pair()? {
            pairs.push((k, c));
        }
        return Ok(LabelEvalResult {
            pairs,
            label_channel_active: false,
            labels: Vec::new(),
            n_samples: 0,
            meta,
        });
    }
    let mut lstream = build_label_stream(expr, &plan)?;
    let n_samples = plan.n_label_samples;
    let (pairs, labels) = drain_label_result(lstream.as_mut(), n_samples, labels_flag)?;
    Ok(LabelEvalResult {
        pairs,
        label_channel_active: true,
        labels,
        n_samples,
        meta,
    })
}

/// Label-aware evaluation over caller-supplied leaf loader (same label rules as on-disk executor).
pub fn evaluate_labels_with_loader<F>(
    expr: &Expr,
    mut loader: F,
    labels_flag: bool,
    labels_out: bool,
) -> ProcessingResult<LabelEvalResult>
where
    F: FnMut(&Path) -> ProcessingResult<Option<(u16, bool, Vec<(u128, u64)>)>>,
{
    let plan = prepare_loader_plan(expr, &mut loader, labels_flag || labels_out)?;
    evaluate_labels_with_plan(plan, expr, labels_flag)
}

/// Execute an expression and atomically write `.rkdb` v2/v3 (and optional `--labels-out` TSV).
///
/// Stage 1 / Stage 2 errors return before any output staging file is created. Stage 3 errors drop
/// both uncommitted `AtomicFileWriter`s, removing their temporary files and leaving pre-existing
/// destination files byte-identical.
pub fn execute_to_path_with_labels(
    expr: &Expr,
    output_path: &Path,
    cfg: &ExecConfig,
    out_cfg: &OutputConfig,
    producer: &str,
    labels_flag: bool,
    labels_out_path: Option<&Path>,
) -> ProcessingResult<(ExecSummary, ResolvedMeta)> {
    if let Some(lp) = labels_out_path {
        if paths_same_file(output_path, lp) {
            return Err(usage("--labels-out path must differ from -o output path"));
        }
    }
    let label_active = labels_flag || labels_out_path.is_some() || expr.contains_label_op();
    if !label_active {
        return execute_to_path_plain(expr, output_path, cfg, out_cfg, producer);
    }
    if matches!(expr, Expr::Similarity { .. }) {
        return Err(usage(
            "--labels and --labels-out are not supported for similarity(...) expressions",
        ));
    }
    if output_path.as_os_str() == "-" {
        return Err(usage(
            "writing binary .rkdb to stdout ('-') is not supported by algebra execution",
        ));
    }

    let plan = prepare_plan_impl(expr, cfg, labels_flag, labels_out_path.is_some())?;
    let format_version = out_cfg.format_version.unwrap_or(plan.meta.target_format);
    if format_version != 2 && format_version != 3 {
        return Err(usage(format!(
            "--format-version must be 2 or 3, got {}",
            format_version
        )));
    }

    let tsv_sink = match labels_out_path {
        Some(p) => Some(TsvSink::new(
            p,
            out_cfg.overwrite,
            plan.n_label_samples,
            &plan.root_sample_meta,
        )?),
        None => None,
    };
    let lstream = build_label_stream(expr, &plan)?;
    let mut outer = LabelRootStream {
        inner: lstream,
        labels_flag,
        sink: tsv_sink,
        k: plan.meta.k,
        n_samples: plan.n_label_samples,
    };
    let meta = plan.meta;

    let summary = if format_version == 3 {
        let mut v3_meta = V3Metadata::new(meta.k, meta.canonical)?;
        v3_meta.producer = producer.to_string();
        if !plan.distinct_db_paths.is_empty() {
            v3_meta.input_digests = sha256_and_size_of_files(&plan.distinct_db_paths)?;
        }
        let atomic = AtomicFileWriter::new(output_path, out_cfg.overwrite)?;
        write_v3_from_stream(atomic, meta.k, meta.canonical, v3_meta, &mut outer, meta)?
    } else {
        write_v2_from_stream(
            output_path,
            out_cfg.overwrite,
            meta.k,
            meta.canonical,
            &mut outer,
            meta,
        )?
    };

    if let Some(sink) = outer.sink.take() {
        sink.commit()?;
    }
    Ok((summary, meta))
}
