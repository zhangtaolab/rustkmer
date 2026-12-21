# rustkmer

## What This Is

rustkmer is a high-performance k-mer counting and querying toolkit written in Rust. It ships through two independent entry points that share a single core library: a CLI binary (`rustkmer`, via clap) and a Python extension module (`pyrustkmer`, via PyO3). Both surfaces read and write the same custom binary `.rkdb` format. It targets bioinformaticians who need to count, query, and merge k-mers at genome scale — either from the command line in pipelines or from Python notebooks/scripts.

## Core Value

Count, query, and merge k-mers at genome scale within practical memory — fast and lean enough to compete with best-in-class tools (KMC / Jellyfish class), from both the CLI and Python.

## Requirements

### Validated

<!-- Shipped and relied upon. Inferred from existing code (see .planning/codebase/). -->

- ✓ CLI: `count`, `query`, `stats`, `dump`, `merge`, `fuzzy-query`, `fuzzy-query-batch`, `prefix-query` — existing
- ✓ Python bindings `pyrustkmer` (PyO3): `PyDatabase`, `PyCounter`, `PyFuzzyQuery`, `PyPrefixQuery`, `PyFormatter` — existing
- ✓ Custom binary `.rkdb` format (magic `RKDB`, version 2; 42-byte header + 20-byte entries) — existing
- ✓ Memory-mapped reads and streaming / prefix-cache external-sort merge for large databases — existing
- ✓ `u128` k-mer encoding (k ≤ 64), canonicalization (`min(kmer, revcomp)`) — existing
- ✓ Fuzzy matching (wildcard expansion + Hamming-distance mutation) and sorted-prefix lookup — existing
- ✓ Reproducible benchmark harness (`scripts/bench/`) measuring count + merge wall-clock AND peak RSS, real-data MD5 integrity + exact conservation, graceful degradation (slice/synthetic), and a real CI regression gate (`performance-regression.yml`) — Phase 4 (BENCH-01/03/04)
- ✓ Jellyfish2 fair-comparison methodology (`scripts/bench/PROTOCOL.md`) + availability-detecting compare harness with a structural verdict guard — Phase 4 (BENCH-02 methodology). The CRR1936095 human-scale verdict is now **MEASURED on this host = `slower`** (rustkmer 3.0352× slower, 1.879× peak RSS vs jellyfish 2.3.1); the match/beat criterion is NOT met → BENCH-02 stays open.

### Active

<!-- Current milestone: performance. Hypotheses until shipped and benchmarked. -->

- [ ] Counting at human-genome scale is competitive with a reference tool (KMC / Jellyfish) in speed and/or memory — **MEASURED vs Jellyfish2 on CRR1936095 R1: NOT competitive (verdict `slower`, 3.0352× wall, 1.879× peak RSS); counting-throughput optimization needed**
- [ ] Merging at human-genome scale is competitive with a reference tool in speed and/or memory
- [ ] Both the CLI and `pyrustkmer` deliver the gains (single Rust core; neither surface regresses)
- [ ] A reproducible benchmark harness on real human-scale Illumina WGS data (CRR1936095) — supplemented by synthetic inputs where needed — guards against regressions (CI)
- [ ] Memory footprint is bounded so human-scale count/merge runs within practical RAM

### Out of Scope

<!-- Explicit boundaries for this round. -->

- New user-facing features / new commands — this round is performance, not feature expansion; would dilute focus
- Rewriting the `.rkdb` format from scratch — format stays compatible; a bump is a surfaced decision only if a specific win demands it
- Non-performance tech debt as the milestone's spine (committed backup files, dead PyO3 modules, orphaned `merge_tests.rs`, god-module splits that don't touch hot paths) — tracked in `.planning/codebase/CONCERNS.md`, cleaned opportunistically when the relevant code is touched, not pursued for its own sake this round
- UI / visualization — N/A (CLI + library)
- Query / prefix-query / fuzzy-query micro-optimization — the user's stated bottleneck is counting and merging, not lookups

## Context

**Current state (v0.5.0, brownfield).** The codebase is fully mapped under `.planning/codebase/` (STACK, ARCHITECTURE, CONCERNS, STRUCTURE, CONVENTIONS, TESTING, INTEGRATIONS). This milestone builds on that baseline.

**Counting — the primary lever.** Phase 2 (Parallel Counting) shipped: the counter is now `dashmap::DashMap<u128, u32>` (sharded, atomic per-key increments — no global write lock) and the per-record loop runs multi-core via rayon chunked `par_iter`, with thread count configurable through `--threads` / `RUSTKMER_THREADS` (default = all cores; precedence `--threads` > `RUSTKMER_THREADS` > `RAYON_NUM_THREADS` > num_cpus) and the GIL released in `pyrustkmer.PyCounter` via `py.detach`. The hardcoded `num_threads = 1` and `parking_lot::RwLock<HashMap>` contention are gone; both the CLI and Python inherit the speedup through the shared core, and a `--threads 1`-vs-`N` differential test proves counts stay identical to the sequential path (PCOUNT-04). What remains is **denser storage** — `u128` still doubles memory for the common k ≤ 32 case that fits in `u64`, so a human genome (~3 Gbp → ~2.5–3 B distinct k-mers for typical k) still demands ~100 GB+ of RAM today. u64 packing for k ≤ 32 lands in Phase 3; a minimizer/signature-partitioned or counting-quotient-filter structure (à la KMC) is v2.

**Merging — the secondary lever.** `merge_databases_inmemory` (`src/database/format.rs`) loads every k-mer of every input into one hashmap, defeating the streaming/external-sort machinery (`src/database/streaming_merge.rs`, `src/database/prefix_cache_merge.rs`) that already exists alongside it. There is no memory-budget admission control before allocation, so a large merge OOMs the process. Routing merge through the streaming path by default and adding admission control is a clear, largely algorithmic win.

**Reference comparators.** KMC (disk-backed, memory-efficient, minimizer-partitioned) and Jellyfish (in-memory, fast, lock-free counters) are the standard human-scale k-mer tools. Pinning which to compete against (or both) determines whether the milestone optimizes for memory efficiency or raw speed.

**Existing perf infrastructure.** `criterion` benchmarks exist (the `python_cli_comparison` bench is currently commented out in `Cargo.toml`); `.github/workflows/performance-regression.yml` is present. **Phase 1 (Foundation & Quality) shipped `.github/workflows/ci.yml`** — a merge gate running `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, and the `maturin` wheel build on every PR (ubuntu + macOS matrix). Library code now emits through the `log` facade (no direct `println!`/`eprintln!`/`dbg!` outside `src/cli/`), the `.rkdb` write logic is consolidated to a single source of truth in `format.rs`, and user-facing library strings are English-only (CJK denied by a `syn`-based test). **Phase 2 (Parallel Counting) shipped** `dashmap`-backed sharded counting + rayon per-record parallelism + the `--threads`/`RUSTKMER_THREADS`/GIL-release plumbing, with a `--threads 1`-vs-`N` commutativity differential proving parallel counts == sequential counts (PCOUNT-04). The merge path still has untested error/cleanup branches (see CONCERNS.md) that become higher-risk once it is the default — these belong to Phase 3.

**Shared core.** Both entry points depend on the same `rustkmer` library crate; the PyO3 crate (`pyo3/`) wraps `rustkmer::hash`, `rustkmer::io`, `rustkmer::kmer`, `rustkmer::database`. Core-layer wins flow to both surfaces automatically.

**Phase 3 (Memory Safety) + Phase 4 (Benchmark & Validation) shipped (2026-12-20/21).** Merge now defaults to the bounded streaming/external-sort path with memory-budget admission control + RAII shard cleanup (MERGE-01..04); dense `u64` storage for k ≤ 32 halves counting memory transparently (DENSE-01..03); pyo3 refreshed to 0.30.1. Phase 4 delivered the reproducible benchmark harness (`scripts/bench/`: count+merge wall-clock + peak RSS, real-data MD5 integrity + exact conservation, slice/synthetic degradation), the Jellyfish2 fair-comparison methodology + availability-detecting compare harness with a structural verdict guard, and a **real** CI performance-regression gate (skip guards removed). Verified: UAT 10/10 pass, SECURITY 9/9 CLOSED, full suite 598/0/3. **The CRR1936095 human-scale verdict (BENCH-02/SC2) is now MEASURED on this Linux host = `slower`** — jellyfish 2.3.1 installed user-level + CRR1936095 read-1 (6 split parts) available locally; rustkmer wall median 2735.79 s / peak RSS 84.9 GiB vs jellyfish 901.34 s / 45.2 GiB (wall ratio 3.0352, RSS ratio 1.879), count_validation pass (24827078404 total / 2268474698 unique agree both tools), decoded_set_equality deferred WR-04. The match/beat criterion is NOT met → BENCH-02 stays open (counting-throughput optimization candidate). The yeast methodology_validation win (1.33× at 36.8M distinct) does not generalize to human scale. Real-scale yeast (SRR3265401) merge peak RSS is an observation (≈8× the count peak), not a gate.

**Benchmark dataset (real, human-scale).** Real Illumina WGS data is available locally on the Linux host at `/home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/`: `CRR1936095` is a GSA-human human WGS sample, NovaSeq 150 bp paired-end; read 1 is present as six split parts (`part_001`..`part_006`, ~15.6 GiB gzipped / ~71.1 GiB decompressed total; valid standard gzip, MD5-verified via an integrity-backed allowlist). Read 2 (R2) is absent on this host, so the milestone run is single-end R1-only coverage (not full paired-end). This sits outside the repo and is **not** committed — the benchmark harness references the path and degrades gracefully to smaller slices / synthetic inputs on machines without the data. Use it as the primary performance target; synthetic inputs fill in for CI matrix and edge cases.

## Constraints

- **Tech stack**: Rust 1.80+ stable, PyO3 0.27.2, existing dependency set (rayon, memmap2, hashbrown, bio, byteorder, parking_lot, flate2/bzip2/xz2) — work within the established stack rather than introducing a new persistence engine
- **Compatibility**: preserve the `.rkdb` v2 on-disk format and the public CLI / Python APIs unless a specific perf win justifies a breaking change — and then only after surfacing the tradeoff explicitly
- **Dual surface**: changes must benefit (or at least not regress) both the CLI and `pyrustkmer`; the shared core is the delivery vehicle
- **Memory**: human-genome-scale count/merge must fit within practical RAM; the concrete ceiling is set when the reference tool is pinned
- **Benchmark**: real human-scale Illumina WGS data (CRR1936095, 150 bp PE, ~15.6 GiB gzipped r1 across six split parts; R2 absent on this host → R1-only coverage) is available locally and is the primary target; the harness must be reproducible, run in CI as a regression gate, and degrade to slices/synthetic inputs where the full dataset is absent
- **MSRV / Python policy inconsistency**: CLAUDE.md says Python 3.10+, `pyo3/pyproject.toml` says `>=3.11`, no enforced Rust MSRV — not blocking, but to be normalized as part of hardening

## Key Decisions

<!-- Decisions that constrain future work. -->

| Decision | Rationale | Outcome |
|----------|-----------|---------|
| Performance (not features, not broad tech debt) is this milestone's focus | Counting + merging at human scale is memory-bound; the user wants competitiveness with reference tools | — Pending |
| Both CLI and Python are first-class surfaces | A single Rust core serves both; core-layer wins flow to both, and the user serves both audiences equally | — Pending |
| Breaking format/API changes are deferred to the point of decision | User prefers to preserve compatibility and weigh tradeoffs only when a concrete change demands it | — Pending |
| Reference comparator (KMC vs Jellyfish vs both) is pinned during requirements | Choice determines whether to optimize for memory-efficiency or raw speed, shaping the whole roadmap | ✓ Jellyfish2 v2.3.1 pinned (Phase 4); KMC3 deferred to v2 (BENCH-V2-01) |
| CRR1936095 human-scale verdict measured on this host (D-01 resolved) | jellyfish 2.3.1 installed user-level + CRR1936095 read-1 (6 split parts) available locally; fair methodology + harness + structural verdict guard delivered in Phase 4; verdict MEASURED = `slower` (rustkmer 3.0352× wall, 1.879× peak RSS vs jellyfish); match/beat criterion NOT met | ◆ Measured slower — BENCH-02 stays open (counting-throughput optimization candidate); report `target/benchmarks/jellyfish-compare-crr/` |
| CI performance gate made real (D-08) | the prior performance-regression.yml all-skipped on every PR; removed skip guards + wired the harness + gate (>10% wall-clock regression fails; peak RSS observation-not-gate) | ✓ Shipped (Phase 4); local rehearsal rc 0, live GitHub run waived by user |

## Evolution

This document evolves at phase transitions and milestone boundaries.

**After each phase transition** (via `/gsd-transition`):
1. Requirements invalidated? → Move to Out of Scope with reason
2. Requirements validated? → Move to Validated with phase reference
3. New requirements emerged? → Add to Active
4. Decisions to log? → Add to Key Decisions
5. "What This Is" still accurate? → Update if drifted

**After each milestone** (via `/gsd-complete-milestone`):
1. Full review of all sections
2. Core Value check — still the right priority?
3. Audit Out of Scope — reasons still valid?
4. Update Context with current state

---
*Last updated: 2026-12-21 after Phase 4 (Benchmark & Validation) completion — executable scope verified (UAT 10/10 pass); CRR1936095 match/beat verdict deferred D-01*
