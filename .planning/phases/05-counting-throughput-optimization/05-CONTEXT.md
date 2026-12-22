# Phase 5: Counting Throughput Optimization - Context

**Gathered:** 2026-12-22
**Status:** Ready for planning

<domain>
## Phase Boundary

Close BENCH-02/SC2: make rustkmer match/beat Jellyfish2 on CRR1936095 counting (wall + peak RSS) under the fair methodology, by replacing the sharded `DashMap` counting core with a compact open-addressing lock-free k-mer table. This phase delivers the storage-core rewrite + measurement; it preserves the `.rkdb` format, CLI flags, and Python API. It builds on the landed `--threads` fix + batched global total (`c8dd57c`) and rolling canonical encoder (`19bec60`). Out of scope: new CLI subcommands, the merge/query pipelines (already optimized in Phases 2–4), and any change to counting semantics.

</domain>

<decisions>
## Implementation Decisions

### Table architecture
- **D-01:** Replace the sharded `DashMap<u64,u32>` / `DashMap<u128,u32>` with a custom open-addressing lock-free table that packs key+count into a single atomic word (jellyfish-style), targeting ~20 B/entry (vs DashMap ~37 B/entry → 85 GiB) so 2.27 B distinct fits ~45 GiB, and eliminating per-shard `RwLock` contention. CAS-based increment, linear probing, power-of-two capacity with a bounded load factor. — **Reversibility:** costly — undo touches the `KmerCounter` storage core, every increment/query call site, and `pyo3/src/counter.rs`; reverting means restoring the DashMap core.

### Implementation language (user hard constraint)
- **D-05:** Implementation MUST be pure Rust — NO C or C++ FFI; do not bind/link/compile jellyfish C++ code. Reference jellyfish's design/algorithms/bit-layout (local source `/home/forrest/Github/Jellyfish`) and Chorus3, but reimplement in Rust. Evaluate Rust crates (flurry / scc / papaya / dashmap / atomig / crossbeam-epoch / elsa) against a custom bit-packed `AtomicU64` open-addressing table; most crates store full keys + per-entry overhead and will NOT match jellyfish's implied-high-bit packing, so a custom table is the likely path. — **Reversibility:** reversible.

### Storage-path scope
- **D-02:** Rewrite the Dense path (k≤32, u64 key) first — CRR1936095 is k=31 (Dense). Keep the Wide path (k>32, u128 key) compatible and differential-aligned (same counts/semantics), not rewritten this phase. — **Reversibility:** reversible — Wide can be migrated later behind the same trait.

### Memory-bounding strategy
- **D-03:** Land the compact table first and MEASURE peak RSS on CRR before deciding whether to also add Chorus3-style window-partition + spill (which decouples RSS from distinct-count at the cost of N-pass re-streaming). Do not pre-commit to window-spill; gate it on measured RSS. — **Reversibility:** reversible.

### Verification methodology
- **D-04 [informational]:** Iterate and verify on the 4M-record slice (fast, byte-identical counts + golden vectors); the BENCH-02 verdict run (CRR1936095 median-of-3 cold-cache, ~3 h) is scheduled by the USER — do not auto-launch it. The user stopped the jellyfish leg of the prior re-run; respect that timing.

### Locked constraints carried from prior phases (do not regress)
- `.rkdb` v2 format byte-identical (20-byte records: 16 B key + 4 B count); release golden vectors (`tests/golden_sha256_tests.rs`, 5 tests) must still pass.
- Python API surface preserved (`pyo3/src/counter.rs`, `database.rs`); CLI flags preserved (`--size`, `--threads`, `--format`, `-k`, `-C`, …).
- Counting semantics unchanged: exact u32 counts saturating at `u32::MAX`; canonical = min(forward, revcomp); invalid-base windows skipped; `total_kmers += counted` per record; `unique_kmers`/`filtered_entry_count` semantics preserved.
- Honest verdict: yeast stays `methodology_validation` only; BENCH-02 is not claimed achieved until a fair CRR run proves it; no fabricated CI/baseline.

### Claude's Discretion
- Internal table layout details (probe sequence, tombstone vs backshift deletion policy, atomic packing bit-widths, growth/rehash strategy) are Claude's discretion provided counts stay byte-identical and the public API/format are preserved.

</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Jellyfish design reference (local source — pure-Rust reimplementation, D-05)
- `/home/forrest/Github/Jellyfish/include/jellyfish/large_hash_array.hpp` — open-addressing main table; `usage_info` memory math; **implied key bits (store-high / imply-low)** `raw_key_len = key_len - lsize` (~line 110) — the LOW log2(size) key bits are recoverable from the slot index, so only the HIGH raw bits are stored (the main memory win; source-verified `large_hash_array.hpp:521-534` stores MSB, implies low).
- `/home/forrest/Github/Jellyfish/include/jellyfish/offsets_key_value.hpp` — bit-packed (key,value) layout in atomic words; key 0x0 = empty marker; "large" bit back-pointer scheme for far-reprobed keys.
- `/home/forrest/Github/Jellyfish/include/jellyfish/atomic_field.hpp` + `compare_and_swap.hpp` — CAS `a_update` load-compute-CAS loop (Rust: `AtomicU64::fetch_update`).
- `/home/forrest/Github/Jellyfish/include/jellyfish/rectangular_binary_matrix.hpp` — invertible GF(2) binary-matrix universal hash.
- `/home/forrest/Github/Jellyfish/include/jellyfish/mer_dna.hpp` — 2-bit canonical k-mer encoding; `hash_counter.hpp` — counter wrapper.

### Chorus3 memory-optimization reference (the design source for this phase)
- `/home/forrest/Github/Chorus3/crates/chorus-kmer/src/dense.rs` — direct-addressed 2-bit packed table; NOTE: `4^k` sizing is infeasible for k=31 (1 EiB) and it saturates at 3 — use as packing inspiration only, NOT a drop-in (rustkmer needs exact u32 counts + sparse open addressing).
- `/home/forrest/Github/Chorus3/crates/chorus-kmer/src/bounded.rs` — window-partition + spill design (deferred per D-03); spill must use bounded `read_exact` into a fixed `Vec`, NEVER mmap (file-backed pages count as RSS).
- `/home/forrest/Github/Chorus3/crates/chorus-kmer/src/backend.rs` — backend selection / integration pattern.
- `/home/forrest/Github/Chorus3/docs/counting-budget-preregistration.md` + `counting-budget-evidence.md` — pre-registered budget line + immutable evidence methodology (count peak 3.6 GB→697 MB).
- `/home/forrest/Github/Chorus3/docs/allocator-preregistration.md` — allocator A/B methodology (15% significance threshold; mimalloc excluded).
- `/home/forrest/Github/Chorus3/docs/lifecycle-memory-evidence.md` — leak-vs-footprint distinction (align 73 GB→3.8 GB).

### rustkmer requirements / roadmap / profiling
- `.planning/REQUIREMENTS.md` §BENCH-02 (line 34) — the exact fair-methodology definition + measured baseline (wall 3.0352×, RSS 1.879×; total 24827078404 / unique 2268474698).
- `.planning/ROADMAP.md` Phase 5 + Phase 4 `### verification` — BENCH-02 open, counting-throughput optimization candidate.
- `target/benchmarks/uat04/prof/PROFILING_REPORT.md` (gitignored) — root-cause profiling: DashMap ~37 B/entry, DRAM random-access penalty 2.3×, `--threads` was a no-op (fixed c8dd57c), rolling encoder landed (19bec60).
- Skill `native-performance-profiling/references/kmer-counting.md` — optimization map + landed fixes + Chorus3 reference summary.

</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- `RollingKmerEncoder` (`src/kmer/encoding.rs`, landed `19bec60`): O(1)/base canonical encoder; the new table consumes the same canonical u128 codes — no encoding change needed.
- `KmerCounter` public API (`src/hash/table.rs`): `increment`/`increment_no_total`/`add_total_kmers`/`get_count`/`total_kmers`/`unique_kmers`/`filtered_entry_count` — preserve these signatures so `count.rs` and `pyo3/src/counter.rs` are untouched or minimally touched.
- Atomic counters `total_kmers`/`unique_kmers`/`filtered_entry_count` (Relaxed `AtomicU64`) — already contention-free; keep.
- Keys-only streaming `.rkdb` writer (`691a3d2`) + cold-cache eviction (`03d6626`) — the output path is already memory-bounded; the new table must feed it the same (key,count) iteration.

### Established Patterns
- Dense/Wide split by k≤32 vs k>32 (`new()` at table.rs ~148–176) — D-02 rewrites Dense, keeps Wide.
- `with_capacity(expected_size)` from `--size` — the new table should pre-size from the same hint to avoid rehash churn.
- Saturating u32 counts (`increment` returns `Option<u32>`, `Some(u32::MAX)` on overflow) — preserve.

### Integration Points
- `src/cli/commands/count.rs` `process_one_record` → `increment_no_total` + batched `add_total_kmers` (4 `try_fold` sites).
- `pyo3/src/counter.rs` — Python `KmerCounter` wrapper; API must stay stable.
- `.rkdb` serialization iterates the table's (key,count) pairs — the new table must expose an equivalent iterator.

</code_context>

<specifics>
## Specific Ideas

- jellyfish's proven design (local source, reimplement in pure Rust per D-05): bit-pack (key,count) into one atomic u64 with CAS increment; **store only the HIGH raw key bits** since the LOW log2(size) bits are implied by the slot index (`raw_key_len = key_len - lsize`; source-verified stores MSB / implies low, `large_hash_array.hpp:521-534`); quadratic reprobing; a "large" bit back-pointer for far-reprobed keys; key 0x0 = empty marker. For k=31 (62-bit key) + ~20-bit count this fits a u64 and is the ~20 B/entry target that gets 2.27 B distinct into ~45 GiB (matching jellyfish's measured 45.2 GiB). The implied-high-bit packing is why off-the-shelf Rust hashmaps (full keys + per-entry overhead) won't match the memory target — a custom table is the likely path.
- Chorus3 `dense.rs` is direct-addressed (`4^k`); explicitly NOT applicable at k=31 — adapt the *packing* idea to a sparse open-addressed table, not the addressing.
- Measure peak RSS via self-built cgroup sampling (journal memory peak is unreliable on this host); `/usr/bin/time -f rss_kb=%M` for slice runs.

</specifics>

<deferred>
## Deferred Ideas

- **Window-partition + spill** (Chorus3 `bounded.rs`): decouples RSS from distinct-count; deferred until compact-table RSS is measured (D-03). Candidate follow-up phase if compact alone misses the RSS target.
- **Wide (k>32) rewrite**: kept compatible/differential-aligned this phase (D-02); migrate later behind the same trait.
- **rusty-alloc allocator A/B** (Chorus3 rec 4): optional RSS follow-up, 15% significance threshold.
- **Parallel decompression** (bio reader is serial): separate throughput lever, not this phase.
- **CRR median-of-3 verdict run**: user-scheduled (D-04); not auto-launched.

</deferred>

---

*Phase: 5-Counting Throughput Optimization*
*Context gathered: 2026-12-22*
