# Scripts Blueprint

## System Overview

Reproducible benchmark, audit-gate, and CI helper scripts (Python standard library + bash) supporting rustkmer's fairness benchmarks, pinned audit contract gate, profile scientific truth gate, and release/contract CI. These are harnesses and gates, not production library code; they invoke the `rustkmer` CLI and comparator tools and verify results against independent oracles.

## Local Interface & Invariants

Direct files in `scripts/`:

- `[scripts/verify_profile_truth_gate.py]` Phase 18 `02-F2` scientific truth gate and `profile` contract verifier; never passes `--lambda` (zero model tuning in profile runs).
- `[scripts/sync_versions.sh]` cross-platform version sync helper (`./scripts/sync_versions.sh <X.Y.Z>` sets the file-based version sources and checks five-source consistency; the git tag is a separate release step).
- `[scripts/benchmark_prefix_vs_fuzzy.sh]` automated prefix-query vs fuzzy-query performance comparison; runs benchmarks and generates comparison reports (`set -e`).
- `scripts/__init__.py` empty package marker.

Invariants:
- The profile truth gate never passes `--lambda` to `profile` (`[scripts/verify_profile_truth_gate.py]`).

Side Effects:
- These scripts spawn the `rustkmer` CLI, write reports/version updates, and run performance comparisons (`[scripts/benchmark_prefix_vs_fuzzy.sh]`, `[scripts/sync_versions.sh]`).

## Subdirectories & System Boundaries

- `bench`: [./bench/EGM.md](./bench/EGM.md) — Python benchmark & verification harness: fairness comparisons against Jellyfish (count/merge/query/dump), phase exit gates, and mechanical report rendering. Child [./bench/multi_tool/EGM.md](./bench/multi_tool/EGM.md) is the Phase 19 pinned multi-tool fair benchmark (driver runs rustkmer/Jellyfish/KMC/meryl; DSK aligner support is optional/secondary and not run by the driver; independent-oracle `count_pass`, ABBA driver, Docker re-exec).
- `audit_gate`: [./audit_gate/EGM.md](./audit_gate/EGM.md) — SHA-256-pinned audit contract gate: locks upstream scripts + patch, applies the C11 DNA-decode patch to a temp copy, builds CLI + isolated PyO3 venv, runs the upstream suites and native v3 contract test, evaluates per-phase invariants with a monotonic fix ratchet. Child [./audit_gate/upstream/EGM.md](./audit_gate/upstream/EGM.md) holds the deterministic reproduction suites.
- `ci`: [./ci/EGM.md](./ci/EGM.md) — standalone release & contract CI gate and packaging helpers (Python stdlib + one bash coverage gate).

## Global Invariants

- Benchmarks verify counts against independent Python oracles (`count_pass`); totals are direct sums, never histogram sums; tool versions and alignment flags are pinned; arms run symmetric ABBA blocks (`[scripts/bench/multi_tool/count_pass.py:verify_full_against_oracle]`, `[scripts/bench/multi_tool/run_benchmark.py:main]`).
- `audit_gate` locks upstream scripts by SHA-256 and never mutates the repository; the fix ratchet is monotonic (`[scripts/audit_gate/run_gate.py]`).

## Global Side Effects

- Spawn comparator/tool binaries (rustkmer, Jellyfish, KMC, meryl), `/usr/bin/time`, and `docker`; write result JSON, provenance manifests, and reports; create temp scratch/work dirs cleaned on exit; container inputs mounted read-only at identical absolute paths (`[scripts/bench/multi_tool/run_benchmark.py:run_inside_container]`, `[scripts/audit_gate/upstream/reproduce_addendum_bugs.py:Suite.build_fixtures]`).

## System Verification

- Run: `python3 -m unittest discover -s scripts/<dir>/tests` (per subdirectory; recorded, not executed here)
