# rustkmer counting-architecture comparison & hybrid decision record

Status: **decision recorded** (user chose the hybrid route, option 1).
Date: 2026-12-22. Branch: `feat/hybrid-count` (base `origin/dev` 146c50e).
Honesty: measured numbers are labelled; projections are NOT measured results.
This is an architecture comparison, **NOT a jellyfish fair verdict** (D-04).

## 1. Measured evidence

### 1a. CRR1936095 4M-slice pilot (median of 3, cold-cache, fair)
Same `crr_4m_r1.fq.gz` (4M reads / 599,294,679 bases), k=31 canonical, threads=8,
`--size 700000000`, systemd `MemoryMax=100G`, FAIR metric = GNU-time maxrss.
Count cross-validation PASS (total=479,271,168 / unique=261,863,892).
Report: `target/benchmarks/arch-compare/report.json`.

| arm | wall median | peak RSS median |
|---|---|---|
| compact (shared lock-free table, 9 B/slot) | 75.27 s | 9.082 GiB |
| CountEngine (partition + hashbrown local) | 17.95 s | 17.129 GiB |

CountEngine **4.19× faster**; compact **1.89× leaner**. compact reproduced the
prior 4M baseline (9.082 GiB) → methodology sound.

### 1b. CRR1936095 FULL (CountEngine median of 3; compact prior reference)
CountEngine binary sha256 `0f243b492354dcd5dab89e0e1f6396452d65dd24c441a2e9b6bb66940104217a`
(origin/dev counting core). k=31 canonical, threads=8, `--size 3000000000`,
systemd `MemoryMax=100G`, cold-cache evict of all 6 parts per repeat, GNU-time
maxrss + wall. Count validation PASS 3/3 (24,827,078,404 / 2,268,474,698). No OOM.
Report: `target/benchmarks/arch-crr/report.json`.

| | peak RSS | wall | vs jellyfish RSS | vs jellyfish wall |
|---|---|---|---|---|
| jellyfish 2.3.1 (reference, git d3f3b06) | 45.19 GiB | 901.34 s | — | — |
| compact (PR #16, git 488b0b2 reference) | 36.752 GiB | 1659.68 s | 0.813× ✓ | 1.841× (<3.04 ✓ / stretch≤1.0 ✗) |
| CountEngine (origin/dev, measured) | 69.063 GiB | 649.91 s | 1.528× ✗ | 0.721× ✓✓ |

CountEngine vs compact: **RSS 1.879×, wall 2.55× faster**.
CountEngine wall median 649.91 s [657.42, 649.91, 648.51]; RSS 69.063 GiB (3 repeats
near-identical). compact CRR is the prior measured median-of-3 reference (same
compact-table source as d58b325; new compact binary reproduced the 4M baseline).

## 2. BENCH-02 acceptance (CRR_VERDICT.md §5) and the decision fact
BENCH-02 requires BOTH:
1. end-to-end peak RSS ≤ jellyfish 45.19 GiB (needs prefix-bucketed write);
2. wall ratio < 3.04 (hard gate), stretch ≤ 1.0 (stretch goal).

- **compact**: ① ✓ (36.752) + ② hard gate ✓ (1.841<3.04), stretch ✗ (1.841>1.0).
- **CountEngine**: ① ✗ (69.063, fundamental hashbrown memory) + ② ✓✓ (0.721).
- **Only compact meets the RSS milestone; only CountEngine meets wall stretch.
  Neither pure architecture closes BENCH-02 alone.** CountEngine's hashbrown
  storage cannot reach RSS≤45.19 at CRR scale.

## 3. Decision (user option 1): hybrid route
Combine compact's memory-efficient storage (9 B/slot: packed `(raw<<32)|count`
u64 word + 1 B reprobe sidecar) with CountEngine's partition / per-worker
exclusive ownership (no shared table, no per-window atomic → no contention).
Goal: RSS ≤ 45.19 GiB AND wall stretch ≤ 1.0 → close BENCH-02 fully.

### Key enabler
`LocalKmerCounts::increment(&mut self, …)` is **single-writer** (each partition
table owned by exactly one worker). The compact table's lock-free atomics
(AcqRel CAS-from-0, Release sidecar publish) were only needed because it was
SHARED. In a single-writer partition the storage can be **plain u64 word + plain
u8 sidecar (no atomics)** — same 9 B/slot, simpler and faster.

### HARD CONSTRAINT found in compact.rs (corrects the earlier pow2 analysis)
The compact packed-word layout stores `raw = key >> lsize` in the HIGH 32 bits of
the word, so it requires `raw_bits = 2k - lsize ≤ 32`, i.e. **`lsize ≥ 2k - 32`**
(enforced by `CompactError::CapacityFloor`). For **k=31 ⇒ lsize ≥ 30 ⇒ each compact
table needs ≥ 2^30 slots = 9.66 GiB**. A 2^26-slot partition (lsize=26 < 30)
**cannot be constructed for k=31** (CapacityFloor error).

**Therefore partitioned-compact (CountEngine-style P≥workers) is INFEASIBLE for
the RSS milestone at k=31 / 8 threads:** P ≥ 8 tables × 2^30 × 9 B ≥ **77 GiB >
45.19**. The earlier "64×2^26 = 2^32 = 36 GiB" claim was WRONG — it ignored the
lsize floor (2^26 has lsize=26 < 30). **The 9 B/slot memory-optimal packed word and
free partitioning are mutually exclusive for k=31.** Any partitionable compact
storage must widen the word to hold the full key (≥12 B/slot → ≥48 GiB at 2^32),
which also misses RSS≤45.19.

### Viable hybrid (revised): single shared compact table + local batched merge
Keep ONE shared compact table (lsize=32, 2^32 slots, **36 GiB**, memory ✓) and add
per-worker local accumulation that periodically flushes into the shared table
(the PAR-02 local-merge idea already present in origin/dev `local.rs`
`KmerCounter::merge_local_counts`/`reduce_local_counts`), with total/unique
accumulated locally and reduced once. This cuts per-window shared-atomic
contention WITHOUT partitioning the compact table. **Memory projection ≈36 GiB
(✓ RSS); wall gain is UNCERTAIN** (the compact CAS still runs on flush; counting
~1366 s may not drop below the 901 s stretch). **Must spike + measure; no claim
of success until CRR confirms RSS≤45.19 AND wall stretch≤1.0.**

## 4. Spike result — NEGATIVE (hybrid-A is slower than compact)
Implemented on `feat/hybrid-spike` (omp job 20261223-000902-omp-d1be): new
`src/hash/coalesce.rs` (per-worker thread-local hashbrown buffer + registry +
generation), `KmerCounter::{uses_coalesced_counting, increment_no_total_coalesced,
flush_coalesced_buffers, flush_buffer}`, CLI hot path + per-file final flush.
compact.rs core UNCHANGED (sha256 766f7513… verified). Correctness gates green:
**39 binaries / 643 passed / 0 failed / 3 ignored**, clippy 0, fmt clean; 4
coalesce tests pass (oracle match, multithread==single, overflow fail-loud, spill).

Fair 4M slice (median of 3, cold-cache, systemd MemoryMax=100G, GNU-time maxrss;
count_all_pass=True 479271168/261863892; binary sha256 88c6034a…):
- hybrid **wall 148.73 s** [148.54, 148.73, 148.82] / **RSS 9.359 GiB**.
- vs compact: RSS **1.030×**, wall **1.976× (2× SLOWER)**.
- vs CountEngine: RSS 0.546×, wall **8.286× slower**.
Report: `target/benchmarks/arch-hybrid/report.json`.

**Root cause (design, not a bug):** the compact CAS is already cheap. The local
buffer adds a per-window Mutex lock + TLS lookup + hashbrown entry, and the flush
STILL runs the shared compact CAS. Work accounting: hybrid ≈ 479M hashbrown entries
+ 261M flush CAS vs compact ≈ 479M CAS — the hybrid does MORE work; the coalescing
CAS saving (479M→261M) is smaller than the added local-buffer overhead. CountEngine
is fast because it has NO shared table at all (pure partition-local ownership); a
hybrid that keeps the shared compact CAS cannot match it.

## 5. Fundamental trade-off conclusion
- Partitioned-compact is INFEASIBLE (lsize ≥ 2k−32 floor; k=31 needs ≥2^30/table).
- Single-shared-compact + local batching is SLOWER than compact (measured above).
- **No hybrid of these storage layouts wins BOTH RSS and wall.** The memory-optimal
  9 B/slot packed word and contention-free partitioning are mutually exclusive at
  k=31. compact wins RSS (0.813× jellyfish) but misses wall stretch (1.841×, passes
  the <3.04 hard gate); CountEngine wins wall stretch (0.721×) but misses RSS
  (1.528×). BENCH-02's dual constraint cannot be closed by either pure architecture
  nor by the tried hybrid.

## 6. Revised decision options (hybrid route exhausted)
1. Land compact (PR #16) for the RSS milestone (RSS≤45.19 + wall<3.04 hard gate;
   stretch≤1.0 aspirational miss). CountEngine stays the mainline speed path.
2. Adopt CountEngine mainline; relax/redefine the BENCH-02 RSS milestone.
3. Dual selectable backend `--engine compact|countengine` (memory vs speed).
4. Redefine BENCH-02 to acknowledge the dual constraint is not jointly satisfiable.

## 6b. CHOSEN — option 3 dual backend: DELIVERED + VERIFIED (feat/dual-engine)
User selected option 3. Implemented surgically on `feat/dual-engine` (base
origin/dev 146c50e, CountEngine mainline), omp job 20261223-004138-omp-ebd9:
- Added `src/hash/compact.rs` (CompactTable, verbatim from dev-phase5; one MSRV
  fix as_chunks→chunks_exact for Rust 1.82, behavior identical).
- Added `src/hash/compact_counter.rs` (dev-phase5 compact KmerCounter renamed
  CompactKmerCounter/CompactCounterTable/… to avoid the name clash; all methods
  + tests intact). origin/dev `src/hash/table.rs` UNCHANGED (sha256 87584f84…).
- Added `src/cli/commands/count_compact.rs::execute_count_compact` (rayon
  CHUNK_SIZE=4096 + CompactKmerCounter + prefix-bucketed write via for_each_entry).
- `--engine {countengine,compact}` flag (clap ValueEnum, default countengine) on
  Commands::Count; execute_count dispatches Compact→count_compact, else the
  UNCHANGED CountEngine body. Added RollingKmerEncoder to encoding.rs (additive).
- `tests/dual_engine_tests.rs`: parity (text counts vs independent reference +
  each other; binary BYTE-IDENTICAL countengine==compact==default; k=10/21/33).

Gates (re-run by Hermes, authoritative): **33 binaries / 536 passed / 0 failed /
4 ignored**, clippy -D warnings 0, fmt clean; both dual_engine parity tests pass.

Fair 4M slice (one binary, both modes, median of 3, cold-cache, systemd 100G,
GNU-time maxrss; count_all_pass=True 479271168/261863892 for BOTH):
- countengine: wall **18.82 s** / RSS **17.128 GiB** (vs standalone ref RSS 1.000×,
  wall 1.048× — within noise).
- compact: wall **74.94 s** / RSS **9.0829 GiB** (vs standalone ref RSS 1.000×,
  wall 0.996×).
- compact vs countengine: RSS **0.530×** (half the memory), wall 3.982×.
Report: `target/benchmarks/arch-dual/report.json`. Both advantages preserved in
the integrated binary; CountEngine default behavior byte-identical to before.

## 7. Plan (original, superseded by the negative spike)
1. Design: resolve the pow2-waste risk; choose partitioned-compact vs
   shared-compact+local-batch. Write design note.
2. Spike: implement the chosen local storage; measure 4M slice (RSS + wall) vs
   compact (9.082 GiB / 75.27 s) and CountEngine (17.129 GiB / 17.95 s).
3. If the spike preserves memory AND speed: full implementation + full test
   suite + golden + count validation.
4. CRR measurement (median of 3, cold-cache, MemoryMax=100G, GNU-time maxrss):
   verify RSS ≤ 45.19 GiB AND wall stretch ≤ 1.0. Honest verdict; no fabrication.

## 5. Constraints
- Pure Rust only (D-05): no C/C++ FFI, no jellyfish bind/link/compile.
- No new concurrent-map deps (05-V10 forbidden alternation).
- Count truth pinned: 24,827,078,404 / 2,268,474,698 (CRR); 479,271,168 /
  261,863,892 (4M slice).
- Fair CRR jellyfish verdict remains USER-SCHEDULED (D-04); this comparison is
  architecture evidence, not the milestone verdict.