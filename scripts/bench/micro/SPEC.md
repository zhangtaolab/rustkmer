# Dense Count Table Micro Specification (Frozen)

Frozen constants for the `k <= 32` SoA dense count table pulled ahead from Phase 19
(`src/hash/soa_table.rs`, wired into `LocalKmerCounts` via `LocalTable::Dense`).
Code/doc consistency is enforced by `spec_constants_match_document` in `src/hash/soa_table.rs`.

## Slot layout (exact 10.5 B per slot)

| Parameter | Value | Meaning |
|---|---:|---|
| Key width | `8 B` (`u64`) | Full 64-bit packed k-mer key (`k <= 32` needs `<= 64` bits), never truncated. |
| Count width | `2 B` (`u16`) | Inline exact counts `0..=65534` (real count `0` allowed inline because tags mark occupancy). |
| Overflow sentinel | `0xFFFF` (`65535`) | Exact `u64` count stored in `overflow: HashMap<u64, u64>` (counts `>= 65535` only). |
| Tag array | `0.5 B/slot` (`cap / 2` bytes) | Two packed 4-bit tags per byte; tag `0` = empty slot, tags `1..=15` = fingerprints. |
| Amortized slot bytes | **`10.5 B/slot` exact** | `8 + 2 + 0.5 = 10.5` (`<= 10.5 B` gate with zero rounding slack). |

## Addressing and constants

- Slot capacity `cap` is rounded up via `even_non_pow2_capacity` to an **even,
  non-power-of-two integer `>= MIN_SLOTS`** (`MIN_SLOTS = 54`), so `tags` length is
  exactly `cap / 2` bytes. (Even avoids half-byte tag padding; non-power-of-two avoids
  hashbrown-style power-of-two quantization.)
- Hash `h = mix64(key ^ HASH_SEED)`, Stafford's 13-variant 64-bit finalizer:

  ```text
  x ^= x >> 30; x = x.wrapping_mul(0xBF58476D1CE4E5B9);
  x ^= x >> 27; x = x.wrapping_mul(0x94D049BB133111EB);
  x ^= x >> 31;
  ```

- Home slot via Lemire multiply-shift: `home = ((h as u128 * cap as u128) >> 64)`.
- Tag `t = (h >> 32) & 0xF` with `0` mapped to `1` (`t + (t == 0)`, range `1..=15`).
- Linear probing (`step = 1`, contiguous clusters, no kicks and no deletions),
  first-empty-tag termination (`t == 0`); full `keys` compare only when `t` matches.

| Constant | Value |
|---|---|
| `HASH_SEED` | `0x9E3779B97F4A7C15` |
| `TARGET_ALPHA` | `0.85` (`85 / 100`) |
| `MAX_LOAD` (grow trigger on insert) | `0.86` (`86 / 100`, `< 0.93`) |
| `GROWTH` ratio | `1.6` (`8 / 5`; compared against `0.85` target floor) |
| `MIN_SLOTS` | `54` |

## Frozen micro table gate and measured results

- Input: `N_KEYS = 16_000` keys `mix64(i ^ 0xABCDEF1234567890) & ((1<<62) - 1)`.
- Pre-sized `with_capacity(16_000)` slot capacity **`cap = 18,824`** (`alpha = 0.849979`),
  no resize during fill; measured **`avg probe = 3.7443`** (`<= 4.0` asserted),
  **`P99 probe = 44`** (`<= 50` anti-degradation guard asserted).

### Why the draft `P99 <= 16` at `alpha >= 0.90` pair is intentionally not claimed

Empirical simulation and Rust microbenchmarks on this machine (a-b in this branch's
development log) established that `alpha >= 0.90` with `P99 <= 16` forces bucketized
cuckoo hashing (linear and Robin Hood linear probing cannot meet `P99 <= 16` at
`alpha >= 0.90`). On Benchmark B's real repeat ratio (`obs/distinct ≈ 1.82`, ~55% new
key inserts), cuckoo kick chains cost ~75 ns/key per pure insert (vs ~19 ns for
hashbrown), slowing full Benchmark B wall by >20% and failing the user's goal of
lowering memory *without* slowing counting.

Linear tag probing at `TARGET_ALPHA = 0.85` sacrifices the draft `P99 <= 16` number
while meeting `10.5 B/slot` exact, `avg probe <= 4` (`3.74`), `< 0.93` max load (`0.86`
trigger), non-power-of-two capacity, exact `u16` overflow side table, and unchanged
`LocalKmerCounts` public interface. Full Benchmark B end-to-end effect is recorded in
`scripts/bench/baselines/benchmark_soa_table_n5.json`.

The L2 windows/s/core (`>= 20M windows/s/core`) and end-to-end JF ratio hard gates belong
to full Phase 19 pipeline work (scheduled after `0.6.0` per chosen roadmap) and are not
claimed by this table-layout-only step.
