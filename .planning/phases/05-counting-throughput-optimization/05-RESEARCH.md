---
phase: 05-counting-throughput-optimization
title: "Counting Throughput Optimization — Compact Lock-Free k-mer Table (Jellyfish-Inspired, Pure Rust)"
date: 2026-12-22
status: complete
requirements: [BENCH-02, BENCH-01, BENCH-03, BENCH-04, DENSE-01, DENSE-02, DENSE-03, FOUND-01, FOUND-03]
researcher: gsd-phase-researcher (Hermes subagent)
confidence: HIGH on design/memory math (local-source VERIFIED + executed probes); MEDIUM on wall-clock parity (unmeasured); verdict run user-scheduled (D-04)
---

# Phase 05 Research: Counting Throughput Optimization

> **DESIGN CORRECTION (planner, executed-probe grounded — implement A1′, NOT A1):** Design A1 below (§2, §10.3–10.4) is **SUPERSEDED by A1′** in `05-01-PLAN.md`. A1's single word `[raw|count]` carries no reprobe index, so (a) iteration j-search is vacuous (the acceptance `home(K)==s-T_j` holds for EVERY j → j=0 always wins → mis-reconstructs reprobed entries; probe k=21/load 0.366 → 553/3000 wrong) and (b) raw-only lookup aliases distinct keys sharing high bits. The research's own "5000/5000" probe ran at load ~5.8e-7 (no reprobing) so never exercised this. **A1′ adds an `AtomicU8` reprobe sidecar (1 B/slot, value j+1)**; lookup uses home-compare verification, iteration reconstructs from stored j. Probe-verified recon/lookup/falsehit=0 across k∈{1,5,15,21,31,32}, load≤1.0, incl same-raw aliasing stress. Revised memory: counting **36 GiB** (9 B/slot), keys-only end-to-end **52.9 GiB**, bucketed **36.1 GiB**. Also §10.3's "Inv·T_j linearity" shortcut is **INVALID** (triangular probing is integer addition mod 2^lsize, not GF(2) XOR). Capacity floor: raw_bits=2k−lsize≤32 → k=31 needs lsize≥30; below floor the facade keeps DashMap. This is D-01 layout discretion; counts/format/API unchanged.

## 1. Phase Requirements

| ID | Status | Requirement (abridged, verbatim source in REQUIREMENTS.md) | Phase-05 obligation |
|----|--------|-------------------------------------------------------------|---------------------|
| **BENCH-02** | **OPEN (primary)** | "rustkmer matches or beats **Jellyfish2** on counting speed on the CRR1936095 human-scale dataset, under fair methodology (cold cache, decompression counted, matched k / canonicalization / input settings)" — measured NOT met: wall ratio **3.0352**, RSS ratio **1.879** (`REQUIREMENTS.md:34`, report `target/benchmarks/jellyfish-compare-crr/report.md`) | Replace sharded DashMap core with compact lock-free table; cut peak RSS toward ~45 GiB and wall toward parity. **Not claimed achieved until a fair CRR median-of-3 run proves it (user-scheduled, D-04).** |
| BENCH-01 | checked (guard) | Reproducible harness, CI regression gate | Harness (`scripts/bench/`) must keep working; slice gate stays green |
| BENCH-03 | checked (guard) | Reports peak memory alongside wall-clock | New memory profile must be reported honestly (counting vs write phase) |
| BENCH-04 | checked (guard) | Degrades to slice/synthetic without CRR data | Slice + synthetic differential paths preserved |
| DENSE-01/02/03 | checked (guard) | u64 dense storage, .rkdb v2 transparent, canonical counts exact | Dense path stays u64-width; **.rkdb v2 byte-identical (sorted mode)**; counts identical to DashMap oracle. NOTE: `dense_memory_tests.rs` payload-ratio constants (0.4..=0.7, `table.rs:1544-1564`) model DashMap overhead and will need a deliberate, documented update for the new table |
| FOUND-01/03 | checked (guard) | CI fmt/clippy/test/wheel; single .rkdb writer | No new warnings; write path stays delegated to `format.rs` canonical writer (`count.rs:766-779`) |

[VERIFIED: /home/forrest/Github/rustkmer/.planning/REQUIREMENTS.md:25-46 — read in full this session]

## 2. Summary

Phase 05 replaces the `DashMap<u64,u32>` Dense counting core with a **custom open-addressing lock-free table of `AtomicU64` words**, reimplementing jellyfish 2.3.1's design in **pure Rust (D-05 hard constraint: no C/C++ FFI)**. The jellyfish design was extracted directly from the local checkout `/home/forrest/Github/Jellyfish` (tag `v2.3.1-7-g47f7ffe`) with verbatim source quotes (§7). The recommended rustkmer design ("**A1**") is simpler than jellyfish's packing because rustkmer's constraints differ (exact u32 counts, no disk spill, k≤32 dense only):

- **One 64-bit atomic word per slot: `[raw_key:30 bits][count:32 bits]`, word `0` = empty.** For k=31 (62-bit key) at 2^32 slots, the low 32 key bits are *implied by the slot position* through an invertible GF(2) matrix hash; only the top 30 bits are stored. Full u32 count fits — no 7-bit counter, no large-bit overflow chain, no straddling blocks, no set bits.
- **Triangular (quadratic) reprobing** `T_j = j(j+1)/2`, limit 126, power-of-two capacity — jellyfish's exact policy (VERIFIED `lib/storage.cc:13-42`), probe-distinctness and probe-length statistics confirmed by executed simulation (§10.5).
- **CAS insert (`0 → raw<<32|1`) and CAS increment (saturating at `u32::MAX`, returning `Err` exactly like the DashMap path)**; no deletions ⇒ no tombstones ⇒ probe-until-empty is correct; count monotonicity ⇒ no ABA during counting.
- **Memory (executed computation, §10.9): counting peak ≈ 32.0 GiB** (2^32 × 8 B; load 0.528 at 2.27 B distinct; **15.15 B/distinct**) vs today's measured **84.91 GiB (40.2 B/distinct)** and jellyfish's measured **45.19 GiB (21.4 B/distinct)**. The sorted-write phase adds a keys-only `Vec<u64>` (+16.9 GiB → ~48.9 GiB end-to-end peak, 1.08× jellyfish); an optional **prefix-bucketed sorted write** (carry counts, no keys Vec) holds peak at ~32.2 GiB (0.71× jellyfish) — gated on measurement per D-03.
- **No Rust crate meets the memory target** (§8): dashmap/flurry/scc/papaya/elsa all store full keys plus per-entry metadata/GC overhead; atomig/crossbeam-epoch/seize are primitives, not maps. The custom table needs **zero new dependencies** (`std::sync::atomic::AtomicU64` + existing rayon).
- The GF(2) "Scheme M-linear" hash/reconstruction was **validated by executed probe: 5000/5000 random 62-bit keys reconstructed exactly, including triangular-reprobe backtracking** (§10.3).
- Validation Architecture (§15) is included (nyquist_validation=true): differential vs DashMap oracle, golden vectors, slice peak-RSS via `/usr/bin/time` + cgroup sampling, and the user-scheduled CRR median-of-3 cold-cache verdict methodology.

**Honest verdict posture:** yeast remains `methodology_validation` only; BENCH-02 stays open until the fair CRR run. Wall-clock parity is plausible (lock-free CAS + compact locality vs per-shard RwLock convoys) but **unmeasured** — MEDIUM confidence; the 3.04× gap also includes serial gzip decode and sorted-write cost, which this phase does not remove.

## 3. User Constraints (locked — from 05-CONTEXT.md)

Read in full this session: `/home/forrest/Github/rustkmer/.planning/phases/05-counting-throughput-optimization/05-CONTEXT.md` (114 lines, committed at `91b7a8f`).

- **D-01 (costly to reverse):** custom open-addressing lock-free table packing key+count into one atomic word (jellyfish-style); target ~20 B/entry vs DashMap ~37 B/entry (85 GiB for 2.27 B distinct) → ~45 GiB; eliminate per-shard RwLock contention; CAS-based increment; power-of-two capacity with bounded load factor. *(CONTEXT says "linear probing" in D-01 but "quadratic reprobing" in the specifics; the discretion clause explicitly covers probe sequence. Recommendation: triangular/quadratic — jellyfish-proven, distinct probes at power-of-two sizes, avoids primary clustering at load 0.53; §10.5.)*
- **D-02:** rewrite Dense (k≤32, u64) first; Wide (k>32, u128) stays compatible and differential-aligned, NOT rewritten this phase.
- **D-03:** land compact table first, MEASURE peak RSS on CRR, then decide on Chorus3-style window-partition+spill. Do not pre-commit to spill.
- **D-04 (informational):** iterate on the 4M-record slice; the CRR median-of-3 cold-cache verdict (~3 h) is **USER-scheduled — do not auto-launch**. The user stopped the jellyfish leg of the prior re-run; respect that timing.
- **D-05 (HARD):** "Implementation MUST be pure Rust — NO C or C++ FFI; do not bind/link/compile jellyfish C++ code. Reference jellyfish's design/algorithms/bit-layout (local source `/home/forrest/Github/Jellyfish`) and Chorus3, but reimplement in Rust." Reversible.
- **Locked constraints:** .rkdb v2 byte-identical (20-byte records: 16 B key + 4 B count; `format.rs:909-913` `RECORD_SIZE: u64 = 20`, 42-byte header); release golden vectors (`tests/golden_sha256_tests.rs`, 5 tests) pass; Python API + CLI flags preserved; exact u32 counts saturating at `u32::MAX`; canonical = min(forward, revcomp); invalid-base windows skipped; `total_kmers += counted` per record; `unique_kmers`/`filtered_entry_count` semantics preserved.
- **Deferred (do not plan as committed work):** window-spill (D-03 gate), Wide rewrite, rusty-alloc allocator A/B (Chorus3 15% significance threshold pattern), parallel decompression, CRR verdict run (user).
- **Chorus3 caveat (CONTEXT):** `dense.rs` is direct-addressed 4^k — INFEASIBLE at k=31 (1 EiB) and saturates at 3; adapt the *packing idea* to sparse open addressing, not the addressing.

**Correction to CONTEXT phrasing (source-verified):** CONTEXT/user notes say "only the low bits are stored". The jellyfish source stores the **HIGH (MSB) raw bits** and implies the **LOW lsize bits** from the slot index: `akey |= key.get_bits(implied_copy, to_copy) << offsets_.reprobe_len()` with `implied_copy = std::min(key_len_, lsize_)` [VERIFIED: large_hash_array.hpp:530-534]. The memory math is identical either way; the planner must implement **store-high/imply-low** (storing only low bits would be unrecoverable — the hash needs the high bits; §10.3).

## 4. Pure-Rust Constraint (D-05 — explicit note)

- The counting core MUST be implemented with `std::sync::atomic::AtomicU64` (and std containers for auxiliary buffers). **No `bindgen`, `cc`, `cmake`, C/C++ source, or jellyfish linkage anywhere in the plan.** Jellyfish is a *design reference only*; its code is dual-licensed `BSD-3-Clause OR GPL-3.0` [VERIFIED: Jellyfish/lib/storage.cc:1-7 header] — reading it is fine, copying code into the repo is not (license + constraint).
- **Pre-existing native FFI is out of scope, not a violation:** `Cargo.toml` already depends on `xz2 = "0.1"`, `bzip2`, `flate2` (zlib) for compression [VERIFIED: Cargo.toml read this session]. D-05 forbids *new* C/C++ FFI for the counting implementation; it does not demand rewriting the compression stack. Plans must not add native dependencies.
- **Verification for the planner:** (a) `Cargo.toml` diff shows zero new dependencies (ideally zero new crates at all); (b) `cargo tree -e normal` contains no new `-sys`/`bindgen` crates; (c) no `unsafe` beyond what std atomics require (the A1 design needs **no unsafe at all** — `Vec<AtomicU64>` is safe Rust); (d) CI wheel build (FOUND-01) stays green.
- Chorus3 reference is also pure Rust — its packing/lifecycle ideas transfer without FFI.

## 5. Phase Scope & Boundaries

**In scope:** new compact Dense table module; `KmerCounter` facade preservation (`increment`, `increment_no_total`, `add_total_kmers`, `get_count`, `total_kmers`, `unique_kmers`, `filtered_entry_count`, `for_each_entry`, `get_all_counts`, `merge`, `memory_usage`, `max_count` builder); count-command hot path integration; differential + golden + concurrency tests; slice peak-RSS measurement; honest reporting.

**Out of scope:** Wide (k>32) rewrite (D-02 — DashMap stays, differential-aligned); window-spill (D-03 gated); merge/query pipeline changes (Phases 2–4 landed); CLI flag surface changes; Python API changes; parallel gzip decode; allocator swap; the CRR verdict run itself (user-scheduled, D-04).

## 6. Architectural Responsibility Map

| Component | Today (VERIFIED source) | Phase-05 change |
|---|---|---|
| `src/hash/table.rs` `CounterTable::Dense` | `DashMap<u64,u32>` (`table.rs:37-43`); `bump_entry!` holds shard write-lock for get+insert (`:45-83`); `HASH_OVERHEAD_PER_ENTRY=24` (`:16`), `COUNT_BYTES=4` (`:19`) | Replace internals with `CompactTable` (new `src/hash/compact.rs`); keep enum variant name or add `Compact` — facade signatures unchanged |
| `increment_no_total` (`table.rs:279-353`) | shard-lock entry API; overflow → `Err("K-mer count overflow reached maximum value {}")`; new insert → `unique_kmers.fetch_add(1, Relaxed)` | CAS loop with identical semantics (saturation + Err + unique counter) |
| `add_total_kmers` (`table.rs:260`) | `AtomicU64::fetch_add(Relaxed)`, batched per chunk (`count.rs:29` `CHUNK_SIZE=4096`) | unchanged |
| `count.rs` hot path (`:370-434`) | `RollingKmerEncoder` + `increment_no_total` per window; overflow Err propagates (aborts run) | unchanged call pattern; only the table behind it changes |
| `for_each_entry` (`table.rs:484-590`) | sorted: keys-only `Vec<u64>` → `sort_unstable` → per-key `get`; unsorted: DashMap iteration | same contract; iteration = slot scan + key reconstruction (§10.8) |
| `src/kmer/encoding.rs` | `RollingKmerEncoder::push` (`:416-455`): invalid base → reset+None; canonical = `forward.min(reverse)`; A=0/C=1/G=2/T=3 (`:1-30`) | unchanged (already matches jellyfish mer_dna; §7.8) |
| `pyo3/src/counter.rs` | `new(kmer_length, canonical=false, initial_capacity=1000, threads=None)`; getters total/unique/kmer_length/canonical_mode/memory_usage; add_kmer/add_sequence/add_from_fasta/add_from_fastq/save_database/get_stats/is_empty/get_count/reset/get_all_counts/`__repr__` | unchanged signatures; `memory_usage` model updates to the new layout |
| `.rkdb` writer (`count.rs:716-779` → `format.rs`) | single canonical writer; 42-B header + 20-B records; sorted default (D-09, `count.rs:64-71`) | unchanged bytes (sorted mode) |

## 7. Reference Design Extraction — Jellyfish 2.3.1 (LOCAL source, VERIFIED)

Provenance: `/home/forrest/Github/Jellyfish`, `git describe` = **`v2.3.1-7-g47f7ffe`**, HEAD `47f7ffe` ("Merge branch 'master-to-main'") [VERIFIED: terminal git log/describe this session]. All quotes below were read directly from these files this session (file:line given). License header: "This work is dual-licensed under 3-Clause BSD License or GPL 3.0" [VERIFIED: lib/storage.cc:1-7].

### 7.1 Implied key bits — the main memory win

`include/jellyfish/large_hash_array.hpp:105-115` (`usage_info::mem`), verbatim:

```cpp
size_t mem(size_t size) {
  uint16_t lsize(ceilLog2(size));
  size_t asize((size_t)1 << lsize);
  reprobe_limit_t areprobe_limit(reprobe_limit_, reprobes_, asize);
  uint16_t raw_key_len(key_len_ > lsize ? key_len_ - lsize : 0);
  Offsets<word> offsets(raw_key_len + bitsize(areprobe_limit.val() + 1),
                        val_len_, areprobe_limit.val() + 1);
  return div_ceil(asize, (size_t)offsets.block_len()) * offsets.block_word_len() * sizeof(word)
    + sizeof(array_base) + sizeof(Offsets<word>);
}
```

[VERIFIED: large_hash_array.hpp:105-115]. The ctor mirrors it: `lsize_(ceilLog2(size)), size_((size_t)1 << lsize_), ... raw_key_len_(key_len_ > lsize_ ? key_len_ - lsize_ : 0)` [VERIFIED: :156-167]. **For k=31 (key_len=62) at 2^32 slots: raw_key_len = 62−32 = 30 stored bits; the low 32 bits are implied by the slot index.** At jellyfish's own CRR config (2^33 slots): raw = 29 bits.

Key recovery on iteration — `large_hash_array.hpp:851-858`, verbatim:

```cpp
size_t oid = id;
if(kreprobe > 1)
  oid -= reprobes_[kreprobe - 1];
oid &= size_mask_;
key.template set_bits<0>(0, lsize_, oid);
```

[VERIFIED: :851-858] — subtract the triangular reprobe offset to get the home slot, write it into the key's low lsize bits. The eager iterator instead multiplies by the inverse hash matrix: `key_.set_bits(0, ary_->lsize(), ary_->inverse_matrix().times(key_));` [VERIFIED: large_hash_iterator.hpp:53]. Lookup verifies implied bits against the probe position: `if(oid != tmp_key.get_bits(0, lsize_)) break;` [VERIFIED: large_hash_array.hpp:455-459].

### 7.2 Bit-packed (key,value) in atomic words; key 0x0 = empty

`include/jellyfish/offsets_key_value.hpp:21-43`, verbatim (header comment):

```cpp
/* A word is whatever aligned type used for atomic operations
 * (CAS). Typically, a uint64_t. We store pairs of (key, value), in a
 * bit packed fashion. ...
 * The key 0x0 is not valid. A key which fits completely within one
 * word is not protected by a "set" bit. A key which straddle the
 * boundary between two aligned words has a set bit in each parts.
 *
 * A value field can have any value and is initialized to 0x0. It has
 * no "set" bit ever.
 *
 * A key is prefixed with a "large" bit. If this bit is 0, the key
 * field is length key_len ... If the large bit has value 1, the
 * key field is just long enough to encode the number of
 * reprobing hops to go backward to find the actual key. The
 * remainder bits is used for the value field. ...
```

[VERIFIED: offsets_key_value.hpp:21-43]. Stored-key construction (`claim_key`), `large_hash_array.hpp:521-534`, verbatim (layout comment + code):

```cpp
// | MSB of key | reprobe |
...
word akey = 1; // start reprobe value == 0. Store reprobe value + 1
to_copy = std::min((uint16_t)(wsize - offsets_.reprobe_len()), raw_key_len_);
implied_copy = std::min(key_len_, lsize_);
akey |= key.get_bits(implied_copy, to_copy) << offsets_.reprobe_len();
```

[VERIFIED: :521-534] — **stores the MSB (high) raw bits**, plus reprobe-hop count (+1 so empty=0 works). Reprobe update: `cid = (*id + reprobes_[reprobe]) & size_mask_; akey = (akey & ~offsets_.reprobe_mask()) | (reprobe + 1);` [VERIFIED: :585-589].

### 7.3 CAS increment — load → compute → CAS retry

`include/jellyfish/atomic_field.hpp:31-41`, verbatim:

```cpp
/** Set value to f(value).
 * @return f(value)
 *
 * The function f may be called more than once. Be careful about
 * side effects (probably better if f has no side effects).
 */
template<typename T>
T a_update(T* x, T (*f)(T)) {
  T ov(a_load(x));
  T nv(f(ov));
  while(!cas(x, ov, nv, &ov)) { nv = f(ov); }
  return nv;
}
```

[VERIFIED: atomic_field.hpp:31-41]. The CAS primitive is a full-barrier GCC builtin: `_cv.w = __sync_val_compare_and_swap((typename val_t::w_t *)ptr, _ov.w, _nv.w);` [VERIFIED: compare_and_swap.hpp:51-59]. Rust equivalent: `AtomicU64::compare_exchange` / `fetch_update` (§10.4). The "f may be called more than once" warning maps directly to: **the CAS closure must be side-effect-free** (no `unique_kmers` increment inside the retry loop — increment it only after a successful *insert* CAS).

### 7.4 Quadratic (triangular) reprobing

`lib/storage.cc:13-16`, verbatim (table head):

```cpp
const size_t _quadratic_reprobes[257] = {
      1,
      1,     3,     6,    10,    15,    21,    28,    36,    45,    55,
     66,    78,    91,   105,   120,   136,   153,   171,   190,   210,
```

[VERIFIED: storage.cc:13-42, full 257-entry table read] — entry j (j≥1) = **T_j = j(j+1)/2** (1, 3, 6, 10, 15, 21, 28, …; T_126 = 8001, T_127 = 8128 appear verbatim in the table). Index 0 = 1 is a sentinel; the first probe is the home slot itself, then `id + reprobes_[reprobe]` after `++reprobe` [VERIFIED: large_hash_array.hpp:585-589]. Limit: `uint16_t reprobe_limit = 126, // Maximum reprobe` [VERIFIED: hash_counter.hpp:54]; CLI default `option("reprobe-max") ... default "126"` [VERIFIED: count_main_cmdline.yaggo:64]. The limit is clamped so probes stay distinct: `while(_reprobes[limit] >= _size && limit >= 1) limit--;` [VERIFIED: large_hash_array.hpp:29-39].

### 7.5 Invertible GF(2) binary-matrix universal hash

- Hash application: `uint64_t hash = hash_matrix_.times(key); ... return add_rec(hash & size_mask_, ...);` [VERIFIED: large_hash_array.hpp:291-295].
- Matrix construction: `RectangularBinaryMatrix(ceilLog2(size), key_len).randomize_pseudo_inverse()`; when `size >= 1<<key_len` it uses `identity(key_len)` instead [VERIFIED: large_hash_array.hpp:953-961, 983-1006].
- The matrix is "assumed ... to have a partial identity" so low key bits are recoverable: "It is assumed that there is above this square matrix an identity block and a zero so as to make the matrix squared." [VERIFIED: rectangular_binary_matrix.hpp:166-169]; `add()` doc: "The lsb of the matrix product, the hsb are assume to be equal to the key itself (the matrix has a partial identity on the first rows)." [VERIFIED: large_hash_array.hpp:274-290].
- `pseudo_inverse()` is Gaussian elimination over GF(2) producing a right-inverse on the low bits; throws `std::domain_error("Matrix is singular")` on failure; `randomize_pseudo_inverse()` retries with fresh random columns [VERIFIED: lib/rectangular_binary_matrix.cc:160-210, 240-247; `res.init_low_identity(false)` at :164; pivot loop `srow = std::min(_r,_c); scol = _c - srow;` at :172-175]. The inverse is stored once at construction: `hash_inverse_matrix_(hash_matrix_.pseudo_inverse())` [VERIFIED: large_hash_array.hpp:167].
- **rustkmer adaptation ("Scheme M-linear", probe-validated §10.3):** use a random r×c GF(2) matrix M whose **low r columns are invertible** (jellyfish's convention puts the identity *above* a pivot square at the *last* r columns; the low-column form is equivalent in power and simpler to implement/verify). `home = M·key` (r bits), `Inv = [M_low⁻¹ | M_low⁻¹·M_high]`, reconstruct `key = (stored_raw << r) | (Inv·home)`. Executed probe: **5000/5000 random 62-bit keys reconstructed exactly at r=33, c=62, including triangular-reprobe backtracking** [VERIFIED: executed Python probe this session; kernel helpers `rand_low_invertible`, `gf2_inv_cols`, Scheme M-linear block].

### 7.6 Growth / rehash — cooperative stop-the-world doubling

`include/jellyfish/hash_counter.hpp:178-238`, verbatim (core):

```cpp
bool handle_full_ary() {
  bool serial_thread = size_barrier_.wait();
  ...
  if(do_size_doubling_)
    success = success || double_size(serial_thread);
  if(!success && dumper_) { ... dumper_->dump(ary_); ... }
  if(!success)
    throw std::runtime_error("Hash full");
  ...
}
bool double_size(bool serial_thread) {
  if(serial_thread) {
    if(ary_->key_len() >= sizeof(size_t) * 8 || ary_->size() < ((size_t)1 << ary_->key_len())) {
      new_ary_ = new array(ary_->size() * 2, ...);          // more slots
    } else {
      new_ary_ = new array(ary_->size(), ..., ary_->val_len() + 1, ...);  // wider counter
    }
  }
  size_barrier_.wait();
  ...
  uint16_t id = atomic_t::fetch_add(&size_thid_, (uint16_t)1);
  eager_iterator it = ary_->eager_slice(id, nb_threads_);
  while(it.next())
    my_ary->add(it.key(), it.val());
  size_barrier_.wait();
  if(serial_thread) { delete ary_; ary_ = new_ary_; }
  size_barrier_.wait();
  return true;
}
```

[VERIFIED: hash_counter.hpp:178-238]. All threads barrier-stop; one allocates (size×2 while size < 2^key_len, else val_len+1); every thread copies its slice; barrier-swap-free. **rustkmer recommendation: pre-size from `--size` (load ≤ 0.7 target) and treat overflow as a clear error first; cooperative doubling is a stretch goal (§10.7).** jellyfish's CRR run never doubled: `-s 8589934592` = 2^33 initial slots, load 0.264.

### 7.7 Counter width default

`sub_commands/count_main_cmdline.yaggo:32-34`, verbatim:

```
option("counter-len", "c") {
  ...
  uint32; default "7"; typestr "Length in bits" }
```

[VERIFIED: count_main_cmdline.yaggo:32-34] — jellyfish defaults to **7-bit counters** (max 127) with the large-bit overflow chain for larger counts; `out-counter-len` default 4 bytes [VERIFIED: :35-37]. **rustkmer must NOT copy this**: locked semantics require exact u32 saturating at `u32::MAX`. A1 stores the full 32-bit count in the word (62 of 64 bits used) — no overflow chain needed. Observed CRR max count 1,054,583 (~20 bits) is user-provided [ASSUMED — verify via `rustkmer histogram` on the verdict run]; u32 headroom is ~4096×.

### 7.8 2-bit canonical encoding — already aligned with rustkmer

- Codes: `#define A 0 / C 1 / G 2 / T 3` + `static const int codes[256]` [VERIFIED: mer_dna.hpp:34-38]; `static const char rev_codes[4] = { 'A', 'C', 'G', 'T' };` [VERIFIED: :63].
- Canonicalize, verbatim `mer_dna.hpp:416-420`:

```cpp
void canonicalize() {
  derived rc = this->get_reverse_complement();
  if(rc < *this)
    *this = rc;
}
```

[VERIFIED: mer_dna.hpp:416-420; `get_canonical()` :428-431 identical min]. Reverse complement is bit-tweedling + `((U)-1) - w` per word [VERIFIED: :82-111]. Bit access is LSB-first within the integer: `res = _data[q] >> r; if(len > wbits-r) res |= _data[q+1] << (wbits-r);` [VERIFIED: :467-475 `get_bits`].
- rustkmer: `A=0, C=1, G=2, T=3` [VERIFIED: src/kmer/encoding.rs:1-30]; rolling push `forward = ((forward << 2) | value) & mask`, canonical `forward.min(reverse)`, invalid base resets and yields None [VERIFIED: encoding.rs:416-455]. **Same integer convention (first base in the high bits, right-aligned), same canonical min, same invalid-window skip.** No encoding change needed; differential tests must still confirm bit-for-bit key equality (§15).

### 7.9 Memory model cross-check (executed)

- Measured jellyfish CRR peak: **47,381,544 KB = 45.187 GiB** [VERIFIED: target/benchmarks/jellyfish-compare-crr/report.md].
- Model: 2^33 slots, normal entry = raw 29 + reprobe 7 + large 1 + count 7 = **44 bits**, packed in aligned blocks with straddle set-bits → base array 44.0 GiB + ~1.2 GiB set-bit/struct overhead. A faithful Python port of `Offsets::compute_offsets` + `usage_info::mem` computed **45.176 GiB (Δ 0.011 GiB vs measured)** [VERIFIED: executed probe this session; offsets_key_value.hpp:87-95 `lval_len_ = std::min(key_len_ + val_len_ - reprobe_len_, bsizeof(word))`, :243-268 compute_offsets; large_hash_array.hpp:105-115].
- rustkmer today: **89,031,488 KB = 84.91 GiB = 40.2 B/distinct** (measured; CONTEXT's "~37 B/entry" is the modeled `8+4+24=36` estimate — use the measured 40.2 for honest ratios) [VERIFIED: report.md; table.rs:16,19].
- jellyfish B/distinct = 21.4; A1 target = 15.15 (counting) — **beats jellyfish's per-distinct footprint** because A1 spends bits on exact u32 counts but zero on reprobe/large/set/block overhead, and runs at load 0.528 vs jellyfish 0.264.

### 7.10 What NOT to copy from jellyfish

| jellyfish feature | Why not for rustkmer Phase 05 |
|---|---|
| 7-bit counter + large-bit overflow chain | Locked semantics: exact u32 saturating at u32::MAX. A1 fits full u32 in-word |
| Straddling bit-blocks + set bits | Complexity for ~12% packing gain; A1's 1-word-per-slot is cache-line-simple and still 15.15 B/distinct |
| Stored reprobe hops in key field | A1 recovers homes via inverse-matrix linearity (§10.3/10.8) — no hop bits needed |
| Cooperative barrier doubling + disk dumper | Pre-sizing + clear error first; doubling stretch; spill deferred (D-03) |
| C++ `__sync` full barriers everywhere | Rust `compare_exchange` with explicit orderings; start AcqRel, A/B Relaxed on aarch64 (§10.6) |

## 8. Rust Crate Evaluation (registry-verified)

All versions/descriptions fetched **directly from the crates.io registry API** this session (`curl https://crates.io/api/v1/crates/<name>`); design claims from official docs/docs.rs source [CITED URLs below]. Memory verdicts are analytical (no crate benchmarks run — research-only) [ASSUMED, grounded in cited designs + VERIFIED DashMap measurement].

| Crate | Version (registry, date) | Design [CITED] | Stores full keys? | Per-entry overhead | Fits ≤20 B/entry @2.27B distinct? |
|---|---|---|---|---|---|
| **dashmap** (current) | **6.2.1** (2026-05-17) — matches `Cargo.toml` | Sharded `RwLock<HashMap<K,V,S>>`; source: `shards: Box<[RwLock<HashMap<K,V,S>>]>` [CITED: docs.rs/dashmap/5.4.0/src/dashmap/lib.rs.html] | Yes (u64 key + u32) | hashbrown control bytes + slot padding + shard locks; **measured 40.2 B/distinct** [VERIFIED: CRR report] | **No** — the baseline being replaced (84.9 GiB) |
| **flurry** | 0.5.2 (2024-11-19) | "Rust port of Java's ConcurrentHashMap" [CITED: crates.io/api/v1/crates/flurry]; per-bin locking + seize GC, full K/V nodes | Yes | Node/GC metadata + full keys | **No** (≥ full-key + node overhead; lock-based writes) |
| **scc** | 3.9.8 (2026-12-18) | Bucket-array HashMap: 32 entries/bucket, ~2 B metadata/entry, bucket-level RwLock for writes, non-blocking resize [CITED: docs.rs/scc + crates.io/api/v1/crates/scc] | Yes | ~2 B meta + bucket pointers + full (K,V) | **No** — u64+u32+meta+alignment ≳ 20-24 B/entry *before* load-factor headroom; write locks remain |
| **papaya** | 0.2.5 (2026-08-21) | Lock-free read-heavy concurrent hash table; seize GC; incremental resize; `update`/`compute` CAS-style API [CITED: docs.rs/papaya/0.2.5 + crates.io/api/v1/crates/papaya] | Yes | Full (K,V) + GC retired-node overhead + resize tables | **No** — best concurrency ergonomics of the lot, but full-key storage misses the memory target |
| **elsa** | 1.11.2 (2025-03-08) | "Append-only collections ... borrows to entries can outlive insertions" [CITED: crates.io/api/v1/crates/elsa] | Yes | Append-only; no in-place saturating counter semantics | **No** — wrong mutation model for counting |
| **atomig** | 0.4.3 (2025-05-17) | "Generic, convenient and lock-free std atomics via Atomic<T>" [CITED: crates.io/api/v1/crates/atomig] | n/a — **not a map** | n/a | n/a — `std::sync::atomic::AtomicU64` already suffices; adds nothing |
| **crossbeam-epoch** | 0.9.21 (2026-09-05) | "Epoch-based garbage collection" [CITED: crates.io/api/v1/crates/crossbeam-epoch] | n/a — GC primitive | n/a | Only needed for concurrent rehash with deferred reclamation; A1's no-delete + stop-the-world/pre-size design avoids it |
| **seize** | 0.5.1 (2025-09-13) | "Fast, efficient, and predictable memory reclamation for concurrent data structures" [CITED: crates.io/api/v1/crates/seize] | n/a — GC library (papaya/flurry dependency) | n/a | Same as above — not needed |

**Recommendation: custom bit-packed `AtomicU64` open-addressing table (Design A1).** Justification:
1. **Memory is the binding constraint.** Every map crate stores the full key plus per-entry metadata/GC; none can imply key bits from slot position. Only a custom table reaches 15.15 B/distinct (32 GiB counting peak) — under jellyfish's 21.4 and the ~20 B/entry D-01 target.
2. **Semantics fit.** Exact u32 saturation + Err-on-overflow, `unique_kmers` on first insert, batched totals — trivially expressible in a CAS loop; crate `update` APIs (papaya) would still carry full-key memory.
3. **Zero new dependencies** (D-05 pure-Rust, minimal supply-chain surface): `std::sync::atomic::AtomicU64`, `Vec`, existing rayon. No GC needed: counting never deletes; reset rebuilds; resize (if added) is stop-the-world.
4. **The hard part (invertible hash + reconstruction) is already de-risked** by the executed 5000/5000 probe (§10.3) and jellyfish's 15-year-production design.
5. Crates remain the fallback if the custom table fails validation: papaya (lock-free, CAS update API) is the least-bad memory compromise, scc the most predictable; both would miss the RSS goal — document as contingency, not plan.

## 9. Standard Stack

**Core (no new crates):**
- `std::sync::atomic::AtomicU64` — the table words; `compare_exchange` / `load` / `store`.
- `std::sync::atomic::AtomicU64` counters (`total_kmers`, `unique_kmers`) — unchanged Relaxed semantics (`table.rs:260`).
- `rayon = "1.8"` (existing) — chunk-parallel counting (`count.rs`), parallel slot-scan iteration.
- GF(2) matrix hash: hand-rolled ~150 lines (no crate exists for invertible binary-matrix universal hashing; algorithm VERIFIED from jellyfish + probe).

**Supporting (existing, unchanged):** `flate2`/xz2/bzip2 decode; `hashbrown 0.14`/`ahash 0.8` remain for the Wide DashMap path; `parking_lot` (not needed by the new table); `format.rs` canonical .rkdb writer; `scripts/bench/` harness.

**Alternatives considered:** §8 crate table. **Installation:** none — `cargo build --release` with existing lockfile. Toolchain: rustc/cargo **1.99.0** [VERIFIED: terminal this session]. Release profile `lto=true, codegen-units=1, panic=abort` [VERIFIED: Cargo.toml] — favorable for CAS hot loops; note `panic=abort` means any CAS-path panic kills the run (no unwinding) — keep the hot path panic-free.

## 10. Architecture Patterns

### 10.1 System diagram (count path, unchanged shape)

```
.gz parts ──(serial gzip producer, flate2)──> 4096-record chunks
   └─ rayon workers (─-threads 8):
        RollingKmerEncoder.push(base) -> Option<canonical u64>   [invalid windows skipped]
        KmerCounter.increment_no_total(key)                      [NEW: CompactTable CAS]
        batched add_total_kmers(counted)                         [Relaxed, unchanged]
   └─ join ──> for_each_entry(filter, sorted=true, emit)         [NEW: slot scan + reconstruct]
        └─ keys-only Vec<u64> sort_unstable ──> get_count ──> KmerEntry::write_to (20 B)
             └─ .rkdb v2 (42-B header + sorted records)          [bytes unchanged]
```

[VERIFIED: count.rs:29,370-434,716-779; table.rs:260,279-353,484-590; format.rs:909-913]

### 10.2 Recommended structure

- New module `src/hash/compact.rs`: `CompactTable { words: Vec<AtomicU64>, mask: u64, m: HashMatrix, inv: InvMatrix, reprobe_consts: [u64; 127], unique: &AtomicU64 (or owned), max_count: u32 }`.
- `CounterTable::Dense` wraps `CompactTable` instead of `DashMap<u64,u32>` (or add `CounterTable::Compact` and route k≤32 there; keep `Wide(DashMap<u128,u32>)` untouched per D-02). Facade methods delegate; **no public signature changes**.
- `HashMatrix`: random 32×62 over GF(2) with invertible low-32 columns (retry on singular — jellyfish `randomize_pseudo_inverse` pattern [VERIFIED: lib/rectangular_binary_matrix.cc:240-247]). Represent columns as `[u64; 62]` (each column a 32-bit vector in a u64); `times(key)` = XOR of columns where key bit set (62 conditional XORs; can halve via 2-bit windowing). Seed from a fixed constant for reproducibility + optional env override for differential fuzzing.
- Sizing: `capacity = next_pow2(max(1024, expected_distinct / 0.7))`; `--size N` maps to expected_distinct=N (document the semantic shift from "DashMap initial capacity"); CRR `--size 3000000000` → 2^32 (load 0.528). Guard: `next_pow2` overflow → error, never wrap.

### 10.3 Pattern: Scheme M-linear GF(2) hash + reconstruction (probe-VERIFIED)

```text
M      : random r×c GF(2) matrix, low r columns invertible (r=32, c=62 for k=31 dense)
Mlow⁻¹ : inverse of the low r columns (Gaussian elimination over GF(2))
Inv    = [ Mlow⁻¹ | Mlow⁻¹ · M_high ]          (r×c)
home(key)   = M · key                           (r bits = slot index)
stored_raw  = key >> r                          (c−r = 30 bits)
reconstruct(slot, raw, j) = (raw << r) | (Inv · (slot − T_j))   where T_j = j(j+1)/2
```

- Lookup of key K: `h = home(K)`; `low_check = Inv·h` (once); probe j=0..126: `s=(h+T_j)&mask`; `w=load(s)`; if `w==0` → absent; if `(w>>32)==(K>>32)` and `low_check==(K & 0xFFFFFFFF)` → found, count = `w & 0xFFFFFFFF`. **O(1) per probe step** (no per-step matrix multiply).
- Iteration (unknown home): for occupied slot s with raw r, use **linearity**: `Inv·(s−T_j) = Inv·s ⊕ Inv·T_j`. Precompute `Inv·T_j` for j=0..126 once; per entry compute `Inv·s` once, then for j=0,1,2,…: `low = inv_s ^ inv_T[j]`; `K = (r<<32)|low`; accept when `home(K) == s−T_j` (also decomposable: `M·K = M_high·r ⊕ M_low·low`, precompute `M_low·inv_T[j]`). Expected ~1.5 tries/entry at load 0.528 (mean successful probes 1.474, §10.5).
- **Executed validation:** 5000/5000 random 62-bit keys reconstructed exactly at r=33,c=62 including reprobe backtracking (triangular T table, size 2^33); `(home, high_bits)` injectivity confirmed; jellyfish's own `pseudo_inverse` is an involution (`pseudo_inverse(pseudo_inverse(R))==R` probe True) [VERIFIED: executed probes this session].
- **Why store-high/imply-low is mandatory:** the hash consumes all 62 bits; two keys sharing low-32 but differing in high-30 would be indistinguishable if only low bits were stored. High bits stored + low bits implied is the only lossless split (jellyfish does exactly this, §7.1).

### 10.4 Pattern: word layout + CAS insert/increment (Design A1)

```text
word (u64):  [ raw_key : bits 32..61 (30 bits) ][ count : bits 0..31 (32 bits) ]  bits 62-63 = 0
empty      ⇔ word == 0        (occupied ⇒ count ≥ 1 ⇒ word ≠ 0; raw may be 0)
```

```rust
// Design sketch (research-only, not compiled). Semantics mirror table.rs:279-353 exactly.
fn increment_no_total(&self, key: u64) -> ProcessingResult<()> {
    let raw = key >> 32;                 // high 30 bits (k=31; for k<31 raw = key>>lsize)
    let low_check = self.inv.times(self.home(key));
    let mut h = self.home(key);
    for j in 0..=126u64 {
        let s = ((h + T[j]) & self.mask) as usize;
        let w = self.words[s].load(Ordering::Acquire);
        if w == 0 {
            // try to insert; another thread may beat us -> re-read and continue probing
            let new = (raw << 32) | 1;
            match self.words[s].compare_exchange(0, new, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => { self.unique.fetch_add(1, Ordering::Relaxed); return Ok(()); }
                Err(cur) => { /* slot taken: fall through to key-check with cur */ }
            }
            // re-load cur and fall through to the occupied branch below
        }
        let w = self.words[s].load(Ordering::Acquire);
        if w == 0 { continue; } // raced insert-then-?? (cannot happen: no delete) -> re-probe
        if (w >> 32) == raw && low_check == (key & 0xFFFF_FFFF) {
            // our key: CAS increment with u32 saturation
            let cnt = (w & 0xFFFF_FFFF) as u32;
            if cnt == self.max_count {
                return Err(KmerError::Overflow(...)); // EXACT DashMap-path behavior
            }
            let new = (w & !0xFFFF_FFFF) | ((cnt + 1) as u64);
            if self.words[s].compare_exchange(w, new, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return Ok(());
            }
            // CAS failed: retry SAME slot (count changed) — loop on this slot, not next probe
            continue; // (planner: implement inner retry-on-same-slot loop)
        }
        // different key occupying this slot -> next probe
    }
    Err(KmerError::HashFull(...)) // reprobe limit exhausted (jellyfish "Hash full" analog)
}
```

Critical semantics to preserve (VERIFIED from `table.rs:279-353`): overflow at `max_count` returns `Err` **without incrementing** (count stays saturated); `unique_kmers` +1 **only on successful insert**; `total_kmers` untouched here (batched `add_total_kmers` upstream); `get_count` returns `Option<u32>`; `max_count` defaults `u32::MAX` (`table.rs:174`), builder `max_count()` (`:891`). The sketch's probe-loop/CAS-retry interleaving is indicative — the planner must write it as: per-slot inner CAS-retry loop, outer probe loop advances only on *different-key* occupancy, insert-race loser re-checks the winner's key. **Differential + stress tests (§15) are the acceptance gate for this logic.**

### 10.5 Pattern: triangular probing — executed statistics

`T_j = j(j+1)/2`, j=0..126 (T_0=0 = home), capacity 2^m, `slot=(home+T_j)&(2^m−1)`.

- **Distinctness:** all 127 offsets distinct mod 2^18 for homes {0,1,12345,2^18−1} — probe True; m=8/10/12 exhaustive 256/1024/4096 homes all-distinct (earlier probe) [VERIFIED: executed probes]. (Theorem: triangular numbers are distinct mod 2^m for j < ~√(2^m); jellyfish clamps the limit for tiny tables, §7.4 — rustkmer must clamp likewise: `while T[limit] >= size { limit -= 1 }`.)
- **Probe lengths (2^18 simulation, random homes, executed):**

| Load | mean successful probes | p99 | max | insert failures (limit 126) |
|---|---|---|---|---|
| 0.264 (jellyfish CRR) | 1.172 | 3 | 8 | 0 |
| **0.528 (A1 CRR)** | **1.474** | **6** | **15** | **0** |
| 0.70 | 1.835 | 9 | 27 | 0 |
| 0.85 | 2.468 | 16 | 53 | 0 |

[VERIFIED: executed simulation this session, seed 7, 2^18 slots]. At the A1 operating load 0.528, max 15 ≪ 126 — ample headroom; 0.7 is a safe resize/error threshold.

### 10.6 Pattern: memory ordering, ABA, false sharing (aarch64 host!)

- **Host is aarch64 big.LITTLE: Cortex-X925 ×10 + Cortex-A725 ×10, 20 cores** [VERIFIED: lscpu this session]. On ARM, AcqRel vs Relaxed CAS **does** change codegen (`ldaxr/stlxr` or LSE `casal` vs `ldxr/stxr`/`cas`) — unlike x86 where both compile to `lock cmpxchg`. Plan: **start AcqRel for insert+CAS, Acquire for loads** (correctness-first, matches jellyfish's full-barrier semantics); A/B Relaxed increments later as a gated micro-optimization with differential tests. Do not assume x86 ordering cost folklore on this host.
- **Publication rule:** insert CAS must be at least Release (publishes raw+count=1 to other threads' Acquire loads); iteration loads Acquire. Count-only increments may be Relaxed (no cross-entry data publication) — but only after the differential/stress gate; the rayon join before writing provides the happens-before for the write phase.
- **ABA:** impossible during counting — a slot's word is monotone (count strictly increases until saturation; saturated slots never CAS again; no deletions; no slot reuse). `reset()` must not race with counting (Python GIL serializes; CLI resets before workers start) — document, and prefer `&mut self` or rebuild-on-reset.
- **False sharing:** 8 slots/cache line; adjacent-home inserts ping-pong lines. Uniform GF(2) hashing spreads homes randomly (contention probability ~ load² per line pair, low at 0.53); jellyfish lives with the same property. **Do not pad slots to 64 B** — it would 8× the memory budget. Measure if hot; the real DashMap killer was shard-lock convoys, which A1 eliminates entirely.
- **big.LITTLE variance:** rayon workers may land on X925 or A725 cores → run-to-run wall variance; the median-of-3 cold-cache protocol absorbs it; record topology in reports. Consider `--threads 8` (matches the locked benchmark command).

### 10.7 Pattern: sizing, load guard, resize

- Pre-size: `capacity = next_pow2(expected/0.7)`; CRR `--size 3e9` → 2^32, load 0.528 (32 GiB). Jellyfish precedent: `-s 2^33` pre-sized, never doubled [VERIFIED: report.md command; hash_counter.hpp:178-238].
- Load guard: if occupied slots would exceed ~0.9 capacity (or reprobe limit exhausted), return a clear `HashFull`-style error telling the user to raise `--size` (jellyfish `throw std::runtime_error("Hash full")` analog [VERIFIED: hash_counter.hpp:195]). Track occupancy with a Relaxed counter incremented on successful insert CAS.
- **Doubling (stretch, recommend defer):** jellyfish's barrier pattern (§7.6) is the reference: stop-the-world via rayon scope barrier, one thread allocates 2× words, all threads copy their slot slice (reconstruct keys → re-insert), swap, free. With pre-sizing correct for CRR it never triggers; implementing it adds concurrent-rehash risk (the #1 correctness hazard). If deferred, the error path must be tested (forced tiny capacity).

### 10.8 Pattern: iteration + sorted write (.rkdb byte-identity)

- `for_each_entry(filter, sorted, emit)` contract (VERIFIED `table.rs:484-590`): sorted ⇒ collect native-width keys, `sort_unstable`, look up each count, emit `(k as u128, count)` ascending; unsorted ⇒ direct iteration. **Sorted output is the byte-identity contract**; ascending u64 order == ascending u128 order (zero-extension), keys unique ⇒ sort stability immaterial (documented in source).
- New table iteration: rayon-parallel slot scan + reconstruction (§10.3) → keys Vec. Keep the **keys-only** design first (minimal change; peak extra = 8 B × unique = 16.9 GiB at CRR).
- **Write-phase RSS is the end-to-end peak:** counting ~32.0 GiB, sorted write ~32.0+16.9 ≈ **48.9 GiB** (1.08× jellyfish 45.19). To beat jellyfish RSS end-to-end: **prefix-bucketed sorted write** — canonical keys are ~uniform in [0, 2^62); partition by top 8 key bits into 256 buckets; scan the table once carrying (key,count) into per-bucket buffers (in-memory one bucket at a time ≈ 2.27B/256 × 12 B ≈ 106 MB, or spill buckets to temp files with the existing RAII TempPolicy pattern); sort each bucket by key and stream-write. Ascending bucket order ⇒ globally ascending output, **byte-identical**, peak extra ≈ 0.1 GiB ⇒ end-to-end ~32.2 GiB (0.71× jellyfish). Cost: one extra table scan + bucket sort; avoids the 2.27B random lookups of the keys-only path. **Recommendation: land keys-only first (D-03 measure-first), add bucketed write as a gated follow-up task if the measured end-to-end RSS must beat jellyfish.** The sort asymmetry vs jellyfish's hash-ordered .jf is already disclosed by PROTOCOL §5 [VERIFIED: PROTOCOL.md:200-217].
- Unsorted mode: iteration order changes (slot order vs DashMap shard order) — **already non-deterministic today** ("sharded DashMap iteration is run-to-run non-deterministic", `count.rs:65-68` VERIFIED); the format tolerates any order; golden *unsorted* fixtures are static committed files hashed as-is, never regenerated at test time [VERIFIED: golden_sha256_tests.rs:180-230 — "The fixtures were last written in Phase 1 and neither they nor the manifest is touched by any Phase-3 code at test time"]. The write-path *differential* tests (regenerating production output for a fixed literal KMER_TABLE, k=21) use the sorted contract and must stay green.

### 10.9 Memory math (executed computation)

N = 2,268,474,698 distinct; total = 24,827,078,404 [VERIFIED: CRR report.md].

| Design | Slots | B/slot | Table GiB | Load | B/distinct | Counting peak | End-to-end peak (sorted write) |
|---|---|---|---|---|---|---|---|
| **A1 (recommended)** | 2^32 | 8 | **32.00** | **0.528** | **15.15** | ~32.1 GiB | ~48.9 GiB (keys Vec) / **~32.2 GiB (bucketed)** |
| A1 at 2^33 | 2^33 | 8 | 64.00 | 0.264 | 30.29 | ~64 GiB | ~80.9 GiB — rejected (2× memory for negligible probe gain) |
| jellyfish (measured) | 2^33 | ~5.5 packed | 45.19 | 0.264 | 21.4 | 45.19 GiB | 45.19 GiB (hash-ordered dump, no sort) |
| rustkmer today (measured) | DashMap | — | 84.91 | — | 40.2 | 84.91 GiB | 84.91 GiB |

[VERIFIED: executed computation this session; measured rows from report.md]. A1 counting peak = **0.71× jellyfish**, **0.38× today**. End-to-end with keys-only sort = 1.08× jellyfish (still 1.74× better than today); bucketed = 0.71×. Auxiliary overheads (encoder, chunk buffers, rayon, binary) are ≲0.5 GiB at CRR scale. **4M-record slice estimate:** ~4M reads × ~120 valid windows ≈ 480M windows, ~300M distinct [ASSUMED — measure] → 2^29 × 8 B = 4.0 GiB table; with keys Vec ~6.4 GiB ⇒ **slice runs also need the >4 GiB scope escape** (§15.4), or use `--no-sort` / the 5000-read micro-slice for quick loops.

### 10.10 Anti-patterns (do NOT)

1. **Do not reintroduce a `KmerKey{U64,U128}` shape enum** — u128 alignment padded slots to 48 B; measured 102.89 vs 69.34 B/entry (1.487×) regression lesson [VERIFIED: table.rs:23-35 comment].
2. **Do not split get+insert across lock acquisitions** (DashMap TOCTOU/deadlock lesson, `bump_entry!` comment [VERIFIED: table.rs:45-68]) — in A1 the analog is: never decide "absent" from a stale load and insert blindly; always CAS-from-0 and handle the race loser.
3. **No per-entry allocation, no tombstones, no GC** — counting is insert+increment only.
4. **No 4^k direct addressing** (Chorus3 dense is k=17-only, 4 GiB, saturates at 3 [VERIFIED: Chorus3 dense.rs:3-4]) — k=31 needs 1 EiB.
5. **No mmap for any spill** (if bucketed-write temp files land): "Spill files are NEVER mmapped ... bounded read_exact calls into a Vec" [VERIFIED: Chorus3 bounded.rs:20-24].
6. **No `unwrap()`/panic in the CAS hot path** — release profile is `panic=abort` [VERIFIED: Cargo.toml].
7. **No silent `--size` semantic drift** — document the mapping change; keep the flag.
8. **No auto-launch of the CRR verdict run** (D-04, user-scheduled; user stopped the prior jellyfish leg).

## 11. Don't Hand-Roll (use existing)

| Need | Use | Why not hand-roll |
|---|---|---|
| Atomic RMW | `std::sync::atomic::AtomicU64` | std is the platform-correct implementation (LSE on aarch64) |
| Parallel chunk counting / slot scan | existing rayon integration | already wired in count.rs |
| Key sort | `sort_unstable` (std) | pdqsort; keys unique ⇒ stability irrelevant (source-documented) |
| gzip/xz/bz2 decode | existing flate2/xz2/bzip2 | unchanged; serial producer is out of scope |
| .rkdb header/record bytes | `format.rs` canonical writer (FOUND-03) | single source of truth; byte-identity |
| Temp-file lifecycle (if bucketed write) | existing TempPolicy/RAII pattern (MERGE-03) | leak-safe cleanup already proven |
| GF(2) matrix inverse | **hand-roll required** (~150 lines) | no Rust crate provides invertible binary-matrix universal hashing; algorithm VERIFIED from jellyfish cc:160-210 + 5000/5000 probe; unit-test against brute-force small matrices |
| Benchmark measurement | `scripts/bench/{measure,cold_cache,compare_jellyfish}.py` | locked fair methodology; don't reinvent |

## 12. Common Pitfalls

| # | Pitfall | Prevention | Detection |
|---|---|---|---|
| 1 | Count-overflow semantics drift (must saturate at max_count AND return Err, no increment) | Mirror `table.rs:279-353` exactly; CAS closure side-effect-free (jellyfish a_update warning §7.3) | Differential with builder `max_count(3)` on repetitive input; assert Err + saturated count |
| 2 | Canonical/encoding mismatch | Encoding already aligned (§7.8); change nothing | Differential on palindromic-rich + odd-k input; k∈{1,21,31,32}; mixed case/N runs |
| 3 | Empty-marker collision (raw=0 occupied word vs empty) | Invariant: occupied ⇒ count≥1 ⇒ word≠0; insert writes count=1 atomically | Exhaustive small-table test: all-zero-key k-mers (AAAA…) insert/lookup/iterate |
| 4 | Probe-to-empty false negative | No-delete invariant; reset rebuilds table; never tombstone | Stress: concurrent insert+increment+get_count; sum(counts)+skipped == total windows |
| 5 | Lost inserts on resize/load overflow | Pre-size + load guard + clear error; doubling deferred or barrier-synchronized | Forced tiny capacity test: error path exercised; if doubling lands, differential across the resize boundary |
| 6 | Wrong home reconstruction for reprobed entries during iteration | Linear decomposition `Inv·(s−T_j)=Inv·s⊕Inv·T_j`; j-search with verification | Exhaustive small-table brute-force comparison (every slot, every j) + 5000-key probe pattern as a Rust unit test |
| 7 | CAS retry advances probe instead of retrying same slot | Inner retry-on-same-slot loop; outer probe only on different-key | Stress test with high contention on one hot key (count must equal exact number of increments) |
| 8 | False sharing / cache-line ping-pong | Uniform hash spread; no padding (budget); measure before optimizing | Slice wall A/B; perf counters if available |
| 9 | big.LITTLE wall variance (X925 vs A725) | median-of-3; record topology; fixed --threads 8 | Report min/max spread; PROTOCOL already records min/max |
| 10 | Write-phase RSS spike forgotten (keys Vec +16.9 GiB) | Measure counting AND write phases separately (cgroup sampler timeline); bucketed option gated | §15.4 sampler; report both peaks honestly (BENCH-03) |
| 11 | Golden unsorted-fixture confusion | Sorted mode is the byte-identity contract; unsorted fixtures are static, never regenerated | 5 golden tests + write-path differential unchanged (§15.2) |
| 12 | aarch64 ordering-cost assumptions | Start AcqRel/Acquire; Relaxed A/B only after differential gate | Codegen inspection (`cargo asm` optional) + slice A/B |
| 13 | Hermes 4 GiB worker cap kills >4 GiB runs | `systemd-run --user --scope -p MemoryMax=100G` escape (VERIFIED working this session) | Scope smoke test before any big run |
| 14 | Stale binary / stdin-pipe pitfalls | `cargo build --release` first; REAL .gz paths (extension-detected format); record git SHA+rustc | PROTOCOL pitfalls 7/9 [VERIFIED: PROTOCOL.md:56-92] |
| 15 | `dense_memory_tests.rs` ratio constants fail after rewrite | Deliberate, documented update of the memory model constants (DENSE-01 guard) — not a silent test deletion | Planner task: update `memory_usage` model + ratio bounds with justification |
| 16 | `unique_kmers` double-count on insert race | Increment ONLY after successful insert CAS (winner), never in retry closure | Concurrent stress: unique == distinct oracle |

## 13. Code Examples (verified-pattern sketches)

GF(2) helpers (port of VERIFIED jellyfish elimination; probe-validated):

```rust
// columns[i] = bit-vector of column i (r bits in a u64). times = XOR of selected columns.
fn times(cols: &[u64], key: u64) -> u64 {
    let mut acc = 0u64; let mut k = key; let mut i = 0;
    while k != 0 { if k & 1 != 0 { acc ^= cols[i]; } k >>= 1; i += 1; }
    acc
}
// invert low r columns (Gaussian elimination over GF(2)); retry random M on singular.
// jellyfish reference: lib/rectangular_binary_matrix.cc:160-210 (pseudo_inverse),
// :240-247 (randomize_pseudo_inverse retry loop). Probe: 5000/5000 reconstruction.
```

Triangular probe constants: `const T: [u64; 127] = [j*(j+1)/2 for j in 0..127]` (compile-time table; jellyfish `_quadratic_reprobes[257]` VERIFIED storage.cc:13-42; clamp limit while `T[limit] >= size`).

Word pack/unpack: `pack(raw,count) = (raw << 32) | count as u64`; `unpack(w) = (w >> 32, (w & 0xFFFF_FFFF) as u32)`; empty = 0.

CAS increment core (semantics from VERIFIED table.rs:279-353 + atomic_field.hpp:36-41): see §10.4 sketch; the planner writes the production version with the inner same-slot retry loop.

## 14. State of the Art

- **jellyfish 2.3.1** (pinned v2.3.1, commit 005774a, 2023-12-07 [VERIFIED: PROTOCOL.md:225-229]; local checkout v2.3.1-7-g47f7ffe): the production reference for implied-bit packed lock-free counting; 7-bit counters + large-bit chain; cooperative doubling; GF(2) matrix hash. Design extraction §7.
- **Chorus3** (local, pure Rust): k=17 direct-address 2-bit table (4 GiB, saturates at 3) [VERIFIED: dense.rs:3-4]; bounded window-partition+spill with **never-mmap** discipline [VERIFIED: bounded.rs:17-24]; **pre-registered budget + immutable evidence** discipline (count peak 3.6 GB→697 MB; coupling tests enforce doc==code) [VERIFIED: docs/counting-budget-preregistration.md head, counting-budget-evidence.md head]; **allocator A/B with 15% significance threshold** [VERIFIED: docs/allocator-preregistration.md threshold sentence]. Phase 05 adopts the *packing inspiration* + *pre-registration/measurement discipline*; window-spill deferred (D-03), allocator A/B deferred.
- **Rust concurrent-map ecosystem (2026):** papaya 0.2.5 (lock-free, seize GC), scc 3.9.8 (bucket arrays), flurry 0.5.2 (CHM port), dashmap 6.2.1 (sharded locks) — all full-key storage (§8). **No crate implements implied-key-bit packing**; the custom table is the differentiator and the only path to ≤20 B/entry.
- Trend note: lock-free read-optimized maps (papaya) are mature, but memory-compact counting remains a custom-table domain (jellyfish, KMC, Chorus3 all hand-roll).

## 15. Validation Architecture (REQUIRED — nyquist_validation=true)

### 15.1 Byte-identical differential testing (new table vs DashMap oracle)

Keep the DashMap path available behind a cfg/feature or test-only constructor as the **oracle** (do not delete until verdict). Differential corpora:
1. **Seeded synthetic FASTQ** (existing synthetic generator pattern, BENCH-04): invalid bases (N runs), lowercase, short reads (<k), empty records, multi-record files; k ∈ {1, 21, 31, 32} (dense boundary) × canonical {on, off}.
2. **5000-read micro-slice** (exists: `target/benchmarks/slice/slice_1.fq.gz`; known totals **340,062 / 24,102** [VERIFIED: report-slice.md]) — fast CI-safe loop, threads=2.
3. **4M-record CRR slice** (D-04; create from part_001 head records into a real `.fq.gz` file — never a stdin pipe, PROTOCOL pitfall 9): ~4 GiB table ⇒ run under the scope escape (§15.4).
4. **Forced overflow:** builder `max_count(3)` + repetitive input ⇒ both paths saturate at 3 and return Err identically.
5. **Forced small capacity:** error path (HashFull analog) exercised; if doubling lands, differential across the resize boundary.
6. **Wide alignment (D-02):** k=64 counts unchanged (DashMap Wide untouched) — differential k=64 new-vs-old must be trivially identical.

Compare per corpus: `total_kmers`, `unique_kmers`, **full sorted (key,count) multiset equality**, `get_count` spot-checks (incl. absent keys), **sorted .rkdb SHA256 equality**, `filtered_entry_count` under filters, `memory_usage` model sanity. Any mismatch = blocker.

### 15.2 Golden vectors (release gate)

`tests/golden_sha256_tests.rs` — **5 tests** (fixture-hash vs manifest; manifest coverage; write-path differential vs literal KMER_TABLE k=21; +2) over **12 fixtures k∈{21,32,64} × canonical × sorted** [VERIFIED: test file read this session, :187-230 + KMER_TABLE]. Must pass **unchanged**. Also: `dense_differential_tests.rs`, `dense_memory_tests.rs` (constants update per pitfall 15), `parallel_count_tests.rs`, full `cargo test` (baseline 598 pass / 0 fail / 3 ignored [VERIFIED: STATE.md history]), `cargo fmt --check`, `cargo clippy -D warnings`, pyrustkmer wheel build (FOUND-01).

### 15.3 Concurrency correctness

- Rayon stress: N threads × mixed insert/increment/get_count on shared keys; invariants: `sum(counts) == total valid windows counted`, `unique == oracle distinct`, hot-key count exact (pitfall 7), no panic (panic=abort).
- Insert-race loser path: two threads same new key ⇒ exactly one `unique_kmers` increment.
- Reset semantics: no concurrent reset+count (document; Python GIL).
- Optional: `loom` model-check of the CAS loop (small scope) [ASSUMED — tool availability not verified; nice-to-have, not a gate].

### 15.4 Slice peak-RSS measurement (counting AND write phases)

- Primary: `/usr/bin/time -f 'elapsed_s=%e maxrss_kb=%M exit=%x'` (kernel ru_maxrss, end-to-end) [VERIFIED: PROTOCOL.md:49-52; /usr/bin/time present].
- Phase-resolved: **self-built cgroup v2 sampler** — run under `systemd-run --user --scope -p MemoryMax=16G` (slice) / `100G` (CRR), poll `memory.peak`/`memory.current` of the scope at ~100 ms; journal `memory.peak` is unreliable on this host (CONTEXT) ⇒ own sampler. cgroup v2 memory controller present [VERIFIED: /sys/fs/cgroup/cgroup.controllers]; user-scope escape smoke-tested OK [VERIFIED: terminal this session]. **Hermes background workers are capped at 4 GiB** — any run >4 GiB MUST use the scope escape (4M slice ≈ 4-6.4 GiB included).
- Record: counting-phase peak, write-phase peak, end-to-end max, wall, exit, git SHA, rustc, threads, topology. Cold-cache evict slice inputs before each repeat (`cold_cache.py::evict`, posix_fadvise DONTNEED) [VERIFIED: PROTOCOL.md:136].
- Report both peaks honestly (BENCH-03); the end-to-end number is the one comparable to jellyfish's 45.19 GiB.

### 15.5 CRR median-of-3 cold-cache verdict (USER-SCHEDULED — do not auto-launch, D-04)

Locked methodology [VERIFIED: PROTOCOL.md §2/§2a/§2b/§5 + report.md]:
- Commands: rustkmer `count -k 31 -C --threads 8 --size 3000000000 --format binary -i <6 real .gz parts> -o out.rkdb`; jellyfish `count -m 31 -s 8589934592 -t 8 -C -g <generators> -G 2 -o out.jf` (decompression counted via generators; `--mem 80G`, no disk spill). Both wrapped in `/usr/bin/time`, **cold-cache evict before EACH repeat, fresh process, median of 3** (report N=3; PROTOCOL default N=5 — record the chosen N), min/max logged.
- Inputs: CRR1936095 R1-only 6 parts (~15.6 GiB compressed / ~71.1 GiB decompressed), md5s recorded in report.md; R2 absent on this host — coverage note mandatory.
- Validation: `count_validation` (total 24,827,078,404 / unique 2,268,474,698 must agree across tools); decoded-set equality via external sort (WR-04 deferred at human scale); `rustkmer stats`/`histogram` vs `jellyfish histo`/`info` cross-checks [VERIFIED: PROTOCOL.md:190-208].
- **Structural verdict guard:** `match`/`beat` reachable ONLY when count_validation passes (`compare_jellyfish.py`) [VERIFIED: PROTOCOL.md:294-296]. Sort asymmetry disclosed (PROTOCOL §5); optional `--no-sort` variant reported SEPARATELY, never mixed.
- Yeast stays `methodology_validation` only. **BENCH-02 is not claimed until this run proves it.** The user schedules the run (stopped the prior jellyfish leg — respect timing).

### 15.6 Acceptance mapping

| Criterion | Gate | Confidence |
|---|---|---|
| Counts byte-identical (sorted .rkdb SHA) vs DashMap oracle on all §15.1 corpora | differential tests | HIGH (design semantics mapped 1:1) |
| 5 golden tests + full suite + clippy/fmt + wheel | CI | HIGH |
| Counting peak RSS ≤ ~35 GiB on CRR (model 32.0) | scope-escaped measurement | HIGH on model (executed math), MEDIUM on measured overheads |
| End-to-end peak ≤ today's 84.9 GiB; stretch ≤ 45.2 GiB (bucketed write) | §15.4 | HIGH for ≤84.9; MEDIUM for ≤45.2 (gated follow-up) |
| Counting wall toward parity (ratio < 3.04, stretch ≤ 1.0) | user-scheduled verdict | **MEDIUM/LOW — unmeasured; serial gzip + sort costs remain** |
| BENCH-01/03/04 harness + slice gates green | CI | HIGH |
| Zero new deps / no FFI (D-05) | Cargo.toml + cargo tree review | HIGH |

## 16. Security Domain (ASVS L1 — security_enforcement=true)

- **V2 Authentication / V3 Session:** N/A — local CLI/library, no auth surface.
- **V5 Input validation:** FASTQ parsing/validation unchanged (invalid bases skipped, encoder reset). New table must handle **all u64 key patterns without panic** (panic=abort ⇒ DoS): exhaustive small-key tests; capacity computation guarded against overflow (`next_pow2` wrap → error); `--size` parsed as u64 with sane bounds; reprobe limit clamped for tiny tables (no infinite probe loop).
- **V7 Error handling:** overflow/HashFull are typed errors, not panics; no `unwrap` in hot path; error messages must not leak input content beyond existing CLI behavior.
- **V13 API:** Python wrapper signatures unchanged; no new `unsafe` exposed; the A1 table is **safe Rust** (Vec<AtomicU64>) — no new memory-unsafe surface. If any unsafe appears (e.g., aligned alloc), it requires explicit review + justification.
- **Supply chain:** zero new dependencies (D-05) ⇒ no new crate attack surface; existing native compression FFI unchanged (out of scope).
- **Threat model:** adversarial FASTQ → memory-exhaustion DoS bounded by `--size` + load guard + scope MemoryMax; no RCE vector in the counting core. No secrets/credentials in scope (research read none).

## 17. Assumptions Log

| # | Assumption | Basis | Risk if wrong | Validation |
|---|---|---|---|---|
| A1 | 4M-record slice ≈ 300M distinct → 2^29 table (4 GiB) | estimate from read length | slice needs bigger scope / different --size | measure slice distinct first (micro-run) |
| A2 | CRR max count 1,054,583 (~20 bits) | user-provided | none for u32 design (4096× headroom) | `rustkmer histogram` on verdict run |
| A3 | Relaxed increments safe (no cross-entry publication) | ordering analysis | subtle visibility bug on ARM | start AcqRel; A/B only after differential+stress gate |
| A4 | Iteration reconstruction cost acceptable (~1.5 tries/entry, parallel scan) | probe stats + linearity | write phase slower than modeled | slice write-phase timing |
| A5 | Keys-only write peak ≈ 48.9 GiB; bucketed ≈ 32.2 GiB | executed math | allocator/fragmentation overhead | cgroup sampler both phases |
| A6 | Crate memory verdicts (no crate ≤20 B/entry) | cited designs, analytical | a crate surprises | none planned; contingency papaya/scc documented |
| A7 | jellyfish model Δ0.011 GiB (faithful offsets port) | executed probe | none (measured value is authoritative) | re-derive only if planner needs exact packing |
| A8 | Wall parity plausible | lock-free vs RwLock + locality | gzip/sort dominate ⇒ ratio stays >1 | verdict run (user); --no-sort secondary variant isolates counting |
| A9 | GF(2) matrix hash uniform enough for probe stats | random-matrix theory + simulation | clustering at scale | slice probe-length histogram vs §10.5 |

## 18. Open Questions (planner decisions) — ALL RESOLVED (annotated 2026-12-22, plan revision iteration 1)

1. `--size` → capacity mapping constant (0.7 target load recommended) and HashFull error wording/exit code. (RESOLVED — load 0.7 + HashFull: 05-02 `<routing_decision>` (capacity = next_pow2(max(1024, ceil(size/0.7))), decision 1) + 05-01 Task 1 step 4 (typed HashFull error `KmerError::HashTableOverflow("...raise --size...")`, decision 1); 05-02 Task 1 step 2 maps Full → HashTableOverflow through the existing processing-error path.)
2. Doubling: defer (recommended) vs implement barrier pattern now. If deferred, error-path test is mandatory. (RESOLVED — DEFERRED: 05-01 fixed-capacity design, no growth/rehash; mandatory error-path coverage in 05-01 Task 2 (forced overflow via max_count(3), capacity-floor/clamp units) + 05-02 Task 2 (small-capacity/overflow differential regimes).)
3. Bucketed sorted write: gated in-phase follow-up (recommended, D-03 style) vs separate phase. Keys-only first either way. (RESOLVED — 05-04 (decision 3): gated in-phase follow-up, fires only if 05-03's measured CRR-projected keys-only end-to-end RSS > 45.19 GiB; keys-only lands first in 05-02/03.)
4. `dense_memory_tests.rs` constant update strategy (pitfall 15) — deliberate model change, documented in commit. (RESOLVED — 05-02 Task 3: deliberate documented update to the compact capacity model (capacity*9), justification in test doc + commit message, all three existing tests retained.)
5. Relaxed-ordering A/B: in-phase micro-task vs deferred (recommended deferred; AcqRel first on aarch64). (RESOLVED — DEFERRED: 05-01 `<locked_constraints>` (start AcqRel insert CAS + Acquire loads on aarch64; Relaxed A/B DEFERRED).)
6. Oracle retention: keep DashMap path as test-only cfg until verdict lands (recommended) vs feature flag surface. (RESOLVED — 05-02 Task 1 step 7 (decision 6): DashMap retained as `#[doc(hidden)] new_dashmap_oracle()` + below-floor fallback until the BENCH-02 verdict; no feature-flag surface.)
7. Matrix seed: fixed constant (reproducible) + optional env override for fuzzing — confirm no CLI flag addition needed. (RESOLVED — 05-01 Task 1 step 1 (decision 7): fixed seed constant + `RUSTKMER_COMPACT_HASH_SEED` env override for fuzzing ONLY; NO new CLI flag.)

## 19. Environment Availability (all VERIFIED this session)

| Item | Status |
|---|---|
| rustc / cargo | 1.99.0 (b940084d7 2026-09-28) / 1.99.0 (5f94df478) ✓ |
| jellyfish | 2.3.1 at /home/forrest/.local/bin/jellyfish ✓ |
| /usr/bin/time | present (GNU time, %e/%M/%x) ✓ |
| python3 | 3.14.9 ✓ (probes/harness) |
| cgroup v2 memory controller | present (`cpuset cpu io memory hugetlb pids rdma misc dmem`) ✓ |
| systemd-run --user --scope | smoke-tested OK ✓ (MemoryMax escape for >4 GiB runs) |
| Host | aarch64, **Cortex-X925 ×10 + Cortex-A725 ×10** (big.LITTLE), 20 cores, 121 GiB RAM ✓ |
| CRR data | 6 parts present `/home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/` (md5s in report.md) ✓ |
| Slice infra | `target/benchmarks/slice/` (5000-read slice + report) ✓; 4M slice to be created |
| Hermes worker cap | 4 GiB ⇒ scope escape required for 4M-slice and CRR runs |
| Repo | branch dev, HEAD `91b7a8f` (D-05 lock commit); pre-existing unrelated working-tree changes present — planner must not sweep them into commits |

## 20. Sources

**Primary — VERIFIED (local files read directly this session, quotes in §7/§10):**
- `/home/forrest/Github/Jellyfish` (v2.3.1-7-g47f7ffe): `include/jellyfish/large_hash_array.hpp` (:29-39, :105-115, :156-167, :274-295, :435-469, :521-534, :585-589, :773-798, :851-858, :953-1006); `offsets_key_value.hpp` (:21-43, :87-95, :243-268); `atomic_field.hpp` (:31-41); `compare_and_swap.hpp` (:51-59); `lib/storage.cc` (:1-42); `hash_counter.hpp` (:54, :178-238); `large_hash_iterator.hpp` (:46-53); `rectangular_binary_matrix.hpp` (:125-128, :142-146, :166-169); `lib/rectangular_binary_matrix.cc` (:34-247); `mer_dna.hpp` (:34-38, :63, :82-111, :416-431, :467-475); `sub_commands/count_main_cmdline.yaggo` (:32-37, :64); `unit_tests/test_rectangular_binary_matrix.cc`.
- rustkmer: `src/hash/table.rs`, `src/cli/commands/count.rs`, `src/kmer/encoding.rs`, `pyo3/src/counter.rs`, `src/database/format.rs`, `tests/golden_sha256_tests.rs`, `Cargo.toml`, `.planning/{REQUIREMENTS,STATE,ROADMAP,config}`, `.planning/phases/05-counting-throughput-optimization/05-CONTEXT.md`, `scripts/bench/PROTOCOL.md`, `target/benchmarks/jellyfish-compare-crr/report.md`, `target/benchmarks/report-slice.md`.
- Chorus3: `crates/chorus-kmer/src/{dense,bounded}.rs`, `docs/{counting-budget-preregistration,counting-budget-evidence,allocator-preregistration}.md`.
- Executed probes (this session, Python, read-only): Scheme M-linear 5000/5000 reconstruction incl. reprobe backtracking; triangular-probe distinctness (m=8/10/12/18) + load-factor probe statistics; jellyfish offsets memory port (45.176 vs 45.187 GiB measured); A1 memory table; GF(2) pseudo-inverse involution.

**Secondary — CITED (official registry/docs, fetched this session):**
- crates.io API: `https://crates.io/api/v1/crates/{flurry,scc,papaya,dashmap,atomig,crossbeam-epoch,elsa,seize}` (versions/dates/descriptions in §8).
- docs.rs: `papaya/0.2.5` (lock-free design, seize, update/compute), `scc` (bucket array, ~2 B meta/entry), `dashmap/5.4.0/src` (shards field), flurry crate page (CHM port).

**Tertiary:** none relied upon; training-knowledge claims are tagged [ASSUMED] in §17.

## 21. Metadata

- Research date: 2026-12-22; phase 05; branch dev @ 91b7a8f.
- Constraints honored: research-only — **no source modified, no builds/tests run, no commits, no subagents**; only this RESEARCH.md written; jellyfish/Chorus3 read-only; no .env/credentials read; git config untouched.
- Confidence: design + memory math **HIGH** (local-source VERIFIED + executed probes); wall-clock parity **MEDIUM/LOW** (unmeasured; verdict user-scheduled).
- Key deliverable for planner: Design A1 (§10.3–10.9) + crate justification (§8) + validation gates (§15) + pitfalls (§12).
