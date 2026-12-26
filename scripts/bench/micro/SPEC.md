# Phase 19 Dense Count Table & L2 Micro Specification (Frozen Before Official Benchmark)

Frozen specification for the Phase 19 `k <= 32` SoA count table (`SoaDenseTable` in
`src/hash/soa_table.rs`, wired into `LocalKmerCounts` via `LocalTable::Dense`).
Code/doc consistency is enforced by `spec_constants_match_document` in
`src/hash/soa_table.rs`. Gate thresholds below were fixed before running the
official Phase 19 microbenchmark and are never relaxed to fit a measurement.

## 1. Bucket layout (exact 10.5 B per slot)

Two-choice cuckoo placement into buckets of `BUCKET_SLOTS = 16` slots backed by three parallel arrays:

| Array | Element type | Bytes per bucket (16 slots) | Bytes per slot |
|---|---|---:|---:|
| `keys` | `u64` (`nb * 16` elements) | `16 * 8 = 128 B` | `8.0 B` |
| `counts` | `u16` (`nb * 16` elements) | `16 * 2 = 32 B` | `2.0 B` |
| `tags` | `u64` (`nb` elements, one packed tag word per bucket) | `1 * 8 = 8 B` | `0.5 B` |
| **Total** | | **`168 B / 16 slots`** | **`10.5 B/slot` exact** |

Lookup touches only the two candidate buckets (`b1`, `b2`), matching 16 nibbles in one `u64` load via SWAR.
`increment_batch_checked` processes mini-batches of 128 keys with software prefetch hints (`prfm`/`_mm_prefetch`) to overlap DRAM latency on large tables.

- `slot_array_bytes() == capacity_slots() * 10.5` exactly (`capacity_slots()` is always a multiple of 16).
- Within a bucket's `u64` tag word, slot `j` (`0..16`) occupies 4-bit nibble `j` (`tags[b] >> (4*j) & 0xF`):
  - nibble `0` (`EMPTY_TAG`) = **empty slot**;
  - nibbles `1..=15` = fingerprint of the stored key (`t = (h >> 40) & 0xF`, with `0` mapped to `1`).
- Tag matching uses an exact zero-borrow SWAR mask (`n0 = x | (x >> 2)`, `n1 = (x >> 1) | (x >> 3)`,
  mask `!((n0 | n1) << 3) & 0x8888_8888_8888_8888`): zero false positives and zero false negatives on 4-bit equality.

## 2. Count exactness and overflow side tables

- `counts` inline holds exact values `0..=65534` (`INLINE_MAX_COUNT = 65534`); `0` is a valid inline
  count because occupancy is carried by the tag nibble, never by `count == 0`.
- Overflow count sentinel `OVERFLOW_SENTINEL = 0xFFFF` (`65535`): exact `u64` count lives in
  `overflow: HashMap<u64, u64, ahash::RandomState>` and is never truncated (`count = 100_000` returns `100_000`).
- Per-key count overflow check against `max_count` (`u32::MAX` in production) fails loud with verbatim message
  `K-mer count overflow reached maximum value <max>` and leaves both key count and local total unchanged (WR-03).
- Unplaced-key side map `unplaced: HashMap<u64, u32, ...>` is only used if a bounded cuckoo kick chain
  (`MAX_KICKS = 256`) fails to place a key (astronomically rare at `alpha <= 0.925`); all lookups, increments,
  seeds, iterations and drains consult it so exactness never depends on placement luck. On Benchmark B and
  the L2 microbenchmark `unplaced.len() == 0` and `overflow.len() == 0`.

## 3. Addressing, capacity and load factor

- Bucket pair (2-choice cuckoo): `h = mix64(key ^ HASH_SEED)` (Stafford 13-variant finalizer, `mix64(0)` for seed).
  - `b1 = ((h as u128 * nb as u128) >> 64)` (Lemire multiply-shift reduction).
  - `b2_raw = ((h2 as u128 * nb as u128) >> 64)` where `h2 = h.wrapping_mul(0x9E3779B97F4A7C15) ^ 0xD6E8FEB86659FD93`;
    if `b2_raw == b1`, `b2 = (b1 + 1) % nb` (guarantees `b1 != b2`).
- Bucket count `nb` is always a **non-power-of-two integer `>= MIN_BUCKETS`**, so slot capacity
  `cap = nb * 16` is always an **even, non-power-of-two** integer (Lemire range reduction, never `& (cap-1)`).
- `MIN_BUCKETS = 5` (`MIN_SLOTS = 80` slots).
- `TARGET_ALPHA = 0.91` (`91 / 100`) for pre-sizing and final normalization.
- `MAX_LOAD = 0.925` (`925 / 1000`, strictly `< 0.93`) grow trigger on insert.
- `GROWTH = 7 / 5` (`1.4x`) emergency growth multiplier (also never smaller than sizing for `TARGET_ALPHA`).
- End-of-count normalization (`normalize_target_alpha`) brings every shard with `len >= MIN_NORMALIZE_LEN (2048)`
  and final load outside `[0.90, 0.93)` to a bucket count targeting `alpha ≈ 0.91`. Because normalization only
  shrinks tables below target alpha, and individual rebuilds swap/drop old arrays immediately, it never creates a
  multi-gigabyte two-table overlap peak.
- Pre-sized table `with_capacity(16_000)` yields `nb = 1099`, `cap = 17_584` slots (`17_584` non-power-of-two),
  `slot_array_bytes = 184_632 B` (`180.3047 KiB`), `alpha = 16_000 / 17_584 = 0.9099181` (in `[0.90, 0.93)`).

## 4. Probe length metric and gate (frozen)

`probe_steps(key)` counts probe work conservatively without undercounting:
- `+1` for each bucket's `u64` tag word loaded for inspection;
- `+1` for each candidate slot whose tag matched and whose `u64` key is compared (early exit on key match).

Frozen hard gates on the 16,000 pre-sized inserted keys (`N_KEYS = 16_000`):
- Amortized slot bytes: **<= 10.5 B/slot** (exact `10.5`).
- Load factor `alpha`: **in `[0.90, 0.93)`**.
- Average `probe_steps` over the 16,000 inserted keys: **<= 4.0**.
- `P99` `probe_steps` over the 16,000 inserted keys: **<= 16**.
- Anti-regression sanity: pure-miss lookup `P99` `probe_steps` also **<= 16** (recorded alongside).

## 5. L2 component microbenchmark specification (frozen)

- Input keys: `N_KEYS = 16_000` fixed pre-encoded keys
  `mix64(i ^ 0xABCDEF1234567890) & ((1u64 << 62) - 1)` for `i in 0..16_000` (62-bit keys in `[0, 2^62)`).
- Initial table: `SoaDenseTable::with_capacity(16_000)` (`cap = 17_584` slots, `alpha ≈ 0.9099`), single-threaded,
  `HASH_SEED = 0x9E3779B97F4A7C15` — **no resize during measurement**.
- Workload (insert + 2-bit parsing/encoding transform on every emitted window):
  - Each of the 16,000 pre-encoded keys `K_i` is decoded from its 62-bit 2-bit packed representation into a
    31-base DNA sequence and re-encoded through the encoder (`encode_kmer` 2-bit pack/unpack path) back to its
    exact key, then inserted/incremented via `SoaDenseTable::increment_checked(key, u32::MAX)` into the pre-sized table.
    Because `K_i` are distinct, the table holds exactly 16,000 keys and never resizes (`alpha = 0.9099`).
  - Also report fresh-fill insert-only rate (16,000 fresh key insertions per fresh pre-sized table) for component attribution.
  - Timing: 1 warm-up pass + `n = 5` repetitions (report median windows/s/core, plus min/max and p25/p75),
    pinned to one core by running sequentially on a single thread (`threads = 1`).
- **Hard gate**: insert + parsing-encoding throughput **>= 20.0 M windows/s/core**.

## 5b. Official L2 micro measured results (recorded after freeze, thresholds unchanged)

Command: `cargo test --release --offline --test p19_micro_gate_tests -- --ignored --nocapture`
Host: aarch64 (Cortex-X925 / Cortex-A725, 20 cores, Linux 7.0.0-1027-nvidia), Rust 1.99.0 release (`lto = true`, `codegen-units = 1`).

| Metric | Measured median | p25 / p75 or all | Frozen gate | Result |
|---|---:|---|---|---|
| Insert + 2-bit decode/encode + `increment_checked` (`M windows/s/core`) | **33.153** | p25 `32.951` / p75 `33.223` (all 6: 32.500–33.461) | `>= 20.0` | **PASS** |
| Steady-state increment + 2-bit decode/encode (`M windows/s/core`) | **64.340** | p25 `63.696` / p75 `64.930` | informational | — |
| Fresh insert-only (`M keys/s/core`) | **38.436** | all 6: 33.897–39.465 | informational | — |
| Load factor `alpha` on 16,000 keys | `0.909918` (`cap = 17,584`) | no resize (`num_slots == 17,584`) | `[0.90, 0.93)` | **PASS** |
| Amortized slot bytes | `10.5` exact | `slot_array_bytes = 184,632` | `<= 10.5` | **PASS** |
| Probe `avg` / `P99` on 16,000 inserted keys | `~3.15` / `7` | `probe_steps` metric in §4 | `avg <= 4.0`, `P99 <= 16` | **PASS** |

## 6. End-to-end per-core baseline & regression guardrail (P19 frozen baseline)

End-to-end per-core throughput baseline is archived in
`scripts/bench/baselines/p19_per_core_baseline.json` (calibrated from the formal P19 n=6 ABBA run
`benchmark_p19_n5.json` on Benchmark B, k=31 `-C`, t20):
- Metric scope: `end_to_end_user_plus_sys_cpu_s` (total process GNU time `user_s + sys_s`, so all
  stages — parsing, counting, sorting, merging/writing — are charged to CPU time; independent of
  thread-count parallel efficiency).
- **Frozen P19 baseline**: **`6.213171` M windows/CPU-s** (median over the 6 RK runs in `benchmark_p19_n5.json`).
- **Hard regression rule**: `scripts/bench/p19_per_core_gate.py check --baseline ... --run-json ...`
  exits `1` (RED) when `current < 0.95 * baseline` (any regression > 5%), `0` otherwise. Unit-tested in
  `scripts/bench/tests/test_p19_per_core_gate.py`.

P19 Benchmark B formal gate result (`benchmark_p19_n5.json`, n=6 per arm ABBA, same-session JF 2.3.1 fixed grid `{80M,160M,320M}`):
- Best JF fixed-grid arm `-s 320M`: wall median `9.3100 s`, maxrss median `3.1021 GiB`, official `--timing` `Counting` median `5.9947 s`.
- RustKmer (`--engine countengine`, default adaptive S1/S2 router, no internal override): wall median `7.5841 s` (`0.8146x` JF, <=1.0x hard gate PASS), maxrss median `3.0053 GiB` (`0.9688x` JF, both `<=1.05x` hard gate and `<=1.0x` stretch PASS), count segment wall median `2.9512 s` (`0.4923x` JF `Counting`, `<=0.8x` gate PASS), CPU/wall median `18.2334` cores (`>=14` PASS), `spill_bytes == 0` on all runs, serial write fraction (bounds + commit fsync)/total wall median `3.97%` (max `4.39%`, conservative with compaction max `5.59%`, `<=25%` PASS), `count_pass = true` (direct full-dump sums identical `261,863,892` / `479,271,168`, 4,000 sampled keys `jellyfish query` exact, `.rkdb` sha256 identical to P15 golden and across all RK reps).
- Compressed `.fq.gz` ratios are recorded in `benchmark_p19_n5.json` (`compressed_gz`) without a P19 hard ratio gate (hard `<=1.05x` deferred to P20–P22 per plan).
