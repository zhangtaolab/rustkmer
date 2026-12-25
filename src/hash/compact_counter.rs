//! Concurrent hash table for k-mer counting
//!
//! Provides a thread-safe hash table implementation optimized for k-mer counting
//! with minimal contention and efficient memory usage.

use dashmap::DashMap;
use std::sync::OnceLock;

use super::compact::{AddOutcome, CompactTable, CountOutcome};
use super::filtering::{CountFilter, FilteringResult};
use crate::error::{KmerError, ProcessingError, ProcessingResult};
use crate::kmer::encoding::MAX_KMER_SIZE_IN_U64;

/// Modelled per-entry hash/shard overhead in [`CompactKmerCounter::memory_usage`].
///
/// Unchanged by the DENSE-01 key narrowing: it is a property of the sharded hash
/// table, not of the key it stores, so it does not halve with the key.
const HASH_OVERHEAD_PER_ENTRY: usize = 24;

/// Modelled width of the `u32` count value stored alongside every key.
const COUNT_BYTES: usize = 4;

/// The counter's storage, width-selected in [`CompactKmerCounter::new`] (DENSE-01).
///
/// **The width lives on the TABLE, not on the KEY.** Phase 3's first attempt
/// (plan 03-03) put it on the key as a `KmerKey { U64(u64), U128(u128) }`
/// enum. That enum has a `u128` variant, so Rust gives it `u128`'s 16-byte
/// alignment and pads it to **32 bytes**, making the `(K, V)` slot `DashMap`
/// actually stores **48 bytes** instead of 32 — a 4M-entry measurement put
/// counting memory for k ≤ 32 at **102.89 B/entry vs 69.34 B/entry** for the
/// pre-Phase-3 `DashMap<u128, u32>`, a ratio of **1.487**. DENSE-01 claims the
/// opposite. The enum was deleted (plan 03-06) and the width moved here.
///
/// Neither variant's payload mentions the other's width, so `size_of` is decided
/// by the concrete `DashMap`, not by a discriminant. Do NOT reintroduce a
/// `KmerKey`-shaped enum here — a `Box`-ed or `Option`-ed wide arm reintroduces
/// exactly the same padding.
#[derive(Debug)]
enum CompactCounterTable {
    /// **Dense width on the compact lock-free core** (Phase 5, plan 05-02) —
    /// `kmer_length <= MAX_KMER_SIZE_IN_U64` (k ≤ 32) at a capacity that meets
    /// the compact floor (`lsize >= 2k - 32`). The packed word is 8 B + a 1 B
    /// reprobe sidecar per slot (9 B/slot, pre-allocated).
    ///
    /// `key_limit = 2^(2k)` is the exclusive upper bound of keys the packed word
    /// can represent (`raw = key >> lsize` must fit 32 bits). Production callers
    /// encode through `encode_kmer_bytes_u128`, which always yields a key < 2^(2k),
    /// so the spill is never touched on the CLI/Python hot path. It exists ONLY to
    /// preserve the pre-refactor semantics for test/legacy callers that feed an
    /// out-of-range `u64` (e.g. the facade round-trip unit test): such keys route
    /// to a lazily-created sharded spill instead of being silently truncated.
    Compact {
        table: CompactTable,
        spill: OnceLock<DashMap<u64, u32>>,
        key_limit: u128,
    },
    /// **Dense width below the compact capacity floor** — the retained sharded
    /// table (decision 6): the cheap small-input fallback AND the independent
    /// differential oracle (`new_dashmap_oracle`). An 8-byte key + 4-byte count.
    Dense(DashMap<u64, u32>),
    /// **Wide width** — 33..=64, the pre-Phase-3 layout, byte for byte (D-02).
    Wide(DashMap<u128, u32>),
}

/// Atomic per-key count bump, shared by both [`CompactCounterTable`] arms.
///
/// CRITICAL (RESEARCH Pattern 1 / Pitfalls 1, 2, 6): the
/// `entry().and_modify(..).or_insert_with(..)` chain holds the shard lock for
/// the entry's whole lifetime, so the overflow check + increment is ATOMIC
/// per-key — no lost update, no double count under concurrency (PCOUNT-04).
/// Do NOT split this into `get()` + `insert()` — that both loses atomicity
/// (TOCTOU window → lost updates) AND risks deadlock (dashmap docs.rs: "May
/// deadlock if called when holding any sort of reference into the map").
///
/// `and_modify` takes `FnOnce(&mut V) -> ()` and CANNOT return a `Result`
/// (Pitfall 6). The flag-then-check pattern works around the signature: mutate
/// the `flag: $flag` local inside the closure, then inspect it AFTER the entry
/// chain completes (the shard lock has been released by then, so the
/// early-return is safe).
///
/// Both arms need the chain, so it is factored here rather than duplicated —
/// duplication is exactly how the two widths would drift apart, and T-03-23
/// requires the per-key shard-lock hold to be identical on both.
///
/// The `modify` and `insert` blocks are passed in because `increment` and
/// `merge` differ in their overflow predicate (`*count == self.max_count` vs
/// `*existing > u32::MAX - count`) and in what they publish on a fresh insert.
/// The *shape* is identical and that shape is what must not drift.
macro_rules! bump_entry {
    (
        flag: $flag:ident,
        map: $map:expr,
        key: $key:expr,
        modify: |$cur:ident| $modify:block,
        insert: $insert:block $(,)?
    ) => {{
        let mut $flag = false;
        $map.entry($key)
            .and_modify(|$cur| $modify)
            .or_insert_with(|| $insert);
        $flag
    }};
}

/// Map an expected-distinct `initial_capacity` hint to the compact slot count:
/// `next_pow2(max(1024, ceil(initial_capacity / 0.7)))` (target load ~0.7,
/// decision 1). Computed with exact integer arithmetic — `ceil(n/0.7) ==
/// ceil(10n/7)` via `u128::div_ceil` — which yields the same power of two
/// as the float formula for every integer `n` (the next-power-of-two rounding
/// absorbs the float's sub-ulp error, and `10n/7` is never itself a power of two).
/// A mapped capacity above the compact max (2^32) is left for `CompactTable::new`
/// to reject, so `new()` falls back to the sharded table rather than over-filling.
pub fn compact_target_capacity(initial_capacity: usize) -> usize {
    let n = initial_capacity as u128;
    let scaled = (n * 10).div_ceil(7).max(1024u128);
    let pow2 = scaled.next_power_of_two();
    if pow2 > usize::MAX as u128 {
        usize::MAX
    } else {
        pow2 as usize
    }
}

/// Exact description of a compact routing decision that does NOT land on the
/// native lock-free `CompactTable` core (falls back to a sharded `DashMap`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactFallback {
    pub k: usize,
    pub requested_engine: &'static str,
    pub actual_engine: &'static str,
    pub mapped_capacity: usize,
    pub lsize: u32,
    pub min_lsize: u32,
    /// Minimum `--size` (`initial_capacity`) for `k <= 32` to stay on compact;
    /// `0` when `k > 32` has no compact-core capacity (wide width is DashMap-only).
    pub min_initial_size: u64,
    pub reason: String,
}

/// Compute the smallest integer `--size` whose mapped power-of-two capacity passes
/// `CompactTable::validate_capacity(k, mapped)`. Exact integer binary search over
/// the same pure function `with_max_count` uses (zero allocations).
pub fn minimal_size_for_compact_floor(k: usize) -> Option<u64> {
    if k == 0 || k > MAX_KMER_SIZE_IN_U64 {
        return None;
    }
    let valid = |n: u64| -> bool {
        let target = compact_target_capacity(n as usize);
        CompactTable::validate_capacity(k, target).is_ok()
    };
    let mut hi: u64 = 1024;
    while !valid(hi) {
        hi = hi.checked_mul(2)?;
        if hi > (1u64 << 40) {
            return None;
        }
    }
    let mut lo: u64 = 1;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if valid(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    Some(lo)
}

/// Pure diagnostic mirror of `CompactKmerCounter::with_max_count` routing (for
/// `max_count == u32::MAX`, which is the width/lsize routing predicate). Returns
/// `None` iff the counter uses the native compact table core.
pub fn compact_fallback_info(k: usize, initial_capacity: usize) -> Option<CompactFallback> {
    if k > MAX_KMER_SIZE_IN_U64 {
        let target = compact_target_capacity(initial_capacity);
        let lsize = if target.is_power_of_two() && target > 0 {
            target.trailing_zeros()
        } else {
            0
        };
        return Some(CompactFallback {
            k,
            requested_engine: "compact lock-free table",
            actual_engine: "wide sharded DashMap<u128, u32>",
            mapped_capacity: target,
            lsize,
            min_lsize: (2 * k as u32).saturating_sub(32),
            min_initial_size: 0,
            reason: format!(
                "k={k} exceeds compact core maximum k=32 (wide k uses sharded DashMap; compact floor lsize <= 32)"
            ),
        });
    }
    let target = compact_target_capacity(initial_capacity);
    match CompactTable::validate_capacity(k, target) {
        Ok(_) => None,
        Err(err) => {
            let lsize = if target.is_power_of_two() && target > 0 {
                target.trailing_zeros()
            } else {
                0
            };
            let min_lsize = (2 * k as u32).saturating_sub(32);
            Some(CompactFallback {
                k,
                requested_engine: "compact lock-free table",
                actual_engine: "dense sharded DashMap<u64, u32>",
                mapped_capacity: target,
                lsize,
                min_lsize,
                min_initial_size: minimal_size_for_compact_floor(k).unwrap_or(0),
                reason: err.to_string(),
            })
        }
    }
}

/// Thread-safe k-mer counter with concurrent operations
#[derive(Debug)]
pub struct CompactKmerCounter {
    /// Core hash table storing k-mer counts, at the width selected by `new`.
    ///
    /// **Phase 5 (plan 05-02): the dense width (k ≤ 32) runs on the compact
    /// lock-free core** ([`CompactTable`]) when the capacity meets the floor
    /// `lsize >= 2k - 32`; below the floor it falls back to the retained sharded
    /// `dashmap::DashMap<u64, u32>` (decision 6), which also serves as the
    /// independent differential oracle. The wide width (33..=64) stays
    /// `DashMap<u128, u32>`, unchanged (D-02). The compact core is pure safe
    /// Rust (atomics, no shard locks); the DashMap arms keep the
    /// `entry().and_modify().or_insert_with()` shard-lock chain → atomic per-key
    /// (RESEARCH Pattern 1), preserving the u32::MAX overflow semantics verbatim.
    ///
    /// **DENSE-01 (Phase 3, plan 03-06): the WIDTH lives on the TABLE.** For
    /// k ≤ 32 the stored key is 8 bytes (compact packed word or `DashMap<u64>`);
    /// for 33..=64 it is 16 bytes (`DashMap<u128, u32>`), unchanged. The width is
    /// fixed for the counter's lifetime, chosen at exactly one site in `new`, and
    /// every read of it goes through [`CompactKmerCounter::stored_key_bytes`] — which
    /// matches the LIVE variant rather than re-deriving it from `kmer_length`,
    /// which is what makes the DENSE-01 assertions observations rather than
    /// restatements.
    ///
    /// **D-03: this is RAM-only.** No public signature changed (Phase 2 D-05
    /// carry-forward) — `increment`/`get_count` still take `u128` and
    /// `get_all_counts` still returns `Vec<(u128, u32)>`, narrowing/widening at
    /// the boundary. The `.rkdb` v2 write path therefore sees the same
    /// 16-byte-u128 values it always did (DENSE-02 byte-identity).
    table: CompactCounterTable,
    /// Total k-mers successfully counted (excludes per-k-mer overflow
    /// attempts that return `Err` from `increment`). See WR-03.
    total_kmers: std::sync::atomic::AtomicU64,
    /// Number of unique k-mers
    unique_kmers: std::sync::atomic::AtomicU64,
    /// K-mer length for this counting session
    kmer_length: usize,
    /// Whether canonical mode is enabled
    canonical_mode: bool,
    /// Maximum count value (for overflow protection)
    max_count: u32,
}

impl CompactKmerCounter {
    /// Create a new k-mer counter
    ///
    /// # Arguments
    /// * `kmer_length` - Length of k-mers to count
    /// * `canonical_mode` - Whether to count canonical k-mers
    /// * `initial_capacity` - Initial hash table capacity (an expected-distinct
    ///   hint; see the `--size` semantic note below)
    /// * `_num_threads` - Currently unused; thread-pool sizing is performed by
    ///   the caller via `rayon::ThreadPoolBuilder::build_global` (see
    ///   `execute_count` / `PyCounter::new`). Retained for API stability.
    ///
    /// # Returns
    /// New CompactKmerCounter instance
    ///
    /// # Storage width + routing (DENSE-01, Phase 5 plan 05-02)
    /// This is the **single width-selection point**. For k ≤ 32 the dense width
    /// is routed to the compact lock-free core ([`CompactTable`]) when the mapped
    /// capacity meets the floor `lsize >= 2k - 32`; below the floor it keeps the
    /// retained sharded `DashMap<u64, u32>` (decision 6 fallback). For 33..=64 it
    /// stays `DashMap<u128, u32>`, unchanged (D-02). The width is not cached in a
    /// flag — it is observable via [`CompactKmerCounter::stored_key_bytes`] and
    /// [`CompactKmerCounter::uses_dense_storage`], both of which read the live table.
    ///
    /// **`--size` semantic shift (anti-pattern 7 — documented, not silent).**
    /// `initial_capacity` used to be passed straight to `DashMap::with_capacity`
    /// as a bucket hint. On the compact path it is now an *expected-distinct*
    /// hint mapped to a power-of-two slot count at target load ~0.7:
    /// `capacity = next_pow2(max(1024, ceil(initial_capacity / 0.7)))`. The
    /// compact table pre-allocates `capacity * 9` bytes, so a larger `--size`
    /// reserves more memory up front (and lowers the load factor). Below the
    /// floor (e.g. default `--size 1000000` at k=31 → 2^21 < 2^30) the counter
    /// stays on the cheap sharded table, preserving today's small-input behavior.
    pub fn new(
        kmer_length: usize,
        canonical_mode: bool,
        initial_capacity: usize,
        _num_threads: usize,
    ) -> ProcessingResult<Self> {
        Self::with_max_count(
            kmer_length,
            canonical_mode,
            initial_capacity,
            _num_threads,
            u32::MAX,
        )
    }

    /// Internal constructor shared by [`new`](Self::new) (ceiling `u32::MAX`) and
    /// the builder (which honours its `max_count`). The single width-selection +
    /// capacity-floor routing point.
    fn with_max_count(
        kmer_length: usize,
        canonical_mode: bool,
        initial_capacity: usize,
        _num_threads: usize,
        max_count: u32,
    ) -> ProcessingResult<Self> {
        if !(1..=64).contains(&kmer_length) {
            return Err(KmerError::InvalidKmerSize(kmer_length as u32).into());
        }

        // The one and only place the storage width is chosen.
        let table = if kmer_length <= MAX_KMER_SIZE_IN_U64 {
            let target = compact_target_capacity(initial_capacity);
            match CompactTable::new(kmer_length, target, max_count) {
                Ok(ct) => CompactCounterTable::Compact {
                    table: ct,
                    spill: OnceLock::new(),
                    key_limit: 1u128 << (2 * kmer_length),
                },
                // Below the compact floor (`lsize < 2k - 32`), or a capacity the
                // core cannot represent (> 2^32): keep today's cheap sharded
                // Dense table (decision 6). `validate_capacity` is pure arithmetic
                // and runs before any allocation, so the fallback wastes nothing.
                Err(_) => {
                    CompactCounterTable::Dense(DashMap::<u64, u32>::with_capacity(initial_capacity))
                }
            }
        } else {
            CompactCounterTable::Wide(DashMap::<u128, u32>::with_capacity(initial_capacity))
        };

        Ok(Self {
            table,
            total_kmers: std::sync::atomic::AtomicU64::new(0),
            unique_kmers: std::sync::atomic::AtomicU64::new(0),
            kmer_length,
            canonical_mode,
            max_count,
        })
    }

    /// Independent differential oracle (decision 6): forces the retained sharded
    /// `DashMap` Dense path for k ≤ 32 (and Wide for k > 32), bypassing compact
    /// routing entirely. Test-only reference for the 05-V1 differential — never
    /// the compact table compared to itself.
    #[doc(hidden)]
    pub fn new_dashmap_oracle(
        kmer_length: usize,
        canonical_mode: bool,
        initial_capacity: usize,
        _num_threads: usize,
    ) -> ProcessingResult<Self> {
        if !(1..=64).contains(&kmer_length) {
            return Err(KmerError::InvalidKmerSize(kmer_length as u32).into());
        }
        let table = if kmer_length <= MAX_KMER_SIZE_IN_U64 {
            CompactCounterTable::Dense(DashMap::<u64, u32>::with_capacity(initial_capacity))
        } else {
            CompactCounterTable::Wide(DashMap::<u128, u32>::with_capacity(initial_capacity))
        };
        Ok(Self {
            table,
            total_kmers: std::sync::atomic::AtomicU64::new(0),
            unique_kmers: std::sync::atomic::AtomicU64::new(0),
            kmer_length,
            canonical_mode,
            max_count: u32::MAX,
        })
    }

    /// Live compact slot count, or `None` when this counter is on the sharded
    /// Dense fallback / Wide path. Lets DENSE-01 / 05-V1 tests OBSERVE that the
    /// compact core is actually engaged (non-vacuous) rather than restating it.
    #[doc(hidden)]
    pub fn compact_capacity(&self) -> Option<usize> {
        match &self.table {
            CompactCounterTable::Compact { table, .. } => Some(table.capacity()),
            _ => None,
        }
    }

    /// Test-only keys-only sorted reference (the pre-Plan-05-04 write behavior).
    ///
    /// The production pure-compact sorted branch is prefix-bucketed
    /// ([`CompactTable::for_each_sorted_bucketed`]); this exposes the retained
    /// keys-only core path on the SAME live compact table so differential tests
    /// can assert bucketed bytes == keys-only bytes directly (not only vs an
    /// independent DashMap oracle). For spill-present / Dense / Wide counters
    /// it delegates to the facade sorted path, which is keys-only there.
    #[doc(hidden)]
    pub fn compact_for_each_sorted_keys_only<F>(
        &self,
        filter: &Option<CountFilter>,
        emit: F,
    ) -> ProcessingResult<u64>
    where
        F: FnMut(u128, u32) -> ProcessingResult<()>,
    {
        match &self.table {
            CompactCounterTable::Compact { table, spill, .. } if spill.get().is_none() => {
                table.for_each_sorted(filter, emit)
            }
            _ => self.for_each_entry(filter, true, emit),
        }
    }

    /// Bytes occupied by ONE stored key, read from the LIVE table variant.
    ///
    /// **This is the single observation point the DENSE-01 tests build on.**
    /// It matches `self.table` — it never re-derives the width from
    /// `self.kmer_length`. That distinction is the whole point: a function
    /// that recomputed the width from `k` would return the same answer whether
    /// the counter really stored `u64` keys or `u128` keys, so it could not
    /// detect the dense table being reverted. Under the mutation "always build
    /// `CompactCounterTable::Wide`" this accessor reports 16 for a k=21 counter and
    /// the DENSE-01 assertions go red.
    pub fn stored_key_bytes(&self) -> usize {
        match &self.table {
            CompactCounterTable::Compact { .. } | CompactCounterTable::Dense(_) => {
                core::mem::size_of::<u64>()
            }
            CompactCounterTable::Wide(_) => core::mem::size_of::<u128>(),
        }
    }

    /// Whether this counter stores keys at the dense `u64` width (k ≤ 32).
    ///
    /// Same rule as [`CompactKmerCounter::stored_key_bytes`]: reads the live variant,
    /// never `self.kmer_length`.
    pub fn uses_dense_storage(&self) -> bool {
        matches!(
            &self.table,
            CompactCounterTable::Compact { .. } | CompactCounterTable::Dense(_)
        )
    }

    /// Number of entries currently held by the live table.
    fn entry_count(&self) -> usize {
        match &self.table {
            CompactCounterTable::Compact { table, spill, .. } => {
                table.len() as usize + spill.get().map(|m| m.len()).unwrap_or(0)
            }
            CompactCounterTable::Dense(map) => map.len(),
            CompactCounterTable::Wide(map) => map.len(),
        }
    }

    /// Narrow an encoded k-mer to the dense `u64` storage width.
    ///
    /// Threat **T-03-09** (Tampering): on the dense path this is a `u128 as
    /// u64` truncation, safe only because every production caller encodes
    /// through `encode_kmer_bytes_u128`, which leaves the upper 64 bits zero for
    /// a k ≤ 32 window. The `debug_assert!` enforces that invariant in
    /// dev/test builds (elided in release — zero cost). Without it, a caller
    /// that fed a value with high bits set would alias two distinct k-mers onto
    /// one key and silently merge their counts.
    ///
    /// The message text is preserved VERBATIM from the deleted
    /// `KmerKey::from_u128` so the T-03-09 test keeps matching on it.
    fn narrow_to_dense(&self, value: u128) -> u64 {
        debug_assert!(
            value <= u64::MAX as u128,
            "u64 storage width selected for kmer_length {} but the encoded value \
             has bits set above bit 64 — narrowing would alias two distinct \
             k-mers onto one key",
            self.kmer_length
        );
        value as u64
    }

    /// Increment the count for a k-mer, accounting it in the global total.
    ///
    /// Convenience wrapper over [`increment_no_total`] that bumps `total_kmers`
    /// by one on success. Used by callers that increment one k-mer at a time
    /// (PyO3 bindings, merge, tests). The CLI counting hot path instead calls
    /// `increment_no_total` per k-mer and flushes the total once per chunk via
    /// [`add_total_kmers`] to avoid per-k-mer global-atomic contention.
    ///
    /// # Arguments
    /// * `kmer_encoded` - Packed k-mer representation (u128 for k≤64)
    ///
    /// # Returns
    /// Result indicating success or error
    pub fn increment(&self, kmer_encoded: u128) -> ProcessingResult<()> {
        self.increment_no_total(kmer_encoded)?;
        // WR-03: only successful increments count toward the total — the `?`
        // propagates a per-k-mer overflow Err before this bump.
        self.total_kmers
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// Add `n` to the global total of successfully-counted k-mers in ONE atomic
    /// operation. The counting pipeline accumulates per-chunk success counts and
    /// flushes them here, replacing one `fetch_add` per k-mer (a shared cache
    /// line ping-ponging across all workers) with one per chunk.
    pub fn add_total_kmers(&self, n: u64) {
        self.total_kmers
            .fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    }

    /// Increment the count for a k-mer WITHOUT touching the global total.
    ///
    /// Identical per-key atomic overflow semantics to [`increment`] (PCOUNT-04):
    /// the `entry().and_modify(..).or_insert_with(..)` chain holds the shard lock
    /// for the entry's whole lifetime, so the overflow check + increment is
    /// atomic per-key on both storage widths (threat T-03-23). The caller is
    /// responsible for accounting successful increments in the total (see
    /// [`add_total_kmers`]).
    ///
    /// # Arguments
    /// * `kmer_encoded` - Packed k-mer representation (u128 for k≤64)
    ///
    /// # Returns
    /// Result indicating success or error
    pub fn increment_no_total(&self, kmer_encoded: u128) -> ProcessingResult<()> {
        // CRITICAL (RESEARCH Pattern 1 / Pitfalls 1, 2, 6):
        // On the sharded arms the `entry().and_modify(..).or_insert_with(..)`
        // chain holds the shard lock for the entry's whole lifetime, so the
        // overflow check + increment is ATOMIC per-key (PCOUNT-04). The compact
        // core achieves the same with a same-slot CAS loop (no shard lock). All
        // arms preserve the verbatim overflow message and bump unique ONLY on a
        // fresh insert (pitfall 16).
        //
        // DENSE-01: the dense arms narrow to the storage width chosen at `new()`;
        // `narrow_to_dense` asserts the narrowing invariant with a `debug_assert!`
        // (active under `cargo test`, elided in release — threat T-03-09).
        //
        // Total accounting is the caller's responsibility (`increment` bumps by
        // one; the CLI hot path flushes per chunk via `add_total_kmers`). WR-03:
        // a per-k-mer overflow returns Err BEFORE any total is counted, so
        // `total_kmers()` reflects only successfully-counted k-mers.
        match &self.table {
            CompactCounterTable::Compact {
                table,
                spill,
                key_limit,
            } => {
                let key = self.narrow_to_dense(kmer_encoded);
                if (key as u128) < *key_limit {
                    // Compact core: unique bumps ONLY on the insert winner.
                    // Overflow / typed HashFull errors propagate verbatim.
                    if matches!(table.increment_no_total(key)?, CountOutcome::Inserted) {
                        self.unique_kmers
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    Ok(())
                } else {
                    // Out-of-range key (>= 2^(2k)): lazy sharded spill preserves
                    // the pre-refactor semantics for test/legacy callers.
                    let map = spill.get_or_init(|| DashMap::with_capacity(16));
                    let overflow = bump_entry!(
                        flag: overflow,
                        map: map,
                        key: key,
                        modify: |count| {
                            if *count == self.max_count {
                                overflow = true;
                            } else {
                                *count += 1;
                            }
                        },
                        insert: {
                            self.unique_kmers
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            1u32
                        },
                    );
                    if overflow {
                        return Err(self.count_overflow_error());
                    }
                    Ok(())
                }
            }
            CompactCounterTable::Dense(map) => {
                let overflow = bump_entry!(
                    flag: overflow,
                    map: map,
                    key: self.narrow_to_dense(kmer_encoded),
                    modify: |count| {
                        if *count == self.max_count {
                            overflow = true;
                        } else {
                            *count += 1;
                        }
                    },
                    insert: {
                        self.unique_kmers
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        1u32
                    },
                );
                if overflow {
                    return Err(self.count_overflow_error());
                }
                Ok(())
            }
            CompactCounterTable::Wide(map) => {
                let overflow = bump_entry!(
                    flag: overflow,
                    map: map,
                    key: kmer_encoded,
                    modify: |count| {
                        if *count == self.max_count {
                            overflow = true;
                        } else {
                            *count += 1;
                        }
                    },
                    insert: {
                        self.unique_kmers
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        1u32
                    },
                );
                if overflow {
                    return Err(self.count_overflow_error());
                }
                Ok(())
            }
        }
    }

    /// The verbatim per-k-mer overflow error (PCOUNT-04 byte-identical message),
    /// shared by every sharded arm so the text cannot drift between widths.
    fn count_overflow_error(&self) -> ProcessingError {
        ProcessingError::new(format!(
            "K-mer count overflow reached maximum value {}",
            self.max_count
        ))
    }

    /// Get the count for a specific k-mer
    ///
    /// # Arguments
    /// * `kmer_encoded` - Packed k-mer representation (u128 for k≤64)
    ///
    /// # Returns
    /// Number of occurrences, or None if not found
    pub fn get_count(&self, kmer_encoded: u128) -> Option<u32> {
        // DENSE-01: `narrow_to_dense` debug-asserts the high-bit invariant before
        // the cast (dev/test only; elided in release — threat T-03-09).
        match &self.table {
            CompactCounterTable::Compact {
                table,
                spill,
                key_limit,
            } => {
                let key = self.narrow_to_dense(kmer_encoded);
                if (key as u128) < *key_limit {
                    table.get_count(key)
                } else {
                    spill.get().and_then(|m| m.get(&key).map(|r| *r))
                }
            }
            CompactCounterTable::Dense(map) => {
                map.get(&self.narrow_to_dense(kmer_encoded)).map(|r| *r)
            }
            CompactCounterTable::Wide(map) => map.get(&kmer_encoded).map(|r| *r),
        }
    }

    /// Get all k-mer counts as a vector
    ///
    /// # Returns
    /// Vector of (kmer_encoded, count) pairs
    ///
    /// DENSE-01 / D-03: the dense arm maps its stored `u64` key out as
    /// `k as u128` — a **lossless zero-extension**, because every k ≤ 32
    /// encoder leaves the upper 64 bits zero. This is the D-03 / DENSE-02
    /// byte-identity guarantee: this signature, and every byte that reaches the
    /// `.rkdb` writer, are unchanged from the pre-Phase-3 counter.
    pub fn get_all_counts(&self) -> Vec<(u128, u32)> {
        match &self.table {
            CompactCounterTable::Compact { table, spill, .. } => {
                let mut out: Vec<(u128, u32)> = Vec::new();
                // The collecting emit is infallible (always Ok), so this Result
                // can never be Err; `expect` documents that invariant.
                table
                    .for_each_unsorted(&None, |k, c| {
                        out.push((k, c));
                        Ok(())
                    })
                    .expect("get_all_counts: collecting emit cannot fail");
                if let Some(m) = spill.get() {
                    out.extend(m.iter().map(|r| (*r.key() as u128, *r.value())));
                }
                out
            }
            CompactCounterTable::Dense(map) => {
                map.iter().map(|r| (*r.key() as u128, *r.value())).collect()
            }
            CompactCounterTable::Wide(map) => map.iter().map(|r| (*r.key(), *r.value())).collect(),
        }
    }

    /// Get the top N most frequent k-mers
    ///
    /// # Arguments
    /// * `n` - Number of top k-mers to return
    ///
    /// # Returns
    /// Vector of (kmer_encoded, count) pairs sorted by count descending
    pub fn get_top_n(&self, n: usize) -> Vec<(u128, u32)> {
        // DENSE-01: iterates the LIVE variant via `get_all_counts`, so the
        // dense arm's zero-extension applies here too.
        let mut pairs: Vec<(u128, u32)> = self.get_all_counts();

        // Sort by count descending, then by kmer value for deterministic ordering
        pairs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

        pairs.into_iter().take(n).collect()
    }

    /// Filter k-mers by count range
    ///
    /// # Arguments
    /// * `min_count` - Minimum count (inclusive)
    /// * `max_count` - Maximum count (inclusive)
    ///
    /// # Returns
    /// Vector of (kmer_encoded, count) pairs within the specified range
    pub fn filter_by_count(&self, min_count: u32, max_count: u32) -> Vec<(u128, u32)> {
        match &self.table {
            CompactCounterTable::Compact { table, spill, .. } => {
                let mut out: Vec<(u128, u32)> = Vec::new();
                table
                    .for_each_unsorted(&None, |k, c| {
                        if c >= min_count && c <= max_count {
                            out.push((k, c));
                        }
                        Ok(())
                    })
                    .expect("filter_by_count: collecting emit cannot fail");
                if let Some(m) = spill.get() {
                    out.extend(
                        m.iter()
                            .filter(|r| *r.value() >= min_count && *r.value() <= max_count)
                            .map(|r| (*r.key() as u128, *r.value())),
                    );
                }
                out
            }
            CompactCounterTable::Dense(map) => map
                .iter()
                .filter(|r| *r.value() >= min_count && *r.value() <= max_count)
                // D-03 / DENSE-02: lossless zero-extension back to the public
                // `u128` representation.
                .map(|r| (*r.key() as u128, *r.value()))
                .collect(),
            CompactCounterTable::Wide(map) => map
                .iter()
                .filter(|r| *r.value() >= min_count && *r.value() <= max_count)
                .map(|r| (*r.key(), *r.value()))
                .collect(),
        }
    }

    /// Get k-mers with filtering applied using CountFilter
    ///
    /// # Arguments
    /// * `filter` - Optional count filter to apply
    ///
    /// # Returns
    /// Vector of (kmer_encoded, count) pairs after filtering
    pub fn get_filtered_kmers(&self, filter: &Option<CountFilter>) -> Vec<(u128, u32)> {
        let all_kmers = self.get_all_counts();

        match filter {
            Some(f) => all_kmers
                .into_iter()
                .filter(|(_, count)| {
                    let count_u64 = *count as u64;
                    f.passes(count_u64)
                })
                .collect(),
            None => all_kmers,
        }
    }

    /// Count entries passing `filter` WITHOUT materializing them.
    ///
    /// Human-scale header sizing: the legacy write path called
    /// `get_filtered_kmers().len()`, which first built a full `Vec<(u128,u32)>`
    /// just to learn the count. This iterates and counts in O(1) extra memory.
    pub fn filtered_entry_count(&self, filter: &Option<CountFilter>) -> u64 {
        let passes = |count: u32| -> bool {
            match filter {
                Some(f) => f.passes(count as u64),
                None => true,
            }
        };
        match &self.table {
            CompactCounterTable::Compact { table, spill, .. } => {
                let mut n = table.filtered_entry_count(filter);
                if let Some(m) = spill.get() {
                    n += m.iter().filter(|r| passes(*r.value())).count() as u64;
                }
                n
            }
            CompactCounterTable::Dense(map) => {
                map.iter().filter(|r| passes(*r.value())).count() as u64
            }
            CompactCounterTable::Wide(map) => {
                map.iter().filter(|r| passes(*r.value())).count() as u64
            }
        }
    }

    /// Memory-bounded entry iteration for database writing (human-scale fix).
    ///
    /// The legacy `get_filtered_kmers()` materializes a `Vec<(u128, u32)>` —
    /// **32 bytes per entry** because `u128` forces 16-byte alignment — which
    /// at human scale (billions of distinct k-mers) piles a second full copy of
    /// the data on top of the live DashMap and OOMs (CRR1936095 read-1: 2.27B
    /// entries ≈ 72 GiB Vec + DashMap > 121 GiB physical RAM). This streams
    /// entries through a callback instead:
    ///   * unsorted — iterate the DashMap directly, no intermediate collection;
    ///   * sorted — collect only native-width keys (`u64` dense / `u128` wide),
    ///     sort them, then look up each count. Peak extra memory is one key
    ///     array (8 B/entry dense ≈ 18 GiB at 2.27B), not a 32 B/entry pair array.
    ///
    /// Byte-identity (D-03 / DENSE-02): dense `u64` keys zero-extend to `u128`
    /// losslessly, and ascending native-key order equals ascending `u128` order
    /// (keys are unique, so stable vs unstable sort is immaterial). The emitted
    /// `(u128, u32)` stream is therefore identical to the legacy
    /// `get_filtered_kmers() + sort_by_key` path — golden tests stay green.
    ///
    /// Plan 05-04 (measurement-gated): the pure-compact SORTED branch is now
    /// PREFIX-BUCKETED ([`CompactTable::for_each_sorted_bucketed`]) — one bucket
    /// resident at a time (~0.1 GiB at CRR) instead of the full keys-only sort
    /// Vec (~16.9 GiB). Ascending bucket order ⇒ globally ascending ⇒ the same
    /// byte-identical stream. Dense / Wide / spill-present sorted paths remain
    /// keys-only; unsorted is unchanged everywhere.
    pub fn for_each_entry<F>(
        &self,
        filter: &Option<CountFilter>,
        sorted: bool,
        mut emit: F,
    ) -> ProcessingResult<u64>
    where
        F: FnMut(u128, u32) -> ProcessingResult<()>,
    {
        let mut written: u64 = 0;
        match &self.table {
            CompactCounterTable::Compact { table, spill, .. } => {
                match spill.get() {
                    None => {
                        // Pure compact (the production hot path). Sorted writes
                        // are PREFIX-BUCKETED (Plan 05-04, measurement-gated):
                        // one bucket resident at a time (~0.1 GiB at CRR) instead
                        // of the full keys-only sort Vec (~16.9 GiB) — see
                        // CompactTable::for_each_sorted_bucketed. Unsorted stays
                        // a direct slot scan. The spill root matches
                        // MergeConfig::default (std::env::temp_dir); the public
                        // signature + count.rs call pattern are UNCHANGED.
                        if sorted {
                            written += table.for_each_sorted_bucketed(
                                filter,
                                emit,
                                &std::env::temp_dir(),
                            )?;
                        } else {
                            written += table.for_each_unsorted(filter, emit)?;
                        }
                    }
                    Some(spill_map) => {
                        // Out-of-range test/legacy keys live in the spill; merge
                        // them with the compact keys. Ranges are disjoint
                        // (compact < key_limit <= spill), so no key collides.
                        if sorted {
                            let mut keys: Vec<u64> = Vec::new();
                            table.for_each_unsorted(filter, |k, _| {
                                keys.push(k as u64);
                                Ok(())
                            })?;
                            for r in spill_map.iter() {
                                if let Some(f) = filter {
                                    if !f.passes(*r.value() as u64) {
                                        continue;
                                    }
                                }
                                keys.push(*r.key());
                            }
                            keys.sort_unstable();
                            for k in keys {
                                let count = self.get_count(k as u128).unwrap_or(0);
                                emit(k as u128, count)?;
                                written += 1;
                            }
                        } else {
                            written += table.for_each_unsorted(filter, &mut emit)?;
                            for r in spill_map.iter() {
                                let count = *r.value();
                                if let Some(f) = filter {
                                    if !f.passes(count as u64) {
                                        continue;
                                    }
                                }
                                emit(*r.key() as u128, count)?;
                                written += 1;
                            }
                        }
                    }
                }
            }
            CompactCounterTable::Dense(map) => {
                if sorted {
                    let mut keys: Vec<u64> = match filter {
                        Some(f) => map
                            .iter()
                            .filter(|r| f.passes(*r.value() as u64))
                            .map(|r| *r.key())
                            .collect(),
                        None => map.iter().map(|r| *r.key()).collect(),
                    };
                    keys.sort_unstable();
                    for k in keys {
                        let count = map.get(&k).map(|r| *r.value()).unwrap_or(0);
                        emit(k as u128, count)?;
                        written += 1;
                    }
                } else {
                    for r in map.iter() {
                        let count = *r.value();
                        if let Some(f) = filter {
                            if !f.passes(count as u64) {
                                continue;
                            }
                        }
                        emit(*r.key() as u128, count)?;
                        written += 1;
                    }
                }
            }
            CompactCounterTable::Wide(map) => {
                if sorted {
                    let mut keys: Vec<u128> = match filter {
                        Some(f) => map
                            .iter()
                            .filter(|r| f.passes(*r.value() as u64))
                            .map(|r| *r.key())
                            .collect(),
                        None => map.iter().map(|r| *r.key()).collect(),
                    };
                    keys.sort_unstable();
                    for k in keys {
                        let count = map.get(&k).map(|r| *r.value()).unwrap_or(0);
                        emit(k, count)?;
                        written += 1;
                    }
                } else {
                    for r in map.iter() {
                        let count = *r.value();
                        if let Some(f) = filter {
                            if !f.passes(count as u64) {
                                continue;
                            }
                        }
                        emit(*r.key(), count)?;
                        written += 1;
                    }
                }
            }
        }
        Ok(written)
    }

    /// Get filtering statistics
    ///
    /// # Arguments
    /// * `filter` - Optional count filter to analyze
    ///
    /// # Returns
    /// FilteringResult with statistics
    ///
    /// # Denominator note (WR-01)
    /// `total_before` reflects the post-WR-03 `total_kmers` semantics: the
    /// number of k-mers **successfully** counted, excluding per-k-mer overflow
    /// attempts that returned `Err` from `increment`. On a saturating input
    /// (one or more k-mers hit `u32::MAX`), `total_before` is therefore
    /// smaller than the raw number of input k-mer windows. Any retention
    /// percentage derived from this value (`FilteringResult::kept_percentage`)
    /// is computed against the "successful k-mers" denominator, not the raw
    /// input-window count. This is arguably the more useful numerator for
    /// retention reporting, but it differs from the pre-WR-03 ("attempts")
    /// denominator; the shift is intentional and documented here so callers
    /// comparing pre/post stats on saturating inputs are not surprised.
    pub fn get_filtering_stats(&self, filter: &Option<CountFilter>) -> FilteringResult {
        // Human-scale fix: compute the entry counts by STREAMING iteration
        // (`filtered_entry_count`, O(1) extra memory) instead of materializing
        // `get_all_counts()` — a `Vec<(u128, u32)>` that is 32 B/entry (~72 GiB
        // at 2.27B distinct) and OOM'd CRR1936095 AFTER the database write.
        // Only the counts are needed here, never the materialized pairs.
        let total_before = self.total_kmers.load(std::sync::atomic::Ordering::Relaxed);
        let unique_before = self.filtered_entry_count(&None);

        match filter {
            Some(f) => {
                let kept_after = self.filtered_entry_count(filter);
                FilteringResult::new(total_before, unique_before, kept_after, f.clone())
            }
            None => FilteringResult::new(
                total_before,
                unique_before,
                unique_before,
                CountFilter::default(),
            ),
        }
    }

    /// Get total number of k-mers processed
    ///
    /// **SUM OF COUNTS**, not a record count: this `AtomicU64` is bumped once
    /// per successful observation, so a k-mer seen 10 times contributes 10.
    /// (IN-03) The same NAME on `DatabaseHeader::total_kmers`
    /// (`src/database/format.rs`) and on `PyDatabaseStats::total_kmers`
    /// (`pyo3/src/database_backup.rs`) means the opposite thing — the number of
    /// distinct k-mer RECORDS in a file. `pyo3/tests/test_database_merge.py`
    /// has to state in prose which one its admission model needs, which is how
    /// the collision was noticed. Renaming either is a breaking public-API
    /// change and is deliberately out of scope; this doc comment is the fix.
    pub fn total_kmers(&self) -> u64 {
        self.total_kmers.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Get number of unique k-mers found
    pub fn unique_kmers(&self) -> u64 {
        self.unique_kmers.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Get k-mer length
    pub fn kmer_length(&self) -> usize {
        self.kmer_length
    }

    /// Check if canonical mode is enabled
    pub fn canonical_mode(&self) -> bool {
        self.canonical_mode
    }

    /// Reset the counter to empty state
    pub fn reset(&self) {
        match &self.table {
            CompactCounterTable::Compact { table, spill, .. } => {
                table.clear();
                if let Some(m) = spill.get() {
                    m.clear();
                }
            }
            CompactCounterTable::Dense(map) => map.clear(),
            CompactCounterTable::Wide(map) => map.clear(),
        }
        self.total_kmers
            .store(0, std::sync::atomic::Ordering::Relaxed);
        self.unique_kmers
            .store(0, std::sync::atomic::Ordering::Relaxed);
    }

    /// Get current memory usage estimate
    ///
    /// # Returns
    /// Estimated memory usage in bytes
    ///
    /// # Phase 5 (plan 05-02): the compact capacity model
    ///
    /// On the **compact** dense path the table pre-allocates `capacity` slots of
    /// 8 B packed word + 1 B reprobe sidecar = **9 B/slot**, so this reports the
    /// real allocation `capacity * 9` (via [`CompactTable::memory_usage`]), NOT a
    /// per-entry amortization. It is therefore occupancy-INDEPENDENT: it does not
    /// grow as k-mers are added (the slots are reserved up front). A lazy spill
    /// (out-of-range test/legacy keys only) adds the sharded per-entry model below.
    ///
    /// On the **sharded** Dense fallback (below the compact floor) and the Wide
    /// path the per-entry model is unchanged: 24 B (modelled hash/shard overhead)
    /// plus 4 B (`u32` count) plus the stored key — 36 B/entry for k ≤ 32, 44
    /// B/entry above k=32. The keyed *payload* is what DENSE-01 halves (20 B →
    /// 12 B); the 24 B overhead is a modelled constant common to both widths.
    ///
    /// **What this method is, and is not.** The key width comes from
    /// [`CompactKmerCounter::stored_key_bytes`] (the LIVE variant). The compact arm is a
    /// real allocation measurement; the sharded arms' 24 B overhead + 4 B count
    /// remain a MODEL. The end-to-end evidence for DENSE-01 is the real-
    /// `CompactKmerCounter` bytes-per-entry measurement in `tests/dense_memory_tests.rs`.
    pub fn memory_usage(&self) -> usize {
        match &self.table {
            CompactCounterTable::Compact { table, spill, .. } => {
                let mut usage = table.memory_usage();
                if let Some(m) = spill.get() {
                    usage += m.len()
                        * (HASH_OVERHEAD_PER_ENTRY + core::mem::size_of::<u64>() + COUNT_BYTES);
                }
                usage
            }
            CompactCounterTable::Dense(_) | CompactCounterTable::Wide(_) => {
                self.entry_count() * (HASH_OVERHEAD_PER_ENTRY + self.key_bytes() + COUNT_BYTES)
            }
        }
    }

    /// Modelled bytes for one k-mer key at this counter's storage width.
    ///
    /// DENSE-01 (plan 03-06): delegates to [`CompactKmerCounter::stored_key_bytes`],
    /// which matches the live table variant. Before plan 03-06 this method
    /// branched on `kmer_length` itself — which made it a restatement of the
    /// width-selection condition rather than an observation of the width
    /// actually selected, and therefore unable to detect the dense storage
    /// being reverted.
    fn key_bytes(&self) -> usize {
        self.stored_key_bytes()
    }

    /// Get statistics for the counter
    ///
    /// # Returns
    /// Statistics struct with current counts
    pub fn get_stats(&self) -> CompactCounterStats {
        CompactCounterStats {
            total_kmers: self.total_kmers.load(std::sync::atomic::Ordering::Relaxed),
            unique_kmers: self.unique_kmers.load(std::sync::atomic::Ordering::Relaxed),
            kmer_length: self.kmer_length,
            canonical_mode: self.canonical_mode,
        }
    }

    /// Get all k-mers as a vector (alias for get_all_counts)
    ///
    /// # Returns
    /// Vector of (kmer_encoded, count) pairs
    pub fn get_all_kmers(&self) -> Vec<(u128, u32)> {
        self.get_all_counts()
    }

    /// Get k-mer length (alias for kmer_length)
    pub fn get_kmer_length(&self) -> usize {
        self.kmer_length
    }

    /// Merge counts from another CompactKmerCounter
    ///
    /// On success, `total_kmers` / `unique_kmers` are updated to reflect the
    /// merged contents.
    ///
    /// **Overflow poisoning (WR-02):** if any per-k-mer merge would overflow
    /// (`existing + count > u32::MAX`), `merge` returns
    /// [`ProcessingError`]("Count overflow during merge"). Rolling back the
    /// partial DashMap mutation would require cloning the whole table before
    /// the loop (prohibitively expensive for genome-scale counters), so the
    /// counter is left **poisoned**: all k-mers processed before the
    /// overflowing one have already been merged into `self.table`, and the
    /// `total_kmers` / `unique_kmers` atomics are updated incrementally to
    /// stay consistent with the (partial) table contents. Callers that
    /// recover from this `Err` and continue to use `self` will see correct
    /// statistics for the partial merge, but should treat the counter as
    /// tainted (the missing post-overflow k-mers are lost). The recommended
    /// recovery is to discard the poisoned counter.
    ///
    /// **Thread safety (WR-04):** the DashMap table is safe under concurrent
    /// `increment`, but `merge` MUST NOT run concurrently with `increment` or
    /// another `merge` on the same `CompactKmerCounter`. `merge` takes `&self` so
    /// the compiler permits it, but the per-loop-iteration atomic-publish of
    /// `total_kmers` / `unique_kmers` (the WR-02 fix) is only guaranteed to
    /// stay consistent with the table contents when observed single-threaded:
    /// a concurrent `increment` that completes during `merge`'s loop can land
    /// its own `fetch_add` between `merge`'s local accumulator and the final
    /// `fetch_add`, transiently under-reporting `total_kmers()` relative to
    /// the table. The values eventually converge (addition commutes), but the
    /// transient window is observable. The recommended pattern is to merge
    /// into a counter that is not currently being incremented, or to hold an
    /// external mutex around `merge`.
    ///
    /// # Arguments
    /// * `other` - Another CompactKmerCounter to merge from
    ///
    /// # Returns
    /// Result indicating success or error
    pub fn merge(&self, other: &CompactKmerCounter) -> ProcessingResult<()> {
        if self.kmer_length != other.kmer_length {
            return Err(ProcessingError::new(format!(
                "Cannot merge counters with different k-mer lengths: {} vs {}",
                self.kmer_length, other.kmer_length
            )));
        }

        if self.canonical_mode != other.canonical_mode {
            return Err(ProcessingError::new(
                "Cannot merge counters with different canonical modes",
            ));
        }

        let other_counts = other.get_all_counts();

        // WR-02: update total_kmers / unique_kmers incrementally inside the
        // loop so the atomics stay consistent with the table contents at every
        // per-k-mer boundary. Previously both atomics were updated only after
        // the loop completed successfully, so an overflow mid-loop returned
        // `Err` but left `self.table` mutated and the atomics reporting the
        // pre-merge values — an internally inconsistent state.
        let mut merged_unique: u64 = 0;
        let mut merged_total: u64 = 0;

        for (kmer, count) in other_counts {
            // Mirror `increment`'s flag-then-check (Pitfall 6) — see the
            // `bump_entry!` doc comment. `and_modify` is `FnOnce(&mut V) -> ()`
            // and cannot return `Result`. The shard lock is held for the entry's
            // whole lifetime, so the overflow-check + add is atomic per-key (no
            // TOCTOU window). Both arms go through the same macro, so the
            // invariant is identical on both storage widths (threat T-03-23).
            //
            // DENSE-01: `other_counts` are widened back to `u128` by
            // `get_all_counts`, so the Dense arm re-narrows them with the same
            // rule `increment` used. `merge` already rejected a differing
            // `kmer_length` above, so `self` and `other` necessarily agree on
            // the width and this round-trip (`u64 -> u128 -> u64`) is exact.
            let mut delta_total: u64 = 0;
            match &self.table {
                CompactCounterTable::Compact {
                    table,
                    spill,
                    key_limit,
                } => {
                    let key = self.narrow_to_dense(kmer);
                    if (key as u128) < *key_limit {
                        match table.add_count(key, count) {
                            Ok(AddOutcome::Inserted) => {
                                merged_unique += 1;
                                delta_total = count as u64;
                            }
                            Ok(AddOutcome::Added) => {
                                delta_total = count as u64;
                            }
                            Err(e) => {
                                // WR-02: publish partial atomics, then propagate
                                // (verbatim overflow or typed HashFull). The core
                                // leaves the key unchanged on overflow, so the
                                // partial table stays consistent with the stats.
                                self.publish_merge_partials(merged_total, merged_unique);
                                return Err(e);
                            }
                        }
                    } else {
                        let map = spill.get_or_init(|| DashMap::with_capacity(16));
                        let overflow = bump_entry!(
                            flag: overflow,
                            map: map,
                            key: key,
                            modify: |existing| {
                                if *existing > u32::MAX - count {
                                    overflow = true;
                                } else {
                                    *existing += count;
                                    delta_total = count as u64;
                                }
                            },
                            insert: {
                                merged_unique += 1;
                                delta_total = count as u64;
                                count
                            },
                        );
                        if overflow {
                            self.publish_merge_partials(merged_total, merged_unique);
                            return Err(ProcessingError::new("Count overflow during merge"));
                        }
                    }
                }
                CompactCounterTable::Dense(map) => {
                    let overflow = bump_entry!(
                        flag: overflow,
                        map: map,
                        key: self.narrow_to_dense(kmer),
                        modify: |existing| {
                            if *existing > u32::MAX - count {
                                overflow = true;
                            } else {
                                *existing += count;
                                delta_total = count as u64;
                            }
                        },
                        insert: {
                            merged_unique += 1;
                            delta_total = count as u64;
                            count
                        },
                    );
                    if overflow {
                        self.publish_merge_partials(merged_total, merged_unique);
                        return Err(ProcessingError::new("Count overflow during merge"));
                    }
                }
                CompactCounterTable::Wide(map) => {
                    let overflow = bump_entry!(
                        flag: overflow,
                        map: map,
                        key: kmer,
                        modify: |existing| {
                            if *existing > u32::MAX - count {
                                overflow = true;
                            } else {
                                *existing += count;
                                delta_total = count as u64;
                            }
                        },
                        insert: {
                            merged_unique += 1;
                            delta_total = count as u64;
                            count
                        },
                    );
                    if overflow {
                        self.publish_merge_partials(merged_total, merged_unique);
                        return Err(ProcessingError::new("Count overflow during merge"));
                    }
                }
            }
            merged_total += delta_total;
        }

        // Publish the accumulated totals on success.
        self.publish_merge_partials(merged_total, merged_unique);

        Ok(())
    }

    /// WR-02: publish accumulated merge totals into the atomics — on success AND
    /// on a mid-loop overflow, so a poisoned counter's stats match its partial
    /// contents.
    fn publish_merge_partials(&self, total: u64, unique: u64) {
        self.total_kmers
            .fetch_add(total, std::sync::atomic::Ordering::Relaxed);
        self.unique_kmers
            .fetch_add(unique, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Statistics for a CompactKmerCounter
#[derive(Debug, Clone)]
pub struct CompactCounterStats {
    /// Total number of k-mers processed
    pub total_kmers: u64,
    /// Number of unique k-mers found
    pub unique_kmers: u64,
    /// K-mer length
    pub kmer_length: usize,
    /// Whether canonical mode is enabled
    pub canonical_mode: bool,
}

/// Builder for CompactKmerCounter with configuration options
pub struct CompactKmerCounterBuilder {
    kmer_length: usize,
    canonical_mode: bool,
    initial_capacity: Option<usize>,
    max_count: u32,
}

impl CompactKmerCounterBuilder {
    /// Create a new builder
    pub fn new(kmer_length: usize) -> Self {
        Self {
            kmer_length,
            canonical_mode: false,
            initial_capacity: None,
            max_count: u32::MAX,
        }
    }

    /// Enable canonical mode
    pub fn canonical(mut self, canonical: bool) -> Self {
        self.canonical_mode = canonical;
        self
    }

    /// Set initial hash table capacity
    pub fn capacity(mut self, capacity: usize) -> Self {
        self.initial_capacity = Some(capacity);
        self
    }

    /// Set maximum count value
    pub fn max_count(mut self, max: u32) -> Self {
        self.max_count = max;
        self
    }

    /// Build the CompactKmerCounter
    ///
    /// Phase 5 (plan 05-02): honours the builder's `max_count` ceiling (previously
    /// dropped — `new()` always used `u32::MAX`). Routed through the same
    /// width-selection + capacity-floor logic as `new()`.
    pub fn build(self) -> ProcessingResult<CompactKmerCounter> {
        let capacity = self.initial_capacity.unwrap_or(1000);
        CompactKmerCounter::with_max_count(
            self.kmer_length,
            self.canonical_mode,
            capacity,
            1,
            self.max_count,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seed `kmer` directly into `counter`'s live table at the saturation
    /// ceiling (`u32::MAX`), bypassing four billion `increment` calls.
    ///
    /// DENSE-01 (plan 03-06): `table` is now an enum over two concrete
    /// `DashMap`s, so a test that seeds a k-mer must insert into the map the
    /// counter ACTUALLY built. Routing every seed through this helper is what
    /// keeps the seeding itself from becoming a source of width drift — a test
    /// that hard-coded an arm would silently keep passing against a counter
    /// that had reverted to the wide table.
    ///
    /// `kmer_length` is asserted against the live variant so a test calling
    /// this with a length that contradicts the counter fails loudly instead of
    /// quietly narrowing (or not).
    fn seed_saturated(counter: &CompactKmerCounter, kmer: u128, kmer_length: usize) {
        // The caller's `kmer_length` must match the counter's own, so a test
        // that seeds with the wrong k fails loudly. Note this deliberately
        // compares the two lengths and nothing else: restating the width
        // predicate here would put a second `kmer_length <= MAX_KMER_SIZE_IN_U64`
        // in the file, which is precisely the "width chosen at two sites" drift
        // plan 03-06 exists to prevent.
        assert_eq!(
            counter.kmer_length(),
            kmer_length,
            "seed_saturated: caller said k={} but the counter was built for k={}",
            kmer_length,
            counter.kmer_length()
        );

        match &counter.table {
            // Narrow through the SAME production helper `increment` uses, so the
            // T-03-09 debug guard covers test seeds too.
            CompactCounterTable::Compact {
                table,
                spill,
                key_limit,
            } => {
                let key = counter.narrow_to_dense(kmer);
                if (key as u128) < *key_limit {
                    // The public merge API inserts at an arbitrary count on a
                    // fresh slot — seeds u32::MAX WITHOUT touching compact.rs
                    // internals. (All seed_saturated callers seed a fresh key.)
                    table
                        .add_count(key, u32::MAX)
                        .expect("seed_saturated: fresh compact slot must accept u32::MAX");
                } else {
                    spill
                        .get_or_init(|| DashMap::with_capacity(16))
                        .insert(key, u32::MAX);
                }
            }
            CompactCounterTable::Dense(map) => {
                map.insert(counter.narrow_to_dense(kmer), u32::MAX);
            }
            CompactCounterTable::Wide(map) => {
                map.insert(kmer, u32::MAX);
            }
        }
    }

    #[test]
    fn test_basic_increment() {
        let counter = CompactKmerCounter::new(31, false, 1000, 1).unwrap();

        counter.increment(0x12345678).unwrap();
        assert_eq!(counter.get_count(0x12345678), Some(1));
        assert_eq!(counter.total_kmers(), 1);
        assert_eq!(counter.unique_kmers(), 1);
    }

    #[test]
    fn test_multiple_increments() {
        let counter = CompactKmerCounter::new(31, false, 1000, 1).unwrap();

        counter.increment(0x12345678).unwrap();
        counter.increment(0x12345678).unwrap();
        counter.increment(0x87654321).unwrap();

        assert_eq!(counter.get_count(0x12345678), Some(2));
        assert_eq!(counter.get_count(0x87654321), Some(1));
        assert_eq!(counter.total_kmers(), 3);
        assert_eq!(counter.unique_kmers(), 2);
    }

    #[test]
    fn test_increment_no_total_batched_matches_increment() {
        // The CLI counting hot path uses increment_no_total per k-mer and flushes
        // the global total once per chunk via add_total_kmers (avoiding a
        // per-k-mer shared-cache-line atomic). The batched path must produce the
        // SAME total/unique/per-key counts as the per-k-mer increment() path.
        let batched = CompactKmerCounter::new(31, false, 1000, 1).unwrap();
        let per_kmer = CompactKmerCounter::new(31, false, 1000, 1).unwrap();

        let keys = [0x1u128, 0x2, 0x2, 0x3, 0x3, 0x3, 0x1];
        let mut counted = 0u64;
        for &kmer in &keys {
            batched.increment_no_total(kmer).unwrap();
            counted += 1;
            per_kmer.increment(kmer).unwrap();
        }
        batched.add_total_kmers(counted);

        assert_eq!(batched.total_kmers(), per_kmer.total_kmers());
        assert_eq!(batched.unique_kmers(), per_kmer.unique_kmers());
        assert_eq!(batched.total_kmers(), keys.len() as u64);
        for &kmer in &keys {
            assert_eq!(batched.get_count(kmer), per_kmer.get_count(kmer));
        }

        // WR-03 overflow exclusion: a saturated key's increment_no_total must Err
        // and NOT be counted in the flushed total (total unchanged by a failed
        // increment + a zero flush).
        let cap = CompactKmerCounter::new(31, false, 1000, 1).unwrap();
        let sat: u128 = 0xDEAD_BEEF;
        seed_saturated(&cap, sat, 31);
        let before = cap.total_kmers();
        assert!(cap.increment_no_total(sat).is_err());
        cap.add_total_kmers(0);
        assert_eq!(cap.total_kmers(), before);
        assert_eq!(cap.get_count(sat), Some(u32::MAX));
    }

    #[test]
    fn test_top_n() {
        let counter = CompactKmerCounter::new(31, false, 1000, 1).unwrap();

        counter.increment(0x1).unwrap(); // count 1
        counter.increment(0x2).unwrap();
        counter.increment(0x2).unwrap();
        counter.increment(0x3).unwrap();
        counter.increment(0x3).unwrap();
        counter.increment(0x3).unwrap();

        let top = counter.get_top_n(2);
        assert_eq!(top.len(), 2);
        assert_eq!(top[0], (0x3, 3)); // Highest count
        assert_eq!(top[1], (0x2, 2)); // Second highest
    }

    #[test]
    fn test_filter_by_count() {
        let counter = CompactKmerCounter::new(31, false, 1000, 1).unwrap();

        counter.increment(0x1).unwrap(); // count 1
        counter.increment(0x2).unwrap();
        counter.increment(0x2).unwrap();
        counter.increment(0x3).unwrap();
        counter.increment(0x3).unwrap();
        counter.increment(0x3).unwrap();
        counter.increment(0x4).unwrap();
        counter.increment(0x4).unwrap();

        let filtered = counter.filter_by_count(2, 2);
        assert_eq!(filtered.len(), 2);
        // Check that both entries have count 2 (order may vary)
        assert!(filtered.contains(&(0x2, 2)));
        assert!(filtered.contains(&(0x4, 2)));
    }

    #[test]
    fn test_merge() {
        let counter1 = CompactKmerCounter::new(31, false, 1000, 1).unwrap();
        let counter2 = CompactKmerCounter::new(31, false, 1000, 1).unwrap();

        counter1.increment(0x1).unwrap();
        counter1.increment(0x2).unwrap();

        counter2.increment(0x2).unwrap();
        counter2.increment(0x3).unwrap();

        counter1.merge(&counter2).unwrap();

        assert_eq!(counter1.get_count(0x1), Some(1));
        assert_eq!(counter1.get_count(0x2), Some(2));
        assert_eq!(counter1.get_count(0x3), Some(1));
        assert_eq!(counter1.total_kmers(), 4);
        assert_eq!(counter1.unique_kmers(), 3);
    }

    #[test]
    fn test_merge_different_lengths() {
        let counter1 = CompactKmerCounter::new(31, false, 1000, 1).unwrap();
        let counter2 = CompactKmerCounter::new(21, false, 1000, 1).unwrap();

        let result = counter1.merge(&counter2);
        assert!(result.is_err());
    }

    /// WR-02 regression: when `merge` hits a per-k-mer overflow mid-loop,
    /// the counter's `total_kmers` / `unique_kmers` atomics must reflect the
    /// partial mutation that already landed in `self.table` (poisoned-but-
    /// internally-consistent). Before WR-02 the atomics were updated only
    /// after the loop completed successfully, so an overflow return left the
    /// table mutated but the stats reporting the pre-merge values.
    ///
    /// Setup: `counter1` holds `0x1 -> u32::MAX`. `counter2` holds
    /// `0x1 -> 1` (will overflow when added) and `0x2 -> 1` (will succeed
    /// if processed before the overflow). Because `get_all_counts` iteration
    /// order is unspecified, we assert the *weaker* invariant: after the
    /// `Err` return, the per-atomic value must equal the sum of `count`s
    /// that were actually merged into `self.table` — i.e. it must be
    /// consistent with `self.get_all_counts().map(|(_, c)| c as u64).sum()`.
    #[test]
    fn test_merge_overflow_poisons_consistently() {
        let counter1 = CompactKmerCounter::new(31, false, 1000, 1).unwrap();
        let counter2 = CompactKmerCounter::new(31, false, 1000, 1).unwrap();

        // Seed counter1's kmer at the ceiling. The private `table` field is in
        // scope from this child module; `seed_saturated` matches the live
        // variant, and this counter was built with k=31 (<= 32) so the dense
        // arm is the one taken.
        seed_saturated(&counter1, 0x1, 31);
        // Manually keep counter1's atomics in sync with the seed for a fair
        // starting point (the table field is private but in-scope from this
        // child module).
        counter1
            .total_kmers
            .store(u32::MAX as u64, std::sync::atomic::Ordering::Relaxed);
        counter1
            .unique_kmers
            .store(1, std::sync::atomic::Ordering::Relaxed);

        // counter2 has a kmer that will overflow (0x1 += 1) and a fresh one
        // that will succeed (0x2 -> 1).
        counter2.increment(0x1).unwrap();
        counter2.increment(0x2).unwrap();

        let result = counter1.merge(&counter2);
        assert!(result.is_err(), "merge that overflows must return Err");
        let msg = format!("{}", result.unwrap_err());
        assert!(
            msg.contains("Count overflow during merge"),
            "expected verbatim overflow message; got: {}",
            msg
        );

        // WR-02 invariant: the atomics must agree with the actual table
        // contents. Whatever the iteration order, the sum of counts in
        // `self.table` and `self.total_kmers()` must match.
        let table_total: u64 = counter1
            .get_all_counts()
            .iter()
            .map(|(_, c)| *c as u64)
            .sum();
        assert_eq!(
            counter1.total_kmers(),
            table_total,
            "after poisoned merge, total_kmers must equal the sum of \
             counts in self.table (WR-02): got total={} table_sum={}",
            counter1.total_kmers(),
            table_total
        );
        let table_unique = counter1.get_all_counts().len() as u64;
        assert_eq!(
            counter1.unique_kmers(),
            table_unique,
            "after poisoned merge, unique_kmers must equal the number of \
             entries in self.table (WR-02)"
        );

        // The overflow target must NOT have advanced past the ceiling.
        assert_eq!(counter1.get_count(0x1), Some(u32::MAX));
    }

    #[test]
    fn test_reset() {
        let counter = CompactKmerCounter::new(31, false, 1000, 1).unwrap();

        counter.increment(0x12345678).unwrap();
        assert_eq!(counter.total_kmers(), 1);

        counter.reset();
        assert_eq!(counter.total_kmers(), 0);
        assert_eq!(counter.unique_kmers(), 0);
        assert_eq!(counter.get_count(0x12345678), None);
    }

    #[test]
    fn test_builder() {
        let counter = CompactKmerCounterBuilder::new(21)
            .canonical(true)
            .capacity(1000)
            .max_count(10000)
            .build()
            .unwrap();

        assert_eq!(counter.kmer_length(), 21);
        assert!(counter.canonical_mode());
    }

    /// PCOUNT-02 / PCOUNT-04 (VALIDATION.md Wave 0): concurrent increments
    /// on the same k-mer must produce a count equal to the number of
    /// increments — the commutativity property at unit scale. Any divergence
    /// is a lost-update / double-count bug (RESEARCH Pitfall 1), since integer
    /// addition is commutative and associative.
    ///
    /// Uses `std::thread::scope` (Rust 1.63+; project is 1.80+) to spawn N
    /// threads that share the SAME `&CompactKmerCounter` (DashMap gives interior
    /// mutability so `increment` takes `&self`). The sharded `entry()` upsert
    /// holds only the relevant shard lock for each increment → atomic per-key.
    ///
    /// DENSE-01 note: this counter is built with k=31, so `increment` narrows
    /// the argument into the dense `u64` storage width. The literal is a
    /// 64-bit value (16 hex digits), so it is a representable k ≤ 32 k-mer and
    /// satisfies the narrowing invariant `narrow_to_dense` asserts. A literal
    /// with bits above bit 63 would now be a programming error and would trip
    /// that assert (threat T-03-09) — which is the point.
    #[test]
    fn test_increment_atomic_under_concurrency() {
        let counter = CompactKmerCounter::new(31, false, 1000, 1).unwrap();
        const THREADS: usize = 8;
        const INCREMENTS_PER_THREAD: usize = 1000;
        let kmer: u128 = 0xCAFE_BABE_DEAD_BEEF;

        std::thread::scope(|s| {
            for _ in 0..THREADS {
                // `counter` borrows are `&` — DashMap's interior mutability
                // makes the concurrent `increment` calls sound.
                let counter_ref = &counter;
                s.spawn(move || {
                    for _ in 0..INCREMENTS_PER_THREAD {
                        counter_ref
                            .increment(kmer)
                            .expect("increment must not overflow");
                    }
                });
            }
        });

        assert_eq!(
            counter.get_count(kmer),
            Some((THREADS * INCREMENTS_PER_THREAD) as u32),
            "concurrent increments must not lose updates or double-count (PCOUNT-04)"
        );
        assert_eq!(
            counter.total_kmers(),
            (THREADS * INCREMENTS_PER_THREAD) as u64,
            "total_kmers atomic must match the sum of all increments"
        );
        assert_eq!(
            counter.unique_kmers(),
            1,
            "only one unique k-mer was touched"
        );
    }

    /// PCOUNT-04 (VALIDATION.md Wave 0): the u32::MAX overflow guard must
    /// still fire per-k-mer with the EXACT verbatim message preserved from
    /// the pre-refactor path (table.rs:76-79). The flag-then-check pattern
    /// inside `and_modify` preserves this byte-for-byte.
    ///
    /// Rather than looping `u32::MAX` times (4 billion iterations — too slow),
    /// the test seeds the k-mer at `u32::MAX` directly via the private `table`
    /// field (accessible because the test module is a child of the module
    /// that owns `CompactKmerCounter`). The next `increment` then hits the
    /// `*count == self.max_count` branch inside `and_modify`, sets the
    /// `overflow` flag, and the post-entry-chain check returns the verbatim
    /// error.
    #[test]
    fn test_overflow_preserved() {
        let counter = CompactKmerCounter::new(31, false, 1000, 1).unwrap();
        let kmer: u128 = 0xBAD_F00D;

        // Seed the k-mer at the saturation ceiling WITHOUT 4 billion increments.
        // (The test module is a child of `table`'s module, so the private
        // `table` field is in scope. DENSE-01: `seed_saturated` inserts into
        // whichever map the counter actually built — k=31 selects the dense
        // `u64` table.)
        seed_saturated(&counter, kmer, 31);

        // The next increment must hit the overflow guard and return Err with
        // the verbatim "K-mer count overflow reached maximum value 4294967295"
        // message (PCOUNT-04 — byte-identical to the pre-refactor path).
        let result = counter.increment(kmer);
        assert!(
            result.is_err(),
            "increment at u32::MAX must error, not wrap"
        );
        let msg = format!("{}", result.unwrap_err());
        assert!(
            msg.contains("K-mer count overflow reached maximum value"),
            "overflow message must contain the verbatim prefix; got: {}",
            msg
        );
        assert!(
            msg.contains(&u32::MAX.to_string()),
            "overflow message must contain the max value ({}) ; got: {}",
            u32::MAX,
            msg
        );

        // The count must NOT have advanced past the ceiling (no silent wrap).
        assert_eq!(
            counter.get_count(kmer),
            Some(u32::MAX),
            "saturated k-mer count must remain at u32::MAX, not wrap"
        );

        // WR-03 regression: a per-k-mer overflow attempt must NOT inflate
        // `total_kmers`. Before WR-03, `increment` bumped `total_kmers`
        // unconditionally at the top of the function, so this overflow attempt
        // would have reported `total_kmers == 1` despite the increment
        // failing and the per-k-mer count not advancing.
        assert_eq!(
            counter.total_kmers(),
            0,
            "a failed (overflow) increment must not inflate total_kmers (WR-03)"
        );
    }

    /// WR-01 regression: after the WR-03 fix moved `total_kmers.fetch_add`
    /// below the overflow check, the `total_before` denominator that
    /// `get_filtering_stats` feeds into `FilteringResult::new` / `kept_percentage`
    /// reflects "successful k-mers" rather than "attempted k-mers". This test
    /// pins the post-overflow filtering-stats behavior so the semantic shift
    /// is locked in and documented.
    ///
    /// Setup: seed one k-mer at the `u32::MAX` ceiling, then attempt one more
    /// increment on it (which overflows and returns `Err`, so `total_kmers`
    /// does NOT advance). Also successfully increment a second, distinct
    /// k-mer. The post-overflow `total_kmers` is therefore 1 (only the
    /// successful increment on the second k-mer), NOT 2 (the two attempts).
    /// A `CountFilter` of `min_count = 1` keeps both unique k-mers, so
    /// `kept_after == 2` and `unique_before == 2`, but `total_before == 1`.
    #[test]
    fn test_filtering_stats_after_overflow_uses_success_denominator() {
        use crate::hash::CountFilter;

        let counter = CompactKmerCounter::new(31, false, 1000, 1).unwrap();

        // Seed 0x1 at the ceiling so the next increment on it overflows.
        // DENSE-01: `seed_saturated` matches the live variant; k=31 is dense.
        seed_saturated(&counter, 0x1, 31);
        counter
            .total_kmers
            .store(u32::MAX as u64, std::sync::atomic::Ordering::Relaxed);
        counter
            .unique_kmers
            .store(1, std::sync::atomic::Ordering::Relaxed);

        // Overflow attempt on 0x1 (returns Err, must NOT advance total_kmers).
        let overflow_result = counter.increment(0x1);
        assert!(overflow_result.is_err());

        // Successful increment on a distinct k-mer 0x2 (advances total_kmers
        // by 1 and unique_kmers by 1).
        counter.increment(0x2).unwrap();

        // After overflow: total_kmers = u32::MAX (seed) + 1 (the 0x2 success),
        // NOT + 2 (the 0x2 success + the failed 0x1 attempt).
        assert_eq!(
            counter.total_kmers(),
            u32::MAX as u64 + 1,
            "total_kmers must reflect successful increments only (WR-03)"
        );

        // The filtering-stats denominator is `total_kmers` (WR-01): on a
        // saturating input it is the "successful k-mers" count, not the raw
        // input-window count. Pin the value so a future change to the
        // denominator semantics triggers this test.
        let filter = CountFilter::new(Some(1), None);
        let stats = counter.get_filtering_stats(&Some(filter));

        assert_eq!(
            stats.unique_before, 2u64,
            "both seeded k-mers (0x1 at ceiling, 0x2 at 1) are present"
        );
        assert_eq!(
            stats.kept_after, 2u64,
            "min_count=1 keeps both k-mers (0x1 has count u32::MAX >= 1)"
        );
        assert_eq!(
            stats.total_before, counter.total_kmers(),
            "FilteringResult::total_before must equal the post-WR-03 total_kmers (WR-01 denominator)"
        );
    }

    /// Threat T-03-09 (Tampering): the `u128 -> u64` narrowing on the dense path
    /// must not silently truncate a value that does not fit the dense width.
    ///
    /// `CompactKmerCounter::narrow_to_dense` guards that with a `debug_assert!` —
    /// compiled out in release (zero cost, D-03 zero-extension discipline), active
    /// in `cargo test`. This test proves the guard actually fires, rather than
    /// merely asserting it in a comment: without it, a caller that encoded a k-mer
    /// with bits above bit 64 would alias two distinct k-mers onto one key and
    /// merge their counts silently.
    ///
    /// Rewritten in plan 03-06 against the live variant (the deleted enum key type
    /// no longer exists to be called directly). The body drives the SAME production
    /// entry point a caller uses — `increment` — so what is proven is that the
    /// guard is reachable from the public API, not merely that a helper panics.
    ///
    /// Gated on `debug_assertions` because the release profile sets
    /// `panic = "abort"` — a release-mode run of this test would abort the
    /// process instead of panicking catchably, so there is no sound way to assert
    /// it there. The guard is a development/test-time invariant by design.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(
        expected = "u64 storage width selected for kmer_length 21 but the encoded value has bits set above bit 64"
    )]
    fn dense_narrowing_rejects_high_bits_on_the_u64_path() {
        // k=21 selects the dense u64 table; `u128::MAX` cannot fit a u64.
        let counter = CompactKmerCounter::new(21, false, 16, 1).unwrap();
        let _ = counter.increment(u128::MAX);
    }

    /// The other half of T-03-09: the same value is *legitimate* on the wide
    /// path, so the guard must not fire there — it is width-scoped, not a
    /// blanket rejection of large k-mers.
    #[test]
    fn dense_narrowing_guard_does_not_fire_on_the_u128_path() {
        let counter = CompactKmerCounter::new(64, false, 16, 1).unwrap();

        // The wide table must report the full-width key...
        assert_eq!(
            counter.stored_key_bytes(),
            core::mem::size_of::<u128>(),
            "k=64 must report the full u128 stored key width"
        );
        assert!(
            !counter.uses_dense_storage(),
            "k=64 must not be on the dense storage path"
        );
        // ...and must actually accept `u128::MAX` without narrowing.
        assert!(
            counter.increment(u128::MAX).is_ok(),
            "k=64 must store the full u128 with no narrowing"
        );
        assert_eq!(counter.get_count(u128::MAX), Some(1));
    }

    /// A round-trip through the two conversions must be lossless for every k-mer a
    /// given width is allowed to represent — this is the property that makes the
    /// `.rkdb` write path byte-identical (D-03 / DENSE-02).
    ///
    /// Rewritten in plan 03-06 as a `get_all_counts()` round-trip over REAL
    /// counters, which is the property that actually matters: the key that comes
    /// out is the key that went in. The old body exercised the deleted enum key
    /// type's conversions in isolation; this one goes through the production table.
    #[test]
    fn dense_key_round_trip_is_lossless_on_both_widths() {
        let dense_value: u128 = 0x0123_4567_89AB_CDEF_u64 as u128;
        for &k in &[1usize, 15, 21, 31, 32] {
            let counter = CompactKmerCounter::new(k, false, 16, 1).unwrap();
            assert!(
                counter.uses_dense_storage(),
                "k={} must store at the dense u64 width",
                k
            );
            counter.increment(dense_value).unwrap();
            assert_eq!(
                counter.get_all_counts(),
                vec![(dense_value, 1u32)],
                "k={} must round-trip a representable u64 k-mer exactly",
                k
            );
        }

        let wide_value: u128 = u128::MAX - 12345;
        for &k in &[33usize, 64] {
            let counter = CompactKmerCounter::new(k, false, 16, 1).unwrap();
            assert!(
                !counter.uses_dense_storage(),
                "k={} must store at the wide u128 width",
                k
            );
            counter.increment(wide_value).unwrap();
            assert_eq!(
                counter.get_all_counts(),
                vec![(wide_value, 1u32)],
                "k={} must round-trip a full-width u128 k-mer exactly",
                k
            );
        }
    }

    /// DENSE-01 / Phase 5 (plan 05-02, pitfall 15): the dense (k ≤ 32) counter now
    /// runs on the compact lock-free core, whose memory model is a CAPACITY-based
    /// pre-allocation, not a per-entry amortization.
    ///
    /// **DELIBERATE, DOCUMENTED UPDATE — not a silent deletion (pitfall 15 /
    /// 05-V7).** The pre-Phase-5 test `dense_counter_memory_usage_halved_for_k21`
    /// pinned the sharded `DashMap` per-entry model: `memory_usage ==
    /// N * (24 + key_bytes + 4)`, a keyed-payload ratio band `0.4..=0.7`, and
    /// `wide - dense == N * 8`. That model is OBSOLETE for the compact path: the
    /// compact table pre-allocates `capacity` slots of 8 B packed word + 1 B
    /// reprobe sidecar = 9 B/slot, so `memory_usage == capacity * 9` regardless of
    /// occupancy, where `capacity = next_pow2(max(1024, ceil(N / 0.7)))` (target
    /// load ~0.7). For N=4096 that is 8192 slots → 73728 B, vs the wide DashMap's
    /// N*44 = 180224 B. The old `0.4..=0.7` payload band and `wide-dense==N*8`
    /// equality are REPLACED by the exact capacity model + a strictly-cheaper
    /// comparison. The sharded per-entry model (24 B overhead + key + 4 B count)
    /// is retained for the below-floor DashMap fallback and the Wide path, and is
    /// still asserted on the wide side here.
    ///
    /// DENSE-01 observation discipline: the capacity is read from the LIVE layout
    /// via `compact_capacity()` (not restated from `kmer_length`), and
    /// `stored_key_bytes()` / `uses_dense_storage()` confirm the dense width.
    #[test]
    fn dense_counter_memory_usage_follows_compact_capacity_model() {
        const N: usize = 4096;
        // Sharded per-entry model, retained for the Wide path + below-floor fallback.
        const OVERHEAD: usize = 24;
        const WIDE_PAYLOAD: usize = 16 + 4;
        // Compact layout: 8 B packed word + 1 B reprobe sidecar per slot.
        const COMPACT_BYTES_PER_SLOT: usize = 8 + 1;

        let dense = CompactKmerCounter::new(21, false, N, 1).unwrap();
        let wide = CompactKmerCounter::new(64, false, N, 1).unwrap();

        // The modelled per-entry cost must be derived from the LIVE variant.
        // Without this, the arithmetic assertions below would pass against a
        // counter that had silently reverted to wide keys — the exact
        // vacuity plan 03-06 was written to close.
        assert_eq!(
            dense.stored_key_bytes(),
            core::mem::size_of::<u64>(),
            "a k=21 counter must report the dense 8-byte stored key width"
        );
        assert!(
            dense.uses_dense_storage(),
            "a k=21 counter must be on the dense storage path"
        );
        assert_eq!(
            wide.stored_key_bytes(),
            core::mem::size_of::<u128>(),
            "a k=64 counter must report the wide 16-byte stored key width"
        );
        assert!(
            !wide.uses_dense_storage(),
            "a k=64 counter must not be on the dense storage path"
        );

        for i in 0..N {
            // Distinct k-mers on both sides, so both tables hold N entries.
            let kmer = i as u128;
            dense.increment(kmer).unwrap();
            wide.increment(kmer).unwrap();
        }
        assert_eq!(dense.unique_kmers(), N as u64);
        assert_eq!(wide.unique_kmers(), N as u64);

        // DENSE-01: observe the LIVE compact capacity (non-vacuous). k=21 at
        // N=4096 maps to 8192 slots, well above the floor 2^(2*21-32) = 2^10.
        let capacity = dense
            .compact_capacity()
            .expect("k=21 at N=4096 must engage the compact core");
        assert_eq!(
            capacity, 8192,
            "capacity must be next_pow2(max(1024, ceil(4096/0.7))) = 8192"
        );
        assert_eq!(
            wide.compact_capacity(),
            None,
            "the wide path stays on the sharded table, not compact"
        );

        let dense_usage = dense.memory_usage();
        let wide_usage = wide.memory_usage();

        // Compact: capacity-based pre-allocation, occupancy-INDEPENDENT.
        assert_eq!(
            dense_usage,
            capacity * COMPACT_BYTES_PER_SLOT,
            "compact memory_usage must equal capacity*9 (8 B word + 1 B sidecar)"
        );
        // Wide: the retained sharded per-entry model (44 B/entry).
        assert_eq!(
            wide_usage,
            N * (OVERHEAD + WIDE_PAYLOAD),
            "a k=64 counter must keep the 44 B/entry sharded model"
        );

        // Strictly cheaper at this occupancy (replaces the obsolete 0.4..=0.7
        // keyed-payload band and the wide-dense==N*8 equality, which described
        // the per-entry DashMap model the compact path no longer uses).
        assert!(
            dense_usage < wide_usage,
            "the compact dense counter must report strictly lower memory usage \
             ({} vs {})",
            dense_usage,
            wide_usage
        );
    }
}
