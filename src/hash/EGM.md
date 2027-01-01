# Hash — Concurrent K-mer Counting Storage

## Overview

`src/hash` provides the counting storage layer of rustkmer: shared thread-safe
k-mer counters, a lock-free matrix-hash compact table, a cuckoo-style
struct-of-arrays dense table, per-worker local accumulators with a
generation-based handle registry, count filtering, disk overflow storage, a
deterministic matrix hash wrapper, and a fast SHA-256 used for input-file
digests. Storage width is selected once at construction from
`MAX_KMER_SIZE_IN_U64` (`crate::kmer::encoding`): `k <= 32` uses dense `u64`
keys, `k > 32` uses wide `u128` keys. Public entry points are re-exported at
`crate::hash::{KmerCounter, LocalKmerCounts, CountFilter, CountFilterConfig,
FilteringResult}` [src/hash/mod.rs:pub use].

External boundaries (outside this package): error types from `crate::error`
(`KmerError`, `ProcessingError`, `ProcessingResult`), temp-file lifecycle from
`crate::database::temp_lifecycle` and `crate::database::streaming_merge::TempFileManager`,
and free-disk probing from `crate::io::system_info` (see `src/io/EGM.md`).

## Interface

### Module surface (`mod.rs`)
- [src/hash/mod.rs:pub mod] Declares `compact`, `compact_counter`, `filtering`, `local`, `matrix`, `overflow`, `soa_table`, `table` as public modules and `sha256_fast` as `pub(crate)`.
- [src/hash/mod.rs:pub use] Re-exports `filtering::{CountFilter, CountFilterConfig, FilteringResult}`, `local::LocalKmerCounts`, `table::KmerCounter`.

### Shared counter (`table.rs`)
- [src/hash/table.rs:KmerCounter] Thread-safe concurrent k-mer counter backed by a sharded `DashMap`; storage width (Dense `u64` / Wide `u128`) fixed at construction.
- [src/hash/table.rs:KmerCounter::new] `new(kmer_length, canonical_mode, initial_capacity, _num_threads) -> ProcessingResult<Self>`; validates k and selects table width.
- [src/hash/table.rs:KmerCounter::increment] Atomic per-key increment of an encoded `u128` key; overflow returns an error.
- [src/hash/table.rs:KmerCounter::get_count] Lookup returning `Option<u32>` at the live storage width.
- [src/hash/table.rs:KmerCounter::get_all_counts] All entries as `Vec<(u128, u32)>`; dense keys zero-extended to `u128`. `get_all_kmers` is an alias.
- [src/hash/table.rs:KmerCounter::get_top_n] Top N entries sorted by count descending, then k-mer value ascending.
- [src/hash/table.rs:KmerCounter::filter_by_count] Entries with inclusive `min_count <= count <= max_count`.
- [src/hash/table.rs:KmerCounter::get_filtered_kmers] Entries passing an optional `CountFilter`.
- [src/hash/table.rs:KmerCounter::get_filtering_stats] `FilteringResult` computed from total/unique counts and filter.
- [src/hash/table.rs:KmerCounter::total_kmers] `AtomicU64` sum of successfully counted k-mer observations; [src/hash/table.rs:KmerCounter::unique_kmers] distinct-key count.
- [src/hash/table.rs:KmerCounter::kmer_length] Configured k; [src/hash/table.rs:KmerCounter::canonical_mode] canonical flag; `get_kmer_length` aliases `kmer_length`.
- [src/hash/table.rs:KmerCounter::stored_key_bytes] Key width (8 or 16) read from the live table variant; [src/hash/table.rs:KmerCounter::uses_dense_storage] true for the dense variant.
- [src/hash/table.rs:KmerCounter::memory_usage] Estimate `entries * (HASH_OVERHEAD_PER_ENTRY + key_bytes + COUNT_BYTES)`.
- [src/hash/table.rs:KmerCounter::reset] Clears the table and zeroes both atomics.
- [src/hash/table.rs:KmerCounter::get_stats] `CounterStats` snapshot.
- [src/hash/table.rs:KmerCounter::merge] Merges another `KmerCounter` into self with overflow checking.
- [src/hash/table.rs:KmerCounter::new_local_counts] Creates an empty per-worker `LocalKmerCounts` matching k/canonical mode.
- [src/hash/table.rs:KmerCounter::local_handle] This thread's reusable `Arc<Mutex<LocalKmerCounts>>` from the registry.
- [src/hash/table.rs:KmerCounter::local_skipped] Sum of skipped invalid windows across registered locals.
- [src/hash/table.rs:KmerCounter::merge_local_counts] Merges one local into the shared table with checked addition.
- [src/hash/table.rs:KmerCounter::reduce_local_counts] Drains all registered locals and merges them (sequential for <= 1, rayon-parallel otherwise).
- [src/hash/table.rs:CounterStats] Struct: `total_kmers`, `unique_kmers`, `kmer_length`, `canonical_mode` (Debug, Clone).
- [src/hash/table.rs:KmerCounterBuilder] Builder (`new`, `canonical`, `capacity`, `max_count`, `build`); `build` calls `KmerCounter::new(k, canonical, capacity.unwrap_or(1000), 1)`.

### Compact counter facade (`compact_counter.rs`)
- [src/hash/compact_counter.rs:CompactKmerCounter] Thread-safe counter routing between the lock-free `CompactTable` core and sharded `DashMap` Dense/Wide tables; holds `AtomicU64` total/unique counters.
- [src/hash/compact_counter.rs:CompactKmerCounter::new] Constructor delegating to `with_max_count` with ceiling `u32::MAX`.
- [src/hash/compact_counter.rs:CompactKmerCounter::new_dashmap_oracle] Doc-hidden constructor forcing the sharded DashMap path (differential-test oracle).
- [src/hash/compact_counter.rs:CompactKmerCounter::increment] `increment_no_total` then bumps `total_kmers` on success only.
- [src/hash/compact_counter.rs:CompactKmerCounter::increment_no_total] Per-key count bump without touching totals; routes by `key_limit` to compact core or lazy spill; errors on count overflow.
- [src/hash/compact_counter.rs:CompactKmerCounter::add_total_kmers] Adds n to `total_kmers` in one relaxed `fetch_add` (per-chunk total flush).
- [src/hash/compact_counter.rs:CompactKmerCounter::get_count] `Option<u32>` lookup across compact, spill, Dense, or Wide storage.
- [src/hash/compact_counter.rs:CompactKmerCounter::get_all_counts] All entries as `Vec<(u128, u32)>` (dense keys zero-extended); `get_all_kmers` alias.
- [src/hash/compact_counter.rs:CompactKmerCounter::get_top_n] Top n by count descending, then key ascending.
- [src/hash/compact_counter.rs:CompactKmerCounter::filter_by_count] Inclusive min/max count selection.
- [src/hash/compact_counter.rs:CompactKmerCounter::get_filtered_kmers] Materializes entries passing an optional `CountFilter`.
- [src/hash/compact_counter.rs:CompactKmerCounter::filtered_entry_count] Streaming count of filter-passing entries, O(1) extra memory.
- [src/hash/compact_counter.rs:CompactKmerCounter::for_each_entry] Memory-bounded iteration `(filter, sorted, emit)` emitting `(u128, u32)`; sorted output ascending by key; returns number written.
- [src/hash/compact_counter.rs:CompactKmerCounter::compact_for_each_sorted_keys_only] Doc-hidden keys-only sorted path on the live compact table when no spill exists.
- [src/hash/compact_counter.rs:CompactKmerCounter::get_filtering_stats] `FilteringResult` via streaming counts plus `total_kmers`.
- [src/hash/compact_counter.rs:CompactKmerCounter::total_kmers] / [src/hash/compact_counter.rs:CompactKmerCounter::unique_kmers] Relaxed-loaded atomic totals.
- [src/hash/compact_counter.rs:CompactKmerCounter::kmer_length] / [src/hash/compact_counter.rs:CompactKmerCounter::canonical_mode] Configuration accessors; `get_kmer_length` alias.
- [src/hash/compact_counter.rs:CompactKmerCounter::compact_capacity] `Some(slot_count)` only when the live table is the Compact variant.
- [src/hash/compact_counter.rs:CompactKmerCounter::stored_key_bytes] 8 for Compact/Dense, 16 for Wide, from the live variant.
- [src/hash/compact_counter.rs:CompactKmerCounter::uses_dense_storage] True iff Compact or Dense variant.
- [src/hash/compact_counter.rs:CompactKmerCounter::memory_usage] Compact arm: real `CompactTable::memory_usage` plus spill model; sharded arms: `entries * (24 + key_bytes + 4)`.
- [src/hash/compact_counter.rs:CompactKmerCounter::reset] Clears live table (and spill) and zeroes totals.
- [src/hash/compact_counter.rs:CompactKmerCounter::get_stats] `CompactCounterStats` snapshot.
- [src/hash/compact_counter.rs:CompactKmerCounter::merge] Merges another counter with incremental total/unique accounting; errors on k/canonical mismatch or count overflow.
- [src/hash/compact_counter.rs:CompactCounterStats] Struct: `total_kmers`, `unique_kmers`, `kmer_length`, `canonical_mode`.
- [src/hash/compact_counter.rs:CompactKmerCounterBuilder] Builder (`new`, `canonical`, `capacity`, `max_count`, `build`); `build` honors `max_count` via `with_max_count`, default capacity 1000.
- [src/hash/compact_counter.rs:compact_target_capacity] Maps an expected-distinct hint to `next_pow2(max(1024, ceil(10n/7)))` via exact `div_ceil`; clamps to `usize::MAX` on overflow.
- [src/hash/compact_counter.rs:CompactFallback] Struct describing a DashMap fallback routing decision (`k`, `requested_engine`, `actual_engine`, `mapped_capacity`, `lsize`, `min_lsize`, `min_initial_size`, `reason`).
- [src/hash/compact_counter.rs:minimal_size_for_compact_floor] Smallest `--size` whose mapped capacity passes `CompactTable::validate_capacity`; `None` for k == 0 or k > 32.
- [src/hash/compact_counter.rs:compact_fallback_info] Pure diagnostic mirror of `with_max_count` routing (for `max_count == u32::MAX`); `None` iff the native compact core is used.

### Lock-free compact table (`compact.rs`)
- [src/hash/compact.rs:DEFAULT_HASH_SEED] `pub const u64 = 0x5255_5354_4B4D_4552` (ASCII "RUSTKMER"), fixed reproducible GF(2) matrix seed.
- [src/hash/compact.rs:HASH_SEED_ENV] `pub const &str = "RUSTKMER_COMPACT_HASH_SEED"`, env override for the matrix seed (fuzzing only).
- [src/hash/compact.rs:CompactError] Typed errors: `InvalidKmerSize`, `InvalidCapacity`, `BelowCapacityFloor`, `SingularMatrix`, `ZeroCount`; `Display`/`Error`/`From<CompactError> for ProcessingError`.
- [src/hash/compact.rs:CountOutcome] `{Inserted, Incremented}` from `increment_no_total`; facade bumps unique only on `Inserted`.
- [src/hash/compact.rs:AddOutcome] `{Inserted, Added}` from the `add_count` merge path.
- [src/hash/compact.rs:HashMatrix] r×c GF(2) hash matrix stored as column words; `new(k, lsize, seed)`, `rows`/`cols`/`columns`, `times(key)` home hash, `pseudo_inverse() -> Option<InvMatrix>`.
- [src/hash/compact.rs:InvMatrix] Pseudo-inverse with `rows`/`cols`/`columns`/`times`.
- [src/hash/compact.rs:reconstruct_key] Reconstructs a key from `(inv, mask, lsize, slot, raw, j)` via integer home `(slot - T_j) & mask` then inverse multiply.
- [src/hash/compact.rs:CompactTable] Lock-free open-addressing `u64`-key counting table (`AtomicU64` words + `AtomicU8` reprobe sidecar); custom `Debug`.
- [src/hash/compact.rs:CompactTable::new] `new(k, capacity, max_count) -> Result<Self, CompactError>` using `resolve_seed()`; [src/hash/compact.rs:CompactTable::with_seed] explicit-seed variant for tests/fuzzing.
- [src/hash/compact.rs:CompactTable::validate_capacity] Pure-arithmetic `(k, capacity) -> Result<u32, CompactError>` returning `lsize` and enforcing the capacity floor.
- [src/hash/compact.rs:CompactTable::capacity] / [src/hash/compact.rs:CompactTable::len] / [src/hash/compact.rs:CompactTable::is_empty] / [src/hash/compact.rs:CompactTable::load_factor] Occupancy accessors.
- [src/hash/compact.rs:CompactTable::kmer_length] / [src/hash/compact.rs:CompactTable::max_count] / [src/hash/compact.rs:CompactTable::lsize] / [src/hash/compact.rs:CompactTable::reprobe_limit] Parameter accessors.
- [src/hash/compact.rs:CompactTable::stored_key_bytes] / [src/hash/compact.rs:CompactTable::uses_dense_storage] Always 8-byte dense keys / true.
- [src/hash/compact.rs:CompactTable::memory_usage] Actual allocation `words.len()*8 + reprobe.len()*1` bytes.
- [src/hash/compact.rs:CompactTable::matrix] / [src/hash/compact.rs:CompactTable::inverse] `HashMatrix` / `InvMatrix` accessors.
- [src/hash/compact.rs:CompactTable::clear] Zeroes words, sidecar, occupied (must not race counting).
- [src/hash/compact.rs:CompactTable::increment_no_total] Lock-free CAS insert/increment; errors on `max_count` overflow or reprobe exhaustion.
- [src/hash/compact.rs:CompactTable::get_count] Probe + home-compare lookup; `None` on empty slot or probe exhaustion.
- [src/hash/compact.rs:CompactTable::add_count] Merge path rejecting `count == 0` and `u32` overflow.
- [src/hash/compact.rs:CompactTable::reconstruct] Reconstructs an occupied slot's key using the published reprobe sidecar.
- [src/hash/compact.rs:CompactTable::for_each_sorted] Collects 8 B/entry keys, sorts, re-looks-up counts, emits `(u128, u32)`.
- [src/hash/compact.rs:CompactTable::for_each_unsorted] Streams entries in slot order.
- [src/hash/compact.rs:CompactTable::for_each_entry] Dispatcher to sorted/unsorted paths.
- [src/hash/compact.rs:CompactTable::for_each_sorted_bucketed] Prefix-bucketed (256 buckets, <= 64 group spill files) bounded-memory sorted write with disk precheck and RAII temp lifecycle.
- [src/hash/compact.rs:CompactTable::filtered_entry_count] O(1)-memory streaming count of filter-passing occupied slots.

### SoA dense table (`soa_table.rs`)
- [src/hash/soa_table.rs:INLINE_MAX_COUNT] `pub const u32 = 65534`; max inline `u16` count. [src/hash/soa_table.rs:OVERFLOW_SENTINEL] `u16::MAX` marks counts in the `u64` overflow side table. [src/hash/soa_table.rs:EMPTY_TAG] `0` empty-slot tag nibble.
- [src/hash/soa_table.rs:BUCKET_SLOTS] 16 slots/bucket; [src/hash/soa_table.rs:MIN_BUCKETS] 5; [src/hash/soa_table.rs:MIN_SLOTS] 80; [src/hash/soa_table.rs:MAX_KICKS] 256 bounded cuckoo kicks.
- [src/hash/soa_table.rs:TARGET_ALPHA_NUM] / [src/hash/soa_table.rs:TARGET_ALPHA_DEN] 91/100 target load; [src/hash/soa_table.rs:MAX_LOAD_NUM] / [src/hash/soa_table.rs:MAX_LOAD_DEN] 925/1000 grow trigger; [src/hash/soa_table.rs:MIN_ALPHA_NUM] / [src/hash/soa_table.rs:MIN_ALPHA_DEN] 90/100 normalization band floor; [src/hash/soa_table.rs:GROWTH_NUM] / [src/hash/soa_table.rs:GROWTH_DEN] 7/5 emergency growth; [src/hash/soa_table.rs:MIN_NORMALIZE_LEN] 2048.
- [src/hash/soa_table.rs:HASH_SEED] Frozen mix seed `0x9E37_79B9_7F4A_7C15`.
- [src/hash/soa_table.rs:mix64] Stafford 13-variant 64-bit finalizer.
- [src/hash/soa_table.rs:even_non_pow2_capacity] Rounds slots up to a multiple of 16 with non-power-of-two bucket count.
- [src/hash/soa_table.rs:count_overflow_error] `pub(crate)` shared verbatim overflow `ProcessingError`.
- [src/hash/soa_table.rs:SoaDenseTable] Compact `u64 -> exact count` dense SoA table (keys `Vec<u64>`, counts `Vec<u16>`, packed tag words `Vec<u64>`, overflow/unplaced side maps) for k <= 32.
- [src/hash/soa_table.rs:SoaDenseTable::with_capacity] / [src/hash/soa_table.rs:SoaDenseTable::with_slot_capacity] Empty pre-sized constructors (target alpha 0.91 / explicit slots).
- [src/hash/soa_table.rs:SoaDenseTable::len] / [src/hash/soa_table.rs:SoaDenseTable::is_empty] / [src/hash/soa_table.rs:SoaDenseTable::num_buckets] / [src/hash/soa_table.rs:SoaDenseTable::num_slots] / [src/hash/soa_table.rs:SoaDenseTable::capacity_slots] / [src/hash/soa_table.rs:SoaDenseTable::load_factor] Occupancy accessors.
- [src/hash/soa_table.rs:SoaDenseTable::overflow_len] / [src/hash/soa_table.rs:SoaDenseTable::unplaced_len] Side-map sizes.
- [src/hash/soa_table.rs:SoaDenseTable::slot_array_bytes] / [src/hash/soa_table.rs:SoaDenseTable::amortized_slot_bytes] Array bytes / bytes per slot (10.5 by construction).
- [src/hash/soa_table.rs:SoaDenseTable::get] Exact count probing up to two buckets then the unplaced map.
- [src/hash/soa_table.rs:SoaDenseTable::probe_steps] Lookup returning `(Option<u32>, frozen probe-step count)`.
- [src/hash/soa_table.rs:SoaDenseTable::increment_checked] / [src/hash/soa_table.rs:SoaDenseTable::add_count_checked] Fail-loud guarded increment/add; `Ok(true)` iff new key.
- [src/hash/soa_table.rs:SoaDenseTable::increment_batch_checked] Prefetch-pipelined batch increment preserving exact scalar semantics.
- [src/hash/soa_table.rs:SoaDenseTable::reserve_for_keys] Pre-sizes for expected keys at 0.91 without shrinking.
- [src/hash/soa_table.rs:SoaDenseTable::seed] Seeds a key at a count (0 valid); returns `(saturating positive delta, is_new)`.
- [src/hash/soa_table.rs:SoaDenseTable::normalize_target_alpha] Rebuilds tables >= 2048 entries into load [0.90, 0.93).
- [src/hash/soa_table.rs:SoaDenseTable::into_compacted_entries] Consuming in-place compaction into `CompactedDenseEntries`.
- [src/hash/soa_table.rs:SoaDenseTable::iter] Lazy zero-allocation occupied `(u64, u32)` iterator chained with unplaced.
- [src/hash/soa_table.rs:SoaDenseTable::drain_into] Consuming drain into a caller `Vec`.
- [src/hash/soa_table.rs:SoaDenseTable::invariant_holds] Structural invariant checker (test helper).
- [src/hash/soa_table.rs:CompactedDenseEntries] Compacted keys/counts Vecs + `u64` overflow map + rare extra pairs; `len`, `is_empty`, `count_at`.

### Worker-local accumulation (`local.rs`)
- [src/hash/local.rs:LocalKmerCounts] Worker-private accumulator with total/unique/skipped counters, k, canonical mode, max_count; width-selected `LocalTable` (Dense `SoaDenseTable` for k <= 32, Wide `hashbrown` `HashMap<u128, u32>` otherwise).
- [src/hash/local.rs:LocalKmerCounts::new] / [src/hash/local.rs:LocalKmerCounts::with_capacity] Constructors (default hint `LOCAL_INITIAL_CAPACITY` 8192 / explicit capacity).
- [src/hash/local.rs:LocalKmerCounts::increment] One-key increment reproducing shared-counter overflow/total/unique semantics.
- [src/hash/local.rs:LocalKmerCounts::add_count] Checked exact-delta addition.
- [src/hash/local.rs:LocalKmerCounts::increment_dense_batch] Batch increment via the dense prefetch pipeline (per-key fallback on Wide).
- [src/hash/local.rs:LocalKmerCounts::reserve_dense_for_keys] / [src/hash/local.rs:LocalKmerCounts::normalize_dense_table] Dense capacity reservation / load normalization.
- [src/hash/local.rs:LocalKmerCounts::into_compacted_dense] Consuming compacted extraction; `None` for Wide.
- [src/hash/local.rs:LocalKmerCounts::record_skipped] Increments the skipped-window counter.
- [src/hash/local.rs:LocalKmerCounts::total_kmers] / [src/hash/local.rs:LocalKmerCounts::unique_kmers] / [src/hash/local.rs:LocalKmerCounts::skipped] / [src/hash/local.rs:LocalKmerCounts::key_count] / [src/hash/local.rs:LocalKmerCounts::kmer_length] / [src/hash/local.rs:LocalKmerCounts::canonical_mode] / [src/hash/local.rs:LocalKmerCounts::uses_dense_storage] / [src/hash/local.rs:LocalKmerCounts::is_dense] / [src/hash/local.rs:LocalKmerCounts::stored_key_bytes] Read-only accessors.
- [src/hash/local.rs:LocalKmerCounts::get_count] Width-correct lookup.
- [src/hash/local.rs:LocalKmerCounts::iter] Boxed `(u128, u32)` iterator (dense keys zero-extended).
- [src/hash/local.rs:LocalKmerCounts::into_pairs_into] / [src/hash/local.rs:LocalKmerCounts::drain_dense_into] Consuming drains into `u128`- / `u64`-keyed vectors.
- [src/hash/local.rs:LocalKmerCounts::seed_count] Direct seeding for tests/benchmarks with consistent totals.
- [src/hash/local.rs:LocalKmerCounts::release] `pub(crate)`; replaces the table with a zero-capacity accumulator to free the large table after reduction (dense k≤32 locals retain the minimum 5-bucket/80-slot floor ≈840 B; wide locals hold no heap).
- [src/hash/local.rs:lock_local] `pub(crate)`; locks a local handle, recovering from mutex poisoning.
- [src/hash/local.rs:LocalHandleRegistry] `pub(crate)` per-counter registry with generation counter and state mutex; `new`, `handle`, `drain`, `skipped_total`.

### Count filtering (`filtering.rs`)
- [src/hash/filtering.rs:CountFilter] Inclusive `min_count`/`max_count` `Option<u64>` thresholds; `new`, `passes(count)`.
- [src/hash/filtering.rs:CountFilterConfig] Filter + `enabled` + `validation_state`; `new` (validates), `is_valid`, `get_errors`.
- [src/hash/filtering.rs:ValidationState] `Valid` | `Invalid(Vec<String>)`.
- [src/hash/filtering.rs:FilteringResult] `total_before`, `unique_before`, `kept_after`, `filtered_out`, `filter`; `new`, `has_filtering`, `kept_percentage`.

### Matrix hash wrapper (`matrix.rs`)
- [src/hash/matrix.rs:MatrixHashFunction] Deterministic matrix-based k-mer hash; `new(kmer_length)` (matrix of `2*k` entries from fixed seed `0x123456789abcdef0`), `hash(kmer_encoded)`, `size`, `size_mask`.

### Disk overflow (`overflow.rs`)
- [src/hash/overflow.rs:DiskOverflow] Temporary disk overflow for `(u64 kmer, u32 count)` records; `new` (creates temp dir, `records_per_file = 1_000_000`), `store`, `close`, `kmer_count`, `size_bytes` (`kmer_count * 12`), `read_all` (iterator over all overflow files); `Drop` calls `close` ignoring errors.

### Fast SHA-256 (`sha256_fast.rs`, `pub(crate)`)
- [src/hash/sha256_fast.rs:FastSha256] Runtime-selected backend (ARMv8 SHA-2 hardware on aarch64 with the `sha2` CPU feature, else `sha2::Sha256`); `new`, `update`, `finalize`, running `total_bytes`.
- [src/hash/sha256_fast.rs:sha256_and_size_of_files_fast] Parallel (rayon) `(size, sha256)` `V3InputDigest` records for many paths, sorted sha256-ascending then size-ascending; drop-in replacement for `format_v3::sha256_and_size_of_files`.

## Invariants

### Width selection and key encoding
- [src/hash/table.rs:KmerCounter::new] k must be in `1..=64` else `KmerError::InvalidKmerSize`; width chosen at one site: `k <= MAX_KMER_SIZE_IN_U64` → Dense `DashMap<u64, u32>`, else Wide `DashMap<u128, u32>`; width lives on the table enum, never on a padded key enum [src/hash/table.rs:CounterTable].
- [src/hash/compact_counter.rs:with_max_count] Single width-selection point: k in `1..=64`; k <= 32 tries `CompactTable::new` and falls back to DashMap Dense on capacity-floor/lsize errors; k > 32 uses Wide. Same k validation in `new_dashmap_oracle`.
- [src/hash/table.rs:stored_key_bytes] Width reported from the live table variant, never re-derived from k.
- [src/hash/table.rs:narrow_to_dense] `debug_assert` value <= `u64::MAX` before narrowing (release-elided; safe because k <= 32 encoders leave upper 64 bits zero). Same guard in [src/hash/compact_counter.rs:narrow_to_dense] and [src/hash/local.rs:LocalKmerCounts::increment].
- [src/hash/table.rs:KmerCounter::get_all_counts] Dense `u64` keys zero-extend losslessly to `u128`, preserving `.rkdb` byte identity; same in [src/hash/compact_counter.rs:get_all_counts] and [src/hash/local.rs:LocalKmerCounts::iter].
- [src/hash/local.rs:LocalTable] k <= 32 → Dense `SoaDenseTable`; wider k → Wide `u128` HashMap.

### Counting semantics and overflow
- [src/hash/table.rs:bump_entry] `entry().and_modify().or_insert_with()` holds the shard lock for the whole chain, making overflow check + increment atomic per key; `get()`+`insert()` must not replace it. Same macro contract in [src/hash/compact_counter.rs:bump_entry].
- [src/hash/table.rs:KmerCounter::increment] Overflow at `max_count` returns verbatim "K-mer count overflow reached maximum value {max_count}"; `total_kmers` advances only on success. Same verbatim error from [src/hash/soa_table.rs:count_overflow_error], [src/hash/compact.rs:CompactTable::increment_no_total], [src/hash/local.rs:LocalKmerCounts::increment].
- [src/hash/compact_counter.rs:increment_no_total] Overflow predicate `*count == max_count` on increment, `*existing > u32::MAX - count` on merge ("Count overflow during merge"); unique bumped only on fresh insert (`CountOutcome::Inserted` / `AddOutcome::Inserted` / `or_insert_with`).
- [src/hash/table.rs:KmerCounter::merge] Rejects differing k/canonical mode; must not run concurrently with `increment` or another merge. [src/hash/compact_counter.rs:CompactKmerCounter::merge] same k/canonical requirements and WR-04 concurrency restriction; mid-loop overflow leaves the counter poisoned but publishes partial total/unique atomics (WR-02).
- [src/hash/table.rs:KmerCounter::merge_local_counts] Rejects k/canonical mismatch; `checked_add` sums never wrap; total publication uses `fetch_update` compare-exchange so concurrent merges compose; concurrent `merge_local_counts` supported, concurrent merge+increment unsupported.
- [src/hash/table.rs:KmerCounter::get_filtering_stats] `total_before` is `total_kmers` (successful increments only, WR-01/WR-03 denominator); same in [src/hash/compact_counter.rs:get_filtering_stats] and [src/hash/filtering.rs:FilteringResult::total_before].
- [src/hash/table.rs:KmerCounterBuilder::build] Builder `max_count` is stored but not passed to `KmerCounter::new` (counter uses `u32::MAX`); the compact builder does honor `max_count` [src/hash/compact_counter.rs:CompactKmerCounterBuilder::build].
- [src/hash/local.rs:LocalKmerCounts::increment] `checked_add` total computed before table mutation so total overflow never leaves partial state; failed increment does not advance total; fresh key advances unique by one.
- [src/hash/local.rs:LocalKmerCounts::add_count] delta == 0 is a no-op; checked totals and per-key max before mutation.
- [src/hash/local.rs:LocalKmerCounts::record_skipped] Skipped windows use `saturating_add` and never advance `total_kmers`.
- [src/hash/table.rs:KmerCounter::get_top_n] Deterministic order: count descending, then k-mer ascending (same in [src/hash/compact_counter.rs:CompactKmerCounter::get_top_n]).

### Compact table (matrix hash) protocol
- [src/hash/compact.rs:CompactTable::with_seed] Capacity must be a power of two in `1024..=2^32` (`MIN_CAPACITY`/`MAX_LSIZE`) else `InvalidCapacity`; [src/hash/compact.rs:CompactTable::validate_capacity] k in `1..=32` and floor `lsize >= 2k - 32` else `BelowCapacityFloor`.
- [src/hash/compact.rs:COUNT_MASK] Low 32 bits of each word hold the exact `u32` count, high bits hold `raw = key >> lsize`; empty iff word == 0 (occupied always count >= 1; no tombstones).
- [src/hash/compact.rs:MAX_REPROBE] Reprobe step j bounded to `0..=126` (T_126 = 8001); limit clamped while `T[limit] >= capacity` so probe offsets stay distinct mod capacity; exhaustion returns typed `KmerError::HashTableOverflow` instructing to raise `--size` [src/hash/compact.rs:full_error].
- [src/hash/compact.rs:HashMatrix::new] lsize in `1..=32` (debug_assert); identity embedding when `2k <= lsize`; otherwise SplitMix64 draws retried at most `MAX_MATRIX_RETRIES` (256) then `SingularMatrix` — never loops forever.
- [src/hash/compact.rs:HashMatrix::pseudo_inverse] `None` when low r columns singular; identity inverse when `2k <= lsize`.
- [src/hash/compact.rs:reconstruct_key] Home uses integer wraparound `(slot - T_j) & mask` mod `2^lsize`, NOT GF(2) XOR; `debug_assert j < TRIANGULAR.len()`.
- [src/hash/compact.rs:increment_no_total] Insert is AcqRel CAS-from-0; sidecar published Release after CAS, then occupied bumped Relaxed; increment contention retries the same slot (never advances probe); no unwrap/expect/panic in the CAS path.
- [src/hash/compact.rs:await_sidecar] Reader seeing an occupied word with sidecar 0 spins 64 times then yields; converges because the winner always publishes the sidecar and there are no deletions.
- [src/hash/compact.rs:get_count] Home-compare verifies the occupant exactly since `(home, raw)` is injective; an empty slot is a correct absence proof.
- [src/hash/compact.rs:add_count] count == 0 rejected (`ZeroCount`); overflow predicate `existing > u32::MAX - count` errors without mutation.
- [src/hash/compact.rs:resolve_seed] Accepts decimal or `0x`/`0X` hex u64 from `RUSTKMER_COMPACT_HASH_SEED`; unset/unparseable falls back to `DEFAULT_HASH_SEED`, never panics; fixed seed keeps matrices deterministic across builds.
- [src/hash/compact.rs:CompactTable::clear] Documented: must not race counting.
- [src/hash/compact_counter.rs:CompactCounterTable] Compact arm stores `key_limit = 2^(2k)`; keys below it go to the compact core, keys at/above route to a lazily created spill `DashMap<u64, u32>` — never silently truncated; compact and spill key ranges are disjoint, so sorted iteration concatenates ascending.
- [src/hash/compact_counter.rs:compact_target_capacity] Exact `next_pow2(max(1024, ceil(10n/7)))` matches the float formula; clamps to `usize::MAX` instead of overflowing.
- [src/hash/compact_counter.rs:minimal_size_for_compact_floor] `None` for k == 0 or k > 32; gives up if the capacity search exceeds `1<<40`.
- [src/hash/compact_counter.rs:compact_fallback_info] `None` iff `validate_capacity(k, target)` is Ok (at `max_count == u32::MAX`); `min_initial_size` is 0 for k > 32.
- [src/hash/compact_counter.rs:memory_usage] Compact arm occupancy-independent (`capacity*9` via `CompactTable::memory_usage`) plus spill model; sharded model 24 + 4 + key_bytes per entry (36 or 44 B). Same per-entry model in [src/hash/table.rs:KmerCounter::memory_usage] (estimate, not measurement).
- [src/hash/compact_counter.rs:AtomicU64] All total/unique updates use `Ordering::Relaxed` (same in [src/hash/table.rs:KmerCounter]).

### Bucketed sorted iteration
- [src/hash/compact.rs:BUCKET_PREFIX_BITS] Sorted bucketed write partitions the key space by top 8 bits (256 buckets), shift `2k - 8` saturating.
- [src/hash/compact.rs:BUCKET_RECORD_BYTES] Spill records are exactly 12 bytes: `u64` LE key + `u32` LE count.
- [src/hash/compact.rs:SPILL_GROUP_FILES] At most 64 contiguous bucket-group spill files open at once (RLIMIT_NOFILE safety); groups monotone in key.
- [src/hash/compact.rs:for_each_sorted_bucketed] Ascending group order + ascending within-group keys yields a byte-identical `(u128, u32)` stream to the keys-only sorted path; bucket file length must be a multiple of 12 else error; only one group file open for reading / one group resident at a time; temp files never memory-mapped; `temp_dir` must already exist.
- [src/hash/compact.rs:BUCKET_READ_CHUNK_RECORDS] Chunk byte size is a multiple of record size so `chunks_exact` has no remainder.
- [src/hash/compact.rs:for_each_sorted] Keys-only path collects one 8 B/entry key array, `sort_unstable`, re-looks-up counts via `get_count(k).unwrap_or(0)`.

### SoA dense table structure
- [src/hash/soa_table.rs:SoaDenseTable] keys = nb*16 full 64-bit keys (never truncated), counts = nb*16 `u16`, tags = nb packed 16×4-bit words; `slot_array_bytes == nb*168 == capacity_slots*10.5` exactly.
- [src/hash/soa_table.rs:nb_for_min_slots] Bucket count always >= `MIN_BUCKETS` and never a power of two (enforced across constructors, growth, reserve, normalization).
- [src/hash/soa_table.rs:tag_of] Tag nibble `(h >> 40) & 0xF` with 0 remapped to 1; valid fingerprints 1..=15, 0 reserved for `EMPTY_TAG`.
- [src/hash/soa_table.rs:bucket_pair_h] Two-choice buckets are distinct (second remapped to `(b1+1) % nb` on collision).
- [src/hash/soa_table.rs:with_bucket_count] `max_len = cap * 925 / 1000`; insert paths grow whenever `len >= max_len` before placing a new key.
- [src/hash/soa_table.rs:write_slot_count] Counts <= 65534 inline; larger counts set `OVERFLOW_SENTINEL` and store the exact `u64` in the overflow map; demotion removes the overflow entry.
- [src/hash/soa_table.rs:add_count_checked] Overflow check before any mutation (errors do not mutate); delta == 0 returns `Ok(false)`.
- [src/hash/soa_table.rs:kick_or_side_table] Cuckoo kicks bounded to `MAX_KICKS` (256); unplaceable keys go to the unplaced map, never silently dropped.
- [src/hash/soa_table.rs:grow] Target nb = max(1.4×nb + 1, keys needed for 0.91, `MIN_BUCKETS`) skipping powers of two; retries `target_nb += 2` until `len < max_len`.
- [src/hash/soa_table.rs:reserve_for_keys] Never shrinks; rebuilds only when target nb grows or expected keys exceed `max_len`.
- [src/hash/soa_table.rs:increment_batch_checked] Fast inline path only when `max_count == u32::MAX` and both side maps empty; pre-grows while `len + n > max_len`; direct slot write only if the tag nibble is still empty, else scalar fallback; prefetch lookahead within chunk bounds.
- [src/hash/soa_table.rs:normalize_target_alpha] No-op below 2048 entries or when load already in [0.90, 0.93); rebuild retries until load lands in band.
- [src/hash/soa_table.rs:rebuild_at] `debug_assert_eq!(next.len, self.len)`; reinserts all unplaced keys at their two-choice buckets.
- [src/hash/soa_table.rs:into_compacted_entries] `debug_assert_eq!(write + unplaced.len(), len)`; sentinel encoding preserved.
- [src/hash/soa_table.rs:SoaDenseTable::invariant_holds] Checks non-power-of-two geometry, array lengths, 10.5 B/slot, two-choice bucket membership + tag match, sentinel↔overflow bijection, `occ + unplaced == len`, no duplicate unplaced keys.
- [src/hash/soa_table.rs:SoaDenseTable::get] Probes at most two buckets via SWAR nibble equality, then unplaced only if non-empty.

### Local accumulators and registry
- [src/hash/local.rs:LocalKmerCounts::new] `debug_assert` k in `1..=64`; release builds rely on the owning `KmerCounter` validation.
- [src/hash/local.rs:LocalKmerCounts::increment_dense_batch] Total advances by checked `keys.len()`; unique synced to exact live `map.len()`; reserve/normalize `debug_assert` unique == dense len.
- [src/hash/local.rs:LocalKmerCounts::release] Zero-capacity replacement frees the large table behind a stale TLS handle; dense (k≤32) locals retain the minimum 5-bucket/80-slot floor (≈840 B), wide locals hold no heap.
- [src/hash/local.rs:lock_local] Poisoned mutex recovered via `into_inner()` rather than panicking; same recovery for all registry state locks [src/hash/local.rs:LocalHandleRegistry].
- [src/hash/local.rs:LocalHandleRegistry::new] Counter ids from `NEXT_COUNTER_ID.fetch_add(1, Relaxed)`, never repeating; TLS map keyed by id, not address, so a dropped counter's reused address cannot alias another counter's local [src/hash/local.rs:WORKER_LOCALS].
- [src/hash/local.rs:LocalHandleRegistry::handle] TLS entry valid only when cached generation equals current; generation re-read under the state mutex on miss; [src/hash/local.rs:LocalHandleRegistry::drain] stores generation Release while holding the state mutex so misses cannot interleave into the old generation.
- [src/hash/table.rs:KmerCounter::reduce_local_counts] Registry drained via `drain()`; afterwards `local_handle` hands out fresh locals (generation advanced); locals released even on merge failure.

### Filtering and misc
- [src/hash/filtering.rs:CountFilter::passes] Thresholds inclusive; [src/hash/filtering.rs:CountFilterConfig::validate_parameters] min > max (both Some) → Invalid "Minimum count cannot exceed maximum count"; `enabled` iff either bound is Some [src/hash/filtering.rs:CountFilterConfig::new].
- [src/hash/filtering.rs:FilteringResult::new] `filtered_out = unique_before.saturating_sub(kept_after)`; [src/hash/filtering.rs:FilteringResult::kept_percentage] 100.0 when `unique_before == 0`.
- [src/hash/matrix.rs:MatrixHashFunction::new] `size_mask = (1 << min(2k, 63)) - 1`; matrix has `2k` entries from fixed seed; [src/hash/matrix.rs:MatrixHashFunction::hash] returns the key unchanged when size == 0, else XOR-bit fold masked by `size_mask`.
- [src/hash/overflow.rs:DiskOverflow::store] Records exactly 12 bytes (u64 LE kmer + u32 LE count); files named `overflow_{:04}.dat`; roll to a new file every 1,000,000 records (flush+sync first); [src/hash/overflow.rs:OverflowFileReader::next] treats `UnexpectedEof` as end-of-current-file (trailing partial record = EOF); `read_all` lists only `overflow_*.dat` sorted lexicographically.
- [src/hash/sha256_fast.rs:FastSha256::new] Hardware backend only on aarch64 after runtime `is_aarch64_feature_detected!("sha2")`; both backends documented bit-identical to FIPS 180-2 / `sha2::Sha256`; [src/hash/sha256_fast.rs:FastSha256::update] hardware path buffers partial 64-byte blocks, `total_bytes` saturating; [src/hash/sha256_fast.rs:sha256_and_size_of_files_fast] file sizes `checked_add` (overflow → invalid_input), 4 MiB read chunks, canonical sort sha256-then-size ascending.

## Side Effects

- [src/hash/table.rs:KmerCounter] DashMap internal sharded locks held during entry chains and iteration; `AtomicU64` totals (Relaxed); `LocalHandleRegistry` of Mutex-wrapped worker handles; `reset` clears table and atomics.
- [src/hash/table.rs:KmerCounter::reduce_local_counts] Rayon `par_iter`/`try_for_each` parallel local merging when more than one local exists.
- [src/hash/compact_counter.rs:CompactKmerCounter] Interior-mutable shared state through `&self`; DashMap arms take per-shard locks; compact arm uses lock-free atomics/CAS; lazy `OnceLock<DashMap<u64, u32>>` spill initialized with capacity 16 on first out-of-range key.
- [src/hash/compact_counter.rs:for_each_entry] Calls `std::env::temp_dir()` and passes it as the bucket-scratch root to `CompactTable::for_each_sorted_bucketed`.
- [src/hash/compact.rs:resolve_seed] Reads env var `RUSTKMER_COMPACT_HASH_SEED` on every `CompactTable::new`.
- [src/hash/compact.rs:CompactTable] Interior mutability via `AtomicU64` words, `AtomicU8` reprobe sidecar, `AtomicU64` occupied; [src/hash/compact.rs:await_sidecar] busy-wait `spin_loop` (64 spins) then `thread::yield_now`.
- [src/hash/compact.rs:for_each_sorted_bucketed] Probes free disk via `crate::io::system_info::aggregate_free_disk_bytes()` (errors if free < len*12 B, `log::warn!` when undeterminable); runs `sweep_stale_merge_dirs` startup sweep; creates a process-unique merge temp subdir and a `TempFileManager` "sort" operation; creates up to 64 group temp files, appends 12-byte records via 64 KiB `BufWriter`, flushes/drops writers, then reopens with 1 MiB `BufReader`; RAII temp cleanup on normal return, early error, and panic unwind.
- [src/hash/soa_table.rs:prefetch_read] Unsafe non-faulting prefetch hints: aarch64 `prfm pldl1keep` asm / x86_64 `_mm_prefetch`, no-op elsewhere; issued by `increment_batch_checked` with 16-element lookahead.
- [src/hash/soa_table.rs:with_bucket_count] Allocates keys/counts/tags Vecs and two `hashbrown` HashMaps with fresh `ahash::RandomState::new()`; `rebuild_at` allocates a replacement table; `into_compacted_entries` shrinks Vecs in place; no disk IO, env reads, locks, or global mutable state in this file.
- [src/hash/local.rs:WORKER_LOCALS] Thread-local `RefCell<HashMap>` keyed by counter id (overlapping re-borrow panics); [src/hash/local.rs:NEXT_COUNTER_ID] process-global `AtomicU64` bumped per registry; registry state `Mutex` contended on miss/drain/skipped_total with poison recovery; generation `AtomicU64` Acquire/Release; Wide variant constructs runtime-seeded `ahash::RandomState`.
- [src/hash/overflow.rs:DiskOverflow] `new` creates the temp dir (`create_dir_all`); `store` buffered disk writes; file roll/close flush + `sync_all`; `Drop` flushes/syncs but does NOT delete overflow files; `read_all` scans the dir and opens files.
- [src/hash/sha256_fast.rs:FastSha256::new] Runtime CPU feature query; [src/hash/sha256_fast.rs:sha256_and_size_of_files_fast] opens input files, spawns rayon tasks, allocates a 4 MiB buffer per path.
- [src/hash/filtering.rs:None] Pure value types; no side effects.
- [src/hash/matrix.rs:MatrixHashFunction::new] Heap allocation only; fixed seed, no IO or global state.

## Verification

- Run: `cargo test --offline --locked`
