# Phase 4: Benchmark & Validation - Context

**Gathered:** 2026-12-21
**Status:** Ready for planning

> **Assumption banner:** The discuss-phase clarification (4 gray-area questions) timed out unanswered. The decisions below are the **recommended conservative defaults**, recorded explicitly as assumptions per the project convention (clarify timeout ≠ authorization). The user may override any D-NN before/during planning; downstream agents should treat them as locked unless overridden.

<domain>
## Phase Boundary

Deliver a **reproducible performance benchmark harness** for rustkmer that measures counting and merge **wall-clock time AND peak memory**, runnable in CI as a regression gate, plus a **fair-methodology comparison protocol against Jellyfish2** on the CRR1936095 human-scale dataset. The harness must **degrade gracefully to a slice or synthetic input** on machines without the full 5.2 GB dataset so CI always runs.

Requirements: **BENCH-01** (reproducible harness, wall-clock + peak memory, CI regression gate), **BENCH-02** (match/beat Jellyfish2 counting speed on CRR1936095 under fair methodology — milestone success criterion), **BENCH-03** (peak memory reported alongside wall-clock), **BENCH-04** (graceful degradation to slice/synthetic for CI).

**In scope:** the harness, the measurement methodology, the fair-comparison protocol (documented + runnable when data/tool present), synthetic/slice fixtures, CI wiring, peak-memory reporting (including the CLI end-to-end peak deferred from Phase 3).
**Out of scope:** KMC3 comparison (BENCH-V2-01, v2), minimizer/partitioned counting (MINIM-*, v2), configurable counter width (SAT-*, v2). Acquiring the 5.2 GB dataset / building Jellyfish2 on THIS machine is deferred (see D-01).
</domain>

<decisions>
## Implementation Decisions

### Benchmark strategy & dependencies
- **D-01:** BENCH-02 strategy — build the harness and **lock the fair-comparison protocol now**; CI runs on synthetic/slice input (BENCH-04). The **full CRR1936095 + Jellyfish2 comparison executes on a data-equipped machine per the documented protocol**; do NOT download the 5.2 GB dataset or build Jellyfish2 on this machine as part of the phase. The protocol + a runnable comparison script (that detects data/tool availability and degrades gracefully) are the deliverables; the actual full-dataset verdict is recorded when run elsewhere. — **Reversibility:** reversible — protocol/script are local artifacts; acquiring data later is additive.
- **D-05:** Jellyfish2 acquisition is a **documented protocol** (build from source, github.com/gmarcais/Jellyfish, pin a version/commit, record `jellyfish --version`), not a phase task on this host. The comparison script must detect absence and skip-with-notice (BENCH-04).
- **D-06:** CRR1936095 (the BENCH-02 milestone human-scale dataset) is **GSA-human** human WGS (NovaSeq 150 bp paired-end; controlled access, NOT open ENA/SRA). Per `.planning/PROJECT.md:58` it **IS available on the user's Mac** at `/Users/forrest/Data/data/illumina/CRR1936095_r1.fq.gz.split/` (two R1 split parts `part_001`/`part_006`, ~5.2 GB gzipped total, valid gzip) — the primary performance target. It is **NOT on this Linux host** and the Mac was not connected during planning (path documented, not live-verified). The full CRR1936095 + Jellyfish2 comparison runs on a data-equipped machine (e.g. the Mac) per the D-01 protocol; new acquisition elsewhere = GSA-human access request + record checksums/decompressed size. CI uses a slice/synthetic fallback (BENCH-04).
- **D-09 (user-provided local data):** A **real local dataset IS available** and the user authorized its use: `data/SRR3265401/input/SRR3265401_1.fastq.gz` + `SRR3265401_2.fastq.gz` (Saccharomyces cerevisiae, paired-end). Use the **clean published files only** — the `.part* / .tail* / .assembling / .attempt / .prefix` siblings are bad download fragments and MUST NOT be used. Verified: R1 421,392,234 B MD5 `184b0c1a30be5270561a1e35ddb3088b`; R2 419,670,791 B MD5 `1b505170772b66c6bca6b774734ca069`; 13,075,986 reads / 1,278,223,010 bases / 885,923,194 valid k-mer windows / 36,843,075 distinct k-mers at k=31. The harness benchmarks **counting + merge wall-clock + peak memory on this real data** (BENCH-01/03), using the documented settings k=31, canonical, 8 threads (see REPORT). **Caveat:** SRR3265401 is yeast (~12 Mb genome), NOT the human-scale CRR1936095 — it validates the harness/methodology and gives real-data measurements, but does NOT by itself satisfy the BENCH-02 milestone SC (which names CRR1936095). The data dir is gitignored (`.gitignore:237` `/data/SRR3265401/`): reference it by path, never commit it; CI uses a small slice or synthetic input (BENCH-04). The fair-comparison script MAY exercise its methodology on SRR3265401 when Jellyfish2 is present, while the official CRR1936095 verdict stays deferred (D-01).

### Harness technology & measurement
- **D-02:** Harness technology — a **custom end-to-end harness** that wraps the rustkmer CLI (`count`, `merge`) and measures **wall-clock + peak RSS via `/usr/bin/time -v`** (present on this host), emitting a **JSON + Markdown report**. *(Implementation refinement, RESEARCH-verified 2026-12-21: the harness uses the measurement-equivalent `-f 'elapsed_s=%e maxrss_kb=%M exit=%x'` form — same kernel `ru_maxrss` wall-clock + peak RSS as `-v`, but machine-parseable; substance of D-02 unchanged.)* criterion 0.5 (already a dev-dep, Cargo.toml:101) MAY be used for optional in-process micro-benches, but the end-to-end CLI harness is primary because it captures peak memory and the real CLI path. — **Reversibility:** reversible — harness is additive tooling.
- **D-07:** Peak-memory measurement (BENCH-03) — `/usr/bin/time -v` maximum resident set size for end-to-end CLI runs; reuse the **`/proc/self/status` VmRSS sampling pattern** actually used in `tests/merge_bounded_memory_tests.rs` (:119) / `tests/dense_memory_tests.rs` (:65) — note the tests read **VmRSS + poll**, not VmHWM (RESEARCH provenance correction); a single VmHWM read is a simpler alternative for in-process micro-benches. Report peak memory **alongside** wall-clock for every benchmark. **Explicitly measure the CLI end-to-end merge peak** (the Phase 3 deferred item: `src/cli/commands/merge.rs` materializes inputs in validation loops before the bounded merge — ~2x largest input); this is the BENCH-03 end-to-end observation Phase 4 owes.
- **D-08:** The existing `.github/workflows/performance-regression.yml` is **non-functional scaffolding** — every step is an `if <script> exists … else skip` guard, and all four referenced scripts (`check_performance_regression.py`, `memory_profiling_test.py`, `analyze_performance_trends.py`, `generate_performance_report.py`) are MISSING; the `python_cli_comparison` criterion bench is commented out (Cargo.toml:130-131) and there is no `benches/` dir. Phase 4 must **make the regression gate real**: implement the harness + the regression-check script (relative threshold) and wire the workflow to actually run them (or replace the scaffold with a functional workflow). Do not leave all-skip guards as the deliverable.

### Fair methodology (BENCH-02)
- **D-03:** Fair-comparison settings — **k=31**, **canonicalization ON**, **matched thread count** between rustkmer and Jellyfish2, **cold cache** (fresh process / drop caches between runs), **decompression counted** in the timed region (CRR1936095 is compressed FASTQ), and **matched input format/settings** (same input files, same k, same canonical mode, same threads). Document the exact command lines for both tools so the comparison is reproducible and fair. — **Reversibility:** reversible — methodology parameters are config.

### CI regression gate (BENCH-01 / BENCH-04)
- **D-04:** CI gate form — **synthetic/slice input + relative regression threshold** (fail only when a metric regresses beyond a threshold relative to a stored baseline), so CI runs without the full dataset. Baseline storage + threshold value are Claude's discretion (suggest ~10% wall-clock, consistent with the scaffold's existing `--threshold 0.10`). Peak-memory regression should also be reportable. The gate must be deterministic enough for CI (fixed seed synthetic data, controlled thread count).

### Claude's Discretion
- Harness implementation language (bash/python/rust binary), report JSON schema details, exact threshold values, synthetic-data generator design (deterministic, representative k-mer spectrum), slice size, optional criterion micro-bench scope, and whether to repair vs replace `performance-regression.yml`. Researcher should verify Jellyfish2 CLI flags (`count -m -s -t -C` etc.) and fair-methodology best practices.
</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Scope & requirements
- `.planning/ROADMAP.md` §Phase 4 — goal + 4 success criteria (incl. milestone SC: match/beat Jellyfish2 on CRR1936095).
- `.planning/REQUIREMENTS.md` §Benchmark / Validation — BENCH-01…BENCH-04 full text; §v2 (BENCH-V2-01 KMC3) and §Out of Scope.

### Existing benchmark / CI assets (verify actual state)
- `.github/workflows/performance-regression.yml` — the scaffolding workflow to make functional (all-skip guards; missing scripts; criterion + valgrind massif + memory-profiler references).
- `.github/workflows/ci.yml` — the Phase 1 CI gate (fmt/clippy/test/wheel) the benchmark gate must coexist with.
- `scripts/benchmark_prefix_vs_fuzzy.sh` — existing benchmark script; examine for reusable measurement patterns.
- `Cargo.toml` :101 (criterion 0.5 dev-dep), :130-131 (commented-out `python_cli_comparison` bench).

### Measurement patterns to reuse
- `tests/merge_bounded_memory_tests.rs` — `/proc/self/status` VmHWM RSS sampling + SERIAL mutex pattern (proven peak-memory measurement).
- `tests/dense_memory_tests.rs` — stored-representation memory ratio observation.

### Local benchmark data (user-provided, verified)
- `data/SRR3265401/REPORT.zh-CN.md` — dataset provenance + integrity (ENA MD5s), exact `rustkmer count --k 31 --canonical --threads 8 --size 100000000 --format binary` command, and conservation figures (reads/bases/valid-windows/distinct). Read before designing the real-data benchmark.
- `data/SRR3265401/input/SRR3265401_1.fastq.gz`, `SRR3265401_2.fastq.gz` — the clean verified inputs (gitignored; reference by path). Ignore `.part*/.tail*/.assembling/.attempt/.prefix` fragments.

### Phase 3 carry-over
- `.planning/phases/03-memory-safety/03-VERIFICATION.md` §deferred — CLI merge validation materializes whole inputs (`src/cli/commands/merge.rs` :165/:177/:242/:396) before the bounded merge; end-to-end CLI peak ~2x largest input. Phase 4 BENCH-03 must measure this end-to-end peak.
- `src/cli/commands/merge.rs`, `src/cli/commands/count.rs` — the CLI entry points the harness wraps.
</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- `/usr/bin/time` (GNU time, `-v` max RSS) — present on this host; primary end-to-end peak-memory tool.
- criterion 0.5 (dev-dep, html_reports) — available for optional micro-benches.
- `/proc/self/status` VmHWM RSS sampling in `tests/merge_bounded_memory_tests.rs` / `dense_memory_tests.rs` — reusable in-process peak-memory pattern.
- `scripts/benchmark_prefix_vs_fuzzy.sh` — existing bench script to study/extend.
- CLI `count` / `merge` subcommands (`src/main.rs` :42/:121) — the surfaces to benchmark.

### Established Patterns
- Peak-memory tests use a binary-wide SERIAL mutex to avoid parallel RSS contention (merge_bounded_memory_tests.rs) — the harness should serialize memory measurements similarly.
- Phase 1 CI gate (ci.yml) enforces fmt/clippy/test/wheel — benchmark gate must not break it.

### Integration Points
- `performance-regression.yml` references four missing Python scripts + a commented-out bench — Phase 4 implements the real harness/scripts and wires the workflow.
- No `benches/` directory exists yet; criterion bench harness would need creating if used.

### Environment facts (verified)
- Jellyfish2: NOT on PATH. CRR1936095 (BENCH-02 milestone human-scale dataset): NOT present. `benches/`: absent. The four perf scripts: all MISSING. `python_cli_comparison` bench: commented out.
- **Real local data PRESENT (user-authorized):** `data/SRR3265401/input/SRR3265401_{1,2}.fastq.gz` (yeast paired-end, verified MD5, k=31; ~800 MB compressed / ~3 GB decompressed; gitignored). Use clean files only; CI fallback = slice/synthetic. `/usr/bin/time` present.
</code_context>

<specifics>
## Specific Ideas

- Fair methodology MUST count decompression in the timed region (CRR1936095 is compressed FASTQ), use cold cache, and match k/canonicalization/threads/input between rustkmer and Jellyfish2 — otherwise the comparison is unfair (BENCH-02).
- The harness should produce a machine-readable JSON report (for the CI regression check) AND a human-readable Markdown report (peak memory alongside wall-clock, BENCH-03).
- Graceful degradation (BENCH-04): when the full dataset or Jellyfish2 is absent, the comparison script skips-with-notice and the synthetic/slice benchmark still runs and gates CI.
</specifics>

<deferred>
## Deferred Ideas

- **Full CRR1936095 + Jellyfish2 comparison execution** — runs on a data-equipped machine per the D-01/D-05/D-06 protocol; the actual match/beat verdict is recorded then (BENCH-02 milestone SC). This phase delivers the harness + protocol + graceful CI, not the 5.2 GB download.
- **KMC3 comparison** (BENCH-V2-01) — v2 requirement, out of this milestone.
- **Minimizer/partitioned bounded counting** (MINIM-01…03) — v2.
- **Configurable counter width / saturation promotion** (SAT-01/02) — v2.
</deferred>

---
*Phase: 4-benchmark-validation*
*Context gathered: 2026-12-21*
