# largek — Native Large K-mer Support (k = 65..=256)

## Overview

Clean counting/query path for k-mers too wide for the right-aligned `u128`
representation used by the `.rkdb` v2/v3 containers (`k <= 64`). Keys are
`BigKmer` (`[u64; 8]`, 512 bits, right-aligned 2-bit packing, bit-identical to
`encode_kmer_bytes_u128` for `k <= 64`). Storage is the self-contained `RKDBK1`
binary container: a 24-byte header plus fixed-stride `(key, count)` records
sorted strictly ascending, memory-mappable and binary-searchable with a 12-bit
prefix lookup table. Counting runs a two-pass prefix-binned parallel algorithm
over `RollingBigKmerScanner` windows; merge supports default sum only. Depends
on `src/kmer` for the `k <= 64` parity contract (see `../kmer/EGM.md`) and on
`src/io`, `src/database`, `src/cli`, `src/hash` (other partitions) for streams,
headers, args, and filtering.

## Interface

- Crate re-exports: `execute_largek_count`, `merge_largek_databases`,
  `revcomp_bits`, `BigKNtCardSampler`, `BigKmer`, `BigKmerScanner`,
  `write_largek_db`, `LargeKReader`, `LARGEK_FORMAT_VERSION`,
  `LARGEK_HEADER_LEN`, `LARGEK_MAGIC` — [src/largek/mod.rs]
- `BIGKMER_LIMBS = 8` — [src/largek/kmer.rs:BIGKMER_LIMBS]
- `BigKmer(pub [u64; 8])`: `ZERO`, `from_dna`, `from_acgt_bytes`, `revcomp(k)`,
  `canonical_key(k)`, `to_dna_string(k)`, `to_be_bytes_compact(kb)`,
  `from_be_bytes_compact(bytes, k)`; `FromStr`, `Ord`/`PartialOrd` (most-
  significant limb first), `Hash`, `Debug` — [src/largek/kmer.rs:BigKmer]
- `revcomp_bits(limbs, k)`: table-free bitwise reverse complement, equal to
  `BigKmer::revcomp` — [src/largek/kmer.rs:revcomp_bits]
- `RollingBigKmerScanner`: `new(k, canonical)`, `reset`, `push(byte)` —
  forward-limb-only rolling scanner — [src/largek/kmer.rs:RollingBigKmerScanner]
- `BigKmerScanner`: `new`, `reset`, `push`, `count_chunk(bytes, counts)` into
  `AHashMap<BigKmer, u64>` — [src/largek/kmer.rs:BigKmerScanner]
- `hash_big_kmer(key) -> u64` (mix64 over all 8 limbs); `BigKNtCardSampler`:
  `new(kmer_size, canonical, sample_bits, bucket_count)`,
  `sample_chunk(bytes) -> (windows, sampled, hit_buckets)` —
  [src/largek/kmer.rs:hash_big_kmer]
- Container constants: `LARGEK_MAGIC = b"RKDBK1\0\0"`, `LARGEK_HEADER_LEN = 24`,
  `LARGEK_FORMAT_VERSION = 1` — [src/largek/store.rs:LARGEK_MAGIC]
- `key_bytes_for_k(k) = ceil(2*k/8)`; `count_width_from_header(byte12)`
  (`0` legacy → 8; `1|2|4|8` literal); `count_width_for_max(max_count)` —
  [src/largek/store.rs:key_bytes_for_k]
- Writers: `write_largek_db(path, k, canonical, records, policy)`;
  `write_largek_db_bodies(path, k, canonical, count_bytes, record_count,
  bodies, policy)` — [src/largek/store.rs:write_largek_db]
- `LargeKReader`: `open`, `k`, `canonical`, `record_count`, `count_bytes`,
  `file_size`, `info_header` (synthesized `DatabaseHeader`), `query_key`
  (binary search), `for_each` (validated stream), `to_sorted_pairs` —
  [src/largek/store.rs:LargeKReader]
- Counting: `count_largek_paths(paths, k, canonical, threads, filter)` →
  sorted unique `(BigKmer, u64)` records — [src/largek/count.rs:count_largek_paths]
- CLI entry points: `execute_largek_count(args: &Args)` (`count -k 65..256`),
  `merge_largek_databases(args: &MergeArgs)` —
  [src/largek/count.rs:execute_largek_count]

## Invariants

- `BigKmer` is right-aligned: limb 0 holds the lowest 64 bits, the lowest 2
  bits are the last nucleotide; `A=0, C=1, G=2, T=3` —
  [src/largek/kmer.rs:BigKmer]
- `from_acgt_bytes` accepts only length `1..=256` and only `ACGT`/`acgt`
  bytes; anything else is `ProcessingError::invalid_input` —
  [src/largek/kmer.rs:BigKmer::from_acgt_bytes]
- `Ord` compares limbs from most significant to least, so key ordering matches
  the big-endian compact byte ordering used on disk —
  [src/largek/kmer.rs:BigKmer::cmp]
- `to_be_bytes_compact` requires `kb` in `1..=64`; `from_be_bytes_compact`
  requires exactly `ceil(2*k/8)` bytes and zeroes unused high bits of the first
  byte — [src/largek/kmer.rs:BigKmer::from_be_bytes_compact]
- Both scanners reset the rolling window on any non-ACGT byte (including `N`
  and IUPAC codes); a window is emitted only after `k` consecutive valid bases;
  `count_chunk` increments with `checked_add` and fails loud on `u64` overflow —
  [src/largek/kmer.rs:BigKmerScanner::count_chunk]
- RKDBK1 header layout (24 bytes): magic `[0..8]`, `k` u16 LE `[8..10]`,
  canonical u8 `[10]`, flags u8 `[11]` (bit 0 = sorted ascending), `count_width`
  at byte `[12]`, reserved `[13..16]`, `record_count` u64 LE `[16..24]` —
  [src/largek/store.rs:largek_header]
- Body records are fixed-stride (`kb + count_width`), strictly ascending by
  key with no duplicates and all counts `>= 1`; keys are big-endian compact
  bytes of the low `2k` bits, counts little-endian —
  [src/largek/store.rs:write_largek_db]
- `write_largek_db` validates `k` in `1..=256` and rejects zero counts or
  non-ascending/duplicate keys before writing; `write_largek_db_bodies`
  rejects `count_bytes` outside `{1, 2, 4, 8}` —
  [src/largek/store.rs:write_largek_db_bodies]
- `LargeKReader::open` validates magic, `k` range, canonical flag in `{0, 1}`,
  count-width byte, and exact file length `24 + record_count * stride`
  (checked arithmetic); `for_each` re-validates positive counts and strict
  ascending order at read time — [src/largek/store.rs:LargeKReader::open]
- `count_binned_buckets`: concatenating the per-bucket sorted runs in bucket
  index order yields globally sorted unique records with no duplicates;
  counts are exact run lengths filtered by `CountFilter::passes` —
  [src/largek/count.rs:count_binned_buckets]
- `execute_largek_count` rejects: `k <= 64`, `-o -` (stdout), `--engine
  compact`/`bucket`, `--memory`, `--format-version 2`, `--compress-blocks`,
  `--no-sort`, non-binary `--format`, `--memory-report`; output is always the
  sorted native RKDBK1 container — [src/largek/count.rs:execute_largek_count]
- `merge_largek_databases` requires `>= 2` inputs, all detected as
  `DatabaseFileKind::LargeK`, identical `k` and `canonical` across inputs;
  only default sum merge is allowed (no set algebra, `--labels`, `--labels-out`,
  `--param`, `--clamp-min`, `--compress-blocks`, `--format-version`); `--check-compatibility`
  returns early after printing compatibility without writing output; merged counts use
  `checked_add` — [src/largek/count.rs:merge_largek_databases]
- Prefix-bit choice keeps `>= 1000` estimated windows per bucket, shrinking
  from `DEFAULT_PREFIX_BITS = 14` down to a floor of 10 —
  [src/largek/count.rs:choose_prefix_bits]

## Side Effects

- `write_largek_db` / `write_largek_db_bodies` write through `AtomicFileWriter`
  (staging file + atomic commit) honoring `OverwritePolicy`, with
  `LARGE_BUFFER_CAPACITY` buffering — [src/largek/store.rs:write_largek_db_bodies]
- `LargeKReader::open` memory-maps the database file read-only (`unsafe`
  `MmapOptions::map`) and, when `key_bytes >= 2` and the container is non-empty, builds a
  4097-slot prefix LUT (`PREFIX_LUT_SIZE + 1`) by binary search (otherwise full-range binary search) —
  [src/largek/store.rs:LargeKReader::open]
- `execute_largek_count` discovers/expands inputs (directory walk or
  `expand_inputs`, which may hold a stdin `TempDir` guard), stats input files,
  spawns one scoped producer thread plus `threads.clamp(1, 256)` scoped
  workers and rayon tasks for scatter/sort/encode, writes the RKDBK1 output
  with `OverwritePolicy::AllowOverwrite`, and prints a summary to stderr
  unless quiet (`--verbose` overrides `--quiet`) — [src/largek/count.rs:execute_largek_count]
- `merge_largek_databases` loads every input fully into memory via
  `to_sorted_pairs`, k-way merges with a `BinaryHeap`, writes the output
  (`NoClobber` when `--no-clobber`), and prints a summary to stderr unless
  quiet — [src/largek/count.rs:merge_largek_databases]
- `count_binned_buckets` reads sequence files through `SequenceStream`
  (compression-aware) on a dedicated producer thread, separating records with
  `N` bytes in 4 MiB batches — [src/largek/count.rs:count_binned_buckets]

## Verification

- Run: `cargo test --offline --locked`