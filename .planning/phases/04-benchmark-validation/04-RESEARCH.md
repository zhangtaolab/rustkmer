# Phase 4: Benchmark & Validation - Research

**Researched:** 2026-12-21
**Domain:** Reproducible performance benchmarking (wall-clock + peak RSS) of a Rust k-mer counter CLI, CI regression gating, and fair-methodology comparison against Jellyfish2 on human-scale Illumina WGS data.
**Confidence:** HIGH (harness/measurement/CI — verified locally and against official docs); MEDIUM (full CRR1936095 + Jellyfish2 verdict — deferred, data/tool absent on this host).

## User Constraints (from CONTEXT.md)

> Copied verbatim from `.planning/phases/04-benchmark-validation/04-CONTEXT.md`. These are locked unless the user overrides them. The CONTEXT assumption banner records that the discuss-phase clarification timed out unanswered, so these are conservative defaults — downstream agents treat them as locked. [VERIFIED: .planning/phases/04-benchmark-validation/04-CONTEXT.md:6]

### Locked Decisions

- **D-01:** BENCH-02 strategy — build the harness and **lock the fair-comparison protocol now**; CI runs on synthetic/slice input (BENCH-04). The **full CRR1936095 + Jellyfish2 comparison executes on a data-equipped machine per the documented protocol**; do NOT download the 5.2 GB dataset or build Jellyfish2 on this machine as part of the phase. The protocol + a runnable comparison script (that detects data/tool availability and degrades gracefully) are the deliverables; the actual full-dataset verdict is recorded when run elsewhere. — **Reversibility:** reversible — protocol/script are local artifacts; acquiring data later is additive.
- **D-02:** Harness technology — a **custom end-to-end harness** that wraps the rustkmer CLI (`count`, `merge`) and measures **wall-clock + peak RSS via `/usr/bin/time -v`** (present on this host), emitting a **JSON + Markdown report**. criterion 0.5 (already a dev-dep, Cargo.toml:101) MAY be used for optional in-process micro-benches, but the end-to-end CLI harness is primary because it captures peak memory and the real CLI path. — **Reversibility:** reversible — harness is additive tooling.
- **D-03:** Fair-comparison settings — **k=31**, **canonicalization ON**, **matched thread count** between rustkmer and Jellyfish2, **cold cache** (fresh process / drop caches between runs), **decompression counted** in the timed region (CRR1936095 is compressed FASTQ), and **matched input format/settings** (same input files, same k, same canonical mode, same threads). Document the exact command lines for both tools so the comparison is reproducible and fair. — **Reversibility:** reversible — methodology parameters are config.
- **D-04:** CI gate form — **synthetic/slice input + relative regression threshold** (fail only when a metric regresses beyond a threshold relative to a stored baseline), so CI runs without the full dataset. Baseline storage + threshold value are Claude's discretion (suggest ~10% wall-clock, consistent with the scaffold's existing `--threshold 0.10`). Peak-memory regression should also be reportable. The gate must be deterministic enough for CI (fixed seed synthetic data, controlled thread count).
- **D-05:** Jellyfish2 acquisition is a **documented protocol** (build from source, github.com/gmarcais/Jellyfish, pin a version/commit, record `jellyfish --version`), not a phase task on this host. The comparison script must detect absence and skip-with-notice (BENCH-04).
- **D-06:** CRR1936095 (the BENCH-02 milestone human-scale dataset) is NOT present; its acquisition remains a **documented protocol** (ENA/SRA source, ~5.2 GB, record checksum + decompressed size), deferred to a data-equipped machine. Provide a slice/synthetic fallback for CI.
- **D-07:** Peak-memory measurement (BENCH-03) — `/usr/bin/time -v` maximum resident set size for end-to-end CLI runs; reuse the **`/proc/self/status` VmHWM sampling pattern** already proven in `tests/merge_bounded_memory_tests.rs` / `tests/dense_memory_tests.rs` for in-process measurement. Report peak memory **alongside** wall-clock for every benchmark. **Explicitly measure the CLI end-to-end merge peak** (the Phase 3 deferred item: `src/cli/commands/merge.rs` materializes inputs in validation loops before the bounded merge — ~2x largest input); this is the BENCH-03 end-to-end observation Phase 4 owes.
- **D-08:** The existing `.github/workflows/performance-regression.yml` is **non-functional scaffolding** — every step is an `if <script> exists … else skip` guard, and all four referenced scripts (`check_performance_regression.py`, `memory_profiling_test.py`, `analyze_performance_trends.py`, `generate_performance_report.py`) are MISSING; the `python_cli_comparison` criterion bench is commented out (Cargo.toml:130-131) and there is no `benches/` dir. Phase 4 must **make the regression gate real**: implement the harness + the regression-check script (relative threshold) and wire the workflow to actually run them (or replace the scaffold with a functional workflow). Do not leave all-skip guards as the deliverable.
- **D-09 (user-provided local data):** A **real local dataset IS available** and the user authorized its use: `data/SRR3265401/input/SRR3265401_1.fastq.gz` + `SRR3265401_2.fastq.gz` (Saccharomyces cerevisiae, paired-end). Use the **clean published files only** — the `.part* / .tail* / .assembling / .attempt / .prefix` siblings are bad download fragments and MUST NOT be used. Verified: R1 421,392,234 B MD5 `184b0c1a30be5270561a1e35ddb3088b`; R2 419,670,791 B MD5 `1b505170772b66c6bca6b774734ca069`; 13,075,986 reads / 1,278,223,010 bases / 885,923,194 valid k-mer windows / 36,843,075 distinct k-mers at k=31. The harness benchmarks **counting + merge wall-clock + peak memory on this real data** (BENCH-01/03), using the documented settings k=31, canonical, 8 threads (see REPORT). **Caveat:** SRR3265401 is yeast (~12 Mb genome), NOT the human-scale CRR1936095 — it validates the harness/methodology and gives real-data measurements, but does NOT by itself satisfy the BENCH-02 milestone SC (which names CRR1936095). The data dir is gitignored (`.gitignore:237` `/data/SRR3265401/`): reference it by path, never commit it; CI uses a small slice or synthetic input (BENCH-04). The fair-comparison script MAY exercise its methodology on SRR3265401 when Jellyfish2 is present, while the official CRR1936095 verdict stays deferred (D-01).

> **Provenance correction (researcher note):** D-06 says "ENA/SRA source" for CRR1936095. The `CRR` prefix is a **GSA** (Genome Sequence Archive, NGDC/CNCB) run accession, and PROJECT.md identifies CRR1936095 specifically as a **GSA-human** human WGS sample (controlled access), not an open ENA/SRA run. The acquisition protocol below reflects GSA-human, with the user's existing Mac copy as the primary route. [VERIFIED: .planning/PROJECT.md:58] [CITED: ngdc.cncb.ac.cn/gsa]

### Claude's Discretion

> Verbatim from CONTEXT.md: "Harness implementation language (bash/python/rust binary), report JSON schema details, exact threshold values, synthetic-data generator design (deterministic, representative k-mer spectrum), slice size, optional criterion micro-bench scope, and whether to repair vs replace `performance-regression.yml`. Researcher should verify Jellyfish2 CLI flags (`count -m -s -t -C` etc.) and fair-methodology best practices."

Researcher recommendations on these discretion items are in **Standard Stack**, **Architecture Patterns**, and **Recommendations for the Planner** below.

### Deferred Ideas (OUT OF SCOPE)

- **Full CRR1936095 + Jellyfish2 comparison execution** — runs on a data-equipped machine per the D-01/D-05/D-06 protocol; the actual match/beat verdict is recorded then (BENCH-02 milestone SC). This phase delivers the harness + protocol + graceful CI, not the 5.2 GB download.
- **KMC3 comparison** (BENCH-V2-01) — v2 requirement, out of this milestone.
- **Minimizer/partitioned bounded counting** (MINIM-01…03) — v2.
- **Configurable counter width / saturation promotion** (SAT-01/02) — v2.

## Phase Requirements

| ID | Description (from REQUIREMENTS.md) | Research Support |
|----|-------------|------------------|
| BENCH-01 | A reproducible benchmark harness measures counting and merge wall-clock time and peak memory, runnable in CI as a regression gate | Architecture Patterns (end-to-end harness), Code Examples (GNU time `-f`), CI regression gate design; verified local probes |
| BENCH-02 | rustkmer matches or beats Jellyfish2 on counting speed on CRR1936095 under fair methodology (cold cache, decompression counted, matched k/canonicalization/input) | Jellyfish2 Fair-Comparison Methodology + Acquisition Protocol; deferred execution per D-01 |
| BENCH-03 | The benchmark reports peak memory alongside wall-clock, so memory wins (not just speed) are visible | Peak-Memory Measurement section; `/usr/bin/time -v` max RSS + VmHWM/VmRSS; CLI end-to-end merge peak (Phase 3 deferred) |
| BENCH-04 | The harness degrades gracefully to a slice or synthetic input on machines without the full CRR1936095 dataset, so CI can still run | Graceful-degradation pattern; deterministic synthetic fixtures; availability detection |

[VERIFIED: .planning/REQUIREMENTS.md:33-36]

## Summary

Phase 4 is a **measurement-and-gating** phase, not an algorithm phase. The deliverable is a reproducible end-to-end benchmark harness that wraps the existing `rustkmer count` / `rustkmer merge` CLI, captures **wall-clock and peak RSS together** via GNU `/usr/bin/time`, emits a machine-readable JSON report (for a CI regression check) plus a human-readable Markdown report, and **degrades gracefully** to deterministic synthetic/slice inputs when the full CRR1936095 dataset or Jellyfish2 is absent. The fair Jellyfish2 comparison is delivered as a **documented, runnable protocol** (exact command lines, cold-cache rules, matched settings, availability detection); the actual human-scale verdict is deferred to a data-equipped machine (D-01). The existing `performance-regression.yml` is non-functional scaffolding (all-skip guards, four missing Python scripts, a commented-out criterion bench, no `benches/`) and must be made real (D-08).

Every load-bearing measurement claim was verified on this host: GNU time is present and its `-f '%e %M %x'` format yields parseable elapsed-seconds / max-RSS-KB / exit-status; a real synthetic gzip count measured 0.04 s / 16,792 KB peak; merging two `.rkdb` inputs measured 0.04 s / 38,080 KB peak (higher than counting, consistent with the Phase 3 deferred materialization); and `rustkmer stats --format json` exposes `total_kmers` (observations) and `unique_kmers` (distinct) for apples-to-apples validation against Jellyfish `stats`. Jellyfish2's CLI, canonical semantics, compressed-input handling, `stats`/`mem`/`histo`/`dump` subcommands, and the v2.3.1 release pin were confirmed against the official manual and GitHub API. The real local yeast dataset (SRR3265401) is present and MD5-verified, but is **not** human-scale and cannot satisfy BENCH-02 by itself.

**Primary recommendation:** Build a **Python 3 end-to-end harness** (`scripts/bench/`) that shells out to `/usr/bin/time -f` around release-built `rustkmer count`/`merge`, writes a versioned JSON report + Markdown summary, gates CI on a **relative ~10% wall-clock regression vs a committed synthetic baseline** (peak-memory regression reported, optionally gated), and ships a separate `compare_jellyfish.py` that detects data/tool availability and skips-with-notice. Lead with **one tracer slice** (synthetic count → JSON → regression check) verified end-to-end before expanding to merge, real data, and the Jellyfish protocol.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Wall-clock + peak-RSS capture | External measurement (`/usr/bin/time` wrapping the CLI process) | In-process `/proc/self/status` for micro-benches | End-to-end CLI peak (incl. merge materialization) is only observable from outside the process; `time` reads the kernel `ru_maxrss` of the child + waited descendants |
| Counting benchmark | CLI `count` (release binary) | criterion micro-bench (optional) | The real CLI path includes decompression, thread setup, sorting, and `.rkdb` write — what users actually run |
| Merge benchmark | CLI `merge` (release binary, ≥2 `.rkdb` inputs) | library `merge_databases_to_path` (bounded core) | CLI end-to-end peak ≠ bounded-core peak; BENCH-03 owes the CLI observation |
| Report serialization | Harness (JSON + Markdown) | — | JSON for CI machine check; Markdown for human peak-memory-alongside-wall-clock reporting |
| CI regression gate | `performance-regression.yml` + `check_performance_regression.py` | `ci.yml` (unchanged correctness gate) | Perf gate is additive; must not break the fmt/clippy/test/wheel merge gate |
| Fair Jellyfish2 comparison | `compare_jellyfish.py` (availability-detecting) | documented protocol | Deferred execution; script runs only where data + tool exist |
| Synthetic/slice fixtures | Deterministic generator (fixed seed) | real-data slice (optional) | CI must run without the 5.2 GB dataset; fixed seed + controlled threads for determinism |

## Standard Stack

### Core

| Library / Tool | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| GNU `/usr/bin/time` | present (GNU Time; version string reports "UNKNOWN" on this host) | End-to-end wall-clock (`%e`) + peak RSS KB (`%M`) + exit (`%x`) | D-02 mandated; reads kernel `ru_maxrss`, captures the whole CLI process incl. merge materialization; `-f` gives parseable output [VERIFIED: local probe 2026-12-21] |
| Python 3 | 3.14.9 on this host; CI pins 3.11 (ci.yml) / 3.10 (scaffold) | Harness orchestration, JSON/Markdown report, regression check | Stdlib `subprocess`/`json`/`statistics` suffice; no new deps; matches existing scaffold's Python choice [VERIFIED: local probe; .github/workflows/ci.yml:111] |
| rustkmer release binary | 0.5.0 (`Cargo.toml:3`), built `cargo build --release` | The measured subject (`count`, `merge`, `stats`) | Release profile `lto=true, codegen-units=1, panic="abort"` — debug builds are not representative [VERIFIED: Cargo.toml:116-119] |
| Jellyfish2 | **v2.3.1** (tag `v2.3.1`, commit `005774a`, published 2023-12-07) | Reference comparator (deferred build) | Latest stable release; lock-free parallel counter; the milestone's named comparator [VERIFIED: api.github.com/repos/gmarcais/Jellyfish/releases/latest] |
| criterion | 0.5 (dev-dep, `html_reports`) | Optional in-process micro-benches | Already in tree; D-02 permits but does not require; end-to-end harness is primary [VERIFIED: Cargo.toml:101] |

### Supporting

| Library / Tool | Version | Purpose | When to Use |
|---------|---------|---------|-------------|
| `rand` / `rand_chacha` | 0.8 / 0.3 (dev-deps) | Deterministic synthetic FASTQ (fixed seed) | Already in tree; ChaCha8/12 seeded RNG gives reproducible k-mer spectra [VERIFIED: Cargo.toml:113-114] |
| `tests/common` helpers | in-tree | `create_test_database`, `create_overlapping_database`, `encode_test_kmer` for synthetic `.rkdb` merge inputs | Reuse for merge fixtures (≥2 `.rkdb`); `encode_test_kmer(value: u64, kmer_size: u8) -> u128` [VERIFIED: tests/common/mod.rs:21,42,92] |
| `taskset`, `nice` | present | Pin CPU affinity / priority for CI timing stability | Optional noise reduction on shared runners [VERIFIED: local probe] |
| `jq`, `bc` | present | Shell-side JSON inspection / arithmetic | Convenience; harness uses Python stdlib instead [VERIFIED: local probe] |
| `serde_json` | 1.0.145 (dep) | If a Rust harness bin is chosen instead of Python | Only if planner opts for a Rust harness; Python recommended to avoid touching the crate [VERIFIED: Cargo.toml:29] |

### Alternatives Considered

| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| Python harness | Rust `benches/` criterion harness | criterion gives statistical micro-bench rigor but **cannot capture end-to-end CLI peak RSS** (in-process only) and misses the real CLI path; D-02 makes end-to-end primary. Use criterion only as an optional supplement. |
| Python harness | Bash harness | Bash + `date +%s.%N` + `bc` (the existing `benchmark_prefix_vs_fuzzy.sh` pattern) measures wall-clock but **not peak memory**, and JSON handling is fragile. Python stdlib is cleaner for JSON+MD+regression math. |
| `/usr/bin/time -v` (verbose parse) | `/usr/bin/time -f '%e %M %x'` (format string) | `-f` emits exactly the three fields needed, trivially parseable; `-v` requires scraping "Maximum resident set size (kbytes)" and "Elapsed (wall clock) time (h:mm:ss…)" (mixed time formats). **Use `-f`.** Both verified working. |
| Replace `performance-regression.yml` | Repair it in place | Repair preserves the existing job names/PR-comment/issue-notify machinery; replacement is cleaner but loses scaffolding. **Recommend repair**: keep the workflow shell, replace the all-skip guards with real harness invocations. |

**Installation:** No new packages are installed by this phase on this host. The harness uses Python stdlib + GNU time + the release-built rustkmer binary. Jellyfish2 build is a **deferred documented protocol** (see Acquisition Protocol), not a phase install.

**Version verification:** rustkmer 0.5.0 / criterion 0.5 / rand 0.8 / rand_chacha 0.3 read directly from `Cargo.toml` this session. Jellyfish v2.3.1 confirmed via the official GitHub releases API (`tag_name: v2.3.1`, `published_at: 2023-12-07T04:29:52Z`, asset `jellyfish-2.3.1.tar.gz`, 1,151,250 bytes). Python 3.14.9 / cargo 1.99.0 / rustc 1.99.0 confirmed by local probe.

## Package Legitimacy Audit

> This phase installs **no new external packages** on this host. All recommended tooling is already in the dependency tree or is an OS binary. The Package Legitimacy Gate is therefore satisfied trivially; the table records the in-tree packages the harness relies on.

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| criterion | crates.io | mature (0.5 line) | high | github.com/bheisler/criterion.rs | OK (in-tree dev-dep) | Approved — already present, no install |
| rand / rand_chacha | crates.io | mature | high | github.com/rust-random/rand | OK (in-tree dev-deps) | Approved — already present, no install |
| Jellyfish2 | GitHub release (C++ autotools) | since 2011; v2.3.1 2023-12-07 | 10,341 tarball downloads | github.com/gmarcais/Jellyfish | OK (official, deferred) | Approved as comparator; build deferred per D-05 |

**Packages removed due to [SLOP] verdict:** none.
**Packages flagged as suspicious [SUS]:** none.

*No package was discovered via WebSearch and recommended for install; the Jellyfish2 comparator is the official upstream repo cited in the milestone requirements, pinned to a verified release.*

## Architecture Patterns

### System Architecture Diagram

```
                        ┌─────────────────────────────────────────────┐
                        │  bench harness (Python: scripts/bench/)      │
                        └─────────────────────────────────────────────┘
   input selection              │ run each workload N times
   ┌──────────────┐             ▼
   │ synthetic    │   ┌──────────────────────┐   wrap child process
   │ (fixed seed) │──▶│ /usr/bin/time -f      │──────────────────────────┐
   └──────────────┘   │ '%e %M %x'            │                          ▼
   ┌──────────────┐   └──────────────────────┘                ┌───────────────────┐
   │ real slice / │             │                             │ rustkmer (release)│
   │ SRR3265401   │─────────────┤                             │  count… / merge…  │
   └──────────────┘             │                             │  (decompress in-  │
   ┌──────────────┐             │                             │   process, sort,  │
   │ CRR1936095   │ (deferred)  │                             │   write .rkdb)    │
   └──────────────┘             ▼                             └───────────────────┘
                        ┌──────────────────────┐                          │
                        │ parse elapsed/RSS/exit│◀─────────────────────────┘
                        └──────────────────────┘
                                  │
                 ┌────────────────┴─────────────────┐
                 ▼                                   ▼
        ┌─────────────────┐                ┌──────────────────┐
        │ report.json     │                │ report.md         │
        │ (machine/CI)    │                │ (human: peak mem  │
        └─────────────────┘                │  beside wall-clock)│
                 │                         └──────────────────┘
                 ▼
        ┌─────────────────────────────┐      ┌──────────────────────────┐
        │ check_performance_regression│      │ compare_jellyfish.py      │
        │ vs committed baseline (~10%)│      │ detects data+tool;        │
        │ → CI pass/fail              │      │ skips-with-notice if absent│
        └─────────────────────────────┘      └──────────────────────────┘
```

### Recommended Project Structure

```
scripts/
└── bench/
    ├── run_bench.py            # end-to-end harness: workloads × repeats → JSON + MD
    ├── check_performance_regression.py   # relative-threshold gate vs baseline (D-08)
    ├── compare_jellyfish.py    # fair-comparison protocol; availability-detecting (D-01/05)
    ├── gen_synthetic.py        # deterministic FASTQ + .rkdb fixtures (fixed seed)
    ├── report.py               # JSON schema + Markdown rendering (shared)
    └── baselines/
        └── ci-synthetic.json   # committed CI baseline (small, deterministic)
benchmarks/                      # generated outputs (gitignored): report.json/md, raw time logs
```

> The four missing scaffold scripts (`check_performance_regression.py`, `memory_profiling_test.py`, `analyze_performance_trends.py`, `generate_performance_report.py`) are referenced at `scripts/` root by the workflow. **Recommendation:** implement `check_performance_regression.py` at the path the workflow expects (`scripts/check_performance_regression.py`) OR update the workflow to call `scripts/bench/…`. The other three (memory profiling / trend analysis / report generation) are optional scaffold extras — fold memory profiling into the harness (BENCH-03) and report generation into `report.py`; trend analysis is out of scope for the gate. Do **not** leave the all-skip guards (D-08). [VERIFIED: .github/workflows/performance-regression.yml:142,228,266,275]

### Pattern 1: End-to-end measurement with GNU time `-f`

**What:** Wrap each CLI invocation in `/usr/bin/time -f '%e %M %x'` and parse the three fields. `%e` = elapsed wall-clock seconds, `%M` = maximum resident set size in **KB**, `%x` = exit status.
**When to use:** Every counting and merge benchmark (BENCH-01/03). This is the primary measurement path.
**Example:**
```bash
# Source: local probe 2026-12-21 (verified working on this host)
/usr/bin/time -f 'elapsed_s=%e maxrss_kb=%M exit=%x' \
  target/release/rustkmer count -k 31 -C --threads 8 --size 100000000 \
  -i data/SRR3265401/input/SRR3265401_1.fastq.gz \
     data/SRR3265401/input/SRR3265401_2.fastq.gz \
  -o out.rkdb 2> time.log
# time.log last line → elapsed_s=… maxrss_kb=… exit=0
```
Verified probe output (synthetic gzip count, 2 threads): `elapsed_s=0.04 maxrss_kb=16792 exit=0`. [VERIFIED: local probe 2026-12-21]

**Pipeline aggregation (for Jellyfish via pipes):** GNU time reports the `ru_maxrss` of the timed child **plus its waited-for descendants**, so wrapping a whole pipeline captures the max across stages:
```bash
/usr/bin/time -f '%e %M %x' bash -c 'zcat reads.fq.gz | jellyfish count -m 31 -s 1G -t 8 -C /dev/fd/0 -o out.jf'
```
This counts decompression (the `zcat` stage) inside the timed region and aggregates RSS. [VERIFIED: local probe — `time -f … bash -c 'zcat … | wc -l'` aggregated child RSS; CITED: gmarcais.github.io/Jellyfish doc/Readme.md "How to read compressed files"]

### Pattern 2: JSON report schema (machine-readable, for CI)

**What:** A versioned, stable schema the regression check consumes. Peak memory sits beside wall-clock for every workload (BENCH-03).
**When to use:** Emitted by `run_bench.py`; consumed by `check_performance_regression.py`.
**Example schema:**
```json
{
  "schema_version": 1,
  "git_sha": "e92affb…",
  "build_profile": "release",
  "rustc_version": "1.99.0",
  "host": {"nproc": 20, "ram_gb": 121, "os": "Linux"},
  "threads": 8,
  "workloads": [
    {
      "name": "count.synthetic.k31.canonical",
      "input": "synthetic",
      "k": 31, "canonical": true, "sorted": true,
      "repeats": 5,
      "wall_clock_s": {"median": 0.04, "min": 0.03, "max": 0.05, "samples": [0.04, …]},
      "peak_rss_kb": {"median": 16792, "max": 16900, "samples": [16792, …]},
      "exit_status": 0,
      "output_validation": {"total_kmers": 280000, "unique_kmers": 140000}
    },
    {
      "name": "merge.synthetic.k31",
      "inputs": ["m1.rkdb", "m2.rkdb"],
      "wall_clock_s": {"median": 0.04, …},
      "peak_rss_kb": {"median": 38080, …},
      "exit_status": 0
    }
  ]
}
```
> Use the **median** of N repeats as the gate statistic (robust to CI noise), record min/max/samples for transparency. The schema fields above are a researcher recommendation (Claude's discretion); `total_kmers`/`unique_kmers` come from `rustkmer stats --format json` (verified). [VERIFIED: local probe — stats JSON]

### Pattern 3: Serialize memory measurements (reuse the SERIAL-mutex idea)

**What:** Peak RSS is process-global; concurrent benchmarks contaminate each other's peaks. The in-repo memory tests solve this with a binary-wide `SERIAL` mutex held for the whole measurement body.
**When to use:** Any in-process micro-bench (criterion) that reads `/proc/self/status`; for the end-to-end harness, **run workloads sequentially** (one CLI process at a time) — the same principle, achieved by serialization rather than a mutex.
**Example (in-repo pattern to reuse):**
```rust
// Source: tests/merge_bounded_memory_tests.rs:90 (verbatim)
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
// every #[test] takes SERIAL as its FIRST statement and holds it for the whole body
```
[VERIFIED: tests/merge_bounded_memory_tests.rs:52-58,90]

### Pattern 4: Deterministic synthetic fixtures (BENCH-04)

**What:** Fixed-seed synthetic FASTQ with a controlled, representative k-mer spectrum (a few dominant high-count k-mers + a long tail of error k-mers), plus per-mate `.rkdb` files for merge. Small enough to run in CI seconds, large enough to exercise the counting/merge paths.
**When to use:** CI gate input; fallback whenever real data is absent.
**Example:**
```python
# Source: researcher recommendation; RNG pattern matches in-tree rand_chacha dev-dep
import random, gzip
random.seed(42)                      # fixed seed → deterministic
# generate reads with a planted high-frequency k-mer spectrum + random error tail
# write syn_1.fq.gz / syn_2.fq.gz (R2 = reverse-complement of R1 for canonical overlap)
```
Verified probe: 2000 paired 100 bp reads (seed 42) → `total_kmers=280000`, `unique_kmers=140000` (canonical R1/R2 overlap doubles counts). [VERIFIED: local probe 2026-12-21]
For merge fixtures, reuse `tests/common::create_test_database(num_kmers, kmer_size, canonical, sorted)` / `create_overlapping_database` to emit ≥2 `.rkdb` inputs. [VERIFIED: tests/common/mod.rs:21,42]

### Pattern 5: Graceful degradation (BENCH-04)

**What:** Detect absence of the full dataset and/or Jellyfish2; skip-with-notice the affected workload while the synthetic benchmark still runs and gates CI.
**When to use:** `compare_jellyfish.py` and the real-data path of `run_bench.py`.
**Example:**
```python
import shutil, os, sys
jf = shutil.which("jellyfish")
data = os.path.exists("data/SRR3265401/input/SRR3265401_1.fastq.gz")
if jf is None:
    print("NOTICE: jellyfish not on PATH — skipping Jellyfish2 comparison (BENCH-04).", file=sys.stderr)
if not data:
    print("NOTICE: SRR3265401 absent — falling back to synthetic/slice (BENCH-04).", file=sys.stderr)
# synthetic workload ALWAYS runs and gates CI regardless
```
[VERIFIED: jellyfish ABSENT on this host; data PRESENT — local probe]

### Anti-Patterns to Avoid

- **All-skip guards as the deliverable:** the current workflow's `if [ -f script ]; then … else echo skipping; fi` pattern means CI never actually gates. D-08 forbids leaving this. Implement the scripts and remove the skip-else branches for the gate step.
- **Debug-build benchmarking:** `benchmark_prefix_vs_fuzzy.sh` uses `target/debug/rustkmer` (lines 101,172,188). Debug is not representative; the harness must `cargo build --release` first. [VERIFIED: scripts/benchmark_prefix_vs_fuzzy.sh:101,172,188]
- **In-process-only peak memory:** criterion/VmHWM inside the library cannot see the CLI's pre-merge materialization. BENCH-03 requires the **end-to-end CLI** peak via `time`.
- **Warm-cache timing:** re-running on a cached input file inflates apparent speed. Cold-cache protocol below.
- **Comparing `dump`/query output byte-for-byte:** Jellyfish dump is hash-ordered ("fairly pseudo-random"), rustkmer `.rkdb` is sorted by default — compare **decoded (k-mer, count) sets**, not file bytes. [CITED: doc/Readme.md dump section]

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Peak RSS of a CLI process | Custom `/proc` polling of a child PID | GNU `/usr/bin/time -f '%M'` | Kernel `ru_maxrss` is authoritative, captures waited descendants, zero race; polling a child can miss the peak |
| Wall-clock timing | `date +%s.%N` + `bc` shell math | `/usr/bin/time -f '%e'` | Monotonic, includes the whole process, parseable; shell `date` math is fragile (the existing script's approach) |
| In-process peak (micro-bench) | New sampling thread | Read `VmHWM` from `/proc/self/status` (or reuse the proven VmRSS-poll pattern) | VmHWM is the kernel high-water mark — one read, no polling needed; the in-repo VmRSS+500µs-poll pattern is proven if finer granularity is wanted |
| Statistical regression decision | Ad-hoc "is it slower?" | median-of-N + relative threshold vs committed baseline | Robust to CI noise; matches scaffold `--threshold 0.10` |
| Synthetic RNG | Custom LCG | `rand`/`rand_chacha` (in-tree) or Python `random.seed` | Reproducible, well-distributed; avoids biased k-mer spectra |
| Jellyfish hash-size sizing | Guessing `-s` | `jellyfish mem -m 31 --mem <budget>` / `-s <size>` | Official estimator; avoids disk-spill auto-merge that would unfairly slow Jellyfish |

**Key insight:** The measurement primitives (kernel RSS, monotonic wall-clock, relative thresholds) already exist and are battle-tested; the phase's value is in **wiring them into a reproducible, fair, gracefully-degrading harness**, not in inventing new measurement code.

## Peak-Memory Measurement (BENCH-03)

Two distinct peaks must be reported, and they are **not** the same number:

1. **End-to-end CLI peak** (the BENCH-03 deliverable, Phase 3 deferred): measured with `/usr/bin/time -f '%M'` around `rustkmer merge`. The CLI **materializes whole inputs in validation loops before the bounded merge runs**:
   - `src/cli/commands/merge.rs:165` — `let reference_db = RKDatabase::from_file_path(first_db_path)?;` loads input[0] in full.
   - `:177` and `:242` — `let db = match RKDatabase::from_file_path(db_path) {…}` materialize each remaining input in the validation loops (including under `--use-prefix-cache`).
   - `:396` — the `--check-compatibility` path loads **all** databases into a `Vec`.
   - `:455` — `let summary = RKDatabase::merge_databases_to_path(&args.input, &config, &args.output)?;` is the bounded core.
   - Net effect: **end-to-end CLI peak ≈ 2× the largest input** before the bounded merge starts. [VERIFIED: src/cli/commands/merge.rs:165,177,242,396,455; .planning/phases/03-memory-safety/03-VERIFICATION.md:76-88]
   - The Phase 3 verification explicitly defers this to Phase 4: *"BENCH-03 must measure end-to-end CLI peak including this pre-merge materialization."* [VERIFIED: 03-VERIFICATION.md:87-88]

2. **Library bounded-merge peak** (the Phase 3 guarantee): the streaming core's peak is bounded by the chunk, not the dataset. The in-repo test proves this by reading **`VmRSS`** from `/proc/self/status` and sampling on a **500 µs poll thread** during `merge_databases_to_path`, asserting the peak delta < `RSS_BOUND_BYTES`. [VERIFIED: tests/merge_bounded_memory_tests.rs:18-21,115-130,344-359]

> **Provenance nuance (researcher correction):** CONTEXT D-07 calls the in-repo pattern "VmHWM", but the actual tests read **`VmRSS`** (current RSS) and track the peak by polling — `merge_bounded_memory_tests.rs:119` uses `line.strip_prefix("VmRSS:")`, and `dense_memory_tests.rs:73` likewise. `VmHWM` (the kernel's high-water mark) is a *different, simpler* field: one read gives the peak directly, no polling. **Recommendation:** for in-process micro-benches, read `VmHWM` (simplest correct peak); reuse the VmRSS-poll pattern only if sub-read granularity is needed. For end-to-end CLI, `/usr/bin/time`'s `%M` already reports the kernel peak (`ru_maxrss`) — no `/proc` parsing needed. [VERIFIED: tests/merge_bounded_memory_tests.rs:119; tests/dense_memory_tests.rs:67-78]

**`time -v` vs VmHWM accuracy:** `/usr/bin/time` reports `ru_maxrss` from `wait4()` — the peak RSS of the child **and its waited-for descendants**, in KB on Linux. This is the authoritative end-to-end peak and is what BENCH-03 should report. VmHWM read in-process is equivalent for a single process but cannot observe a separate CLI process. Verified: `time -f '%M'` on a real count returned 16792 KB; on a merge of two `.rkdb` returned 38080 KB (higher, consistent with materialization). [VERIFIED: local probe 2026-12-21]

**Reporting rule:** every workload row in both JSON and Markdown carries `wall_clock_s` **and** `peak_rss_kb` side by side (BENCH-03). The Markdown report should make memory wins visible (e.g., a peak-RSS column next to wall-clock, and a rustkmer-vs-Jellyfish RSS ratio when the comparison runs).

## Jellyfish2 Fair-Comparison Methodology (BENCH-02)

> All Jellyfish facts below are from the official manual (`gmarcais.github.io/Jellyfish`, `doc/Readme.md`) and the GitHub releases API. Jellyfish2 is **NOT installed on this host**; this is a documented protocol, execution deferred (D-01/D-05). [CITED: gmarcais.github.io/Jellyfish; raw.githubusercontent.com/gmarcais/Jellyfish/main/doc/Readme.md]

### Exact CLI and setting matching

Basic count command (official example): `jellyfish count -m 21 -s 100M -t 10 -C reads.fasta` → writes `mer_counts.jf` by default (change with `-o`). [CITED: doc/Readme.md "Counting all k-mers"]

Match rustkmer ↔ Jellyfish2 for the milestone (k=31, canonical, 8 threads):

| Setting | rustkmer | Jellyfish2 | Fairness note |
|---------|----------|-----------|---------------|
| k-mer length | `count -k 31` | `count -m 31` | identical k |
| Canonical | `-C` / `--canonical` (default OFF) | `-C` / `--canonical` | both store lexicographically-first of k-mer/revcomp and count **both** strands' occurrences — semantically identical [CITED: doc/Readme.md; VERIFIED: src/cli/args.rs:250-252] |
| Threads | `--threads 8` | `-t 8` | matched thread count (D-03) |
| Hash size | `--size 100000000` (default 1000000) | `-s <size>` (e.g. `-s 1G`) | **both must be large enough to avoid spill** — see below |
| Input | same `.fastq.gz` files | same files (via pipe/generators) | identical input bytes |
| Counter width | u32 counts | default 4-byte counter (`--out-counter-len 4`) | matched; do NOT use Jellyfish 1/2-byte counters or Bloom-filter modes |
| Output | `.rkdb` binary (sorted by default) | `.jf` binary (hash-ordered) | compare decoded counts, not bytes |

[VERIFIED: src/cli/args.rs:224-292 (count flags); CITED: doc/Readme.md]

**Hash-size fairness (critical):** Jellyfish2's `-s` is only an *estimate*; if too small, the hash auto-grows **or partial results are written to disk and auto-merged** inside `count` — which adds wall-clock and I/O and would unfairly penalize Jellyfish. `jellyfish merge` "should never be necessary." Size `-s` to hold all distinct k-mers in memory: use `jellyfish mem -m 31 --mem <budget>` to get the max hash size fitting a RAM budget (official example: `jellyfish mem -m 31 --mem 8g` → `1073741824 (1G)`), or `jellyfish mem -m 31 -s <size>` to get the memory a size needs. For yeast (36.8M distinct) `-s 100M` suffices; for human-scale (~2.5–3B distinct) size accordingly. rustkmer's `--size` is the initial DashMap capacity (default 1M is far too small for real data — the REPORT used 100M); set it comparably large. [CITED: doc/Readme.md "How much memory is needed", "-s parameter is only an estimation"; VERIFIED: src/cli/args.rs:254-256; data/SRR3265401/REPORT.zh-CN.md:64]

**Avoid Bloom-filter / high-frequency-only modes:** `--bf-size`, `jellyfish bc`, `--L`/`--U` filters change the counted k-mer set and report counts off-by-one. rustkmer counts **all** k-mers exactly; the fair comparison must use plain `jellyfish count -C` with no Bloom filter and no count filters. [CITED: doc/Readme.md "Counting high-frequency k-mers"]

### Counting decompression in the timed region

rustkmer reads `.fastq.gz` **directly** — decompression is in-process (single-threaded gzip producer feeding rayon workers; `CHUNK_SIZE = 4096`), so timing `rustkmer count … -i reads.fq.gz` naturally includes decompression. [VERIFIED: src/cli/commands/count.rs:21-30,415-419; local probe — gzip count measured end-to-end]

Jellyfish reads **only FASTA/FASTQ**, not compressed files. To count decompression fairly, use one of:
- **Generators (recommended):** Jellyfish spawns the decompression subprocesses itself, so a single `time`-wrapped command captures everything:
  ```bash
  ls reads_*.fastq.gz | xargs -n 1 echo gunzip -c > generators
  /usr/bin/time -f '%e %M %x' jellyfish count -m 31 -s 1G -t 8 -C -g generators -G 2 -o out.jf
  ```
  `-g generators` = command list, `-G 2` = 2 concurrent generators. [CITED: doc/Readme.md "How to read multiple files at once"]
- **Pipe / process substitution:** `zcat reads.fq.gz | jellyfish count … /dev/fd/0` or `jellyfish count <(zcat f1.fq.gz) <(zcat f2.fq.gz) …`; wrap the **whole pipeline** in `time … bash -c '…'` so decompression is timed and RSS aggregated. `-F 2` opens two files simultaneously. [CITED: doc/Readme.md "How to read compressed files"]

> **rustkmer pipe pitfall (verified):** rustkmer detects input format **by file extension**; piping FASTQ into `rustkmer count -i /dev/stdin` fails with "Expected > at record start" (it defaults to FASTA for an unrecognized extension). The harness should pass real `.gz` paths to rustkmer (in-process decompression) and reserve pipes/generators for Jellyfish. [VERIFIED: local probe 2026-12-21 — `/dev/stdin` FASTQ pipe failed]

### Cold-cache protocol

- Fresh process per run (both tools are one-shot CLI processes — naturally fresh).
- Evict the input files from the page cache between runs. Two options:
  - **Root:** `sync; echo 3 > /proc/sys/vm/drop_caches` (the in-repo PITFALLS.md recommendation). **Not available to this user** — `sudo` needs a password here. [VERIFIED: local probe; .planning/research/PITFALLS.md:284]
  - **No root (recommended for CI / this host):** `posix_fadvise(fd, POSIX_FADV_DONTNEED)` on each input file via a tiny helper, or `vmtouch -e <files>` (vmtouch not installed here). A small Python helper using `os.posix_fadvise` evicts per-file without root. [ASSUMED — standard Linux technique; verify helper in tracer]
- Run each workload N times (e.g., 5), cold-cache before each, take the **median**. Record min/max to expose cache/thermal variance.
- Pin threads (`--threads 8` / `-t 8`) and optionally CPU affinity (`taskset`) to reduce scheduler noise.

### Apples-to-apples output validation

Compare **counts**, not file bytes (Jellyfish dump is hash-ordered; rustkmer is sorted). Use:
- `jellyfish stats out.jf` → fields **Unique** (k-mers occurring exactly once), **Distinct** (cardinality), **Total** (sum of counts), **Max_count**. [CITED: doc/Readme.md stats]
- `rustkmer stats --format json out.rkdb` → `total_kmers` (observations) and `unique_kmers` (distinct). [VERIFIED: local probe — stats JSON; src/cli/commands/count.rs:320-321]

**Terminology trap (must document):** rustkmer `unique_kmers` = **distinct cardinality** = Jellyfish **Distinct**. Jellyfish **Unique** means *count == 1* — a different quantity. The correct equalities are:
```
rustkmer total_kmers   == Jellyfish Total      (sum of all counts)
rustkmer unique_kmers  == Jellyfish Distinct   (cardinality)
```
For SRR3265401 k=31 canonical: expect Total = 885,923,194 and Distinct = 36,843,075. [VERIFIED: data/SRR3265401/REPORT.zh-CN.md:111-112; CITED: doc/Readme.md stats]
For full set equality, `jellyfish dump -c out.jf` (column format) and rustkmer dump/query → compare sorted (k-mer, count) pairs. `jellyfish histo` vs `rustkmer histogram` gives a frequency-vector cross-check. `jellyfish info -j out.jf` records the exact command + JSON header for reproducibility. [CITED: doc/Readme.md dump/histo/info]

### Quality-filtering parity

rustkmer does **not** quality-filter; it skips k-mer windows containing non-ACGT bases (SRR3265401: 8,007 non-ACGT bases → 160,292 invalid windows; 886,083,486 total windows − 160,292 = 885,923,194 valid). Jellyfish likewise skips ambiguous-base k-mers and does not quality-filter by default. Keep both at default (no quality filtering) so the counted sets match. [VERIFIED: data/SRR3265401/REPORT.zh-CN.md:108-110; .planning/research/PITFALLS.md:417-421]

## CRR1936095 + Jellyfish2 Acquisition Protocol (deferred execution)

> Per D-01/D-05/D-06 this is a **documented protocol**, not executed on this host. The comparison script detects availability and skips-with-notice.

### CRR1936095 dataset

- **Identity:** GSA-human human WGS sample, NovaSeq 150 bp paired-end. `CRR` is a GSA run accession (NGDC/CNCB Genome Sequence Archive); GSA-human is **controlled access**. [VERIFIED: .planning/PROJECT.md:58; CITED: ngdc.cncb.ac.cn/gsa]
- **Primary route (user already has it):** the user's macOS machine holds `/Users/forrest/Data/data/illumina/CRR1936095_r1.fq.gz.split/` — currently **two split parts of read 1** (`part_001`, `part_006`, ~5.2 GB gzipped total, valid standard gzip). The full comparison runs there (or on a Linux machine the data is copied to). Record exactly which parts/files are present. [VERIFIED: .planning/PROJECT.md:58,66]
- **New acquisition (if needed):** request access via GSA-human (ngdc.cncb.ac.cn/gsa-human), then download the run files; **record MD5/SHA-256 + decompressed size** for each file before benchmarking. Note: a public browse page for CRR1936095 itself was not retrievable (controlled access); the accession semantics are confirmed via sibling GSA runs. [CITED: ngdc.cncb.ac.cn/gsa; ASSUMED — exact download URL pending access]
- **Integrity gate:** mirror the SRR3265401 REPORT's hard gate — verify publisher bytes + whole-file MD5 before counting; use clean files only, never `.part/.tail/.assembling` fragments. [VERIFIED: data/SRR3265401/REPORT.zh-CN.md:36-41]
- **Slice fallback:** a small slice (e.g., first N reads via `zcat … | head`) gives a CI-runnable real-data subset; the synthetic fixture is the primary CI input.

### Jellyfish2 build (pin v2.3.1)

```bash
# Source: gmarcais.github.io/Jellyfish "From source" + GitHub releases API (v2.3.1)
curl -L -o jellyfish-2.3.1.tar.gz \
  https://github.com/gmarcais/Jellyfish/releases/download/v2.3.1/jellyfish-2.3.1.tar.gz
# verify: asset size 1,151,250 bytes; tag v2.3.1; commit 005774a; published 2023-12-07
tar xzf jellyfish-2.3.1.tar.gz
cd jellyfish-2.3.1
./configure --prefix=$HOME/.local        # needs make + g++ >= 4.4
make -j 4
make install
jellyfish --version                       # RECORD this in the comparison report
```
- From the **release tarball** only `make` + `g++ ≥ 4.4` are needed. From the **git tree** you additionally need autoconf, automake, libtool, gettext, pkg-config, yaggo, and `autoreconf -i` first. **Use the release tarball** (simpler, pinned). [CITED: gmarcais.github.io/Jellyfish "From source"]
- v2.3.1 notes: GCC-12 compile fix, no deprecated distutils, reproducible builds via `SOURCE_DATE_EPOCH`. Dual-licensed BSD-3 / GPL-3 (since 2.3.0). [VERIFIED: api.github.com/repos/gmarcais/Jellyfish/releases/latest]
- Alternative: `apt install jellyfish` (Debian/Ubuntu) — but the distro version may differ; **pin the source build** for a reproducible comparator. [CITED: gmarcais.github.io/Jellyfish "Linux Binaries"]
- Citation: Marcais & Kingsford, *A fast, lock-free approach for efficient parallel counting of occurrences of k-mers*, Bioinformatics 2011 27(6):764–770, doi:10.1093/bioinformatics/btr011. [CITED: gmarcais.github.io/Jellyfish]

### Availability detection in the comparison script

`compare_jellyfish.py` checks `shutil.which("jellyfish")` and the dataset path; if either is absent it prints a NOTICE and exits 0 (skip-with-notice), while the synthetic CI gate runs independently. When both are present it runs the matched-settings protocol above and records `jellyfish --version`, the git SHA, host specs, and per-tool wall-clock + peak RSS + count validation.

## Local Real-Data Benchmark Plan (SRR3265401)

- **Inputs (clean only):** `data/SRR3265401/input/SRR3265401_1.fastq.gz` (421,392,234 B) + `SRR3265401_2.fastq.gz` (419,670,791 B). MD5-verified; gitignored (`.gitignore:237` = `/data/SRR3265401/`) — reference by path, never commit. Ignore `.part*/.tail*/.assembling/.attempt/.prefix` fragments. [VERIFIED: local probe — file sizes; data/SRR3265401/REPORT.zh-CN.md:38-39; .gitignore:237]
- **Counting workload (documented settings):**
  ```bash
  /usr/bin/time -f '%e %M %x' target/release/rustkmer count \
    --k 31 --canonical --threads 8 --size 100000000 --format binary \
    --input data/SRR3265401/input/SRR3265401_1.fastq.gz \
            data/SRR3265401/input/SRR3265401_2.fastq.gz \
    --output data/SRR3265401/results/SRR3265401.k31.rkdb
  ```
  This is the exact REPORT command (k=31, canonical, 8 threads, size 100M, binary). Expected: Total = 885,923,194, Distinct = 36,843,075. [VERIFIED: data/SRR3265401/REPORT.zh-CN.md:63-67,111-112]
- **Merge workload (≥2 `.rkdb`):** count each mate separately → `R1.rkdb`, `R2.rkdb`, then `rustkmer merge -i R1.rkdb R2.rkdb -o merged.rkdb` under `time`. This exercises the CLI end-to-end merge peak (the Phase 3 deferred ~2× materialization). Verified probe: merge peak (38,080 KB) > count peak (16,792 KB) on synthetic inputs. [VERIFIED: local probe; src/cli/commands/merge.rs:165,455]
- **Report:** wall-clock + peak RSS for count and merge, with count validation against the conservation figures.
- **Caveat (BENCH-02):** yeast (~12 Mb genome) is **not** human-scale. This validates the harness/methodology and yields real-data measurements (BENCH-01/03) but does **not** satisfy the CRR1936095 milestone SC. The fair-comparison script MAY run its methodology on SRR3265401 when Jellyfish2 is present; the official verdict stays deferred. [VERIFIED: 04-CONTEXT.md:26 (D-09)]

## Existing Assets Audit

| Asset | State (verified this session) | Reusable? |
|-------|-------------------------------|-----------|
| `.github/workflows/performance-regression.yml` | **Non-functional scaffolding.** 5 jobs (baseline-benchmarks, performance-comparison, memory-profiling, performance-trend-analysis, notify-performance-regression). Every substantive step is an `if <script/bench> exists … else skip` guard. `--threshold 0.10` at :145. PR-comment + issue-notify machinery present. | Repair: keep job shell + PR comment/notify; replace skip-guards with real harness calls. [VERIFIED: .github/workflows/performance-regression.yml:66-75,128-137,142-150,228-232,266-281] |
| `scripts/check_performance_regression.py` | **MISSING** | Implement (the gate). |
| `scripts/memory_profiling_test.py` | **MISSING** | Fold into harness peak-RSS (BENCH-03); valgrind massif optional. |
| `scripts/analyze_performance_trends.py` | **MISSING** | Out of scope for the gate (trend analysis is a scaffold extra). |
| `scripts/generate_performance_report.py` | **MISSING** | Fold into `report.py` (JSON+MD). |
| `Cargo.toml` criterion dev-dep | Present: `criterion = { version = "0.5", features = ["html_reports"] }` (:101) | Optional micro-benches. [VERIFIED: Cargo.toml:101] |
| `Cargo.toml` `python_cli_comparison` bench | **Commented out** (:130-132: `# [[bench]] / # name = "python_cli_comparison" / # harness = false`) | Not needed for end-to-end harness; leave commented or remove. [VERIFIED: Cargo.toml:130-132] |
| `benches/` directory | **ABSENT** | Create only if criterion micro-benches are added. [VERIFIED: local probe] |
| `benchmarks/` directory | **ABSENT** | `benchmark_prefix_vs_fuzzy.sh` references `benchmarks/prefix_query_performance.py` which does not exist → that script is also non-functional. [VERIFIED: local probe; scripts/benchmark_prefix_vs_fuzzy.sh:108-111] |
| `scripts/benchmark_prefix_vs_fuzzy.sh` | Present (371 lines). Benchmarks **prefix-query vs fuzzy-query** (not count/merge). Uses `target/debug/rustkmer` (:101,172,188), `date +%s.%N`+`bc` wall-clock (:170-175), **no peak memory**, requires missing `benchmarks/prefix_query_performance.py` + `psutil`. | Reusable *patterns*: timestamped log dir, jq JSON summary, HTML report. **Not** reusable as-is (wrong scope, debug build, no RSS, missing dep). [VERIFIED: scripts/benchmark_prefix_vs_fuzzy.sh] |
| `tests/merge_bounded_memory_tests.rs` | VmRSS `/proc/self/status` read (:115-130) + 500 µs poll peak sampler (:344-359) + `SERIAL` mutex (:90). | Reuse measurement pattern + serialization idea. [VERIFIED] |
| `tests/dense_memory_tests.rs` | `vm_rss_kb()` VmRSS read (:67-78); stored-representation ratio observation (102.89 vs 69.34 B/entry, ratio 1.487, :14-15). | Reuse for in-process memory ratio micro-bench. [VERIFIED] |
| `tests/common/{mod,memory,performance,temp_files}.rs` | `create_test_database` (:21), `create_overlapping_database` (:42), `encode_test_kmer(value,kmer_size)->u128` (:92); MemoryMonitor/PerformanceMetrics helpers. | Reuse for synthetic `.rkdb` merge fixtures. [VERIFIED: tests/common/mod.rs] |
| `tests/performance/test_fuzzy_query_performance.py` | Present (Python, fuzzy-query perf). | Different scope; not the count/merge harness. [VERIFIED: local probe] |
| `.github/workflows/ci.yml` | Functional Phase 1 merge gate: fmt / clippy-root / test-root / pyo3-build (ubuntu+macOS matrix), `permissions: contents: read`, concurrency cancel-in-progress, no continue-on-error. | **Must not break.** Perf gate is a separate workflow/job. [VERIFIED: .github/workflows/ci.yml:27-131] |
| `data/SRR3265401/` | Real yeast data present + MD5-verified; gitignored. | Real-data benchmark input (BENCH-01/03). [VERIFIED] |

**Upstream prior-benchmark context (MEDIUM confidence, not a local artifact):** the remote `github.com/zhangtaolab/rustkmer` dev README reports prior Jellyfish2 comparisons — k=31 full count rustkmer 494.19 s / 55.22 GiB vs Jellyfish2 843.02 s / 84.00 GiB (wall −41.4%, RSS −34.3%); k=31 slice 16.17 s / 5.59 GiB vs 22.90 s / 84.84 GiB; and a v2.0 CRR1936095 re-measure (k=21 CLI 144.69 s, k=31 CLI 147.08 s, both faster than Jellyfish). These reference `.planning/milestones/v2.0-phases/10-benchmark-verdict/`, which does **not** exist in this checkout, and the local README has no such table — so this is a different/advanced planning lineage, useful only for setting expectations, **not** a reproducible local result. The local milestone verdict remains deferred (D-01). [CITED: github.com/zhangtaolab/rustkmer/blob/dev/README.md via web search; VERIFIED: local README grep absent, .planning/milestones absent]

## Common Pitfalls

### Pitfall 1: Warm-cache / unfair timing
**What goes wrong:** cached input files make a run look faster; comparing rustkmer (in-process decompression) against Jellyfish timed *without* decompression rigs the result.
**Why it happens:** page cache persists across runs; Jellyfish needs a pipe/generator for `.gz` and it's easy to time only the `jellyfish` stage.
**How to avoid:** cold-cache before each run (drop_caches if root, else `posix_fadvise(DONTNEED)`); time the **whole** pipeline for Jellyfish (`time … bash -c 'zcat … | jellyfish …'` or generators); median of N.
**Warning signs:** re-run variance > 2×; benchmarked time < 10% of real runtime. [VERIFIED: .planning/research/PITFALLS.md:272-299]

### Pitfall 2: Mismatched k / canonical / threads / hash size
**What goes wrong:** different k or canonical mode counts different sets; mismatched threads compares parallelism not efficiency; a too-small Jellyfish `-s` triggers disk-spill auto-merge that unfairly slows it.
**How to avoid:** lock k=31, `-C`/`--canonical` ON, matched `-t`/`--threads`; size both hashes large enough (`jellyfish mem`); no Bloom-filter/count-filter modes.
**Warning signs:** count validation (Total/Distinct) mismatches between tools.

### Pitfall 3: Terminology — rustkmer "Unique" ≠ Jellyfish "Unique"
**What goes wrong:** equating rustkmer `unique_kmers` with Jellyfish `Unique` (count==1) instead of `Distinct` (cardinality) produces a false mismatch.
**How to avoid:** map rustkmer `unique_kmers`→Jellyfish `Distinct`, rustkmer `total_kmers`→Jellyfish `Total`.
**Warning signs:** validation "fails" while both tools are actually correct. [VERIFIED: count.rs:320-321; CITED: doc/Readme.md stats]

### Pitfall 4: Sort-order fairness
**What goes wrong:** rustkmer `.rkdb` is **sorted by default** (D-09 no-op `--sort` alias; `--no-sort` disables), adding sort wall-clock that Jellyfish's hash-ordered `.jf` doesn't pay.
**How to avoid:** disclose this; primary comparison uses each tool's default count-to-binary (the real CLI path), and optionally report a rustkmer `--no-sort` variant to isolate counting from sorting. Never compare output bytes (different orders).
**Warning signs:** rustkmer appears slower purely due to sorting. [VERIFIED: src/cli/args.rs:277-284; CITED: doc/Readme.md dump]

### Pitfall 5: Peak-RSS measurement accuracy
**What goes wrong:** in-process VmHWM/VmRSS misses the CLI's pre-merge materialization; polling a child can miss the peak; `time -v` wall-clock parsing mishandles `h:mm:ss`.
**How to avoid:** use `/usr/bin/time -f '%e %M %x'` for end-to-end (kernel `ru_maxrss`, parseable); report CLI merge peak separately from bounded-core peak.
**Warning signs:** merge peak reported lower than count peak (should be higher given materialization). [VERIFIED: local probe; merge.rs:165,455]

### Pitfall 6: CI timing noise
**What goes wrong:** shared GitHub runners (ubuntu-latest = 4 vCPU / 16 GB / 14 GB SSD on public repos; 2 vCPU / 8 GB on private) vary run-to-run; a single-run absolute threshold flaps.
**How to avoid:** fixed-seed synthetic input, controlled thread count (≤ runner vCPUs), median of N, **relative** threshold vs a baseline measured on the same runner class; gate on relative regression not absolute seconds.
**Warning signs:** intermittent CI failures with no code change. [CITED: docs.github.com/en/actions/reference/runners/github-hosted-runners]

### Pitfall 7: Stale / debug binary
**What goes wrong:** benchmarking a stale or debug binary misrepresents performance. The pre-built `target/release/rustkmer` showed `merge --batch-size` default 100000 while the source says 50000 — the binary lagged the working tree.
**How to avoid:** harness runs `cargo build --release` first; record git SHA + rustc version + build profile in the report.
**Warning signs:** CLI help defaults disagree with source. [VERIFIED: src/cli/commands/merge.rs:117 (default 50000) vs binary help (100000); scripts/benchmark_prefix_vs_fuzzy.sh:101 uses debug]

### Pitfall 8: yeast ≠ human-scale (BENCH-02 caveat)
**What goes wrong:** claiming the milestone SC is met because rustkmer beat Jellyfish on SRR3265401.
**How to avoid:** SRR3265401 validates harness/methodology only; the CRR1936095 verdict is deferred and must be recorded on the human-scale data.
**Warning signs:** a "match/beat Jellyfish" claim citing yeast. [VERIFIED: 04-CONTEXT.md:26]

### Pitfall 9: rustkmer extension-based input format detection
**What goes wrong:** piping FASTQ via `/dev/stdin` (no `.fq` extension) makes rustkmer default to FASTA and fail.
**How to avoid:** pass real `.gz`/`.fq` paths to rustkmer; use pipes/generators only for Jellyfish.
**Warning signs:** "Expected > at record start" on a FASTQ pipe. [VERIFIED: local probe 2026-12-21]

### Pitfall 10: Large-data handling
**What goes wrong:** downloading 5.2 GB or building Jellyfish on this host violates D-01; committing gitignored data; using bad download fragments.
**How to avoid:** reference data by path; clean files only; acquisition deferred; CI uses synthetic/slice.
**Warning signs:** a phase task that downloads CRR1936095 or runs `apt install jellyfish` on this host. [VERIFIED: 04-CONTEXT.md:23-26; .gitignore:237]

## Code Examples

### GNU time end-to-end measurement (verified)
```bash
# Source: local probe 2026-12-21 — verified working
/usr/bin/time -f 'elapsed_s=%e maxrss_kb=%M exit=%x' \
  target/release/rustkmer count -k 31 -C --threads 2 --size 200000 \
  -i syn_1.fq.gz syn_2.fq.gz -o syn.rkdb 2> time.log
# → elapsed_s=0.04 maxrss_kb=16792 exit=0
```

### Merge two .rkdb under time (verified)
```bash
# Source: local probe 2026-12-21
target/release/rustkmer count -k 31 -C --threads 2 --size 200000 -i syn_1.fq.gz -o m1.rkdb
target/release/rustkmer count -k 31 -C --threads 2 --size 200000 -i syn_2.fq.gz -o m2.rkdb
/usr/bin/time -f 'elapsed_s=%e maxrss_kb=%M exit=%x' \
  target/release/rustkmer merge -i m1.rkdb m2.rkdb -o merged.rkdb 2> time.log
# → elapsed_s=0.04 maxrss_kb=38080 exit=0   (merge peak > count peak)
```

### rustkmer stats JSON for validation (verified)
```bash
# Source: local probe 2026-12-21
target/release/rustkmer stats --format json syn.rkdb
# → {"kmer_size":31,"canonical":true,"sorted":true,"total_kmers":280000,
#    "unique_kmers":140000,"min_count":2,"max_count":2,…,"memory_peak_bytes":0}
# NOTE: stats' own memory_peak_bytes is NOT the count's peak — use /usr/bin/time for BENCH-03.
```

### Jellyfish2 count + stats + mem (official; deferred execution)
```bash
# Source: gmarcais.github.io/Jellyfish doc/Readme.md (official)
jellyfish count -m 31 -s 1G -t 8 -C -o out.jf reads.fasta      # canonical 31-mers, 8 threads
jellyfish stats out.jf                                          # Unique / Distinct / Total / Max_count
jellyfish mem -m 31 --mem 8g                                    # → max hash size fitting 8 GB (1G)
jellyfish histo out.jf                                          # frequency histogram
jellyfish dump -c out.jf                                        # column-format (k-mer, count)
jellyfish info -j out.jf                                        # JSON header + reproducible command
# compressed input via generators (decompression counted):
ls reads_*.fastq.gz | xargs -n 1 echo gunzip -c > generators
/usr/bin/time -f '%e %M %x' jellyfish count -m 31 -s 1G -t 8 -C -g generators -G 2 -o out.jf
```

### In-process VmHWM read (recommended for micro-benches)
```rust
// Source: researcher recommendation; contrasts with in-repo VmRSS-poll pattern
// (tests/merge_bounded_memory_tests.rs:115-130 reads VmRSS + polls).
#[cfg(target_os = "linux")]
fn vm_hwm_kb() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    status.lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|v| v.parse::<u64>().ok())
        .expect("VmHWM line")
}
```

### Relative regression check (gate logic)
```python
# Source: researcher recommendation; matches scaffold --threshold 0.10
import json, statistics, sys
THRESHOLD = 0.10
base = json.load(open("scripts/bench/baselines/ci-synthetic.json"))
curr = json.load(open("benchmarks/report.json"))
def med(w, name): return statistics.median(w["wall_clock_s"]["samples"])
regressions = []
for cw in curr["workloads"]:
    bw = next((b for b in base["workloads"] if b["name"] == cw["name"]), None)
    if bw is None: continue
    b, c = med(bw, cw["name"]), med(cw, cw["name"])
    if b > 0 and (c - b) / b > THRESHOLD:
        regressions.append((cw["name"], b, c, (c - b) / b))
# peak-memory regression reported (optionally gated) similarly on peak_rss_kb
if regressions:
    print("REGRESSION:", regressions); sys.exit(1)
print("OK: no wall-clock regression > 10%")
```

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| Jellyfish 1 fixed `-s` (must fit) | Jellyfish 2 `-s` is an estimate; auto-grow / disk-spill + auto-merge | Jellyfish 2 | Size `-s` generously to avoid spill-induced slowdown in fair comparison [CITED: doc/Readme.md] |
| Shell `date`+`bc` wall-clock, no RSS (existing script) | GNU `time -f '%e %M %x'` end-to-end | this phase | Captures peak memory + parseable timing [VERIFIED: local probe] |
| In-process-only memory tests | End-to-end CLI peak via `time` + in-process VmHWM | Phase 3 → 4 | BENCH-03 owes the CLI merge materialization peak [VERIFIED: 03-VERIFICATION.md:76-88] |
| All-skip CI perf scaffolding | Real relative-threshold gate on synthetic baseline | this phase (D-08) | CI actually gates regressions |

**Deprecated/outdated:**
- `python_cli_comparison` criterion bench (commented out) — not the end-to-end path; superseded by the CLI harness.
- `benchmark_prefix_vs_fuzzy.sh` debug-build query benchmark — wrong scope for BENCH-01..04; patterns reusable, script not.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | ~10% wall-clock relative threshold is appropriate for CI noise | CI gate / Code Examples | Too tight → flaky CI; too loose → misses real regressions. Mitigate: median-of-N, tune after first runs. (Claude's discretion per D-04.) |
| A2 | `posix_fadvise(DONTNEED)` helper evicts page cache without root | Cold-cache protocol | If ineffective, cold-cache claims weaken; verify in tracer; drop_caches needs root (unavailable here). |
| A3 | Python 3 harness is the best implementation language | Standard Stack | Planner may prefer Rust/bash; recommendation, not locked (Claude's discretion). |
| A4 | Synthetic spectrum (planted high-count + error tail) is representative enough for a regression gate | Pattern 4 | A gate on unrepresentative data may miss real-world regressions; supplement with real-data slice when available. |
| A5 | CRR1936095 new-acquisition download URL (GSA-human) | Acquisition Protocol | Controlled access; exact URL pending access request. Primary route is the user's existing Mac copy (verified). |
| A6 | Upstream prior benchmark numbers (494.19 s / 55.22 GiB etc.) | Existing Assets Audit | Different planning lineage; not locally reproducible. Use only for expectations, not as a result. |
| A7 | rustkmer `--size` initial capacity behaves comparably to Jellyfish `-s` for fairness | Fair methodology | DashMap auto-grows; exact growth semantics not deeply verified — set both large to avoid spill on either side. |

## Open Questions (RESOLVED)

> All four open questions are RESOLVED — each recommendation below was adopted by the plan set
> (checker-confirmed). Marked inline per #1602 so no undecided choice reaches the executor.

1. **Exact CI baseline storage location/format** — (RESOLVED)
   - What we know: D-04 leaves baseline storage to discretion; scaffold used `target/criterion/baseline/`.
   - What's unclear: commit a small synthetic baseline JSON vs generate-per-run on the base branch.
   - Recommendation: commit a versioned `scripts/bench/baselines/ci-synthetic.json` (deterministic synthetic), regenerate intentionally when a perf change is expected; gate PRs against it.
   - **RESOLVED:** adopted in 04-01 — committed `scripts/bench/baselines/ci-synthetic.json`; gate PRs against it.

2. **Whether to gate peak-memory regression or only report it** — (RESOLVED)
   - What we know: D-04 says peak-memory regression "should also be reportable"; wall-clock is the gate.
   - Recommendation: report peak RSS always; gate wall-clock at ~10%; optionally gate peak RSS at a looser threshold (e.g., 20%) once baseline noise is characterized.
   - **RESOLVED:** adopted in 04-01 — peak RSS always reported; wall-clock gated ~10%; optional `--gate-memory` looser threshold.

3. **rustkmer `--size` growth semantics vs Jellyfish `-s`** — (RESOLVED)
   - What we know: rustkmer uses DashMap (auto-growing); Jellyfish `-s` too small spills to disk.
   - What's unclear: whether rustkmer ever spills; exact initial-capacity effect on timing.
   - Recommendation: set both large enough to hold all distinct k-mers; document the chosen sizes in the report.
   - **RESOLVED:** adopted in 04-04 PROTOCOL.md — both tools sized to avoid spill; chosen sizes documented in the report.

4. **CRR1936095 full file set on the data-equipped machine** — (RESOLVED)
   - What we know: PROJECT.md records two R1 split parts (~5.2 GB) on the Mac.
   - What's unclear: whether R2 / additional parts exist there; the milestone names the full dataset.
   - Recommendation: the comparison script records exactly which files are present + checksums before running; the verdict notes the input scope.
   - **RESOLVED:** adopted in 04-04 — `compare_jellyfish.py` records file presence + checksums + `input_scope`; verdict guarded so a CRR1936095 match/beat is emitted only when that dataset is actually measured.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| GNU `/usr/bin/time` | BENCH-01/03 end-to-end peak | ✓ | GNU Time (version string "UNKNOWN") | — (primary tool) |
| rustkmer release binary | measured subject | ✓ (build required) | 0.5.0 | `cargo build --release` |
| Python 3 | harness | ✓ | 3.14.9 (host); CI 3.11/3.10 | stdlib only |
| cargo / rustc | build | ✓ | 1.99.0 / 1.99.0 | — |
| criterion | optional micro-bench | ✓ (dev-dep) | 0.5 | skip micro-benches |
| rand / rand_chacha | synthetic fixtures | ✓ (dev-deps) | 0.8 / 0.3 | Python `random` |
| Jellyfish2 | BENCH-02 comparator | ✗ ABSENT | — (pin v2.3.1) | skip-with-notice; deferred build |
| CRR1936095 full dataset | BENCH-02 milestone | ✗ ABSENT on this host | — | synthetic/slice; user's Mac copy |
| SRR3265401 real data | BENCH-01/03 real-data | ✓ | MD5-verified | synthetic if absent |
| passwordless sudo (drop_caches) | cold cache | ✗ needs password | — | `posix_fadvise(DONTNEED)` helper |
| vmtouch | cold cache (alt) | ✗ | — | `posix_fadvise` helper |
| taskset / nice / jq / bc | noise reduction / convenience | ✓ | — | optional |
| Host CPU / RAM | sizing | ✓ | 20 cores / 121 GB | CI: 4 vCPU / 16 GB (public ubuntu-latest) |

[VERIFIED: local probe 2026-12-21; CITED: docs.github.com github-hosted-runners]

**Missing dependencies with no fallback:** none for the CI gate (synthetic path needs only time + Python + release binary, all present).
**Missing dependencies with fallback:** Jellyfish2 (skip-with-notice, deferred build); CRR1936095 (synthetic/slice, user's Mac copy); passwordless sudo (posix_fadvise helper).

## Validation Architecture

> `workflow.nyquist_validation` is `true` in `.planning/config.json:24` — this section is required. [VERIFIED: .planning/config.json:24]

### Test Framework

| Property | Value |
|----------|-------|
| Framework | Rust `cargo test` (in-tree, 35 test binaries / 516 tests per REPORT) + Python harness self-checks |
| Config file | none for harness (stdlib); existing `tests/` for Rust |
| Quick run command | `python3 scripts/bench/run_bench.py --synthetic --repeats 3` |
| Full suite command | `cargo test` + `python3 scripts/bench/run_bench.py --all` |

### Phase Requirements → Test Map

| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| BENCH-01 | harness measures count+merge wall-clock & peak RSS; CI gate | integration | `python3 scripts/bench/run_bench.py --synthetic` then `python3 scripts/check_performance_regression.py --threshold 0.10 --baseline … --current …` | ❌ Wave 0 |
| BENCH-02 | fair Jellyfish2 comparison protocol runnable + availability-detecting | integration (deferred data) | `python3 scripts/bench/compare_jellyfish.py` (skips-with-notice here) | ❌ Wave 0 |
| BENCH-03 | peak memory reported alongside wall-clock; CLI merge end-to-end peak | integration | harness report assertion: every workload has `peak_rss_kb` beside `wall_clock_s`; merge peak measured | ❌ Wave 0 |
| BENCH-04 | graceful degradation to synthetic/slice | integration | run harness with data/Jellyfish absent → synthetic gate still runs | ❌ Wave 0 |

### Sampling Rate
- **Per task commit:** `cargo test --lib` (fast) + harness synthetic quick run.
- **Per wave merge:** `cargo test` + full harness synthetic run + regression check.
- **Phase gate:** full suite green + CI perf gate functional (no all-skip guards) before `/gsd-verify-work`.

### Wave 0 Gaps
- [ ] `scripts/bench/run_bench.py` — end-to-end harness (BENCH-01/03)
- [ ] `scripts/bench/gen_synthetic.py` — deterministic fixtures (BENCH-04)
- [ ] `scripts/bench/report.py` — JSON schema + Markdown (BENCH-03)
- [ ] `scripts/check_performance_regression.py` — relative gate (BENCH-01/04, D-08)
- [ ] `scripts/bench/compare_jellyfish.py` — fair protocol + availability detection (BENCH-02)
- [ ] `scripts/bench/baselines/ci-synthetic.json` — committed baseline
- [ ] Repair `.github/workflows/performance-regression.yml` to call the real scripts (D-08)

## Security Domain

> `security_enforcement` is enabled, `security_asvs_level: 1`, `security_block_on: high` in config. [VERIFIED: .planning/config.json:46-48]

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | local benchmark tooling, no auth |
| V3 Session Management | no | no sessions |
| V4 Access Control | partial | CI workflow least privilege (`permissions: contents: read`); perf workflow may need `pull-requests: write` for PR comments — keep minimal |
| V5 Input Validation | yes | harness validates input paths exist + are clean files (reject `.part/.tail/.assembling` fragments); validate CLI exit status before trusting metrics |
| V6 Cryptography | no | checksums (MD5/SHA-256) for data integrity only, not security crypto |

### Known Threat Patterns for this stack

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Benchmarking bad download fragments as real data | Tampering | clean-file allowlist + MD5 gate (mirror REPORT) |
| CI workflow over-privilege / secret exposure | Elevation of Privilege | `pull_request` (not `pull_request_target`), least-privilege permissions, no secrets in perf jobs (matches ci.yml T-01-SC) |
| Untrusted PR code running in perf workflow | Tampering | read-only checkout for fork PRs; synthetic-only gate; no data download in CI |
| Reporting fabricated metrics | Repudiation | record git SHA, build profile, raw `time` logs, samples; never synthesize results |

[VERIFIED: .github/workflows/ci.yml:21-25 (least privilege, pull_request rationale)]

## Recommendations for the Planner

**Tracer-first decomposition** — lead with one end-to-end slice verified before expansion:

1. **04-01 (tracer): synthetic count → JSON → regression check.** Build `gen_synthetic.py` (fixed seed) + `run_bench.py` count workload + `report.py` JSON/MD + `check_performance_regression.py`. Verify: a synthetic count produces a JSON with `wall_clock_s` + `peak_rss_kb`, and the regression check passes against a committed baseline and **fails when a regression is injected**. This proves BENCH-01/03/04 end-to-end on the smallest slice. *(Maps: BENCH-01, BENCH-03, BENCH-04.)*
2. **04-02: merge workload + CLI end-to-end peak.** Add per-mate `.rkdb` fixtures + merge workload; assert merge peak is captured (the Phase 3 deferred ~2× materialization). *(Maps: BENCH-01, BENCH-03.)*
3. **04-03: real-data path (SRR3265401) + graceful degradation.** Wire the clean yeast files (k=31/canonical/8 threads/size 100M) with availability detection; verify count validation against conservation figures (Total 885,923,194 / Distinct 36,843,075). Confirm synthetic gate still runs when data absent. *(Maps: BENCH-01, BENCH-03, BENCH-04.)*
4. **04-04: fair Jellyfish2 protocol + comparison script.** Implement `compare_jellyfish.py` (matched settings, cold cache, decompression counted, generators/pipe, stats validation, availability skip-with-notice) + the documented acquisition protocol. Verify it skips-with-notice on this host and is runnable where data+tool exist. *(Maps: BENCH-02; execution deferred per D-01.)*
5. **04-05: make the CI gate real (D-08).** Repair `performance-regression.yml` to invoke the real harness + regression check (remove all-skip guards for the gate step), coexisting with `ci.yml`. Verify a PR run actually gates. *(Maps: BENCH-01, BENCH-04.)*
6. **04-06 (optional): criterion micro-benches.** Only if valuable; uncomment/add a `benches/` target for in-process hot-path micro-benches using VmHWM. *(Supplements BENCH-01; not required.)*

**Validation/verify commands:**
- `cargo build --release` (always before benchmarking; record git SHA + rustc).
- `python3 scripts/bench/run_bench.py --synthetic --repeats 5` → `benchmarks/report.json` + `report.md`.
- `python3 scripts/check_performance_regression.py --threshold 0.10 --baseline scripts/bench/baselines/ci-synthetic.json --current benchmarks/report.json`.
- `python3 scripts/bench/compare_jellyfish.py` (skips-with-notice here).
- `cargo test` (correctness gate unchanged).
- Inject a synthetic regression (e.g., artificially inflate a baseline) to prove the gate **fails** — a gate that never fails is not a gate.

**Key cautions for the planner:** do not download CRR1936095 or build Jellyfish2 on this host (D-01); do not leave all-skip guards (D-08); do not claim BENCH-02 met on yeast (D-09); always rebuild release before measuring (stale-binary pitfall); report peak RSS beside wall-clock for every workload (BENCH-03); measure the CLI end-to-end merge peak, not just the bounded core (Phase 3 deferred).

## Sources

### Primary (HIGH confidence)
- `.planning/phases/04-benchmark-validation/04-CONTEXT.md` — locked decisions D-01..D-09 (read in full).
- `.planning/ROADMAP.md:123-142`, `.planning/REQUIREMENTS.md:33-36,62-80`, `.planning/PROJECT.md:58,66` — scope, requirements, dataset provenance.
- `src/cli/commands/merge.rs:165,177,242,396,455`, `src/cli/commands/count.rs:21-30,320-321,415-419`, `src/cli/args.rs:224-307`, `src/main.rs:42-43,121-149` — CLI surfaces + materialization (read this session).
- `Cargo.toml:101,116-119,130-132`, `tests/merge_bounded_memory_tests.rs:90,115-130,344-359`, `tests/dense_memory_tests.rs:67-78`, `tests/common/mod.rs:21,42,92` — measurement patterns + deps.
- `.github/workflows/performance-regression.yml`, `.github/workflows/ci.yml`, `scripts/benchmark_prefix_vs_fuzzy.sh`, `data/SRR3265401/REPORT.zh-CN.md`, `.planning/phases/03-memory-safety/03-VERIFICATION.md:76-88` — existing assets + deferred item.
- Local probes 2026-12-21: GNU time `-f` format, synthetic count/merge/stats measurements, `/dev/stdin` format-detection failure, environment audit.
- `gmarcais.github.io/Jellyfish` + `raw.githubusercontent.com/gmarcais/Jellyfish/main/doc/Readme.md` — official Jellyfish2 manual (CLI, canonical, compressed input, stats/mem/histo/dump/info, build).
- `api.github.com/repos/gmarcais/Jellyfish/releases/latest` — v2.3.1 pin (tag, commit, date, tarball).

### Secondary (MEDIUM confidence)
- `docs.github.com/en/actions/reference/runners/github-hosted-runners` — ubuntu-latest runner specs (4 vCPU / 16 GB / 14 GB public).
- `ngdc.cncb.ac.cn/gsa` — GSA accession semantics (CRR prefix); CRR1936095 specific browse page not retrievable (controlled access).
- `.planning/research/PITFALLS.md:272-299,417-421` — in-repo prior research on benchmark fairness + quality filtering.

### Tertiary (LOW confidence)
- `github.com/zhangtaolab/rustkmer/blob/dev/README.md` (via web search) — upstream prior benchmark numbers; different planning lineage, not locally reproducible; expectations only.

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH — GNU time, Python, release binary, criterion all verified present; Jellyfish v2.3.1 pinned via official API.
- Architecture: HIGH — end-to-end harness pattern verified by local probes; measurement primitives proven.
- Pitfalls: HIGH — fairness traps grounded in official docs + in-repo PITFALLS + verified probes (terminology, sort, /dev/stdin, stale binary).
- BENCH-02 full verdict: MEDIUM/deferred — data + tool absent on this host; protocol locked, execution elsewhere (D-01).

**Research date:** 2026-12-21
**Valid until:** ~2027-01-20 (30 days; stable tooling — GNU time/Python/Jellyfish v2.3.1 are stable; re-verify runner specs and Jellyfish release if planning slips).
