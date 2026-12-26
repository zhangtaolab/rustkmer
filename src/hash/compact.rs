//! Compact lock-free k-mer counting table — corrected Design A1′ (Phase 05, plan 05-01).
//!
//! This is the Dense (k ≤ 32, `u64` keys) counting core that replaces the sharded
//! `DashMap<u64, u32>` storage for the human-scale benchmark regime (BENCH-02 /
//! SC2). It is a lock-free open-addressing table built from **safe `std` atomics
//! only** — no `unsafe`, no C/C++ FFI, no new crate (D-05). The facade wiring lives
//! in Plan 02; this module compiles standalone and is proven at the table boundary
//! by `tests/compact_table_tests.rs` (encode → count → sort → write → SHA-256 vs an
//! independent `BTreeMap` oracle).
//!
//! # Layout (A1′)
//!
//! Each slot carries two atomics:
//!
//! * `words[s]: AtomicU64` — the packed word `(raw << 32) | count`, where
//!   `raw = key >> lsize` (the high `2k - lsize` key bits, ≤ 32 bits) and `count`
//!   is an exact `u32`. **Empty ⇔ word == 0**: an occupied slot always has
//!   `count ≥ 1`, so its word is non-zero even when `raw == 0` (the all-A k-mer,
//!   key 0). There are no deletions, hence no tombstones, so probe-until-empty is
//!   a correct absence proof and counts are monotone (no ABA).
//! * `reprobe[s]: AtomicU8` — the **reprobe sidecar**, storing `j + 1` for the
//!   triangular probe step `j` at which the occupant landed (`0` = empty /
//!   not-yet-published). This is the design correction over RESEARCH Design A1:
//!   A1's word carried no reprobe index, so iteration reconstruction by a
//!   "j-search, accept when `home(K) == s - T_j`" was *vacuous* (the acceptance
//!   holds for every `j`, so `j = 0` always won and mis-reconstructed every
//!   reprobed entry — executed counterexample: 553/3000 wrong at k=21, lsize=13,
//!   load 0.366), and raw-only lookup aliased distinct keys sharing high bits.
//!   The sidecar pins `j` directly: lookup verifies an occupant by a **home
//!   compare** (no inverse multiply in the hot path) and iteration reconstructs
//!   from the stored `j` (no j-search). jellyfish avoids the same flaw by storing
//!   the reprobe count *inside* the key word (`large_hash_array.hpp`
//!   `get_key_from_data`), which A1 cannot afford alongside a full `u32` count.
//!
//! Memory: `9 B/slot` (8 B word + 1 B sidecar). At `2^32` slots that is **36 GiB**
//! counting (words 32 + sidecar 4), ≈ 17.06 B/distinct at load 0.528 — versus the
//! DashMap baseline ≈ 84.91 GiB (40.2 B/distinct). Keys-only sorted write peaks at
//! one `8 B/entry` key array (≈ 52.9 GiB end-to-end); the prefix-bucketed write
//! ([`CompactTable::for_each_sorted_bucketed`], Plan 04 — measurement gate FIRED)
//! holds one bucket resident (≈ 0.1 GiB) → ≈ 36.1 GiB end-to-end.
//!
//! # GF(2) store-high / imply-low hash
//!
//! `HashMatrix` is an `r × c` binary matrix (`r = lsize` rows, `c = 2k` columns)
//! stored as `c` column words (each an `r`-bit vector, row `i` = bit `i`,
//! LSB-first). `home = M · key` (XOR of the columns whose key bit is set). The low
//! `r` columns are made invertible (random draw + retry, SplitMix64 from a fixed
//! reproducible seed), so the low `r` key bits are *implied* by `(home, raw)`:
//!
//! ```text
//! low = M_low⁻¹ · (home XOR M_high · raw) = Inv · (home | (raw << lsize))
//! Inv = [M_low⁻¹ | M_low⁻¹ · M_high]      (r × c pseudo-inverse)
//! key = (raw << lsize) | low
//! ```
//!
//! `(home, raw)` is therefore injective on keys, which is what makes the
//! home-compare lookup exact. `pseudo_inverse()` ports jellyfish
//! `rectangular_binary_matrix.cc:160-210` (res starts low-identity, identical
//! column operations applied to pivot and res). When `2k ≤ lsize` the matrix is
//! the identity embedding (`home == key`, `raw == 0`), the degenerate small-k /
//! large-table case.
//!
//! # Triangular reprobing
//!
//! `s = (home + T_j) & mask`, `T_j = j(j+1)/2`, `j = 0..=limit` (`limit ≤ 126`).
//! Reprobing is **integer addition mod 2^lsize**, NOT GF(2) XOR — so there is no
//! `Inv · T_j` linearity shortcut: reconstruction computes `home` by integer
//! subtraction `(s - T_j) & mask` and *then* applies `Inv`. The limit is clamped
//! for tiny tables (`while T[limit] >= capacity { limit -= 1 }`, jellyfish
//! `storage.cc:13-42`) so every probe offset stays distinct mod capacity.
//!
//! # Capacity floor (documented design constraint, D-01 layout discretion)
//!
//! The packed word needs `raw_bits = 2k - lsize ≤ 32`, i.e. `lsize ≥ 2k - 32`:
//! k=31 ⇒ lsize ≥ 30 (2^30 slots), k=32 ⇒ lsize ≥ 32 (2^32 slots), k=21 ⇒
//! lsize ≥ 10 (1024 slots). Below the floor the word cannot hold the key, so
//! [`CompactTable::new`] returns a typed [`CompactError::BelowCapacityFloor`] and
//! the facade keeps DashMap Dense (Plan 02 routing) — never a silent failure.
//!
//! # Ordering / concurrency (RESEARCH §10.6, pitfall 12)
//!
//! Insert is an AcqRel CAS-from-0; the winner publishes the sidecar with a
//! Release store *after* the CAS, then bumps `occupied` (Relaxed). Readers
//! Acquire-load the word and sidecar; a reader that sees an occupied word with
//! sidecar 0 (winner not yet published) does a bounded retry-on-same-slot
//! (spin then yield) that converges because the winner always publishes and
//! there are no deletions. Increment contention retries the **same slot** (never
//! advances the probe — pitfall 7); the CAS winner alone accounts the insert
//! (unique is bumped by the facade on [`CountOutcome::Inserted`], pitfall 16).
//! No `unwrap`/`expect`/`panic` in the CAS path (release `panic = abort`).
//!
//! Counts are exact `u32` saturating at `max_count` (default `u32::MAX`);
//! overflow returns `Err` **without** incrementing, with the verbatim message
//! `"K-mer count overflow reached maximum value {}"` (mirrors `table.rs`).
//! `clear()` must not race counting (same contract as `KmerCounter::reset`).

use std::fmt;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};

use super::filtering::CountFilter;
use crate::database::streaming_merge::TempFileManager;
use crate::database::temp_lifecycle::{
    create_merge_temp_subdir, sweep_stale_merge_dirs, DEFAULT_MERGE_TEMP_TTL,
};
use crate::error::{KmerError, ProcessingError, ProcessingResult};
use crate::kmer::encoding::MAX_KMER_SIZE_IN_U64;

/// Fixed, reproducible GF(2) matrix seed — the ASCII bytes of `"RUSTKMER"`.
///
/// A fixed seed makes builds/tests deterministic (the same `k`/`lsize` always
/// yields the same matrix). Overridable via [`HASH_SEED_ENV`] for differential
/// fuzzing ONLY (decision 7); there is no CLI flag for it.
pub const DEFAULT_HASH_SEED: u64 = 0x5255_5354_4B4D_4552;

/// Environment override for [`DEFAULT_HASH_SEED`] (fuzzing only).
///
/// Accepts a decimal or `0x`-prefixed hexadecimal `u64`. An unset or unparseable
/// value falls back to [`DEFAULT_HASH_SEED`] (never panics).
pub const HASH_SEED_ENV: &str = "RUSTKMER_COMPACT_HASH_SEED";

/// Maximum triangular reprobe step (jellyfish `storage.cc` reprobes table).
const MAX_REPROBE: usize = 126;

/// Triangular offsets `T_j = j(j+1)/2` for `j = 0..=126` (`T_126 = 8001`).
const TRIANGULAR: [u64; MAX_REPROBE + 1] = {
    let mut t = [0u64; MAX_REPROBE + 1];
    let mut j = 0usize;
    while j <= MAX_REPROBE {
        t[j] = (j * (j + 1) / 2) as u64;
        j += 1;
    }
    t
};

/// Low 32 bits of a word hold the count; the high bits hold `raw`.
const COUNT_MASK: u64 = 0xFFFF_FFFF;

/// Smallest supported capacity (jellyfish minimum; keeps the probe table sane).
const MIN_CAPACITY: usize = 1024;

/// Largest supported `lsize` (capacity ≤ 2^32 ⇒ ≤ 36 GiB counting allocation).
const MAX_LSIZE: u32 = 32;

/// Prefix-bucketed sorted write (Plan 05-04, measurement-gated): prefix bits
/// partitioning the canonical key space into `2^8 = 256` buckets. ONE bucket
/// is sorted in memory at a time (≈ 2.27B/256 × 12 B ≈ 106 MB at CRR scale).
const BUCKET_PREFIX_BITS: u32 = 8;

/// Bytes per spilled bucket record: `u64` LE key + `u32` LE count — the
/// compact native widths (12 B/entry), NOT the 20 B on-disk `.rkdb` record.
/// The canonical writer callback still emits the on-disk format unchanged,
/// so the output bytes are identical to the keys-only sorted path.
const BUCKET_RECORD_BYTES: usize = 12;

/// Spill files partition the contiguous bucket space into at most 64 contiguous
/// groups so at most `SPILL_GROUP_FILES` writers (or ONE reader in pass 2) are
/// open at once. Stock macOS sets `RLIMIT_NOFILE` soft limit to 256: holding all
/// 256 bucket writers open simultaneously (plus output/std fds) failed with
/// `EMFILE` at file #252. 64 open handles (≈68 total fds) stays well below both
/// 128 and 256. Each group spans a contiguous key interval and keys in the table
/// are unique, so sorting each group by key and emitting groups in ascending
/// order produces the exact same global ascending `(key, count)` stream.
const SPILL_GROUP_FILES: usize = 64;

/// Per-group spill writer buffer (64 × 64 KiB = 4 MiB total resident).
const BUCKET_SPILL_BUF_BYTES: usize = 64 * 1024;

/// Per-group read buffer (only ONE group is open at a time).
const BUCKET_READ_BUF_BYTES: usize = 1024 * 1024;

/// Records per bounded `read_exact` chunk: 8192 × 12 B = 96 KiB, a multiple
/// of the record size so chunk boundaries never split a record. Keeps the
/// number of `read_exact` calls O(bytes / 96 KiB) instead of O(records).
const BUCKET_READ_CHUNK_RECORDS: usize = 8192;

/// Decode the `u64` key from a 12-byte bucket record (LE key | LE count).
#[inline]
fn bucket_record_key(rec: &[u8; BUCKET_RECORD_BYTES]) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&rec[..8]);
    u64::from_le_bytes(b)
}

/// Decode the `u32` count from a 12-byte bucket record (LE key | LE count).
#[inline]
fn bucket_record_count(rec: &[u8; BUCKET_RECORD_BYTES]) -> u32 {
    let mut b = [0u8; 4];
    b.copy_from_slice(&rec[8..]);
    u32::from_le_bytes(b)
}

/// Retry budget for drawing an invertible GF(2) matrix. A random `r × r` binary
/// matrix is invertible with probability ≈ 0.288, so 256 consecutive singular
/// draws has probability ≈ 1e-138 — practically unreachable, but bounded so
/// construction can never loop forever or panic.
const MAX_MATRIX_RETRIES: usize = 256;

/// Resolve the matrix seed: env override (fuzzing) or the fixed default.
fn resolve_seed() -> u64 {
    match std::env::var(HASH_SEED_ENV) {
        Ok(s) => {
            let t = s.trim();
            let parsed = if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                u64::from_str_radix(hex, 16).ok()
            } else {
                t.parse::<u64>().ok()
            };
            parsed.unwrap_or(DEFAULT_HASH_SEED)
        }
        Err(_) => DEFAULT_HASH_SEED,
    }
}

/// SplitMix64 PRNG — hand-rolled from `std` (no `rand` crate, D-05).
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// Typed construction / input errors for the compact table.
///
/// Construction errors are returned (never panicked) so the facade can route a
/// below-floor regime to DashMap (Plan 02) and surface a clear message otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactError {
    /// `k` outside the Dense range `1..=32`.
    InvalidKmerSize { k: usize },
    /// Capacity not a power of two in `1024..=2^32`.
    InvalidCapacity { capacity: usize },
    /// `lsize < 2k - 32`: the packed word cannot hold the high key bits.
    BelowCapacityFloor {
        k: usize,
        lsize: u32,
        min_lsize: u32,
    },
    /// The GF(2) matrix stayed singular after the retry budget (unreachable in
    /// practice; bounded so construction never loops forever).
    SingularMatrix { k: usize, lsize: u32 },
    /// `add_count(key, 0)`: compact counts are ≥ 1 by construction.
    ZeroCount,
}

impl fmt::Display for CompactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CompactError::InvalidKmerSize { k } => write!(
                f,
                "invalid k-mer size {k} for the compact dense table (must be 1..=32)"
            ),
            CompactError::InvalidCapacity { capacity } => write!(
                f,
                "invalid compact table capacity {capacity} (must be a power of two in 1024..=2^32)"
            ),
            CompactError::BelowCapacityFloor {
                k,
                lsize,
                min_lsize,
            } => write!(
                f,
                "capacity floor: k={k} needs lsize>={min_lsize} (2k-32) so the high key bits \
                 fit in 32; got lsize={lsize} — raise --size or use the DashMap fallback"
            ),
            CompactError::SingularMatrix { k, lsize } => write!(
                f,
                "GF(2) hash matrix for k={k}, lsize={lsize} stayed singular after the retry budget"
            ),
            CompactError::ZeroCount => write!(
                f,
                "compact counts are >=1 by construction; add_count(key, 0) is not representable"
            ),
        }
    }
}

impl std::error::Error for CompactError {}

impl From<CompactError> for ProcessingError {
    fn from(err: CompactError) -> Self {
        ProcessingError::with_context("Compact table error", err)
    }
}

/// Outcome of a successful [`CompactTable::increment_no_total`].
///
/// The facade bumps `unique_kmers` ONLY on [`CountOutcome::Inserted`] (the CAS
/// winner); overflow / full are `Err` variants, not outcomes (pitfall 16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountOutcome {
    /// This call won the insert CAS and published a new key (count = 1).
    Inserted,
    /// This call incremented an existing key's count.
    Incremented,
}

/// Outcome of a successful [`CompactTable::add_count`] (merge path).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddOutcome {
    /// This call won the insert CAS and published `count` directly.
    Inserted,
    /// This call added `count` to an existing key.
    Added,
}

/// XOR of the columns selected by the set bits of `v` (GF(2) matrix·vector).
///
/// `v` must have no bits set at or above `cols.len()` (callers mask first), so
/// the index can never run past the slice — no panic in the hot path.
#[inline]
fn xor_selected(cols: &[u64], mut v: u64) -> u64 {
    let mut acc = 0u64;
    let mut i = 0usize;
    while v != 0 {
        if v & 1 != 0 {
            acc ^= cols[i];
        }
        v >>= 1;
        i += 1;
    }
    acc
}

/// GF(2) hash matrix: `r = lsize` rows, `c = 2k` columns, stored as `c` column
/// words (each an `r`-bit vector, row `i` = bit `i`, LSB-first column order =
/// key bit order). `home = M · key`.
#[derive(Debug, Clone)]
pub struct HashMatrix {
    r: u32,
    c: usize,
    cols: Vec<u64>,
}

impl HashMatrix {
    /// Build the matrix for `k`/`lsize` from an explicit `seed`.
    ///
    /// If `c = 2k ≤ r = lsize`, uses the identity embedding (column `i = 1 << i`,
    /// injective, `raw = 0` degenerate case). Otherwise draws random `r`-bit
    /// columns from SplitMix64 and retries until the low `r` columns are
    /// invertible. `lsize` must be in `1..=32` (the caller validates capacity).
    pub fn new(k: usize, lsize: u32, seed: u64) -> Result<Self, CompactError> {
        debug_assert!((1..=MAX_LSIZE).contains(&lsize), "lsize must be 1..=32");
        let c = 2 * k;
        let r = lsize;
        if c <= r as usize {
            let cols = (0..c).map(|i| 1u64 << i).collect();
            return Ok(Self { r, c, cols });
        }
        let row_mask = (1u64 << r) - 1;
        let mut rng = SplitMix64::new(seed);
        for _ in 0..MAX_MATRIX_RETRIES {
            let cols: Vec<u64> = (0..c).map(|_| rng.next_u64() & row_mask).collect();
            let m = Self { r, c, cols };
            if m.pseudo_inverse().is_some() {
                return Ok(m);
            }
        }
        Err(CompactError::SingularMatrix { k, lsize })
    }

    /// Number of rows (`lsize`).
    #[inline]
    pub fn rows(&self) -> u32 {
        self.r
    }

    /// Number of columns (`2k`).
    #[inline]
    pub fn cols(&self) -> usize {
        self.c
    }

    /// Read only the column words (for tests / differential fuzzing).
    pub fn columns(&self) -> &[u64] {
        &self.cols
    }

    /// `home = M · key` — XOR of the columns whose key bit is set.
    ///
    /// The key is masked to `c = 2k` bits first (production keys are always
    /// `< 2^(2k)` by the encoder invariant; the mask is a defensive no-panic
    /// guard against an out-of-range key).
    #[inline]
    pub fn times(&self, key: u64) -> u64 {
        let masked = if self.c >= 64 {
            key
        } else {
            key & ((1u64 << self.c) - 1)
        };
        xor_selected(&self.cols, masked)
    }

    /// The `r × c` pseudo-inverse `Inv = [M_low⁻¹ | M_low⁻¹ · M_high]`, or `None`
    /// if the low `r` columns are singular.
    ///
    /// Port of jellyfish `rectangular_binary_matrix.cc:160-210`: Gauss-Jordan
    /// column elimination on the low `r` columns with `res` starting as the
    /// low-identity, applying identical column operations to pivot and res. After
    /// elimination `res = M_low⁻¹` (columns); the high `Inv` columns are then
    /// `M_low⁻¹ · M_high`. Reconstruction is `low = Inv · (home | (raw << lsize))`.
    pub fn pseudo_inverse(&self) -> Option<InvMatrix> {
        let r = self.r as usize;
        if self.c <= r {
            // Identity embedding: Inv is the identity on c columns (home == low).
            let cols = (0..self.c).map(|i| 1u64 << i).collect();
            return Some(InvMatrix {
                r: self.r,
                c: self.c,
                cols,
            });
        }
        let mut pivot: Vec<u64> = self.cols[..r].to_vec();
        let mut res: Vec<u64> = (0..r).map(|i| 1u64 << i).collect();

        // Phase 1 — forward elimination (make pivot[i] carry bit i, clear it
        // from every later column). Identical ops applied to res.
        for i in 0..r {
            let bit = 1u64 << i;
            if pivot[i] & bit == 0 {
                let j = (i + 1..r).find(|&j| pivot[j] & bit != 0)?;
                pivot[i] ^= pivot[j];
                res[i] ^= res[j];
            }
            for j in i + 1..r {
                if pivot[j] & bit != 0 {
                    pivot[j] ^= pivot[i];
                    res[j] ^= res[i];
                }
            }
        }
        // Phase 2 — back elimination (clear bit i from every earlier column).
        for i in (0..r).rev() {
            let bit = 1u64 << i;
            for j in 0..i {
                if pivot[j] & bit != 0 {
                    pivot[j] ^= pivot[i];
                    res[j] ^= res[i];
                }
            }
        }
        // pivot is now the identity; res holds M_low⁻¹'s columns.
        // Inv = [M_low⁻¹ | M_low⁻¹ · M_high].
        let mut cols = res.clone();
        for &h in &self.cols[r..] {
            cols.push(xor_selected(&res, h));
        }
        Some(InvMatrix {
            r: self.r,
            c: self.c,
            cols,
        })
    }
}

/// The `r × c` pseudo-inverse of a [`HashMatrix`] (columns stored LSB-first).
#[derive(Debug, Clone)]
pub struct InvMatrix {
    r: u32,
    c: usize,
    cols: Vec<u64>,
}

impl InvMatrix {
    /// Number of rows (`lsize`).
    #[inline]
    pub fn rows(&self) -> u32 {
        self.r
    }

    /// Number of columns (`2k`).
    #[inline]
    pub fn cols(&self) -> usize {
        self.c
    }

    /// Read only the column words (for tests / differential fuzzing).
    pub fn columns(&self) -> &[u64] {
        &self.cols
    }

    /// `Inv · v` — XOR of the columns whose `v` bit is set (masked to `c` bits).
    #[inline]
    pub fn times(&self, v: u64) -> u64 {
        let masked = if self.c >= 64 {
            v
        } else {
            v & ((1u64 << self.c) - 1)
        };
        xor_selected(&self.cols, masked)
    }
}

/// Reconstruct a key from its slot, high bits, and reprobe step — pure math, no
/// allocation (used by [`CompactTable::reconstruct`] and the math-only unit gates
/// for k=31/32, which must not allocate 8/32 GiB).
///
/// `home = (slot - T_j) & mask` is **integer** subtraction mod `2^lsize` (NOT
/// GF(2) XOR — there is no `Inv · T_j` linearity shortcut). Then
/// `low = Inv · (home | (raw << lsize))` and `key = (raw << lsize) | low`.
#[inline]
pub fn reconstruct_key(
    inv: &InvMatrix,
    mask: u64,
    lsize: u32,
    slot: u64,
    raw: u64,
    j: usize,
) -> u64 {
    debug_assert!(j < TRIANGULAR.len(), "reprobe step out of range");
    let home = slot.wrapping_sub(TRIANGULAR[j]) & mask;
    let low = inv.times(home | (raw << lsize));
    (raw << lsize) | low
}

/// Compact lock-free counting table (corrected Design A1′).
///
/// See the [module docs](self) for the layout, hash, probing, ordering, and
/// capacity-floor contract. The facade (Plan 02) owns `total_kmers` /
/// `unique_kmers`; this table exposes insert/increment outcomes so the facade
/// bumps unique ONLY on the insert winner.
pub struct CompactTable {
    words: Vec<AtomicU64>,
    reprobe: Vec<AtomicU8>,
    occupied: AtomicU64,
    mask: u64,
    lsize: u32,
    k: usize,
    max_count: u32,
    matrix: HashMatrix,
    inv: InvMatrix,
    limit: usize,
}

impl fmt::Debug for CompactTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompactTable")
            .field("k", &self.k)
            .field("lsize", &self.lsize)
            .field("capacity", &self.capacity())
            .field("occupied", &self.len())
            .field("reprobe_limit", &self.limit)
            .field("max_count", &self.max_count)
            .finish()
    }
}

impl CompactTable {
    /// Build a table for `k` (1..=32), `capacity` (power of two ≥ 1024, ≤ 2^32),
    /// and `max_count` (saturating ceiling, default `u32::MAX`).
    ///
    /// Returns a typed [`CompactError`] for an invalid `k`/capacity or a
    /// below-floor regime (`lsize < 2k - 32`); the facade routes the latter to
    /// DashMap (Plan 02). The GF(2) seed is [`DEFAULT_HASH_SEED`] unless
    /// [`HASH_SEED_ENV`] overrides it (fuzzing only).
    pub fn new(k: usize, capacity: usize, max_count: u32) -> Result<Self, CompactError> {
        Self::with_seed(k, capacity, max_count, resolve_seed())
    }

    /// Like [`CompactTable::new`] but with an explicit GF(2) seed (deterministic
    /// tests / differential fuzzing).
    pub fn with_seed(
        k: usize,
        capacity: usize,
        max_count: u32,
        seed: u64,
    ) -> Result<Self, CompactError> {
        let lsize = Self::validate_capacity(k, capacity)?;
        let matrix = HashMatrix::new(k, lsize, seed)?;
        let inv = matrix
            .pseudo_inverse()
            .ok_or(CompactError::SingularMatrix { k, lsize })?;
        let mut limit = MAX_REPROBE;
        while limit >= 1 && TRIANGULAR[limit] >= capacity as u64 {
            limit -= 1;
        }
        // Exact-size collect (Range is TrustedLen) pre-allocates once — no
        // realloc doubling at human scale.
        let words: Vec<AtomicU64> = (0..capacity).map(|_| AtomicU64::new(0)).collect();
        let reprobe: Vec<AtomicU8> = (0..capacity).map(|_| AtomicU8::new(0)).collect();
        Ok(Self {
            words,
            reprobe,
            occupied: AtomicU64::new(0),
            mask: (capacity - 1) as u64,
            lsize,
            k,
            max_count,
            matrix,
            inv,
            limit,
        })
    }

    /// Validate `k`/`capacity` and return `lsize = log2(capacity)`, enforcing the
    /// capacity floor `lsize ≥ 2k - 32`. Pure arithmetic — no allocation — so the
    /// floor can be unit-proven for k=31/32 without an 8/32 GiB table.
    pub fn validate_capacity(k: usize, capacity: usize) -> Result<u32, CompactError> {
        if k == 0 || k > MAX_KMER_SIZE_IN_U64 {
            return Err(CompactError::InvalidKmerSize { k });
        }
        if capacity < MIN_CAPACITY || !capacity.is_power_of_two() {
            return Err(CompactError::InvalidCapacity { capacity });
        }
        let lsize = capacity.trailing_zeros();
        if lsize > MAX_LSIZE {
            return Err(CompactError::InvalidCapacity { capacity });
        }
        let min_lsize = (2 * k as u32).saturating_sub(32);
        if lsize < min_lsize {
            return Err(CompactError::BelowCapacityFloor {
                k,
                lsize,
                min_lsize,
            });
        }
        Ok(lsize)
    }

    /// Number of slots (power of two).
    #[inline]
    pub fn capacity(&self) -> usize {
        self.words.len()
    }

    /// Number of occupied slots (distinct keys inserted).
    #[inline]
    pub fn len(&self) -> u64 {
        self.occupied.load(Ordering::Relaxed)
    }

    /// Whether the table holds no keys.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Occupancy fraction (`len / capacity`).
    #[inline]
    pub fn load_factor(&self) -> f64 {
        self.len() as f64 / self.capacity() as f64
    }

    /// The k-mer length this table counts.
    #[inline]
    pub fn kmer_length(&self) -> usize {
        self.k
    }

    /// The saturating count ceiling.
    #[inline]
    pub fn max_count(&self) -> u32 {
        self.max_count
    }

    /// `lsize = log2(capacity)`.
    #[inline]
    pub fn lsize(&self) -> u32 {
        self.lsize
    }

    /// The clamped maximum triangular reprobe step.
    #[inline]
    pub fn reprobe_limit(&self) -> usize {
        self.limit
    }

    /// Stored key width in bytes (the packed word is 8 B). Mirrors
    /// `KmerCounter::stored_key_bytes` for the Dense width (DENSE-01).
    #[inline]
    pub fn stored_key_bytes(&self) -> usize {
        core::mem::size_of::<u64>()
    }

    /// This table always stores keys at the dense `u64` width.
    #[inline]
    pub fn uses_dense_storage(&self) -> bool {
        true
    }

    /// Actual counting allocation in bytes: `words.len()*8 + reprobe.len()*1`
    /// (9 B/slot). This is the real layout, not a per-entry model.
    #[inline]
    pub fn memory_usage(&self) -> usize {
        self.words.len() * core::mem::size_of::<u64>()
            + self.reprobe.len() * core::mem::size_of::<u8>()
    }

    /// The GF(2) hash matrix (for tests / differential fuzzing).
    #[inline]
    pub fn matrix(&self) -> &HashMatrix {
        &self.matrix
    }

    /// The pseudo-inverse (for tests / differential fuzzing).
    #[inline]
    pub fn inverse(&self) -> &InvMatrix {
        &self.inv
    }

    /// Reset to empty. **Must not race counting** (same contract as
    /// `KmerCounter::reset`): zeroing words/sidecar concurrently with inserts
    /// would corrupt occupancy. Call only when no worker is counting.
    pub fn clear(&self) {
        for w in &self.words {
            w.store(0, Ordering::Relaxed);
        }
        for r in &self.reprobe {
            r.store(0, Ordering::Relaxed);
        }
        self.occupied.store(0, Ordering::Relaxed);
    }

    /// Wait for the sidecar at slot `s` to be published (`jw >= 1`).
    ///
    /// A reader can observe an occupied word whose winner has not yet stored the
    /// sidecar (`jw == 0`). The winner publishes unconditionally right after its
    /// insert CAS and there are no deletions, so this bounded retry-on-same-slot
    /// (spin, then yield) always converges. No panic.
    #[inline]
    fn await_sidecar(&self, s: usize) -> u8 {
        let mut jw = self.reprobe[s].load(Ordering::Acquire);
        let mut spins = 0u32;
        while jw == 0 {
            if spins < 64 {
                std::hint::spin_loop();
            } else {
                std::thread::yield_now();
            }
            spins = spins.wrapping_add(1);
            jw = self.reprobe[s].load(Ordering::Acquire);
        }
        jw
    }

    /// The typed "table full" error (HashFull analog, decision 1): reprobe limit
    /// exhausted. Tells the user to raise `--size`.
    #[inline]
    fn full_error(&self) -> ProcessingError {
        KmerError::HashTableOverflow(format!(
            "Compact hash table full: reprobe limit {} exhausted at capacity {} (load {:.3}); \
             raise --size to increase capacity",
            self.limit,
            self.capacity(),
            self.load_factor()
        ))
        .into()
    }

    /// Increment the count for a canonical `u64` key WITHOUT touching any global
    /// total (the facade batches totals upstream). Mirrors `table.rs`
    /// `increment_no_total` overflow/unique semantics exactly.
    ///
    /// Returns [`CountOutcome::Inserted`] for the insert CAS winner (the facade
    /// bumps unique ONLY then) or [`CountOutcome::Incremented`]. Overflow at
    /// `max_count` returns `Err` with the verbatim message
    /// `"K-mer count overflow reached maximum value {}"` WITHOUT incrementing;
    /// reprobe-limit exhaustion returns a typed [`KmerError::HashTableOverflow`]
    /// ("raise --size"). No `unwrap`/`panic` (release `panic = abort`).
    pub fn increment_no_total(&self, key: u64) -> ProcessingResult<CountOutcome> {
        let home = self.matrix.times(key);
        let raw = key >> self.lsize;
        let mut j = 0usize;
        while j <= self.limit {
            let s = ((home + TRIANGULAR[j]) & self.mask) as usize;
            let mut w = self.words[s].load(Ordering::Acquire);
            if w == 0 {
                // Genuine-full guard: a full table cannot accept a new key.
                // (Relaxed may lag in-flight inserts; probe exhaustion below is
                // the backstop. Never a false positive — occupied == live slots.)
                if self.occupied.load(Ordering::Relaxed) >= self.capacity() as u64 {
                    return Err(self.full_error());
                }
                let new = (raw << 32) | 1;
                match self.words[s].compare_exchange(0, new, Ordering::AcqRel, Ordering::Acquire) {
                    Ok(_) => {
                        // Publish the sidecar AFTER the winning CAS, then account.
                        self.reprobe[s].store((j + 1) as u8, Ordering::Release);
                        self.occupied.fetch_add(1, Ordering::Relaxed);
                        return Ok(CountOutcome::Inserted);
                    }
                    // Loser: re-read the winner's word and fall through to the
                    // occupied branch — never blind-insert.
                    Err(cur) => w = cur,
                }
            }
            // Occupied (initial load non-zero, or CAS-loser re-read; no deletes
            // so the word cannot have become 0).
            if (w >> 32) != raw {
                j += 1;
                continue;
            }
            // Raw matches: verify the occupant is OUR key by home-compare (no
            // inverse multiply in the hot path). (home, raw) is injective.
            let jw = self.await_sidecar(s);
            let occ_home = (s as u64).wrapping_sub(TRIANGULAR[(jw - 1) as usize]) & self.mask;
            if occ_home != home {
                // Different key sharing the high bits (aliasing) — advance.
                j += 1;
                continue;
            }
            // Verified: same-slot CAS increment loop. Contention retries the
            // SAME slot (re-load), never advances the probe (pitfall 7).
            loop {
                let cnt = (w & COUNT_MASK) as u32;
                if cnt == self.max_count {
                    return Err(ProcessingError::new(format!(
                        "K-mer count overflow reached maximum value {}",
                        self.max_count
                    )));
                }
                let new = (w & !COUNT_MASK) | (cnt as u64 + 1);
                match self.words[s].compare_exchange(w, new, Ordering::AcqRel, Ordering::Acquire) {
                    Ok(_) => return Ok(CountOutcome::Incremented),
                    Err(cur) => w = cur,
                }
            }
        }
        Err(self.full_error())
    }

    /// Look up the count for a canonical `u64` key.
    ///
    /// Same probe + home-compare verification as [`increment_no_total`]; returns
    /// `Some(count)` on a verified match, `None` on an empty slot (absence proof,
    /// no tombstones) or reprobe-limit exhaustion.
    pub fn get_count(&self, key: u64) -> Option<u32> {
        let home = self.matrix.times(key);
        let raw = key >> self.lsize;
        let mut j = 0usize;
        while j <= self.limit {
            let s = ((home + TRIANGULAR[j]) & self.mask) as usize;
            let w = self.words[s].load(Ordering::Acquire);
            if w == 0 {
                return None;
            }
            if (w >> 32) != raw {
                j += 1;
                continue;
            }
            let jw = self.await_sidecar(s);
            let occ_home = (s as u64).wrapping_sub(TRIANGULAR[(jw - 1) as usize]) & self.mask;
            if occ_home != home {
                j += 1;
                continue;
            }
            return Some((w & COUNT_MASK) as u32);
        }
        None
    }

    /// Add `count` to a key (merge path). Mirrors `table.rs` merge `bump_entry`:
    /// insert publishes `count` directly; an existing key overflow predicate
    /// `existing > u32::MAX - count` returns `Err` ("Count overflow during merge")
    /// WITHOUT change. Returns [`AddOutcome`] so the facade owns unique accounting.
    ///
    /// `count == 0` is rejected ([`CompactError::ZeroCount`]): compact counts are
    /// ≥ 1 by construction (a 0-count word with `raw == 0` would collide with the
    /// empty marker). Production merge sources (`get_all_counts`) never yield 0.
    pub fn add_count(&self, key: u64, count: u32) -> ProcessingResult<AddOutcome> {
        if count == 0 {
            return Err(CompactError::ZeroCount.into());
        }
        let home = self.matrix.times(key);
        let raw = key >> self.lsize;
        let mut j = 0usize;
        while j <= self.limit {
            let s = ((home + TRIANGULAR[j]) & self.mask) as usize;
            let mut w = self.words[s].load(Ordering::Acquire);
            if w == 0 {
                if self.occupied.load(Ordering::Relaxed) >= self.capacity() as u64 {
                    return Err(self.full_error());
                }
                let new = (raw << 32) | count as u64;
                match self.words[s].compare_exchange(0, new, Ordering::AcqRel, Ordering::Acquire) {
                    Ok(_) => {
                        self.reprobe[s].store((j + 1) as u8, Ordering::Release);
                        self.occupied.fetch_add(1, Ordering::Relaxed);
                        return Ok(AddOutcome::Inserted);
                    }
                    Err(cur) => w = cur,
                }
            }
            if (w >> 32) != raw {
                j += 1;
                continue;
            }
            let jw = self.await_sidecar(s);
            let occ_home = (s as u64).wrapping_sub(TRIANGULAR[(jw - 1) as usize]) & self.mask;
            if occ_home != home {
                j += 1;
                continue;
            }
            loop {
                let cnt = (w & COUNT_MASK) as u32;
                if cnt > u32::MAX - count {
                    return Err(ProcessingError::new("Count overflow during merge"));
                }
                // cnt + count <= u32::MAX by the predicate — no u32 overflow.
                let new = (w & !COUNT_MASK) | (cnt + count) as u64;
                match self.words[s].compare_exchange(w, new, Ordering::AcqRel, Ordering::Acquire) {
                    Ok(_) => return Ok(AddOutcome::Added),
                    Err(cur) => w = cur,
                }
            }
        }
        Err(self.full_error())
    }

    /// Reconstruct the key occupying `slot` from its high bits `raw`, using the
    /// published reprobe sidecar to pin `j` (direct, NO j-search).
    ///
    /// Precondition: `slot` is occupied. The inverse multiply happens only here
    /// (iteration / reconstruct), never in the increment hot path.
    pub fn reconstruct(&self, slot: usize, raw: u64) -> u64 {
        let jw = self.await_sidecar(slot);
        reconstruct_key(
            &self.inv,
            self.mask,
            self.lsize,
            slot as u64,
            raw,
            (jw - 1) as usize,
        )
    }

    /// Stream entries in ascending key order (byte-identity contract, RESEARCH
    /// §10.8): collect native `u64` keys of filter-passing occupied slots,
    /// `sort_unstable`, then `get_count` per key and `emit(k as u128, count)`.
    ///
    /// Peak extra memory is one `8 B/entry` key array (≈ 18 GiB at 2.27B), not a
    /// 32 B/entry pair array. Mirrors `KmerCounter::for_each_entry(sorted = true)`.
    pub fn for_each_sorted<F>(
        &self,
        filter: &Option<CountFilter>,
        mut emit: F,
    ) -> ProcessingResult<u64>
    where
        F: FnMut(u128, u32) -> ProcessingResult<()>,
    {
        let mut keys: Vec<u64> = Vec::new();
        for s in 0..self.words.len() {
            let w = self.words[s].load(Ordering::Acquire);
            if w == 0 {
                continue;
            }
            let count = (w & COUNT_MASK) as u32;
            if let Some(f) = filter {
                if !f.passes(count as u64) {
                    continue;
                }
            }
            keys.push(self.reconstruct(s, w >> 32));
        }
        keys.sort_unstable();
        let mut written = 0u64;
        for k in keys {
            let count = self.get_count(k).unwrap_or(0);
            emit(k as u128, count)?;
            written += 1;
        }
        Ok(written)
    }

    /// Stream entries in slot order (already non-deterministic today). Filter
    /// applies to the word count; each occupied slot is reconstructed and emitted.
    pub fn for_each_unsorted<F>(
        &self,
        filter: &Option<CountFilter>,
        mut emit: F,
    ) -> ProcessingResult<u64>
    where
        F: FnMut(u128, u32) -> ProcessingResult<()>,
    {
        let mut written = 0u64;
        for s in 0..self.words.len() {
            let w = self.words[s].load(Ordering::Acquire);
            if w == 0 {
                continue;
            }
            let count = (w & COUNT_MASK) as u32;
            if let Some(f) = filter {
                if !f.passes(count as u64) {
                    continue;
                }
            }
            let key = self.reconstruct(s, w >> 32);
            emit(key as u128, count)?;
            written += 1;
        }
        Ok(written)
    }

    /// Dispatch to [`for_each_sorted`](Self::for_each_sorted) /
    /// [`for_each_unsorted`](Self::for_each_unsorted) — mirrors the
    /// `KmerCounter::for_each_entry(filter, sorted, emit)` facade contract so
    /// Plan 02 can drop this in.
    pub fn for_each_entry<F>(
        &self,
        filter: &Option<CountFilter>,
        sorted: bool,
        emit: F,
    ) -> ProcessingResult<u64>
    where
        F: FnMut(u128, u32) -> ProcessingResult<()>,
    {
        if sorted {
            self.for_each_sorted(filter, emit)
        } else {
            self.for_each_unsorted(filter, emit)
        }
    }

    /// Prefix-bucketed sorted write (Plan 05-04, measurement-gated follow-up
    /// to the keys-only [`for_each_sorted`](Self::for_each_sorted)).
    ///
    /// The keys-only path collects one `8 B/entry` key array (≈ 16.9 GiB at
    /// CRR 2.27B distinct) on top of the live 36 GiB table → ≈ 52.9 GiB
    /// end-to-end, missing jellyfish's 45.19 GiB (Plan 03 measurement — the
    /// gate FIRES). This path partitions the canonical key space by its top
    /// [`BUCKET_PREFIX_BITS`] bits into up to `2^8 = 256` prefix buckets grouped
    /// into at most [`SPILL_GROUP_FILES`] contiguous bucket-group spill files:
    ///
    /// 1. ONE scan of the slots reconstructs `(key, count)` for filter-passing
    ///    occupants and appends a 12-byte record to its bucket group's temp
    ///    file (at most 64 open `BufWriter<File>` handles, closed before pass 2;
    ///    files under the RAII [`TempFileManager`] inside a process-unique
    ///    [`create_merge_temp_subdir`] — the MERGE-03 temp lifecycle, including
    ///    the startup sweep). Never opens all 256 bucket files at once because
    ///    stock macOS has `RLIMIT_NOFILE = 256`.
    /// 2. For each group in ASCENDING order (only ONE group file open at a time):
    ///    bounded `read_exact` of that group's records into a `Vec`, `sort_unstable`
    ///    by key, emit through the SAME callback the keys-only path uses. Only
    ///    ONE group is resident in memory at a time.
    ///
    /// Bucket `b` covers the contiguous key range `[b << shift, (b+1) << shift)`
    /// with `shift = 2k - 8` — the top 8 bits of the `2k`-bit canonical key
    /// space (for k=31 that is `key >> 54`, giving 256 ~equal buckets under
    /// the RESEARCH §10.8 uniformity premise; for `2k ≤ 8` the shift is 0 and
    /// there are `2^(2k)` single-key buckets). Group `g` covers the contiguous
    /// bucket range `bucket * n_groups / n_buckets == g`, which is monotone in
    /// `key`. Ascending group order + ascending within-group key order ⇒
    /// globally ascending (table keys are unique, so cross-bucket ties cannot
    /// exist) ⇒ BYTE-IDENTICAL output to the original per-bucket sorted path:
    /// the emitted `(u128, u32)` stream is identical and the canonical `.rkdb`
    /// writer callback is unchanged.
    ///
    /// Temp files are NEVER memory-mapped (anti-pattern 5): reads are bounded
    /// `read_exact` calls into a `Vec`. RAII cleanup covers normal return,
    /// early `?` error return, and `panic = "unwind"`; the startup sweep
    /// ([`sweep_stale_merge_dirs`], run here before spilling) reclaims orphans
    /// of abort/SIGKILL/power loss on the next write (MERGE-03, D-06).
    ///
    /// A disk precheck compares the worst-case spill size (`len() × 12 B`, an
    /// upper bound under filtering) against free local disk space via the
    /// pure-Rust `sysinfo` free-space snapshot (aggregate free space of
    /// local filesystems — exact on single-filesystem hosts) and returns a
    /// clear error if insufficient. If free space cannot be determined the
    /// precheck is skipped with a warning (write errors still surface).
    ///
    /// `temp_dir` is the spill root (the facade passes `std::env::temp_dir()`,
    /// matching `MergeConfig::default`); it must already exist.
    pub fn for_each_sorted_bucketed<F>(
        &self,
        filter: &Option<CountFilter>,
        mut emit: F,
        temp_dir: &Path,
    ) -> ProcessingResult<u64>
    where
        F: FnMut(u128, u32) -> ProcessingResult<()>,
    {
        // --- Disk precheck (T-05-08): worst-case spill = occupied × 12 B.
        let needed_bytes = self.len().saturating_mul(BUCKET_RECORD_BYTES as u64);
        if let Some(free_bytes) = crate::io::system_info::aggregate_free_disk_bytes() {
            if free_bytes < needed_bytes {
                return Err(ProcessingError::io_error(format!(
                    "Insufficient temp disk space for prefix-bucketed sorted write: \
                     need up to {} bytes ({:.2} GiB) for {} entries x {} B/record in '{}', \
                     but only {} bytes ({:.2} GiB) free on local disks. Free space or \
                     point TMPDIR at a larger filesystem.",
                    needed_bytes,
                    needed_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
                    self.len(),
                    BUCKET_RECORD_BYTES,
                    temp_dir.display(),
                    free_bytes,
                    free_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
                )));
            }
        } else {
            log::warn!(
                "Prefix-bucketed write: cannot determine free disk space; \
                 skipping the disk precheck — write errors will still surface."
            );
        }

        // --- RAII temp lifecycle (MERGE-03): startup sweep + unique subdir.
        sweep_stale_merge_dirs(temp_dir, DEFAULT_MERGE_TEMP_TTL);
        let subdir = create_merge_temp_subdir(temp_dir)?;
        // operation = "sort" ⇒ chunk names match SORT_CHUNK_PREFIX, so the
        // existing startup sweep also selects loose bucket chunks (defense in
        // depth; they live inside the RAII subdir, which removes the tree).
        let mut manager = TempFileManager::new(subdir.path().to_path_buf(), "sort");

        // --- Bucket geometry: top 8 bits of the 2k-bit canonical key space.
        let key_bits = 2 * self.k;
        let shift = key_bits.saturating_sub(BUCKET_PREFIX_BITS as usize);
        let n_buckets = 1usize << key_bits.min(BUCKET_PREFIX_BITS as usize);

        let n_groups = n_buckets.min(SPILL_GROUP_FILES);
        // Pre-create and immediately close all group files so path creation never
        // depends on how many handles remain open, then open only n_groups writers.
        let mut paths: Vec<PathBuf> = Vec::with_capacity(n_groups);
        for _ in 0..n_groups {
            let (path, writer) = manager.create_temp_file()?;
            writer.into_inner().map_err(|e| {
                ProcessingError::io_error(format!(
                    "Failed to finalize group temp file '{}': {}",
                    path.display(),
                    e
                ))
            })?;
            paths.push(path);
        }
        let mut writers: Vec<BufWriter<File>> = Vec::with_capacity(n_groups);
        for path in &paths {
            let file = File::options().append(true).open(path).map_err(|e| {
                ProcessingError::io_error(format!(
                    "Failed to open group temp file '{}': {}",
                    path.display(),
                    e
                ))
            })?;
            writers.push(BufWriter::with_capacity(BUCKET_SPILL_BUF_BYTES, file));
        }

        // --- ONE spill scan: reconstruct (key, count), append 12-B records to
        // the group covering the contiguous bucket range. Group index is monotone
        // in bucket (hence in key), and keys in the table are unique, so sorting
        // each group in pass 2 yields exact global ascending order.
        for s in 0..self.words.len() {
            let w = self.words[s].load(Ordering::Acquire);
            if w == 0 {
                continue;
            }
            let count = (w & COUNT_MASK) as u32;
            if let Some(f) = filter {
                if !f.passes(count as u64) {
                    continue;
                }
            }
            let key = self.reconstruct(s, w >> 32);
            let bucket = (key >> shift) as usize;
            let group = bucket * n_groups / n_buckets;
            let mut rec = [0u8; BUCKET_RECORD_BYTES];
            rec[..8].copy_from_slice(&key.to_le_bytes());
            rec[8..].copy_from_slice(&count.to_le_bytes());
            writers[group].write_all(&rec).map_err(|e| {
                ProcessingError::io_error(format!(
                    "Failed to spill group record to '{}': {}",
                    paths[group].display(),
                    e
                ))
            })?;
        }
        for (path, writer) in paths.iter().zip(writers.iter_mut()) {
            writer.flush().map_err(|e| {
                ProcessingError::io_error(format!(
                    "Failed to flush group temp file '{}': {}",
                    path.display(),
                    e
                ))
            })?;
        }
        drop(writers); // close all group files before reading them back

        // --- Ascending group order: read ONE group, sort, emit, drop.
        let mut written = 0u64;
        let chunk_bytes = BUCKET_READ_CHUNK_RECORDS * BUCKET_RECORD_BYTES;
        let mut chunk = vec![0u8; chunk_bytes];
        for path in &paths {
            let len = std::fs::metadata(path)
                .map_err(|e| {
                    ProcessingError::io_error(format!(
                        "Failed to stat bucket temp file '{}': {}",
                        path.display(),
                        e
                    ))
                })?
                .len();
            if len == 0 {
                continue;
            }
            if len % BUCKET_RECORD_BYTES as u64 != 0 {
                return Err(ProcessingError::io_error(format!(
                    "Bucket temp file '{}' has truncated/corrupt length {} \
                     (not a multiple of {} B/record)",
                    path.display(),
                    len,
                    BUCKET_RECORD_BYTES
                )));
            }
            let n_records = (len / BUCKET_RECORD_BYTES as u64) as usize;
            let file = File::open(path).map_err(|e| {
                ProcessingError::io_error(format!(
                    "Failed to open bucket temp file '{}': {}",
                    path.display(),
                    e
                ))
            })?;
            let mut reader = BufReader::with_capacity(BUCKET_READ_BUF_BYTES, file);
            // Bounded read_exact: ONE bucket's records into a Vec (~106 MB at
            // CRR), never all buckets at once; chunked so read_exact calls are
            // O(bytes / 96 KiB) rather than O(records).
            let mut records: Vec<[u8; BUCKET_RECORD_BYTES]> = Vec::with_capacity(n_records);
            let mut remaining = n_records;
            while remaining > 0 {
                let take = remaining.min(BUCKET_READ_CHUNK_RECORDS);
                let bytes = take * BUCKET_RECORD_BYTES;
                reader.read_exact(&mut chunk[..bytes]).map_err(|e| {
                    ProcessingError::io_error(format!(
                        "Failed to read bucket temp file '{}': {}",
                        path.display(),
                        e
                    ))
                })?;
                // `bytes` is a multiple of the record size, so chunks_exact
                // has no remainder. (`as_chunks` is stable only since 1.88;
                // the crate MSRV is 1.82.)
                for rec in chunk[..bytes].chunks_exact(BUCKET_RECORD_BYTES) {
                    let mut entry = [0u8; BUCKET_RECORD_BYTES];
                    entry.copy_from_slice(rec);
                    records.push(entry);
                }
                remaining -= take;
            }
            records.sort_unstable_by_key(bucket_record_key);
            for rec in &records {
                emit(bucket_record_key(rec) as u128, bucket_record_count(rec))?;
                written += 1;
            }
            // records + reader drop here: only ONE bucket resident at a time.
        }
        Ok(written)
        // manager (chunk files) + subdir (whole tree) drop on EVERY exit path
        // (normal return, early `?`, panic unwind) — RAII, no temp-file leaks.
    }

    /// Count filter-passing entries by STREAMING the words in O(1) extra memory
    /// (preserves the d3f3b06 fix — never materializes `get_all_counts`).
    pub fn filtered_entry_count(&self, filter: &Option<CountFilter>) -> u64 {
        let mut n = 0u64;
        for slot in &self.words {
            let w = slot.load(Ordering::Acquire);
            if w == 0 {
                continue;
            }
            let count = (w & COUNT_MASK) as u32;
            match filter {
                Some(f) => {
                    if f.passes(count as u64) {
                        n += 1;
                    }
                }
                None => n += 1,
            }
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::hash_map::Entry;
    use std::collections::{HashMap, HashSet};

    /// Deterministic distinct-ish key generator masked to `2k` bits.
    fn test_keys(k: usize, n: usize, seed: u64) -> Vec<u64> {
        let mut rng = SplitMix64::new(seed);
        let bits = 2 * k;
        let mask = if bits >= 64 {
            u64::MAX
        } else {
            (1u64 << bits) - 1
        };
        (0..n).map(|_| rng.next_u64() & mask).collect()
    }

    /// First-free-slot triangular insert into a simulated occupancy map
    /// (slot -> (raw, j, key)). Mirrors the table's INSERT placement (occupied
    /// slots are skipped regardless of key); no allocation of a real table, so
    /// k=31/32 at lsize=30/32 is exercised math-only.
    fn sim_insert(
        occ: &mut HashMap<u64, (u64, usize, u64)>,
        m: &HashMatrix,
        mask: u64,
        lsize: u32,
        limit: usize,
        key: u64,
    ) -> Option<usize> {
        let home = m.times(key);
        let raw = key >> lsize;
        for (j, &tj) in TRIANGULAR.iter().enumerate().take(limit + 1) {
            let s = (home + tj) & mask;
            if let Entry::Vacant(e) = occ.entry(s) {
                e.insert((raw, j, key));
                return Some(j);
            }
        }
        None
    }

    /// Simulated lookup: probe + raw-compare + home-compare (the table's exact
    /// verification logic), returning the found key or None.
    fn sim_lookup(
        occ: &HashMap<u64, (u64, usize, u64)>,
        m: &HashMatrix,
        mask: u64,
        lsize: u32,
        limit: usize,
        key: u64,
    ) -> Option<u64> {
        let home = m.times(key);
        let raw = key >> lsize;
        for &tj in TRIANGULAR.iter().take(limit + 1) {
            let s = (home + tj) & mask;
            match occ.get(&s) {
                None => return None, // empty slot ⇒ absence (no tombstones)
                Some(&(raw2, j2, key2)) => {
                    if raw2 != raw {
                        continue;
                    }
                    let occ_home = s.wrapping_sub(TRIANGULAR[j2]) & mask;
                    if occ_home != home {
                        continue; // aliasing: same raw, different home
                    }
                    return Some(key2);
                }
            }
        }
        None
    }

    /// V3 — reconstruction is exact for EVERY occupied slot, including j>0, at
    /// k ∈ {21,31,32} and lsize ∈ {10,13,30,32}. Math-only for k=31/32 (no 8/32
    /// GiB allocation). A crafted same-home collision group guarantees j>0
    /// entries deterministically; random keys add raw-mismatch/aliasing coverage.
    /// This is the gate that fails against RESEARCH Design A1's vacuous j-search.
    #[test]
    fn reconstruct() {
        let configs = [
            (21usize, 10u32),
            (21, 13),
            (21, 30),
            (21, 32),
            (31, 30),
            (31, 32),
            (32, 32),
        ];
        for (k, lsize) in configs {
            let seed = DEFAULT_HASH_SEED ^ (k as u64).wrapping_mul(0x10001) ^ lsize as u64;
            let m = HashMatrix::new(k, lsize, seed).unwrap();
            let inv = m.pseudo_inverse().unwrap();
            let cap = 1u64 << lsize;
            let mask = cap - 1;
            let mut limit = MAX_REPROBE;
            while limit >= 1 && TRIANGULAR[limit] >= cap {
                limit -= 1;
            }
            let mut occ: HashMap<u64, (u64, usize, u64)> = HashMap::new();
            let mut inserted: HashSet<u64> = HashSet::new();

            // Crafted same-home group: for fixed home h, varying raw gives
            // distinct keys all hashing to h (low = Inv·(h | raw<<lsize)). This
            // forces triangular reprobing (j = 0,1,2,...) deterministically.
            let g = if lsize == 10 { 40usize } else { 100 };
            let h = 0x9e37u64 & mask;
            for raw in 0..g as u64 {
                let low = inv.times(h | (raw << lsize));
                let key = (raw << lsize) | low;
                // Directly validates the GF(2) inverse: M·key == h.
                assert_eq!(
                    m.times(key),
                    h,
                    "Inv relationship k={k} lsize={lsize} raw={raw}"
                );
                assert!(sim_insert(&mut occ, &m, mask, lsize, limit, key).is_some());
                inserted.insert(key);
            }

            // Random keys (raw-mismatch advance + aliasing crossings).
            let n = if lsize == 10 { 400usize } else { 1500 };
            let mut placed = 0usize;
            for key in test_keys(k, n, seed ^ 0xabc) {
                if inserted.contains(&key) {
                    continue;
                }
                if sim_insert(&mut occ, &m, mask, lsize, limit, key).is_some() {
                    inserted.insert(key);
                    placed += 1;
                }
            }
            assert_eq!(placed, n, "all random keys must place k={k} lsize={lsize}");

            // Every occupied slot reconstructs EXACTLY (no j-search).
            let mut jpos = 0usize;
            for (&s, &(raw, j, key)) in &occ {
                let rec = reconstruct_key(&inv, mask, lsize, s, raw, j);
                assert_eq!(
                    rec, key,
                    "reconstruct mismatch k={k} lsize={lsize} slot={s} j={j}"
                );
                if j > 0 {
                    jpos += 1;
                }
            }
            assert!(
                jpos >= g - 1,
                "j>0 reprobing must be exercised (got {jpos})"
            );
            assert_eq!(occ.len(), inserted.len());

            // Lookup sim: every inserted key found exactly; absent keys None.
            for &key in &inserted {
                assert_eq!(
                    sim_lookup(&occ, &m, mask, lsize, limit, key),
                    Some(key),
                    "lookup must find inserted key k={k} lsize={lsize}"
                );
            }
            for key in test_keys(k, 300, seed ^ 0xdef) {
                if inserted.contains(&key) {
                    continue;
                }
                assert_eq!(
                    sim_lookup(&occ, &m, mask, lsize, limit, key),
                    None,
                    "absent key must not false-hit k={k} lsize={lsize}"
                );
            }
        }
    }

    /// V4 — overflow saturates and returns Err WITHOUT incrementing, with the
    /// verbatim message, at both a small max_count and the u32::MAX default.
    #[test]
    fn overflow() {
        // Small ceiling: 4th observation of a key errors, count stays 3.
        let t = CompactTable::with_seed(21, 1024, 3, DEFAULT_HASH_SEED).unwrap();
        let key = 0x0123_4567_89abu64 & ((1u64 << 42) - 1);
        for i in 0..3 {
            let out = t.increment_no_total(key).unwrap();
            assert_eq!(
                out,
                if i == 0 {
                    CountOutcome::Inserted
                } else {
                    CountOutcome::Incremented
                }
            );
        }
        let err = t.increment_no_total(key).unwrap_err();
        assert_eq!(
            err.to_string(),
            "K-mer count overflow reached maximum value 3"
        );
        assert_eq!(t.get_count(key), Some(3), "count stays saturated");
        assert_eq!(t.len(), 1);

        // Default ceiling u32::MAX: reach MAX-1 via add_count, then saturate.
        let d = CompactTable::with_seed(21, 1024, u32::MAX, DEFAULT_HASH_SEED).unwrap();
        d.add_count(key, u32::MAX - 1).unwrap();
        assert_eq!(d.get_count(key), Some(u32::MAX - 1));
        assert_eq!(
            d.increment_no_total(key).unwrap(),
            CountOutcome::Incremented
        );
        assert_eq!(d.get_count(key), Some(u32::MAX));
        let err = d.increment_no_total(key).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!("K-mer count overflow reached maximum value {}", u32::MAX)
        );
        assert_eq!(
            d.get_count(key),
            Some(u32::MAX),
            "stays at u32::MAX, no wrap"
        );

        // add_count overflow predicate (existing > u32::MAX - count) errors
        // WITHOUT change, mirroring table.rs merge bump_entry.
        let m = CompactTable::with_seed(21, 1024, u32::MAX, DEFAULT_HASH_SEED).unwrap();
        m.add_count(key, u32::MAX - 1).unwrap();
        let err = m.add_count(key, 2).unwrap_err();
        assert_eq!(err.to_string(), "Count overflow during merge");
        assert_eq!(
            m.get_count(key),
            Some(u32::MAX - 1),
            "unchanged on merge overflow"
        );
        // Adding exactly the remaining headroom succeeds.
        assert_eq!(m.add_count(key, 1).unwrap(), AddOutcome::Added);
        assert_eq!(m.get_count(key), Some(u32::MAX));
        // Any further add errors.
        assert!(m.add_count(key, 1).is_err());
        assert_eq!(m.get_count(key), Some(u32::MAX));
    }

    /// V5 — the all-A k-mer (key 0, raw 0) occupies a NON-zero word (count>=1),
    /// inserts/looks up/iterates, and never collides with the empty marker;
    /// word==0 reads as absent.
    #[test]
    fn empty_marker() {
        let t = CompactTable::with_seed(21, 1024, u32::MAX, DEFAULT_HASH_SEED).unwrap();
        assert_eq!(t.get_count(0), None, "empty table: key 0 absent");
        assert!(t.is_empty());
        let mut seen = Vec::new();
        t.for_each_sorted(&None, |k, c| {
            seen.push((k, c));
            Ok(())
        })
        .unwrap();
        assert!(seen.is_empty(), "empty table iterates nothing");

        assert_eq!(t.increment_no_total(0).unwrap(), CountOutcome::Inserted);
        assert_eq!(
            t.get_count(0),
            Some(1),
            "key 0 (raw 0) occupies non-zero word"
        );
        assert_eq!(t.increment_no_total(0).unwrap(), CountOutcome::Incremented);
        assert_eq!(t.get_count(0), Some(2));

        // A normal key coexists; both iterate.
        let other = 0x0abc_def0_1234u64 & ((1u64 << 42) - 1);
        t.increment_no_total(other).unwrap();
        let mut pairs = Vec::new();
        t.for_each_sorted(&None, |k, c| {
            pairs.push((k, c));
            Ok(())
        })
        .unwrap();
        assert!(
            pairs.contains(&(0u128, 2u32)),
            "key 0 iterates with count 2"
        );
        assert!(pairs.contains(&(other as u128, 1u32)));
        assert_eq!(t.len(), 2);

        // An uninserted key reads None (word==0 absence proof).
        let absent = 0x1555_5555_5555u64 & ((1u64 << 42) - 1);
        assert_eq!(t.get_count(absent), None);

        // clear() resets words+sidecar+occupied; key 0 absent again.
        t.clear();
        assert_eq!(t.get_count(0), None);
        assert_eq!(t.get_count(other), None);
        assert!(t.is_empty());
        assert_eq!(t.len(), 0);
    }

    /// Distinct keys sharing the SAME high raw bits keep distinct counts
    /// (home-compare disambiguates); absent same-raw keys never false-hit.
    #[test]
    fn aliasing_same_raw() {
        let k = 21;
        let lsize = 10u32;
        let t = CompactTable::with_seed(k, 1024, u32::MAX, DEFAULT_HASH_SEED).unwrap();
        let raw1 = 0x1234_5678u64;
        let raw2 = 0x0abc_def0u64;
        let mut keys = Vec::new();
        for low in 0..600u64 {
            keys.push((raw1 << lsize) | low);
        }
        for low in 0..100u64 {
            keys.push((raw2 << lsize) | low);
        }
        for &key in &keys {
            assert_eq!(t.increment_no_total(key).unwrap(), CountOutcome::Inserted);
        }
        assert_eq!(t.len(), keys.len() as u64, "no same-raw merges");
        for &key in &keys {
            assert_eq!(t.get_count(key), Some(1), "distinct count preserved");
        }
        for low in 600..1024u64 {
            assert_eq!(
                t.get_count((raw1 << lsize) | low),
                None,
                "absent same-raw no false-hit"
            );
        }
        // Increment one aliasing key; others unaffected.
        t.increment_no_total(keys[0]).unwrap();
        assert_eq!(t.get_count(keys[0]), Some(2));
        assert_eq!(t.get_count(keys[1]), Some(1));
        assert_eq!(t.len(), keys.len() as u64);
    }

    /// Capacity floor (raw_bits = 2k - lsize <= 32) and triangular-limit clamp.
    /// Floor checks for k=31/32 are math-only (validate_capacity), never an
    /// 8/32 GiB allocation.
    #[test]
    fn capacity_floor_and_clamp() {
        // Below floor ⇒ typed error (facade routes to DashMap, Plan 02).
        assert!(matches!(
            CompactTable::validate_capacity(31, 1 << 13),
            Err(CompactError::BelowCapacityFloor { min_lsize: 30, .. })
        ));
        assert!(CompactTable::new(31, 1 << 13, u32::MAX).is_err());
        assert!(matches!(
            CompactTable::validate_capacity(32, 1 << 31),
            Err(CompactError::BelowCapacityFloor { min_lsize: 32, .. })
        ));
        // At/above floor ⇒ Ok (math only for the big ones — NO allocation).
        assert_eq!(CompactTable::validate_capacity(31, 1 << 30).unwrap(), 30);
        assert_eq!(CompactTable::validate_capacity(31, 1 << 32).unwrap(), 32);
        assert_eq!(CompactTable::validate_capacity(32, 1 << 32).unwrap(), 32);
        assert_eq!(CompactTable::validate_capacity(21, 1024).unwrap(), 10);
        // k=21 actually constructs at the floor.
        assert!(CompactTable::with_seed(21, 1024, u32::MAX, DEFAULT_HASH_SEED).is_ok());

        // Invalid k / capacity.
        assert!(matches!(
            CompactTable::validate_capacity(0, 1024),
            Err(CompactError::InvalidKmerSize { .. })
        ));
        assert!(matches!(
            CompactTable::validate_capacity(33, 1024),
            Err(CompactError::InvalidKmerSize { .. })
        ));
        assert!(matches!(
            CompactTable::validate_capacity(21, 1000),
            Err(CompactError::InvalidCapacity { .. })
        ));
        assert!(matches!(
            CompactTable::validate_capacity(21, 512),
            Err(CompactError::InvalidCapacity { .. })
        ));

        // Clamp: limit is the largest j with T_j < capacity (offsets distinct mod cap).
        for (cap, expect) in [(1024usize, 44usize), (2048, 63), (4096, 90), (8192, 126)] {
            let t = CompactTable::with_seed(21, cap, u32::MAX, DEFAULT_HASH_SEED).unwrap();
            assert_eq!(t.reprobe_limit(), expect, "clamp at capacity {cap}");
            for &tj in TRIANGULAR.iter().take(t.reprobe_limit() + 1) {
                assert!(tj < cap as u64, "offset must stay < capacity");
            }
            assert!(t.reprobe_limit() < u8::MAX as usize, "sidecar j+1 fits u8");
        }
    }

    /// Concurrent contention: N threads hammer ONE hot key M times ⇒ count is
    /// EXACTLY N*M (same-slot CAS retry, no lost updates); concurrent distinct
    /// inserts ⇒ unique == distinct (winner-only accounting).
    #[test]
    fn hot_key_contention() {
        let threads = 8usize;
        let per = 10_000u32;
        let t = CompactTable::with_seed(21, 16384, u32::MAX, DEFAULT_HASH_SEED).unwrap();
        let t = &t;
        let hot = 0x0123_4567_89abu64 & ((1u64 << 42) - 1);
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    for _ in 0..per {
                        t.increment_no_total(hot).unwrap();
                    }
                });
            }
        });
        assert_eq!(
            t.get_count(hot),
            Some(threads as u32 * per),
            "hot key count exact under contention"
        );
        assert_eq!(t.len(), 1, "one distinct key");

        // Concurrent DISTINCT inserts: each thread owns a disjoint key range.
        let d = CompactTable::with_seed(21, 16384, u32::MAX, DEFAULT_HASH_SEED).unwrap();
        let d = &d;
        let per_thread = 1000u64;
        std::thread::scope(|scope| {
            for tid in 0..threads as u64 {
                scope.spawn(move || {
                    for i in 0..per_thread {
                        let key = (tid * per_thread + i) & ((1u64 << 42) - 1);
                        assert_eq!(d.increment_no_total(key).unwrap(), CountOutcome::Inserted);
                    }
                });
            }
        });
        assert_eq!(
            d.len(),
            threads as u64 * per_thread,
            "unique == distinct (winner-only)"
        );
        for tid in 0..threads as u64 {
            for i in 0..per_thread {
                let key = (tid * per_thread + i) & ((1u64 << 42) - 1);
                assert_eq!(d.get_count(key), Some(1));
            }
        }
    }

    /// Sidecar publication: a reader never observes an occupied word with a
    /// stale/wrong reprobe index. Concurrent writers + readers exercise the
    /// jw==0 bounded-retry window; after join, every reconstructed key
    /// round-trips through get_count with the exact count.
    #[test]
    fn sidecar_publication() {
        let t = CompactTable::with_seed(21, 8192, u32::MAX, DEFAULT_HASH_SEED).unwrap();
        let t = &t;
        let writers = 4usize;
        let per = 500u64;
        // Known keys each writer inserts (disjoint), hammered repeatedly so
        // readers observe counts mid-publication.
        let keyset: Vec<u64> = (0..(writers as u64 * per))
            .map(|i| (0x0100_0000_0000u64 + i * 7) & ((1u64 << 42) - 1))
            .collect();
        std::thread::scope(|scope| {
            for w in 0..writers {
                let ks = &keyset;
                scope.spawn(move || {
                    for i in 0..per {
                        let key = ks[w * per as usize + i as usize];
                        for _ in 0..5 {
                            t.increment_no_total(key).unwrap();
                        }
                    }
                });
            }
            // Readers: get_count on known keys must never panic and must return
            // a count in 1..=5 once present (monotone, no wrong-key aliasing).
            for _ in 0..2 {
                let ks = &keyset;
                scope.spawn(move || {
                    for &key in ks {
                        if let Some(c) = t.get_count(key) {
                            assert!((1..=5).contains(&c), "reader sees valid monotone count");
                        }
                    }
                });
            }
        });
        // Quiescent: every key has exactly 5, and reconstruction round-trips.
        for &key in &keyset {
            assert_eq!(t.get_count(key), Some(5), "final count exact");
        }
        assert_eq!(t.len(), keyset.len() as u64);
        let mut pairs = Vec::new();
        t.for_each_unsorted(&None, |k, c| {
            pairs.push((k, c));
            Ok(())
        })
        .unwrap();
        assert_eq!(pairs.len(), keyset.len());
        for (k, c) in pairs {
            assert_eq!(c, 5);
            assert_eq!(
                t.get_count(k as u64),
                Some(c),
                "reconstructed key round-trips"
            );
        }
    }

    /// Exercise the env-seed override once (decision 7): hex + decimal parse,
    /// invalid-value fallback to the fixed default. Other unit tests use
    /// `with_seed` (no env read), so this is the only env-touching test.
    #[test]
    fn env_seed_override() {
        let cols = |seed: u64| {
            CompactTable::with_seed(21, 1024, u32::MAX, seed)
                .unwrap()
                .matrix()
                .columns()
                .to_vec()
        };
        // Hex override.
        std::env::set_var(HASH_SEED_ENV, "0x1234");
        assert_eq!(
            CompactTable::new(21, 1024, u32::MAX)
                .unwrap()
                .matrix()
                .columns(),
            cols(0x1234).as_slice(),
            "hex env override selects the explicit seed matrix"
        );
        // Decimal override (4660 == 0x1234).
        std::env::set_var(HASH_SEED_ENV, "4660");
        assert_eq!(
            CompactTable::new(21, 1024, u32::MAX)
                .unwrap()
                .matrix()
                .columns(),
            cols(0x1234).as_slice(),
            "decimal env override parses"
        );
        // Invalid value falls back to the fixed default (never panics).
        std::env::set_var(HASH_SEED_ENV, "not-a-number");
        assert_eq!(
            CompactTable::new(21, 1024, u32::MAX)
                .unwrap()
                .matrix()
                .columns(),
            cols(DEFAULT_HASH_SEED).as_slice(),
            "invalid env value falls back to default"
        );
        // Unset ⇒ default.
        std::env::remove_var(HASH_SEED_ENV);
        assert_eq!(
            CompactTable::new(21, 1024, u32::MAX)
                .unwrap()
                .matrix()
                .columns(),
            cols(DEFAULT_HASH_SEED).as_slice(),
            "unset env uses default seed"
        );
    }
}
