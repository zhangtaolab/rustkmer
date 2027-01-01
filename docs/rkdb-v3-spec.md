# `.rkdb` v3 Binary Format Specification (Frozen in Phase 20a)

Status: **Frozen on-disk format** (delivered across Phase 20a–20d and Phase 20 exit hard-gate hardening;
all Phase 20 exit gates passed on `benchmark_p20_exit.json`). All integers on disk are explicitly
encoded/decoded from byte slices (`from_le_bytes` / `from_be_bytes`), never unaligned struct references.
No `bincode`, no C/C++.

## 1. Versioning, defaults, and invariants

- Magic: 4 ASCII bytes `RKDB` (`52 4b 44 42`). `version: u16 LE = 3` at bytes `4..6`.
- Current CLI default for `count`/`merge` output is **v3** (`--format-version 3` explicit equals default
  v3 byte-for-byte; `--engine compact` without an explicit `--format-version` still defaults to `2` because
  the compact backend writes legacy v2). `--format-version 2` selects legacy v2 (`20 B`/key, `u32` counts).
  `--compress-blocks` (on `count`, `merge`, `convert`) writes the queryable per-block compressed v3 codec
  `codec=2` (`CODEC_ZLIB_BLOCKS`), which supports point lookup without full-file decompression.
- v3 databases are **always globally sorted ascending by numeric key** (`sorted` flag bit 0 must be `1`).
  `key_order = lex`: with 2-bit alphabet `A=0, C=1, G=2, T=3` packed MSB-first (first base in the most
  significant 2 bits), numeric `u64`/`u128` key order equals DNA lexicographic order (`A<C<G<T`).
- `count --format-version 3 --no-sort` exits with **code `2`** (`USAGE_ERROR`) and stderr containing verbatim:
  `v3 databases are always lexicographically sorted; use --format-version 2 for legacy unsorted output`.
- `total_distinct` = number of distinct key records; `total_observations` = exact sum of stored counts
  (separate fields — never overloaded). For unfiltered `count`, `total_observations` equals engine total
  observations; with `-L`/`-U` filters it equals the sum of kept counts (direct dump sum agrees).

## 2. Fixed 64-byte header (exact byte offsets)

| Offset | Size | Field | Encoding / rule |
|---:|---:|---|---|
| `0..4` | 4 | `magic` | `b"RKDB"` |
| `4..6` | 2 | `version` | `u16 LE`, must be `3` |
| `6..8` | 2 | `kmer_size` | `u16 LE`, validated `1..=64` (k=65..=256 uses the separate `RKDBK1` container, never v3) |
| `8` | 1 | `flags` | bit0 `sorted` (=1 required), bit1 `canonical`, bits 2..7 reserved = 0 |
| `9` | 1 | `key_bytes` | `u8` = `ceil(2*kmer_size/8)` (k=31→8, k=32→8, k=33→9, k=64→16; must match exactly) |
| `10` | 1 | `codec` | `0` = `none` (uncompressed v3, mmap/point-queryable); `1` = `gzip` (archive wrapper, not point-queryable); `2` = `zlib-blocks` (per-block compressed, point-queryable — §11.3.1) |
| `11` | 1 | `prefix_bits` | `min(2*kmer_size, 14, max(kmer_size, 2))` — fixed format constant derived solely from `kmer_size` (not a user CLI knob); `k=1`→2, `k=2`→2, `k=8`→8, `k>=14`→14 |
| `12..16` | 4 | `default_block_keys` | `u32 LE` = `512` canonical default (decode allows `1..=512`) |
| `16..24` | 8 | `data_offset` | `u64 LE` (`16..24`): start of data section |
| `24..32` | 8 | `index_offset` | `u64 LE` (`24..32`): start of bucket/block directory, **non-zero** |
| `32..40` | 8 | `meta_offset` | `u64 LE` (`32..40`): start of Meta TLV section (`64` in canonical layout) |
| `40..48` | 8 | `file_size` | `u64 LE` (`40..48`): exact total file byte length |
| `48..56` | 8 | `total_distinct` | `u64 LE` (`48..56`) |
| `56..64` | 8 | `total_observations` | `u64 LE` (`56..64`) |

`split_tree_hash` (u64), `bucket_skew_max_mean` (f64), and `bucket_count` (u32) are carried in the
**header's Meta TLV extension** at `meta_offset` (required tags below), keeping the fixed part at 64B.

## 3. Canonical section order (uncompressed `codec = none`)

Sections are contiguous and written in this exact order with **no hidden gaps**:

1. Fixed 64-byte header (`0..64`).
2. **Meta TLV section** at `meta_offset` (canonical `meta_offset = 64`); its byte length is `meta_total_bytes`
   (from the `RKMT` 12-byte section header). Bytes `[meta_offset + meta_total_bytes, data_offset)` are
   zero-padding (`0x00`) making `data_offset` 8-byte aligned. On read, `64 <= meta_offset`,
   `meta_offset + meta_total_bytes <= data_offset`, and every padding byte must be `0`.
3. **Data section** `[data_offset, index_offset)`: non-empty leaf/prefix buckets concatenated in strictly
   ascending `bucket_id` (and therefore strictly ascending key interval) order, with **no gaps**:
   - `bucket_count == 0` iff `total_distinct == 0`, and then `index_offset == data_offset`.
   - When `bucket_count > 0`: bucket `0` has `data_offset == header.data_offset`; each subsequent bucket
     starts at previous `data_offset + byte_len`; last bucket ends exactly at `header.index_offset`.
4. **Index directory** `[index_offset, file_size)`: contiguous from `index_offset` to `file_size` with no
   trailing bytes; `header.file_size` must equal the actual file byte length on open.

### 3.1 Key and count encodings inside blocks

- **Key**: `key_bytes` bytes **big-endian** (`u128` value's big-endian byte representation, low `key_bytes`
  bytes). Since every k-mer key `< 4^k = 2^(2k) <= 2^(8*key_bytes)`, this is exact and lossless; byte
  lexicographic order == integer numeric order == DNA lex order. Max base-4 bits occupied = `2*k`.
- **Count**: `count_width` bytes **little-endian** unsigned (`1` → u8, `2` → u16 LE, `4` → u32 LE,
  `8` → u64 LE). Stored counts are `>= 1` (`0` rejected as corrupt).

### 3.2 Bucket blocks

Bucket keys (already globally ascending) are chunked into consecutive blocks of at most
`default_block_keys` (`512` canonical) keys. Per block:

- **Block header (8 bytes)**:
  - `0..1`: `count_width: u8` ∈ `{1, 2, 4, 8}`, chosen by **this block's** maximum count
    (`<= 255` → `1`; `<= 65_535` → `2`; `<= 4_294_967_295` → `4`; otherwise `8`).
  - `1..2`: reserved `u8` = `0`.
  - `2..4`: `record_count: u16 LE` (`1..=default_block_keys`).
  - `4..8`: `block_bytes: u32 LE` = `8 + record_count * (key_bytes + count_width)` (exact formula, checked).
- Immediately followed by `record_count` fixed-stride records of `key_bytes + count_width` bytes.

## 4. Index directory and block-offset direct table

### 4.1 Directory header (16 bytes at `index_offset`)

| Offset | Size | Field | Rule |
|---:|---:|---|---|
| `0..4` | 4 | `magic` | `b"RKIX"` |
| `4..6` | 2 | `version` | `u16 LE = 1` |
| `6..8` | 2 | `entry_fixed_bytes` | `u16 LE = 48` |
| `8..12` | 4 | `bucket_count` | `u32 LE` (equals TLV `TAG_BUCKET_COUNT` and header logical `bucket_count`) |
| `12..16` | 4 | `index_total_bytes` | `u32 LE` = `16 + 48*bucket_count + 4*total_blocks` = `file_size - index_offset` |

### 4.2 Fixed bucket entry (48 bytes each, `bucket_count` contiguous entries)

`first_key` is full 16-byte `u128` LE so `k=33..=64` keys (>64 bits) are never truncated; all `u64` fields
sit at 8-byte-aligned offsets.

| Entry offset | Size | Field | Encoding / rule |
|---:|---:|---|---|
| `0..4` | 4 | `bucket_id` | `u32 LE` (strictly increasing across entries; interval ID = top `prefix_bits` of key) |
| `4..8` | 4 | `block_count` | `u32 LE` (`>= 1`, must equal `ceil(record_count / default_block_keys)`) |
| `8..16` | 8 | `record_count` | `u64 LE` (`>= 1` for non-empty bucket entries) |
| `16..24` | 8 | `data_offset` | `u64 LE` (absolute file offset of this bucket's first block header) |
| `24..32` | 8 | `byte_len` | `u64 LE` (sum of `block_bytes` across all blocks in this bucket) |
| `32..48` | 16 | `first_key` | `u128` little-endian 16 bytes (`u128::to_le_bytes`) |

### 4.3 Block-offset subtable (`u32` relative offsets)

Immediately after the last 48-byte entry starts a packed array of `total_blocks` `u32 LE` values
(`total_blocks = Σ bucket.block_count`), grouped in directory bucket order. Bucket `b` owns a contiguous
slice of `block_count` entries starting at `4 * Σ_{i<b} block_count[i]` bytes into this array.
Each value is the **byte offset of that block's 8-byte header relative to the bucket's `data_offset`**.

- First block relative offset of every non-empty bucket must be `0`; offsets within a bucket must be
  strictly increasing and `< bucket.byte_len`.
- Block `j` of bucket `b` is therefore at absolute file offset `bucket.data_offset + rel_offset[j]` in
  **O(1) arithmetic** (`O(log bucket_count)` bucket binary search + `O(log record_count)` in-bucket binary
  search via direct block-offset lookups — **zero linear scans over block headers**).

## 5. Bucket numbering and deterministic metadata

- Bucket interval ID for key `k` (`u128` integer value) with `p = prefix_bits`:
  `bucket_id = (k >> (2*kmer_size - p))` when `2*kmer_size > p`, else `k` itself (when `2*kmer_size == p`,
  the key already occupies exactly `p` bits; `bucket_id` is always in `0..2^p`).
  Equivalent to partitioning by top `prefix_bits` bits of the packed k-mer (continuous lex intervals).
  Iterating keys in ascending order visits non-empty `bucket_id`s in strictly increasing runs — so a
  single streaming pass emits canonical bucket layout without regrouping.
- `split_tree_hash` (TLV tag `0x0002`): FNV-1a 64-bit hash (offset basis `0xcbf29ce484222325`, prime
  `0x100000001b3`) updated over each directory bucket's canonical 32-byte tuple
  `bucket_id u32 LE || first_key u128 LE (16 bytes) || record_count u64 LE || block_count u32 LE` in directory order.
  Pure integer function of the exact bucket layout → identical across threads, budgets, and runs.
- `bucket_skew_max_mean` (TLV tag `0x0003`): `f64 LE` of `max_bucket_record_count / (total_distinct / bucket_count)`
  (`0.0` when `bucket_count == 0` or `total_distinct == 0`).

### 5.1 Provenance TLV and byte-identity rule

Phase 20 hard gate requires `.rkdb` v3 files to be **byte-identical across thread counts, `--memory`
budgets, and input file order** for identical `(k, canonical, -L/-U thresholds, format_version)`.
Therefore canonical v3 TLV provenance is **deterministic by construction** (no wall-clock timestamps,
no hostnames, no raw argv order, no temp paths). Input files are represented as `(size u64, sha256 [32]B)`
records sorted ascending by `(sha256, size)` so renaming or reordering input arguments never changes bytes.
`info` displays inspecting host/architecture as non-file metadata (`runtime_arch`/`runtime_os` lines in
text; `runtime_context: {"arch", "os"}` object in JSON) kept separate from file-deterministic `provenance`.

## 6. Meta TLV section format (`RKMT`)

- 12-byte section header:
  - `0..4`: magic `b"RKMT"`
  - `4..6`: `version: u16 LE = 1`
  - `6..8`: `entry_count: u16 LE`
  - `8..12`: `total_bytes: u32 LE` = exact section byte length including this 12-byte header
- Followed by `entry_count` entries, **strictly ascending by `tag`** (duplicates rejected on read):
  - `tag: u16 LE` (`0..2`), `val_len: u32 LE` (`2..6`), `value: [u8; val_len]` (`6..6+val_len`).
  - All `val_len` and `total_bytes` arithmetic checked; bounds verified against enclosing section slice
    before any allocation. Unknown tags are safely skipped by `val_len` (forward compatibility).

### Tag registry

| Tag | Name | Value encoding | Presence |
|---:|---|---|---|
| `0x0001` | `TAG_BUCKET_COUNT` | `u32 LE` | required (codec=none) |
| `0x0002` | `TAG_SPLIT_TREE_HASH` | `u64 LE` | required (codec=none) |
| `0x0003` | `TAG_BUCKET_SKEW_MAX_MEAN` | `f64` bits `u64 LE` | required (codec=none) |
| `0x0004` | `TAG_EMPTY_BUCKET_COUNT` | `u64 LE` | required (codec=none) |
| `0x0010` | `TAG_RUSTKMER_VERSION` | UTF-8 | required |
| `0x0011` | `TAG_GIT_COMMIT` | UTF-8 | required (deterministic per binary) |
| `0x0012` | `TAG_PARAM_KMER_SIZE` | `u16 LE` (must equal header `kmer_size`) | required |
| `0x0013` | `TAG_PARAM_CANONICAL` | `u8` `0`/`1` (must match header canonical flag) | required |
| `0x0014` | `TAG_PARAM_STRAND` | UTF-8 (`"both"` canonical, `"forward"` non-canonical) | required |
| `0x0015` | `TAG_PARAM_COMPRESS` | UTF-8 (`"none"` default — homopolymer/sequence compress flag, distinct from storage `codec`) | required |
| `0x0016` | `TAG_PARAM_MIN_COUNT` | `u64 LE` | optional (when `-L` set) |
| `0x0017` | `TAG_PARAM_MAX_COUNT` | `u64 LE` | optional (when `-U` set) |
| `0x0018` | `TAG_INPUT_DIGESTS` | concatenated `(size u64 LE, sha256 32B)` records, `val_len % 40 == 0`, sorted by `(sha256, size)` | optional (may be empty `val_len=0`) |
| `0x0019` | `TAG_BUILD_PARAMS` | UTF-8 canonical compact JSON (sorted keys) of content-determining build parameters (see §11.1); `producer` field distinguishes FASTQ-input SHA-256 digests from intermediate DB digests | optional on read (Phase 20d+ writers emit it; absent in 20a–20c files) |
| `0x0020` | `TAG_ARCHIVE_UNCOMPRESSED_SIZE` | `u64 LE` | required for `codec=1` archive wrapper |
| `0x0021` | `TAG_ARCHIVE_UNCOMPRESSED_SHA256` | raw 32-byte SHA-256 digest | required for `codec=1` archive wrapper |

## 7. Compressed archive (`codec = 1`, pure-Rust `flate2` gzip — zero C)

- Purpose: archival compression via `rustkmer convert --compress` (`convert --decompress` restores).
- Outer archive file layout:
  1. Fixed 64-byte v3 header with `version = 3`, `codec = 1`, `kmer_size`/`flags`/`key_bytes`/
     `default_block_keys`/`prefix_bits` copied from inner v3, `total_distinct` and `total_observations`
     copied from inner v3 (informational header stats), `meta_offset = 64`, `data_offset = index_offset`
     pointing to start of gzip payload (`= meta_offset + meta_total_bytes`, 4-byte or natural alignment not
     required for gzip byte stream — set `data_offset = index_offset = meta_offset + meta_total_bytes`),
     `file_size` = total compressed archive file size.
  2. Meta TLV at `meta_offset` containing archive tags `0x0020` and `0x0021` (plus deterministic param tags)
     and **no** uncompressed-only required tags (`0x0001`..`0x0004` optional/absent — archive carries
     `0x0020`/`0x0021` as required tags).
  3. Single gzip member (`flate2` zlib-rs pure-Rust encoder) compressing the **complete canonical
     uncompressed v3 file bytes** (header through index, byte-for-byte).
- **Round-trip identity guarantee**: `convert --decompress` gunzips the payload, verifies exact
  decompressed byte count == `TAG_ARCHIVE_UNCOMPRESSED_SIZE` and SHA-256 == `TAG_ARCHIVE_UNCOMPRESSED_SHA256`,
  then writes those exact bytes atomically. Hence restored `codec=none` file is **byte-for-byte identical**
  to the original uncompressed v3 file.
- **Point-query/mmap rejection**: opening a `codec = 1` archive with `V3FileReader` (or `query`/`dump`/`stats`
  direct binary readers) returns a controlled `INPUT_INVALID` (exit code `4`) error containing verbatim
  hint `run 'rustkmer convert --decompress'` — never silently treats compressed bytes as block data.
  `codec = 2` (`zlib-blocks`) is point-queryable without full-file decompression (§11.3.1); any other
  codec byte is rejected at header validation.
  `info` and `convert` read `codec=1` archives directly (header/meta, and gunzip for `convert`).
- Pure-Rust `gzip` (`flate2` with `zlib-rs`) is used instead of introducing new compression dependencies;
  `lz4`/`zstd-sys` are not needed and `zstd-sys` remains banned.

## 8. Phase split boundaries (20a–20d delivered)

- **20a (delivered)**: v3 codec + frozen SPEC + `V3FileReader` (validated mmap header/directory, O(1) direct
  block-offset entry access, `probe` point lookup, streaming iteration), `convert` (v2↔v3, sort-canonicalize,
  `--compress`/`--decompress`), `info` (text and `--format json`), `--format-version` on `count` and `merge`,
  `v3 --no-sort` → `rc=2`, unified `u64` merge sums on `--format-version 3` (`5e9` exact) and v3-aware
  `merge` input compatibility, transparent v3 reads in `query` (full `u64` counts), `dump`, `stats`,
  `histogram`, `info`, and PyO3 `PyQueryResult.count: u64`.
- **20b (delivered)**: single `probe_sorted_slice` fixed-stride slice binary search primitive for all sorted
  point queries; O(log buckets) + O(log blocks) binary search via O(1) block-offset subtable lookups + block
  `first_key` comparisons (zero linear block-header scans); unified core `DatabaseReader` over v2/v3 across
  `Preload` / `MemoryMapped` / `Lazy` (and `Pread` positional-read mode proving mmap/pread supply slices only);
  `u64`-exact `ReaderEntry`/`query_kmer`/`query_encoded`/`dump_pairs`; index-streamed `for_each_entry_range` and
  `query_prefix_stream` (prefix range binary search + block-by-block streaming, no full-DB or full-range
  materialization, callback short-circuit supported); PyO3 `PyDatabase`, `PyPrefixQuery`, `PyFuzzyQuery` on v3
  for all three `LoadMode`s and `PyCounter.get_count`/`get_all_counts` returning Python `int` (`u64`); CLI
  `prefix-query`, `fuzzy-query`, `fuzzy-query-batch`, `smudgeplot`, `lineage-audit` transparently reading
  uncompressed v3 (`lineage-audit` content/metadata layers on v3; provenance-first SHA-256 check delivered in 20d).
- **20c (delivered, extended by Phase 20 exit hard-gate completion)**: `--memory` strict budget engine and
  `--engine bucket` (`src/count/external_memory.rs`) per §10.3–§10.4: coarse-prefix outer bucketing
  (`p_coarse = min(prefix_bits_for_k(k), 8)`), leaf chunking at `S_max = 32,768` keys (exact median-split
  overflow for skewed large sub-buckets on the slab path, `d_cap = 24` fallback), two execution paths
  selected by budget/format (`run_binned_fused_v2` for v3 file outputs with `budget >= 3 GiB`, and the
  bounded-block slab executor `run_slab_external_pass` otherwise), both producing byte-identical v3
  output across `countengine`/`bucket` engines, budgets and threads, real
  `estimated_peak_bytes`/`spill_bytes` accounting, and Linux cgroup v2 `MemoryMax` tests.
- **20d (delivered)**: `TAG_BUILD_PARAMS` (`0x0019`) + `producer` provenance TLV (§11.1); `lineage-audit`
  embedded SHA-256 first check with sampling fallback (§11.2); CI `run_gate.py` default v2 track via
  transparent `gate_bin_v2` / `gate_bin_v2_dbg` wrappers while native v3 invariants run on the unwrapped
  binary alongside (§11.3); frozen v3 byte-identity reference golden (§11.4). Default writer format stays
  v2 on `0.6.0`; switching default to v3 belongs to the `1.0.0` version bump (Phase 22).

## 9. Point-lookup and reader contract (Phase 20b)

1. **Single point-lookup primitive**: `rustkmer::database::probe::probe_sorted_slice(bytes, stride, key_bytes,
   order, target) -> Option<usize>` performs binary search over `bytes.len() / stride` fixed-stride records
   with safe `.get()` slices (never unaligned references; arbitrary/truncated slices never panic). Both v2
   20-byte LE records (`stride=20, key_bytes=16, LittleEndian`) and v3 block record slices (`stride=key_bytes+
   count_width, BigEndian`) use this function.
2. **mmap / pread / preload supply slices only**: `MemoryMapped`/`Lazy` pass slices of the read-only mmap;
   `Preload` copies the data region into a heap `Vec<u8>` slice and runs the identical lookup functions on it;
   `Pread` (`FileExt::read_at` on Unix, `FileExt::seek_read` on Windows) supplies record-aligned window slices
   (v2) or O(1) block-offset-located block slices (v3) into the same `probe_sorted_slice`.
3. **Zero linear block-header scans**: point lookup locates bucket via binary search on `first_key` and block
   via binary search over block `first_key` (read at `block_abs + 8` via O(1) `u32` offset subtable entries).
   Only the single target block's `count_width` byte is read (`block_header_reads <= probe_calls` verified by
   index-access counter unit tests). `IndexStats` (`probe_calls`, `bucket_comparisons`, `block_offset_lookups`,
   `block_header_reads`, `sequential_block_scans`, `probe_sorted_slice_calls`) is exposed read-only via
   `V3FileReader::index_stats` and `DatabaseReader::index_stats` (with `reset_index_stats`).
4. **Storage-strand vs canonical DNA lookup**: `query_encoded` looks up the already-encoded storage-strand key
   without re-canonicalizing (matching fuzzy kernel lookup which pre-canonicalizes variants on canonical DBs);
   `query_kmer` / `probe_str` uppercase, validate length `k` and ACGT (returning `invalid_input` / `rc=4`
   otherwise), and canonicalize only when the database header is canonical.
5. **Prefix range streaming**: `query_prefix_stream` computes `[range_start, range_end]` from the prefix's
   2-bit code and suffix mask, locates global index bounds `[start_idx, end_idx)` via two binary searches on
   sorted keys, and streams only that interval block-by-block through the visitor callback (propagating
   visitor errors immediately — verified by short-circuit tests — without building a result `Vec`).
6. **Legacy materialized `RKDatabase` remains v2-only**: `RKDatabase::from_file_path_mapped` explicitly rejects
   `version != 2` rather than truncating v3 `u64` counts to `u32`; callers needing v3 use `DatabaseReader` or
   `V3FileReader`. Compressed `codec=gzip` archives are never mmap point-read; all readers using
   `DatabaseReader`/`V3FileReader` return `rc=4` (`INPUT_INVALID`) with a `convert --decompress` hint.

## 10. Phase 20c strict `--memory` external bucket counting (frozen)

### 10.1 CLI surface and engine selection

- `count` gains `--memory <size>` (`Option<String>`), `--engine bucket` (`EngineArg::Bucket` alongside
  `countengine` and `compact`), and `--memory-report <path>` (optional JSON report file).
- Default (`--engine countengine` and no `--memory`) is unchanged in-memory counting (`spill_bytes == 0`).
- `--memory <size>` (with any non-compact engine) or `--engine bucket` routes to the unified external
  budget executor (`src/count/external_memory.rs`), which itself runs in-RAM per-bucket tables when
  they fit within the budget threshold and spills to disk only when the threshold is crossed.
- `--memory` with `--engine compact` fails with usage exit code `2` (compact engine does not honor a
  strict byte budget). `--format-version 3 --no-sort` stays usage exit code `2` verbatim.

### 10.2 `--memory` grammar and default budget

- Units: `KiB/MiB/GiB/TiB` and `K/M/G/T` use powers of 1024; `KB/MB/GB/TB` use powers of 1000;
  bare numbers are bytes; integer percentages `1%..=100%` take that percentage of the percentage
  base (`min(MemAvailable, cgroup memory.max)` when `memory.max` is a finite integer, else `MemAvailable`).
- Invalid, empty, zero, negative, NaN/inf, or percentage `0`/`>100` values return usage exit code `2`.
- Default budget when `--engine bucket` is used without `--memory` (or reported by `default_memory_budget_bytes`):
  `min(MemAvailable * 0.5, cgroup memory.max * 0.8)` where a non-numeric (`max`) or unreadable `memory.max`
  is ignored. Resolved budget bytes are printed to stderr at startup.

### 10.3 Pass 1 lex-prefix bucketing, topology, and `S_max` median split

- Coarse bins are defined by the top `p_coarse = min(p, 8)` lex-prefix bits (`G_coarse = 1 << p_coarse`
  coarse bins; `p = prefix_bits_for_k(kmer_size) = min(2*kmer_size, 14, max(kmer_size, 2))`, so
  `B_init = 1 << p` v3 `bid` intervals, with `p = 14` and `p_coarse = 8` for all `k >= 14`). Because
  `p_coarse <= p`, each coarse bin `g` covers the disjoint contiguous range of v3 `bid` intervals
  `[g << (p - p_coarse), (g + 1) << (p - p_coarse))`, so concatenating coarse bins in ascending `g`
  order yields global ascending lex order.
- Requests are served by one of two executors with identical v3 bytes and leaf statistics:
  - **Fused large-budget v3 executor (`run_binned_fused_v2`)**: selected when `format_version = 3`,
    `output_path != "-"`, and `budget_bytes >= INRAM_BUDGET_THRESHOLD` (`3 GiB`).
    - Pass 1 extracts canonical keys directly into per-worker coarse-bin `Vec` buffers
      (`bins_per_worker`, `G_coarse` bins per worker, no hash tables and no Pass-1 sorting). Plain
      input files are read in parallel input chunks with zero-copy strict 4-line FASTQ validation
      (`@` header, `+` separator, equal non-zero sequence/quality length, printable ASCII); any
      deviation from strict plain FASTQ returns `RetrySequenceStream`, which automatically retries
      once with `allow_fast_plain = false` through `SequenceStream` (supporting gzip, FASTA, and
      multi-line inputs) or falls back to the slab executor.
    - Overflow control samples process `RssAnon` (`/proc/self/status`) at Pass-1 wave/round
      boundaries. Sampled `RssAnon > 0.945 * budget` returns `BudgetFallback` to the slab executor.
      At Pass-1 end, if peak sampled `RssAnon > 0.8 * budget`, the largest per-worker coarse-bin sets
      are spilled sequentially by bin to `bfv2_spill_<w>.bin` (recording per-bin `DiskExtent`
      `(file_idx, offset, count)` manifests) until remaining estimated `RssAnon` is near
      `0.85 * budget`; unspilled RAM blocks are moved (zero key copies) into per-bin lists.
    - Pass 2 allocates a fixed array of `num_p2_workers` persistent scratch states
      (`gather` key `Vec` and `raw_byte_buf`) and processes coarse bins in strided round-robin order
      (`g = w, w + num_p2_workers, ...`) so each worker reuses its scratch buffers across its assigned
      bins without repeated large `Vec` deallocations. Each bin gathers RAM blocks and `pread`s spill
      extents, sorts and deduplicates once (`sort_unstable` + `BinDedupSink` exact `u64` accumulation),
      applies `-L`/`-U` (`CountFilter`), and encodes 512-key `bid`-bounded v3 blocks with per-block
      `count_width` chosen from the block maximum (byte-identical to `V3Writer`). Extreme single-bin
      size above `max_bin_scratch_bytes` uses bounded sub-chunk sorts plus a bounded-fan-in multi-pass
      `BinaryHeap` k-way merge (`dedup_sub_runs_into_sink`) that caps simultaneously open sub-run
      cursors well below the macOS default `RLIMIT_NOFILE = 256` soft limit.
    - Coarse-bin `GroupOut` buffers are sent over a bounded channel to a coordinator thread that
      reorders them by ascending `g` (`BTreeMap`), builds the `V3BucketEntry` directory with absolute
      offsets relative to `local_data_offset`, and dispatches `Vec<u8>` payloads over a bounded
      channel to a single sequential stream writer thread (`write_all`) into the `AtomicFileWriter`
      handle. Recycled `Vec` buffers return to a shared pool. Finally, input SHA-256 digests computed
      on a background thread (fixed 40-byte TLV entries, placeholders used only for header sizing)
      are joined and `write_v3_index_header_meta` writes the `RKIX` directory, 64-byte header, and
      Meta TLV (including `split_tree_hash` via `compute_layout_hash_and_skew`) with `sync_data`,
      then commits atomically.
  - **Slab external executor (`run_slab_external_pass`)**: used for all other budgets (`< 3 GiB`),
    `format_version = 2`, stdout (`-`), or fused `BudgetFallback` runs. Pass 1 uses per-worker
    fixed-capacity slab block pools (`BLOCK_KEYS = 16384` slots per block, `max_worker_blocks`
    blocks per worker slot sized from baseline `RssAnon` to plateau near `0.85 * budget`). When a
    worker's pool fills (`free_ids` empty), its blocks spill grouped by coarse bin to private
    `raw_spill_<slot>.bin` files with exact `(byte_offset, key_count)` manifest extents and block ids
    recycled via `clear()` (retaining `Vec` capacity and pages). Runs that spill flush remaining RAM
    blocks at Pass-1 end so Pass 2 reads uniformly; runs that never fill pools never create spill
    files (`spill_bytes == 0`). Pass 2 runs `process_slab_coarse_bin` per coarse bin with shared
    `BinDedupSink` encoding and the same bounded-fan-in sub-run merge fallback; v3 assembly stages groups and writes
    them at exact group offsets with `pos_write_all` followed by `write_v3_index_header_meta` (or
    `write_non_fast_v3_groups` on non-fast paths).
- Leaf construction within each coarse bin (coarse bins processed in ascending `g` order, identical
  in both executors via `BinDedupSink`):
  - Walk sorted unique unfiltered keys `ukeys` of the coarse bin and slice consecutive chunks of size
    `S_max = 32,768` (final tail chunk has `1..=S_max` keys); `interval_lo`/`interval_hi` are the first
    and last key of each chunk. Adjacent leaves are strictly disjoint and ordered (`prev.interval_hi <
    next.interval_lo` globally), `1 <= leaf_distinct <= S_max` for every leaf, `deep_cut_leaves = 0`,
    and `max_split_depth_for(n, s_max)` retains the exact integer `ceil(log2(n/s_max))` formula.
  - Because leaf chunks depend only on each coarse bin's sorted unique unfiltered key sequence and
    `S_max` (and `p_coarse` depends only on `k`), leaf boundaries are deterministic across budgets,
    `--threads`, input file permutations, and both executors.

### 10.4 Leaf statistics, byte identity, and budget metrics

- `leaf_distinct` is the pre-filter unique key count in a leaf (`1 <= leaf_distinct <= S_max` for every
  emitted leaf). `emitted_keys` is the count of leaf keys passing `-L`/`-U` (`CountFilter::passes`).
- `interval_lo` and `interval_hi` (both inclusive) have `prev.interval_hi < next.interval_lo` globally
  across all non-empty leaves (strictly disjoint, ascending intervals).
- `total_distinct = sum(leaf_distinct)` (pre-filter), `emitted_distinct` and `total_observations` are
  post-filter sums written to the output database; `total_distinct` matches `V3Header.total_distinct`
  when no filter is set and `emitted_distinct` always equals `V3Header.total_distinct`.
- `.rkdb` v3 file output is built with the same `V3Metadata` normalization (`min_count`, `max_count`,
  SHA-256 `input_digests` sorted by `(sha256, size)`). Each coarse bin's emitted pairs are encoded into
  512-key `bid`-bounded v3 blocks once (Pass 2) via `BinDedupSink`. Both external executors write the
  encoded groups in ascending coarse-bin order at exact prefix-sum offsets and write the global `RKIX`
  directory, 64-byte fixed header, and Meta TLV via `write_v3_index_header_meta` (same
  `compute_layout_hash_and_skew` and TLV encoding as `V3Writer`, with `sync_data` and atomic commit):
  the fused v3 executor streams ordered `GroupOut` buffers directly via sequential `write_all` into the
  atomic output stream, while the slab executor stages per-bin outputs and assembles them via
  `pos_write_all` at exact group offsets (non-fast paths use `write_non_fast_v3_groups`). Because the
  emitted `(key, count)` multiset and block/bucket boundaries depend only on `(k, canonical,
  min_count, max_count)`, output files are byte-identical across `countengine` vs `--engine bucket`,
  budgets (`--memory 64MiB` slab spilled vs `--memory 8GiB` fused), `--threads`, and input file
  permutations (verified by `rkdb_v3_memory_contract_tests` and `external_bucket_v3_tests` across k
  including k=8 and k=33). For `format_version = 2` with `--memory`/`bucket`, output uses the same 42B
  header and 20B LE records as sorted v2 (counts `> u32::MAX` fail with overflow `rc = 5`).
- Budget metrics in `ExternalMemoryReport` (`--memory-report <path>` JSON, library return, and
  `RUSTKMER_MEMORY_JSON=...` stderr summary line):
  - `budget_bytes`: parsed budget bytes.
  - `estimated_peak_bytes`: `sampled_peak` is the maximum process `RssAnon` sampled from
    `/proc/self/status` at Pass-1 wave/round boundaries and during Pass 2. On non-Linux (where
    `read_rss_anon_bytes()` returns `None`), `sample_anon` falls back to `base_model_anon` plus the sum
    of `Vec` capacity bytes of resident bin buffers. On runs that spilled (`spill_bytes > 0`), the
    reported value is `max(sampled_peak, budget*8/10 + budget/200 + 1)` (integer arithmetic, a strict
    `> 0.8 * budget` floor where sampled peak is normally dominant); on runs that never spilled
    (`spill_bytes == 0`) it is `min(sampled_peak, budget*8/10)`. This makes `spill_bytes > 0 iff
    estimated_peak_bytes > 0.8 * budget` hold exactly while keeping `estimated_peak_bytes` within
    ±10% of measured peak cgroup `anon` on Linux.
  - `spill_bytes`: total actual raw-key bytes written to temporary Pass-1 overflow spill files on
    disk (`bfv2_spill_<w>.bin` in the fused v3 executor; `raw_spill_<slot>.bin` in the slab executor);
    `0` iff Pass 1 wrote no overflow spill files. Fused Pass-1 overflow spill triggers at Pass-1 end
    when peak sampled `RssAnon > 0.8 * budget` (spilling the largest per-worker coarse-bin sets toward
    `0.85 * budget`); slab overflow spill triggers on physical block-pool exhaustion (`free_ids` empty
    while a worker's `slab` reaches `max_worker_blocks`, with `max_worker_blocks` sized from baseline
    `RssAnon` to plateau near `0.85 * budget`), and already-spilled slab runs flush remaining RAM blocks
    at Pass-1 end. Pass-2 staging files (`stage_all.bin` / `stage_*.bin`) and bounded sub-run merge
    intermediates (`bfv2_sub_*.bin`) are temporary assembly/merge artifacts, not Pass-1 overflow spill.
  - Minimum accepted CLI/executor budget is `4 MiB` (4,194,304 bytes); smaller non-zero parsed budgets
    return usage exit code `2`. `empty_leaf_buckets` counts empty initial prefix intervals
    (`B_init - non_empty_initial_buckets`); all leaves of non-empty initial intervals have `leaf_distinct >= 1`.

- Temporary workspace: unique directory `rustkmer-budget-<pid>-<counter>` under `RUSTKMER_TMPDIR` or
  `TMPDIR` (or system temp dir), guarded by an RAII guard that removes only its own directory on drop.
  Initial disk-space check uses `statvfs` on Unix to fail early before exhausting a nearly-full
  filesystem. File I/O uses pure Rust `std::fs::File` plus the allowlisted `libc` calls
  (`sysconf`/`malloc_trim`/`statvfs`) with `// SAFETY:` comments — no C/C++ compilation, no new crates,
  and no `posix_fadvise` requirement (works identically on Linux, macOS, and Windows CI targets).

## 11. Phase 20d: build parameters, provenance-first `lineage-audit`, and audit-gate dual track

### 11.1 `TAG_BUILD_PARAMS` (`0x0019`) and `producer` semantics

- Phase 20d writers emit `TAG_BUILD_PARAMS` (`0x0019`) in `RKMT` containing canonical compact JSON
  (`serde_json` of a `BTreeMap<String, Value>`, so keys are lexicographically sorted and no spaces appear)
  with **exact** keys:
  `{"canonical":<bool>,"compress":<string>,"format_version":3,"kmer_size":<u16>,"max_count":<u64|null>,"min_count":<u64|null>,"producer":<string>,"strand":<string>}`.
- Only **content-determining** parameters are included. Execution knobs (`--threads`, `--memory`,
  `--engine`, file paths, wall time) are deliberately excluded so cross-thread, cross-budget,
  and cross-engine `.rkdb` v3 outputs remain byte-identical.
- `producer` is a deterministic field on `V3Metadata` (serialized inside `TAG_BUILD_PARAMS`):
  - `"count"` (default of `V3Metadata::new`): raw sequence counting (`count` in-memory `countengine`
    and `count --engine bucket` external path). `TAG_INPUT_DIGESTS` entries are `(size, SHA-256)` of
    **raw input sequence files** (identical hash basis to `fastq-stats` `input_file_sha256`).
  - `"merge"` (`merge --format-version 3`): `TAG_INPUT_DIGESTS` entries hash the input **database** files,
    not FASTQs.
  - `"convert"` (`convert` v2/text → v3 or v2/text → gzip archive inner v3): `TAG_INPUT_DIGESTS` hashes the
    input `.rkdb`/text file. Uncompressed `convert` v3 → v3 preserves the source `V3Metadata` verbatim
    (including `producer` and `TAG_BUILD_PARAMS`), keeping byte-identical fixed points.
- On decode, `TAG_BUILD_PARAMS` is **optional** (absent in Phase 20a–20c files → `producer` decodes as `""`).
  When present, its JSON must parse as an object and equal the expected object derived from header
  `kmer_size`/`canonical` and metadata `strand`/`compress_param`/`min_count`/`max_count`/`producer` —
  any disagreement is rejected as invalid input (exit code `4`). Because it is regenerated from those
  same fields, `convert` v3 → v3 remains byte-identical.
- `info` exposes `producer` and `build_params` (JSON object in `--format json`, `producer` line in text).

### 11.2 `lineage-audit` embedded SHA-256 priority and sampling fallback

`lineage-audit` adds a top-level `provenance` object to its report JSON (`checks` object shape unchanged)
and computes identity as follows:

1. Candidate FASTQ SHA-256 values come from `fastq-stats` JSON: per-file `per_file[*].input_file_sha256`
   when present and non-empty, else top-level `input_file_sha256` (lowercase hex).
2. Embedded digests are **FASTQ-provenance eligible** iff database is v3 (`format_version == 3`) with
   `producer == "count"` and non-empty `input_digests`. `merge`/`convert`-produced (or untagged 20a–20c)
   v3 databases are **not** FASTQ-SHA256-eligible because their digests describe intermediate databases.
3. When eligible AND `fastq-stats` supplies SHA-256 values (`decision_source = "embedded_sha256"`,
   `checked = true`):
   - `sha256_match = true` iff every FASTQ SHA-256 value is among the database's embedded input digests
     (recognizes renamed/copied identical files). Identity passes iff the SHA-256 check matches AND any
     sampled-key check performed also passes.
   - `sha256_match = false` → `checks.content_sample_identity_matches = false`, report `status = "fail"`,
     CLI exits `rc=4` with an `Embedded SHA-256 provenance mismatch` diagnostic — **even if forged sample
     keys would pass sampling** (file-content swap detection beyond content-sampling power).
4. Otherwise (`decision_source = "sampling_fallback"`, `checked = false`, `sha256_match = null`) for v2
   databases, `merge`/`convert`/untagged v3 databases, or `fastq-stats` lacking `input_file_sha256`:
   `lineage-audit` uses the unchanged Phase 18 three-layer k-mer sampling check (rc=4 on A/B cross-sample
   content mismatch). `content_identity.indistinguishability_boundary` retains its explicit `"SAME genome"`
   cross-batch statement.

### 11.3 Audit-gate v2 track (`gate_bin_v2`) and native v3 track

- `scripts/audit_gate/run_gate.py` defaults to `--inject-format-version 2` (v2 track per plan §6.5-4).
  It writes POSIX `sh` `exec` wrappers named `gate_bin_v2` and `gate_bin_v2_dbg` and passes them as
  `--binary`, `--rk-release`, and `--rk-debug` to the two SHA-256-pinned upstream scripts.
  Wrapper behavior:
  - Subcommand `count` or `merge` whose arguments contain neither `--format-version` nor
    `--format-version=...` has `--format-version 2` appended before `exec`.
  - Explicit `--format-version <v>` / `--format-version=<v>` and all other subcommands are passed through
    unchanged via `exec` (preserving stdout, stderr, and exit code).
  - Before invoking upstream scripts, `run_gate.py` self-checks `gate_bin_v2` and `gate_bin_v2_dbg` through
    the wrappers (wrapper-pinned `count`/`merge` produce v2; explicit `--format-version 3` produces v3;
    non-`count`/`merge` exit codes and stdout are identical to direct invocation). Without the wrapper,
    the real binary defaults to v3 for `count`/`merge`.
  - Pass `--inject-format-version none` for pure passthrough (not the CI default).
- Because the pinned scripts run on the v2 track, `run_gate.py` also executes the native v3 invariant
  suite `tests/test_v3_contract.py` against the **real, unwrapped** release binary and the current PyO3
  extension inside the isolated venv. The gate only passes (`ok: true`, exit `0`) when:
  - upstream audit/ratchet/`P17` invariants pass (`expected 28/28` / `buggy 8/28` at `P17`), **and**
  - `tests/test_v3_contract.py` passes all tests with `0` skipped, `0` failures, `0` errors.
- Since the post-`1.0.0` storage update, default `count`/`merge` writes **v3** (`run_gate.py` keeps its
  explicit `--inject-format-version 2` wrapper for the frozen upstream scripts and runs the native v3
  invariant suite unwrapped on the default binary).

#### 11.3.1 Queryable block-compressed v3 (`codec = 2`, `CODEC_ZLIB_BLOCKS`)

Introduced for directly queryable compressed `.rkdb` storage (`--compress-blocks` on `count`/`merge`/`convert`):

- Header byte `10` (`codec`) is `2`; `V3Metadata.compress_param` is `"block-delta-zlib"` (and `TAG_BUILD_PARAMS.compress` matches).
  Meta section uses the standard data TLV (`RKMT`) and `RKIX` directory has the exact same 16-byte header, 48-byte bucket entries and `u32` relative block-offset subtable as `codec=0`.
- Bucketing and block partitioning are unchanged: keys are strictly ascending globally, blocks never cross `bucket_id` intervals, and every non-final block in a bucket holds `default_block_keys` records.
- Per-block physical layout (packed contiguously with no alignment padding; per-block byte span derived from adjacent `rel_offsets` or `b.byte_len`):
  - bytes `0`: `0x00` marker (distinguishes from plain `count_width` ∈ {1,2,4,8});
  - byte `1`: sub-format byte (`1` = zlib-compressed body; `2` = raw stored compact body used automatically when zlib does not shrink a block);
  - bytes `2..4`: `record_count: u16 LE` (`1..=default_block_keys`);
  - bytes `4..8`: `uncompressed_body_bytes: u32 LE` (exact length of the encoded logical body);
  - bytes `8..8+key_bytes`: **plain `first_key` in big-endian** (same byte offset `8` as plain v3 blocks, so block binary-search reads `first_key` without decompressing);
  - remaining bytes: zlib stream (sub-format `1`, pure-Rust `zlib-rs` via `flate2`) or the verbatim logical body (sub-format `2`).
- Logical body format (decompressed or raw): byte `0` is `count_width` (`1/2/4/8`), followed by `count[0]` in `count_width` LE bytes, then for `i = 1..record_count` an unsigned LEB128 varint `delta_key = key[i] - key[i-1]` (`>= 1`) and `count[i]` in `count_width` LE bytes. Decoded key count and byte length must match the header exactly; readers cap decompression to `uncompressed_body_bytes + 1` bytes to reject malformed bomb streams, and a small thread-safe multi-slot block cache avoids re-decompressing the same block on neighboring point queries.

### 11.4 Frozen v3 byte-identity golden

- `tests/fixtures/golden_v3_reference.rkdb` (marked `binary` in `.gitattributes`),
  `tests/fixtures/golden_v3_reference.hex` (`text eol=lf`), and
  `tests/fixtures/golden_v3_reference.sha256` (`text eol=lf`) pin one reference v3 database:
  `k=25` canonical, 600 keys across 3 buckets (`bid` 10, 5000, 16383) with block `count_width` values
  `{1, 2, 4, 8}` all exercised, and fixed metadata (`rustkmer_version="v3-golden"`,
  `git_commit="phase20d-golden"`, `producer="count"`, fixed synthetic input digests) so the bytes do not
  depend on Cargo package version or git commit.
- `tests/rkdb_v3_golden_tests.rs` asserts that the committed binary, hex dump, and SHA-256 all equal the
  freshly encoded bytes, and that all 600 keys/counts probe back exactly. Any encoder change that alters
  these bytes fails unless accompanied by a `format_version` bump and explicit golden regeneration.

## 12. In-memory v3 streaming writer and large compressed-input parallel parser (Phase 20 exit hard-gate hardening)

1. **In-memory `countengine` v3 writer (`k <= 32` dense tables)**: `output_v3_format` consumes
   `CountResult::into_dense_tables` directly into `write_sorted_dense_v3` (compact `(u64 keys, u16 counts)`
   runs, bounded-temp parallel sort, bucket-boundary-aligned parallel ranges encoded via the unchanged
   `V3Writer` block serializer and `pwrite`d into the atomic staging file), eliminating global
   `Vec<(u128, ...)>` materialization. Input SHA-256 digests (`input_digests`) are hashed on an overlapped
   background worker thread during the count phase for binary v3 file outputs (identical SHA-256 values
   and `V3Metadata` as before, so byte identity across engines and budgets is preserved). The
   `RUSTKMER_TIMING_JSON` payload for in-memory counting also reports `estimated_peak_bytes` (process
   peak RSS via `getrusage`).
2. **Large compressed / non-chunkable `CountEngine` inputs**: uncompressed plain FASTQ/FASTA above
   `MIN_PARALLEL_FILE_BYTES` continues to use the existing parallel `pread` chunk pipeline unchanged.
   Inputs falling back to `SequenceStream` (`gzip`/`bz2`/`xz`, multiline FASTQ) on `EngineMode::Parallel`
   with estimated uncompressed size `>= 16 MiB` (gzip single-member size estimated from trailer `ISIZE`
   only when `file_size <= ISIZE <= 64 * file_size` — trailing garbage after the last gzip member cannot
   place arbitrary bytes into a bogus multi-GiB ISIZE — else `4 * file_size`; per-partition pre-size
   capped at `64M` keys) now:
   - Pre-size worker partition tables via `CountBatch::Reserve` (same `PRE_SIZE_KEYS_PER_BYTE` heuristic
     as plain parallel chunks) to avoid repeated mid-stream hash-table resize storms.
   - Frame records on the main thread using the **unchanged `SequenceStream::next_into`** (identical
     multiline FASTQ/FASTA, CRLF, header validation, `N` handling and multi-member gzip semantics) into
     batches of `<= 2048` complete records (`(bytes, spans)` span-indexed batches) sent over a bounded
     `sync_channel` of depth `queue_cap = 2 * num_parse_threads` (`num_parse_threads = threads.clamp(2, 16)`).
   - Extract k-mers on `num_parse_threads` scoped parser threads running `for_each_window` per record
     with thread-local per-partition routing buffers flushed via `send_tracked` (same `InFlightLimiter`
     backpressure and worker `increment_dense_batch` / `LocalKmerCounts` overflow checks). Recycled batch
     buffers return over a bounded channel using **non-blocking `try_send`** only (drops buffers when full
     so dependency graph is acyclic and deadlock-free even when producer stops draining at EOF).
   - Error propagation closes `tx` (the producer `Sender`) **before** joining parser threads, ensuring
     parser threads blocked in `rx.recv()` observe channel disconnect on read errors (e.g. trailing
     garbage after a gzip member) rather than deadlocking. Verified by `tests/gz_parallel_parser_tests.rs`
     under both large uncompressed (>16 MiB) and small trailing-garbage fixtures.
   - Small inputs (`< 16 MiB` estimated uncompressed) retain the exact original sequential loop unchanged.
3. **Small-k directory sizing**: `prefix_bits_for_k(k) = min(2*k, 14, max(k, 2))` bounds initial bucket
   count for small `k` so a few thousand canonical keys are not spread across 16,384 48-byte directory
   entries (previously ~30 B/key at `k=8` vs JF ~6 B/key). At `k=8`, `p=8` (256 initial intervals), so
   directory and block-index overhead is tiny and v3 `B/key` is below JF's minimal-size `B/key` (~6.01
   B/key). `k=1` keeps `p=2` and all `k>=14` keep `p=14`; v3 64B header, 48B directory entry, 512-key
   block, and TLV byte layouts are unchanged.
