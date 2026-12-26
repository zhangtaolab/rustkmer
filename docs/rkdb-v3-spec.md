# `.rkdb` v3 Binary Format Specification (Frozen in Phase 20a)

Status: **Frozen for Phase 20a–20d**. All integers on disk are explicitly encoded/decoded from byte
slices (`from_le_bytes` / `from_be_bytes`), never unaligned struct references. No `bincode`, no C/C++.

## 1. Versioning, defaults, and invariants

- Magic: 4 ASCII bytes `RKDB` (`52 4b 44 42`). `version: u16 LE = 3` at bytes `4..6`.
- Crate `0.6.x` CLI default for `count`/`merge` output remains **v2** (`--format-version 2` explicit equals
  default v2 byte-for-byte). `--format-version 3` selects v3. At the `1.0.0` release boundary the default
  switches to v3 per master plan §3.3.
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
| `6..8` | 2 | `kmer_size` | `u16 LE` (`1..=64` in Phase 20–23 pre-1.1; field u16 allows k≤128 in P23) |
| `8` | 1 | `flags` | bit0 `sorted` (=1 required), bit1 `canonical`, bits 2..7 reserved = 0 |
| `9` | 1 | `key_bytes` | `u8` = `ceil(2*kmer_size/8)` (k=31→8, k=32→8, k=33→9, k=64→16; must match exactly) |
| `10` | 1 | `codec` | `0` = `none` (uncompressed v3, mmap/point-queryable); `1` = `gzip` (archive wrapper) |
| `11` | 1 | `prefix_bits` | `min(14, 2*kmer_size)` — fixed format constant (not a user CLI knob) |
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
- **Point-query/mmap rejection**: opening a `codec != 0` archive with `V3FileReader` (or `query`/`dump`/`stats`
  direct binary readers) returns a controlled `INPUT_INVALID` (exit code `4`) error containing verbatim
  hint `run 'rustkmer convert --decompress'` — never silently treats compressed bytes as block data.
  `info` and `convert` read `codec=1` archives directly (header/meta, and gunzip for `convert`).
- Pure-Rust `gzip` (`flate2` with `zlib-rs`) is used instead of introducing new compression dependencies;
  `lz4`/`zstd-sys` are not needed and `zstd-sys` remains banned.

## 8. Phase split boundaries (20a–20b delivered vs 20c–20d remaining)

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
  uncompressed v3 (`lineage-audit` content/metadata layers on v3; provenance-first SHA-256 check remains 20d).
- **20c**: Pass-1 external bucket spilling (`--memory` budget), recursive median splits under `S_max=32,768`,
  LPT scheduling, `fallocate`/`pwrite`, cgroup budget proof and cross-`--memory` byte-identity at B scale.
- **20d**: `lineage-audit` preferring embedded input SHA-256 and switching CI `run_gate.py` to transparent
  `gate_bin_v2` wrapper (v2 script track) while native v3 invariant tests run alongside. Also switches default
  writer format to v3 at the `1.0.0` release boundary per §1.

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
