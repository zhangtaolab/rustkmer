# CRR1936095 BENCH-02 verdict runbook — **MANUAL / USER-SCHEDULED** (D-04, 05-V9)

> **STATUS: MANUAL / USER-SCHEDULED. This file is DOCUMENTATION ONLY.**
> No plan, task, script, or automation hook may auto-launch the CRR1936095
> verdict run. The full count+compare is scheduled by the **user**. This runbook
> records the *exact fair methodology* so the user-scheduled run is reproducible
> and the verdict is honest. **BENCH-02 is NOT claimed achieved here.**

Phase 5 / plan 05-03 / Task 3 / validation gate **05-V9 = MANUAL/user-scheduled**.
Threat mitigations: **T-05-07** (tampering / honest verdict) and **T-04-10**
(structural verdict guard). See `05-CONTEXT.md` D-04/D-05, `05-VALIDATION.md`
05-V9, `PROTOCOL.md` §2/§3/§5, and `compare_jellyfish.py`.

---

## 0. Why this is user-scheduled (and NOT "deferred / absent")

- **jellyfish 2.3.1 IS PRESENT on this host** at `/home/forrest/.local/bin/jellyfish`
  (on `PATH`; `jellyfish --version` → `jellyfish 2.3.1`). The pinned release
  tarball build (PROTOCOL §6a, tag v2.3.1 / commit 005774a) is already installed.
- The verdict is **user-scheduled because the user STOPPED the prior jellyfish
  leg** of an earlier re-run (D-04). It is **NOT** because jellyfish is absent.
  Respect that timing: do not restart the leg without the user scheduling it.
- The CRR1936095 clean read-1 split parts **are present locally** at
  `/home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/` (part_001..006, integrity
  allowlist below). They are a legitimate integrity-backed split, **not**
  download fragments.
- On a host **without** jellyfish (or without the dataset), `compare_jellyfish.py`
  emits `NOTICE: …` and `verdict_status="deferred"`, exit 0 (skip-with-notice,
  BENCH-04/D-05). It **never fabricates** a verdict. The Phase-4-era docstring in
  `compare_jellyfish.py` saying "jellyfish absent" is stale for this host.

**Yeast (SRR3265401) stays `methodology_validation` only.** It is ~12 Mb, NOT the
human-scale milestone, so it can NEVER satisfy the BENCH-02 milestone SC (D-09).

---

## 1. Inputs — integrity allowlist (read-1 only, never fragments)

Use **ONLY** these six verified clean read-1 split parts (name + bytes + MD5
pinned in `compare_jellyfish.py::CRR_CLEAN_PARTS`, WR-02). Their `.part`
substring is exempted **only** for these exact verified files; the fragment
markers (`.part*`, `.tail*`, `.assembling`, `.attempt`, `.prefix`) stay strict
for everything else (T-04-05).

| file | bytes | md5 |
|---|---|---|
| CRR1936095_r1.part_001.fq.gz | 2785381389 | 7cd064adc9961298082e522ee3ffde95 |
| CRR1936095_r1.part_002.fq.gz | 2785358849 | a45641ca6fda73c55a1714becc56c287 |
| CRR1936095_r1.part_003.fq.gz | 2785356466 | d08afe64ad6f989b93f7b2e8f1eeea58 |
| CRR1936095_r1.part_004.fq.gz | 2785358919 | 3c986e569072aa2145312415a5bbc779 |
| CRR1936095_r1.part_005.fq.gz | 2785372042 | 63a29a618450005750ca8e4a0b2dbbe0 |
| CRR1936095_r1.part_006.fq.gz | 2785388289 | 3ce3d45eee1e0b1a34d03bad2a27c8c2 |

Directory: `/home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/`. Open the source
**READ-ONLY**; never corrupt it or fabricate totals (trust boundary: slice
generator / verdict → real data).

**Expected count_validation (k=31, canonical, read-1):**
`total_kmers == 24827078404`, `unique_kmers == 2268474698`
(= jellyfish **Total** / **Distinct**; terminology mapping PROTOCOL §4 —
rustkmer `unique_kmers` is DISTINCT cardinality, NOT jellyfish "Unique").

---

## 2. Fair matched settings (PROTOCOL §2/§3)

Both tools: **k=31, canonical (`-C`), 8 threads, decompression counted, fresh
process per repeat, median of 3 cold-cache repeats.** Plain exact counting only
— NO `--bf-size`/`-L`/`-U` (rustkmer) and NO `bc`/`--bf-size`/`--L`/`--U`/
reduced `--out-counter-len` (jellyfish), which would change the counted set.

- **rustkmer** `--size 3000000000` (initial capacity for ~2.27 B distinct;
  compact target `next_pow2(ceil(3e9/0.7)) = 2^32` slots). Real `.gz` paths
  (NEVER a stdin pipe — pitfall 9). `cargo build --release` FIRST; record git
  SHA + rustc version (stale/debug-binary pitfall 7).
- **jellyfish** `-s 8589934592` sized via `jellyfish mem -m 31 --mem 80G`
  (uppercase `G` suffix required by 2.3.1). Size `-s` to hold all distinct
  k-mers in memory so there is **NO disk spill / auto-merge inside `count`**
  (which would unfairly penalize jellyfish, PROTOCOL §3). `-g generators -G 2`
  so jellyfish spawns its own `gunzip -c` decompression (counted in wall + RSS).
- **Cold cache per repeat:** `cold_cache.py::evict` (`fsync` +
  `posix_fadvise(POSIX_FADV_DONTNEED)`, no root) before EACH repeat; run
  workloads SEQUENTIALLY (one CLI at a time) so peak RSS is not contaminated.

### 2a. >4 GiB memory-bounded scope escape (REQUIRED on this worker)

The Hermes worker has a **4 GiB** memory cap; the CRR counting table alone is
~36 GiB (2^32 slots × 9 B). Every >4 GiB measurement MUST run under a
memory-bounded systemd user scope (cgroup v2), e.g.:

```bash
systemd-run --user --scope --quiet --unit=<unique> --collect \
  -p MemoryAccounting=yes -p MemoryMax=<budget> -- <cmd>
```

`measure_rss.py` implements this escape and samples the scope's cgroup v2
`memory.peak` / `memory.current` to separate counting vs write phases. **Never**
lower `perf_event_paranoid` or change system settings. Smoke-test the scope
(`measure_rss.py --self-test`) before any large run (T-05-06).

### 2b. Exact fair commands (the user-scheduled run)

rustkmer (read-1 only, real `.gz` paths, decompression inside the timed region
via the release CLI which reads `.gz` directly):

```bash
cargo build --release   # FIRST; record git SHA + rustc version
/usr/bin/time -f 'elapsed_s=%e maxrss_kb=%M exit=%x' \
  target/release/rustkmer count -k 31 -C --threads 8 --size 3000000000 \
  --format binary \
  -i /home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/CRR1936095_r1.part_001.fq.gz \
     /home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/CRR1936095_r1.part_002.fq.gz \
     /home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/CRR1936095_r1.part_003.fq.gz \
     /home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/CRR1936095_r1.part_004.fq.gz \
     /home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/CRR1936095_r1.part_005.fq.gz \
     /home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/CRR1936095_r1.part_006.fq.gz \
  -o crr.rkdb 2> time_rustkmer.log
```

jellyfish (generators = decompression counted; `-s` sized via `--mem 80G`):

```bash
ls /home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/CRR1936095_r1.part_00{1,2,3,4,5,6}.fq.gz \
  | xargs -n 1 echo gunzip -c > generators
/usr/bin/time -f 'elapsed_s=%e maxrss_kb=%M exit=%x' \
  jellyfish count -m 31 -s 8589934592 -t 8 -C -g generators -G 2 -o crr.jf \
  2> time_jellyfish.log
```

Wrap each in the §2a scope escape with a budget above the expected peak. Repeat
3× with cold-cache evict between repeats; take the **median**; record min/max.

---

## 3. The verdict producer + structural guard (T-04-10)

The **only** verdict producer is `compare_jellyfish.py::verdict_status`
(`scripts/bench/compare_jellyfish.py:120-145`). It is structurally gated:

```text
not actually measured                 -> "deferred"
measured, scope != CRR1936095         -> "methodology_validation"   (yeast)
measured CRR1936095, both medians     -> "beat" / "match" / "slower"
```

A milestone verdict (`match`/`beat`/`slower`) is reachable **ONLY** when
`input_scope == "CRR1936095"` AND that dataset was **actually measured** (both
tools ran, exit 0, count_validation passed: total 24827078404 / unique
2268474698). `_assert_verdict_guard` re-checks this at report-emit time;
`--guard-self-test` proves the full truth table. **No code path labels yeast or
a skipped run as the BENCH-02 milestone.**

### compare_jellyfish.py invocation (user-scheduled)

```bash
# Dry-run first: prints the EXACT matched protocol command lines, executes nothing.
python3 scripts/bench/compare_jellyfish.py --dry-run \
  --dataset /home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/CRR1936095_r1.part_00{1,2,3,4,5,6}.fq.gz \
  --threads 8 --repeats 3 --mem-budget 80G

# Prove the structural guard truth table (no data needed).
python3 scripts/bench/compare_jellyfish.py --guard-self-test

# The actual fair verdict run — USER-SCHEDULED ONLY (D-04). Do NOT auto-launch.
python3 scripts/bench/compare_jellyfish.py \
  --dataset /home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/CRR1936095_r1.part_00{1,2,3,4,5,6}.fq.gz \
  --threads 8 --repeats 3 --mem-budget 80G
```

`--yeast` exercises the methodology on the two CLEAN SRR3265401 files
(`data/SRR3265401/input/SRR3265401_1.fastq.gz` + `_2.fastq.gz` ONLY — never the
`.part*`/`.tail*`/`.assembling`/`.attempt`/`.prefix` fragments) and is labelled
`methodology_validation`, never the milestone.

---

## 4. Sort-asymmetry disclosure (PROTOCOL §5, pitfall 4)

rustkmer `.rkdb` is **SORTED by default** (`--sort` is a retained no-op alias;
`--no-sort` disables sorting). Sorting adds wall-clock that jellyfish's
hash-ordered `.jf` does **not** pay.

- **PRIMARY comparison:** each tool's DEFAULT count-to-binary (the real CLI path
  users run). **Disclose the sort asymmetry in the verdict notes.**
- **OPTIONAL secondary variant:** rustkmer `--no-sort` reported SEPARATELY to
  isolate counting cost from sorting cost. **Never mix the two variants.**
- **Full-set equality (pitfall 4):** compare DECODED `(k-mer, count)` SETS, never
  file bytes — jellyfish dump is hash-ordered, rustkmer `.rkdb` is sorted. Byte
  comparison of the two files is MEANINGLESS (different orders).

---

## 5. BENCH-02 acceptance (honest, no fabricated baseline)

BENCH-02 is achieved ONLY when a fair measured CRR1936095 run shows BOTH:

1. **End-to-end peak RSS ≤ jellyfish 45.19 GiB** (measured jellyfish 2.3.1 CRR
   peak). This requires the **Plan 04 prefix-bucketed write** — the keys-only
   end-to-end projection (counting table 36 GiB + keys sort ~16.9 GiB ≈ 52.9 GiB
   model) **exceeds** 45.19 GiB, so the bucketed-write gate is engaged. The
   pre-Phase-5 rustkmer CRR end-to-end was **84.91 GiB**.
2. **Wall parity: ratio < 3.04, stretch ≤ 1.0.** **Wall parity is MEDIUM/LOW
   confidence** — serial gzip decompression + sorted-write costs remain, so a
   wall win is NOT guaranteed even when RSS wins.

**Report honestly.** The 4M-slice CRR projection in
`target/benchmarks/report-rss-compact.md` is labelled `methodology_validation`
(a projection, NOT a measured CRR result). **BENCH-02 is NOT claimed** until the
user-scheduled fair CRR run proves both criteria. No fabricated baseline.

---

## 6. Gate cross-references

- **05-V9 = MANUAL/user-scheduled** (this runbook; documentation only, no
  automation hook; behavioral no-auto-launch enforced via the plan `fails_when`).
- **05-V10** deps/FFI/wheel gates: `cargo tree -e normal` zero new concurrent-map
  deps (forbidden alternation `flurry|scc|papaya|atomig|elsa`; crossbeam-epoch is
  rayon's pre-existing transitive, deliberately excluded); `Cargo.toml`/`Cargo.lock`
  byte-unchanged; no new `unsafe`/C-C++ FFI (D-05); fmt/clippy/full-suite/golden/
  wheel green.
- **T-05-06** (DoS/host memory): scope escape + smoke test + cold-cache + release
  guard. **T-05-07 / T-04-10** (tampering/honest verdict): structural guard +
  user-scheduled + methodology_validation labelling + sort disclosure.
  **T-05-SC** (cargo installs): cargo-tree gate, no install task.
