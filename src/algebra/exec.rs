//! Streaming k-way merge executor for algebra expressions (SPEC §8 and §9).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use memmap2::{Mmap, MmapOptions};

use crate::algebra::expr::{Expr, NaryOp, SimilarityMetric, UnaryOp};
use crate::algebra::kernel::{
    eval_nary, eval_unary, ratio_for_metric, SimilarityRatio, SimilarityStats,
};
use crate::count::{CountEngine, EngineConfig};
use crate::database::format::{DatabaseHeader, KmerEntry};
use crate::database::format_v3::{
    read_v3_header_and_meta, sha256_and_size_of_files, V3BucketEntry, V3FileReader, V3Header,
    V3Metadata, V3SliceView, V3Writer,
};
use crate::database::pairs_io::read_db_pairs_u64;
use crate::database::text_reader::{detect_database_file_kind, DatabaseFileKind};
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
}

impl PairStream for SliceStream {
    fn next_pair(&mut self) -> ProcessingResult<Option<(u128, u64)>> {
        if self.idx >= self.pairs.len() {
            return Ok(None);
        }
        let item = self.pairs[self.idx];
        self.idx += 1;
        Ok(Some(item))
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
            }),
        }
    }
}

struct PreparedPlan {
    meta: ResolvedMeta,
    db_sources: HashMap<PathBuf, Arc<LeafSource>>,
    count_sources: HashMap<PathBuf, Arc<Vec<(u128, u64)>>>,
    distinct_db_paths: Vec<PathBuf>,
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
    if !path.exists() {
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
    // Stage 1: static syntax and parameter checks (no input file reads).
    expr.validate_static()?;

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
pub fn evaluate_with_loader<F>(
    expr: &Expr,
    mut loader: F,
) -> ProcessingResult<(Vec<(u128, u64)>, ResolvedMeta)>
where
    F: FnMut(&Path) -> ProcessingResult<Option<(u16, bool, Vec<(u128, u64)>)>>,
{
    type LoadedLeaf = (u16, bool, Arc<Vec<(u128, u64)>>);
    expr.validate_static()?;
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
                    return Err(invalid("loader supplied non-unique or unsorted keys"));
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
    let plan = PreparedPlan {
        meta: ResolvedMeta {
            k: first_k,
            canonical: first_c,
            target_format: 3,
        },
        db_sources,
        count_sources: sources.into_iter().map(|(p, (_, _, v))| (p, v)).collect(),
        distinct_db_paths: Vec::new(),
    };
    let mut stream = build_stream(expr, &plan)?;
    let mut out = Vec::new();
    while let Some(pair) = stream.next_pair()? {
        out.push(pair);
    }
    Ok((out, plan.meta))
}

/// Evaluate an expression end-to-end into a sorted `Vec<(u128, u64)>` in memory.
pub fn evaluate_to_sorted_vec(
    expr: &Expr,
    cfg: &ExecConfig,
) -> ProcessingResult<(Vec<(u128, u64)>, ResolvedMeta)> {
    let plan = prepare_plan(expr, cfg)?;
    let mut stream = build_stream(expr, &plan)?;
    let mut out = Vec::new();
    while let Some(pair) = stream.next_pair()? {
        out.push(pair);
    }
    Ok((out, plan.meta))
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
    let mut stream = build_stream(expr, &plan)?;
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
