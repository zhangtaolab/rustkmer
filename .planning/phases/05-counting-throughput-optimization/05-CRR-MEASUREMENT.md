---
phase: 05-counting-throughput-optimization
artifact: CRR1936095 rustkmer-only measurement (user-scheduled option 2)
label: rustkmer_only_measurement
is_fair_verdict: false
recorded: 2026-12-22T11:55:00.000Z
git_sha_at_run: 488b0b27a14b9db5def401348c87e6bce611c153
git_sha_script_fix: 1e5c22c
binary_sha256: 7e216fa2a707fe12f047303254f95dd06ea50085673c04dc01baa181644df5ed
rustc: 1.99.0 (b940084d7 2026-09-28)
bench_process: proc_25746960a1dc
raw_report: target/benchmarks/crr-rk-only/report.json (gitignored)
raw_report_md: target/benchmarks/crr-rk-only/report.md (gitignored)
timelines: target/benchmarks/crr-rk-only/crr-rk-only-repeat{1,2,3}.timeline.json (gitignored)
---

# CRR1936095 rustkmer-only measurement — option 2 (user-scheduled, D-04)

> **LABEL `rustkmer_only_measurement`. NOT a fair same-conditions verdict.**
> jellyfish was NOT re-run (the user stopped that leg; D-04 forbids restarting
> it without scheduling). The jellyfish figures are the PRIOR measured baseline
> (git `d3f3b06`: 901.34 s wall / 45.19 GiB peak RSS) used as a **reference**.
> BENCH-02 milestone closure strictly requires the fair BOTH-tools run
> (`CRR_VERDICT.md` §2b, option 1). This single-side run validates the 4M-slice
> bucketed projection at human scale and gives real rustkmer peak RSS + wall.

## Method (real, no fabrication)

- Release CLI `target/release/rustkmer count -k 31 --canonical --threads 8
  --size 3000000000 --format binary --input part_001..006 --output crr.rkdb`
  (read-1 only, real `.gz` paths, decompression inside the timed region).
- `--size 3e9` → compact target `next_pow2(ceil(3e9/0.7)) = 2^32` slots × 9 B.
- **median of 3 cold-cache repeats**; `fresh_build` (anti-vacuity release build)
  + `cold_cache.evict` (fsync + posix_fadvise DONTNEED, no root) before EACH.
- **>4 GiB scope escape**: each repeat under `systemd-run --user --scope
  -p MemoryAccounting=yes -p MemoryMax=100G` (cgroup v2). Scope smoke-test
  (`measure_rss.py --self-test`) PASS all 6 before the run.
- Measurement: `/usr/bin/time` maxrss (process RSS, the FAIR metric) + cgroup v2
  `memory.peak`/`memory.current` sampled at 100 ms, counting/write phases split
  at the `count.rs` write marker. Reuses `measure_rss.run_scoped`.
- Runner: `scripts/bench/crr_rk_only.py` (commit `38d1a5c`, unit fix `1e5c22c`).
- **count_validation gate**: `total_kmers == 24827078404`,
  `unique_kmers == 2268474698` — **PASS on all 3 repeats** (exact match to the
  pinned CRR truth; no fabricated totals).

## Measured (median [min, max]; memory GiB, wall s)

| metric | median | min | max |
|---|---|---|---|
| **process peak RSS (GNU time, FAIR)** | **36.752** | 36.752 | 36.753 |
| counting peak (cgroup, page-cache inclusive) | 51.674 | 51.655 | 51.675 |
| end-to-end peak (cgroup, MemoryMax-capped upper bound) | 100.000 | 100.000 | 100.000 |
| wall (s) | 1659.680 | 1654.440 | 1663.170 |
| bucketed temp-disk spill | 25.352 | 25.352 | 25.352 |

- Process RSS is **extremely stable** (36.752–36.753 GiB across 3 cold-cache
  repeats); wall 1654.44–1663.17 s (±0.3%).
- temp-disk spill 25.352 GiB = 2268474698 distinct × 12 B — the **prefix-bucketed
  write (Plan 04) ran at human scale**, RAII temp lifecycle, no mmap.
- cgroup counting peak 51.674 GiB > process RSS 36.752 GiB because cgroup
  `memory.peak` charges reclaimable page cache (input `.gz` reads + gunzip);
  cgroup end-to-end plateaus at the 100 GiB MemoryMax (page cache: input 16.7 GB
  + output ~27 GB + temp ~25 GB). **GNU-time maxrss is the fair metric** matching
  how jellyfish 45.19 GiB was measured; cgroup is a disclosed upper bound.

## Reference comparison (prior measured baselines, NOT a fresh fair run)

| comparison | rustkmer measured | reference | ratio |
|---|---|---|---|
| peak RSS vs jellyfish 2.3.1 | 36.752 GiB | 45.19 GiB | **0.813×** |
| wall vs jellyfish 2.3.1 | 1659.680 s | 901.34 s | 1.841× |
| peak RSS vs pre-Phase-5 rustkmer (DashMap) | 36.752 GiB | 84.91 GiB | 0.433× |
| wall vs pre-Phase-5 rustkmer | 1659.680 s | 2735.79 s | 0.607× |

- **RSS reduction vs pre-Phase-5: −56.7%**; **wall reduction vs pre-Phase-5: −39.3%**.
- 4M-slice bucketed projection 36.116 GiB → measured 36.752 GiB →
  **projection HOLDS** (+1.76%, within the 10% tolerance).
- **RSS beats the jellyfish reference (≤45.19 GiB): YES.**

## BENCH-02 implications (honest)

1. **Memory criterion — empirically supported.** The compact lock-free table +
   prefix-bucketed write delivers a real human-scale peak RSS of **36.752 GiB**,
   below the jellyfish reference 45.19 GiB (0.813×). The Phase-5 memory goal is
   **achieved and measured**, not merely projected. The pre-Phase-5 84.91 GiB is
   cut by 56.7%.
2. **Wall criterion — improved, not parity.** Wall ratio vs the jellyfish
   reference is **1.841×** (down from the pre-Phase-5 3.0352×, a 39.3%
   reduction). This satisfies the runbook's `ratio < 3.04` improvement bar but
   does **not** reach the `stretch ≤ 1.0` full-parity goal — consistent with the
   RESEARCH/verifier MEDIUM/LOW confidence (serial gzip decompression +
   sorted-write costs remain; jellyfish's hash-ordered `.jf` pays no sort).
3. **Formal closure still pending.** This is a single-side measurement against a
   prior baseline, NOT the fair same-conditions both-tools verdict. BENCH-02
   formal closure (both criteria, fair run, `compare_jellyfish.py::verdict_status`
   reachable only when both tools measured CRR) remains **user-scheduled
   (option 1, D-04)**. The verifier's `human_needed` / T15 UNCERTAIN stands until
   that fair run; this measurement is strong supporting evidence, not a substitute.

## Reproduce

```bash
cargo build --release
python3 scripts/bench/measure_rss.py --self-test          # scope smoke (6/6)
python3 scripts/bench/crr_rk_only.py                      # 3 cold-cache repeats (~2.3 h)
python3 scripts/bench/crr_rk_only.py --report-only        # regenerate report from runs
```

Raw evidence (gitignored): `target/benchmarks/crr-rk-only/report.{json,md}` +
`crr-rk-only-repeat{1,2,3}.timeline.json` + `run.log`. Binary sha256
`7e216fa2…` identical across all 3 repeats (source unchanged; the `38d1a5c`
script commit does not affect the rustkmer binary).
