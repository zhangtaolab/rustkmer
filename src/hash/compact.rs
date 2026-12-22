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
//! one `8 B/entry` key array (≈ 52.9 GiB end-to-end); prefix-bucketed write
//! ≈ 36.1 GiB (Plan 04, measurement-gated).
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
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};

use super::filtering::CountFilter;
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

    /// Count filter-passing entries by STREAMING the words in O(1) extra memory
    /// (preserves the d3f3b06 fix — never materializes `get_all_counts`).
    pub fn filtered_entry_count(&self, filter: &Option<CountFilter>) -> u64 {
        let mut n = 0u64;
        for s in 0..self.words.len() {
            let w = self.words[s].load(Ordering::Acquire);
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
