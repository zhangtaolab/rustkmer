# rustkmer benchmark harness (`scripts/bench/`)

End-to-end performance measurement + CI regression gate for the rustkmer CLI
(BENCH-01/03/04). Python 3 **stdlib only** — no pip dependencies. The CLI is
wrapped in GNU `/usr/bin/time` so every measurement captures **wall-clock AND
peak RSS** (kernel `ru_maxrss`) end-to-end, including in-process gzip
decompression.

Locked phase decisions: `.planning/phases/04-benchmark-validation/04-CONTEXT.md`
(D-01 deferred Jellyfish/CRR1936095 execution, D-04 CI synthetic + relative
~10% gate, D-08 make the gate real, D-09 yeast ≠ milestone). Fair-comparison
methodology: [`PROTOCOL.md`](PROTOCOL.md).

## Layout

| File | Role |
|---|---|
| `run_bench.py` | Evolving orchestration: `--synthetic` / `--real` / `--slice` / `--integrity-self-test` |
| `measure.py` | **Stable core**: GNU-time `run_timed` / `run_repeated` (median-of-N, cold cache per repeat), release-binary guard, git SHA / rustc / host metadata |
| `cold_cache.py` | **Stable core**: no-root page-cache eviction (`fsync` + `posix_fadvise(DONTNEED)`); `--self-test` |
| `report.py` | **Stable core**: schema_version 1 JSON builder + Markdown renderer (wall-clock and Peak RSS side by side) |
| `gen_synthetic.py` | **Stable core**: deterministic paired-FASTQ fixtures (seed 42, gzip mtime=0, R2=revcomp(R1)); `--self-check` |
| `compare_jellyfish.py` | BENCH-02 fair rustkmer↔Jellyfish2 comparison (availability-detecting; verdict structurally guarded) |
| `baselines/ci-synthetic.json` | Committed **measured** CI baseline (count + merge, threads 2, repeats 5) |
| `../check_performance_regression.py` | The CI gate (median-of-N relative wall-clock regression check + `--self-test`) |

The stable core (`measure.py` / `cold_cache.py` / `report.py` / `gen_synthetic.py`)
is imported read-only by the orchestration and comparison modules — edit
`run_bench.py` to add workloads, not the core.

All reports, fixtures, databases and raw time logs are written under
**`target/benchmarks/`** (gitignored via `/target/`). This deliberately avoids
a new top-level `benchmarks/` dir and any `.gitignore` edit. The committed
baseline is the ONLY measured artifact tracked in git
(`scripts/bench/baselines/ci-synthetic.json`).

## Quickstart

Always build the release binary first (the harness also rebuilds it
automatically — see [Troubleshooting](#troubleshooting)):

```bash
cargo build --release
```

### Synthetic (the CI gate input — no real data needed)

```bash
python3 scripts/bench/run_bench.py --synthetic --repeats 5 --threads 2
```

Runs two workloads on byte-deterministic fixtures (2000 paired reads × 100 bp,
seed 42): `count.synthetic.k31.canonical` and `merge.synthetic.k31`. Validates
**exact conservation** (`total_kmers=280000`, `unique_kmers=140000`,
`max_count=2`; every canonical k-mer observed exactly twice). Writes
`target/benchmarks/report.json` + `report.md`. `--threads 2` is CI-safe
(≤ ubuntu-latest vCPUs); local default is 8.

### Real data (SRR3265401 yeast — methodology validation, NOT the milestone)

```bash
python3 scripts/bench/run_bench.py --real                 # default repeats 1 (full yeast count is expensive)
python3 scripts/bench/run_bench.py --real --data-root data/SRR3265401/input
```

MD5/size integrity gate on the two CLEAN published files before counting;
exact conservation `total_kmers=885923194`, `unique_kmers=36843075`. Writes
`report-real.json` + `report-real.md`. **Degradation (BENCH-04):** absent data
→ `NOTICE` + synthetic fallback (exit 0); corrupt / MD5-mismatched / incomplete
pair → **hard error** (exit 2). Download fragments
(`.part`/`.tail`/`.assembling`/`.attempt`/`.prefix`) are never selected.

### Slice (real-data subset, extension-correct)

```bash
python3 scripts/bench/run_bench.py --slice 5000 --threads 2
```

Counts the first N reads of clean R1 as a proper `.fq.gz` file; self-consistency
checked against an independent Python re-count (no hardcoded figures). Writes
`report-slice.json`. Absent data degrades to synthetic like `--real`.

### Integrity self-test (corrupt ≠ absent)

```bash
python3 scripts/bench/run_bench.py --integrity-self-test
```

### Regression gate

```bash
python3 scripts/check_performance_regression.py \
  --threshold 0.10 \
  --baseline scripts/bench/baselines/ci-synthetic.json \
  --current target/benchmarks/report.json
```

Exit 0 = no regression; exit 1 = `REGRESSION:` line(s); exit 2 = bad/missing
report. Flags: `--gate-memory` (also gate peak RSS, default off),
`--memory-threshold` (default 0.20), `--summary-out` (default
`<current dir>/regression_summary.json`), `--self-test`.

**Gate semantics:** statistic = `median(wall_clock_s.samples)`; regression when
`base > 0 and (curr - base) / base > threshold`. A baseline workload **missing**
from the current report = coverage FAIL; a current-only workload = NOTICE + skip
(forward-compat). The gate is **one-sided** (faster runs pass). Peak RSS is
always reported, gated only with `--gate-memory`.

**Discrimination proof** (a gate that cannot fail is not a gate):

```bash
python3 scripts/check_performance_regression.py --self-test
```

Proves PASS on a normal copy of the baseline AND injected-FAIL (samples ×1.5 →
exit 1 with a named `REGRESSION:` line) for EVERY baseline workload, plus the
missing-workload coverage case. Temp copies live under `target/benchmarks/`;
the committed baseline is never modified.

## Report schema (schema_version 1)

```jsonc
{
  "schema_version": 1,
  "git_sha": "...", "build_profile": "release", "rustc_version": "...",
  "host": { "nproc": 20, "ram_gb": 121.6, "os": "Linux" },
  "threads": 2, "generated_utc": "...",
  "workloads": [{
    "name": "count.synthetic.k31.canonical",
    "input": "synthetic", "k": 31, "canonical": true, "sorted": true,
    "repeats": 5,
    "wall_clock_s": { "median": 0.04, "min": 0.04, "max": 0.05, "samples": [/* N */] },
    "peak_rss_kb":  { "median": 16796, "max": 17140, "samples": [/* N */] },
    "exit_status": 0,
    "output_validation": { "total_kmers": 280000, "unique_kmers": 140000 },
    "notes": [/* provenance: fixture, cold-cache, materialization sites, log paths */]
  }]
}
```

Wall-clock and Peak RSS (KB) sit **side by side** for every workload (BENCH-03).
Real reports add `input_scope` + `integrity_gate`; slice reports add `slice`.
The gate's `regression_summary.json` is `{summary, regressions[], peak_rss[]}` —
the contract the CI PR comment consumes.

## Cold cache (no root)

`cold_cache.py::evict` runs `os.fsync(fd)` + `os.posix_fadvise(fd, 0, 0,
POSIX_FADV_DONTNEED)` on each input before EVERY repeat — no root required.
The kernel's global cache-drop interface (`/proc/sys/vm/drop_caches`) needs
root and is unavailable to this user, so per-file `DONTNEED` eviction is the
primitive. `python3 scripts/bench/cold_cache.py --self-test` proves it via libc
`mincore` (residency 1024/1024 → 0/1024 pages). Workloads run sequentially (one
CLI process at a time) so peak RSS is not contaminated.

## Baseline regeneration + commit policy

The committed baseline `scripts/bench/baselines/ci-synthetic.json` is the gate
reference. Regenerate it **only intentionally**, when a performance change is
expected (e.g. after an optimization lands):

```bash
cargo build --release
python3 scripts/bench/run_bench.py --synthetic --repeats 5 --threads 2
cp target/benchmarks/report.json scripts/bench/baselines/ci-synthetic.json
# confirm the gate passes against the new baseline:
python3 scripts/check_performance_regression.py --threshold 0.10 \
  --baseline scripts/bench/baselines/ci-synthetic.json \
  --current target/benchmarks/report.json
git add scripts/bench/baselines/ci-synthetic.json
git commit   # describe WHY the perf changed; baseline records git_sha/host/rustc
```

**NEVER auto-update the baseline on a PR** (T-04-04): a gate that rewrites its
own baseline gates nothing. The baseline is measured by the harness, never
hand-written. If the gate flaps on CI runners (different host than the one that
measured the baseline), regenerate on a CI-like runner — see the quantization
caveat below.

## CI gate behavior (`.github/workflows/performance-regression.yml`)

- **Triggers:** `pull_request` + `push` to `branches: [dev, main]`, plus a
  nightly `schedule`. Concurrency cancels superseded runs.
- **`perf-gate` job** (ubuntu-latest, timeout 20 min): checkout → Rust stable →
  namespaced `cargo-perf-` cache → Python 3.11 → ensure GNU time →
  `cargo build --release` → `run_bench.py --synthetic --repeats 5 --threads 2`
  → `check_performance_regression.py --threshold 0.10 --baseline
  scripts/bench/baselines/ci-synthetic.json --current
  target/benchmarks/report.json`. **No existence-guarded skip branch** on any
  substantive step (D-08); the gate step fails the job on regression.
- **What fails a PR:** any baseline workload's median wall-clock regressing
  > 10%; a baseline workload missing from the current report (coverage); or a
  harness/gate error. Peak RSS is reported but not gated by default.
- **Synthetic-only (BENCH-04/D-04):** no CRR1936095, no Jellyfish2, no yeast
  data is downloaded or present. Needs only GNU time + Python stdlib + the
  release binary (all on ubuntu-latest).
- **PR comment** (same-repo PRs) posts the gate summary JSON; fork PRs are
  read-only (the gate still runs and gates them). **`notify-performance-regression`**
  opens an issue on push/schedule failure pointing at the uploaded report.
- **Coexistence:** separate from `ci.yml` (the FOUND-01 fmt/clippy/test/pyo3
  merge gate, UNTOUCHED). Least privilege: `contents: read` top-level;
  `pull-requests: write` only on perf-gate; `issues: write` only on notify.
  `pull_request` (not the `_target` variant) keeps fork PRs read-only with no
  secrets. Artifacts: `report.json`, `report.md`, `regression_summary.json`,
  raw `logs/`.

## Jellyfish2 comparison + deferred milestone verdict (BENCH-02)

```bash
python3 scripts/bench/compare_jellyfish.py --yeast --dry-run   # print exact matched protocol commands
python3 scripts/bench/compare_jellyfish.py --yeast             # methodology mode (clean SRR3265401)
python3 scripts/bench/compare_jellyfish.py --dataset <CRR1936095 paths>  # data-equipped machine only
python3 scripts/bench/compare_jellyfish.py --guard-self-test   # 24-case verdict truth table
```

Availability-detecting: if Jellyfish2 (`shutil.which('jellyfish')`) OR the
dataset is absent → `NOTICE` naming the gap + `verdict_status="deferred"` report
+ **exit 0** (skip-with-notice; never fabricates). On the Phase-4 host both are
absent, so every mode skips-with-notice here.

**Structural verdict guard (D-01/D-09, T-04-10):** a milestone verdict
(`match`/`beat`/`slower`) is reachable ONLY when `input_scope == "CRR1936095"`
AND that dataset was **actually measured** (both tools ran, exit 0, stats +
decoded-set equality passed). Yeast (SRR3265401, ~12 Mb) →
`methodology_validation` — it validates the harness, **never** satisfies the
BENCH-02 CRR1936095 milestone SC. Absent → `deferred`. The full CRR1936095 +
Jellyfish2 comparison executes on a data-equipped machine (e.g. the user's Mac)
per [`PROTOCOL.md`](PROTOCOL.md) §6 (pinned Jellyfish v2.3.1 tarball; GSA-human
controlled-access acquisition). Do NOT download the 5.2 GB dataset or build
Jellyfish2 on the Phase-4 host.

## Phase 3 merge-peak observation (pointer)

Phase 3 deferred the END-TO-END CLI merge peak (BENCH-03/D-07,
`03-VERIFICATION.md:76-88`): the streaming merge core is chunk-bounded in-process
(`tests/merge_bounded_memory_tests.rs`, VmRSS + poll), but
`src/cli/commands/merge.rs` materializes whole inputs at `:165`/`:177`/`:242`/`:396`
BEFORE the bounded core at `:455`, so the CLI process peak is larger.

- **04-02** closed it at synthetic scale: end-to-end CLI merge peak ≈ 38080 KB
  vs count ≈ 16796 KB (GNU time `%M`). On tiny fixtures the effect is small —
  the "~2× largest input" claim is NOT asserted on synthetic.
- **04-03** measured it at real scale: merge peak 4181688 KB vs largest on-disk
  input `.rkdb` 533364002 B → **8.03×** (the CLI holds inputs as in-memory
  DashMap while `.rkdb` is a compact 20 B/entry format). Recorded as an
  **observation, not a hard gate** (allocator-dependent).

See `04-02-SUMMARY.md` / `04-03-SUMMARY.md` for the full measurements.

## Troubleshooting

- **Stale / debug binary (pitfall 7):** ALWAYS `cargo build --release` before
  measuring. `run_bench.py` rebuilds automatically; `measure.py` refuses a
  non-release binary. A debug build or a stale binary invalidates every number.
- **Extension pitfall (pitfall 9):** rustkmer detects input format BY FILE
  EXTENSION and decompresses `.gz` in-process. Pass REAL `.gz` paths — piping
  FASTQ via `/dev/stdin` or a pseudo-path fails ("Expected > at record start")
  because the unrecognized extension defaults to FASTA. Pipes (`/dev/fd/0`) are
  reserved for Jellyfish, never rustkmer.
- **Terminology trap (pitfall 3):** rustkmer `unique_kmers` == Jellyfish
  **Distinct** (cardinality), NOT Jellyfish **Unique** (which means count==1).
  rustkmer `total_kmers` == Jellyfish **Total**. Compare decoded (k-mer, count)
  SETS, never file bytes (Jellyfish hash-ordered vs rustkmer sorted).
- **Timer quantization / gate flapping:** GNU time `%e` has **0.01 s
  resolution**; the ~0.04 s synthetic count straddles the 0.04/0.05 boundary, so
  median-of-5 can flap between runs. A single +0.01 s tick on a 0.04 s baseline
  is **+25 %** (> the 10 % threshold) — observed directly in the 04-05 local
  rehearsal (one run PASS at +0.0 %, two runs FAIL at +25 % with no code
  change). Median-of-N (CI uses repeats 5) is the stabilizer within the current
  locked fixture. **If the gate flaps on CI runners**, the follow-up (out of
  04-05 scope) is larger fixtures and/or higher-resolution timing and/or
  regenerating the baseline on a CI-like host — NOT lowering the threshold or
  auto-rewriting the baseline on a PR.
- **Absent vs corrupt data:** absent → NOTICE + synthetic fallback (exit 0);
  corrupt / MD5-mismatch / incomplete pair → hard error (exit 2). Run
  `--integrity-self-test` to prove the split. Never benchmark download
  fragments.
