# Core Database Persistence

## Overview
Hybrid on-disk format for k-mer count databases produced by `KmerCounter`: a directory holding JSON metadata (`metadata.json`), binary k-mer data (`data.rkdb`, or gzip-compressed `data.rkdb.gz`), and an optional SHA256 manifest (`checksums.txt`). Provides save/load/merge/validate operations over `HashMap<String, u64>` count maps. Metadata creation and validation are delegated to the parent module (`src/core/metadata.rs`).

## Interface
- `PersistenceError` — error enum: `IoError`, `SerializationError`, `MetadataError`, `InvalidFormat`, `VersionMismatch`, `ChecksumError`, `KmerSizeMismatch`, `CanonicalMismatch` [src/core/database/persistence.rs:PersistenceError]
- `PersistenceConfig` — public fields `compression_enabled: bool`, `compression_level: u8`, `checksum_enabled: bool`, `buffer_size: usize`; `Default` = compression on, level 6, checksums on, buffer 8192 [src/core/database/persistence.rs:PersistenceConfig]
- `save_kmer_database(kmer_counts, database_path, kmer_size, canonical, source_files, config) -> Result<(), PersistenceError>` — writes the full database directory [src/core/database/persistence.rs:save_kmer_database]
- `load_kmer_database(database_path, config) -> Result<(HashMap<String, u64>, DatabaseMetadata), PersistenceError>` — loads metadata + counts [src/core/database/persistence.rs:load_kmer_database]
- `validate_checksums(database_path) -> Result<bool, PersistenceError>` — verifies `checksums.txt` against file contents [src/core/database/persistence.rs:validate_checksums]
- `merge_databases(db1_path, db2_path, output_path, config) -> Result<DatabaseMetadata, PersistenceError>` — sums counts of two compatible databases into a new directory [src/core/database/persistence.rs:merge_databases]
- Re-exports of all five public symbols plus `PersistenceConfig`/`PersistenceError` [src/core/database/mod.rs:pub use persistence]

Binary record layout (little-endian, via `byteorder`): header `u64` record count + `u32` k-mer size, then per record `u32` k-mer byte length, raw UTF-8 k-mer bytes, `u64` count [src/core/database/persistence.rs:save_kmer_data_uncompressed, load_kmer_data_from_reader]. K-mers are encoded as plain string bytes, not 2-bit packed [src/core/database/persistence.rs:encode_kmer_to_bytes].

## Invariants
- Load rejects a database whose loaded record count differs from `metadata.unique_kmers` (`InvalidFormat`) [src/core/database/persistence.rs:load_kmer_database].
- Merge requires identical `kmer_size` (`KmerSizeMismatch`) and identical `canonical` flag (`CanonicalMismatch`) across both inputs; merged counts are summed per k-mer and source-file lists concatenated [src/core/database/persistence.rs:merge_databases].
- The binary header's k-mer-size field is a hardcoded placeholder `21`, not the actual `kmer_size` argument (marked "should be parameterized" in code); readers ignore it (`_kmer_size`) [src/core/database/persistence.rs:save_kmer_data_compressed, save_kmer_data_uncompressed, load_kmer_data_from_reader].
- `load_kmer_database` prefers `data.rkdb.gz` when compression is enabled and the file exists, else falls back to `data.rkdb`; decoding is chosen by the `.gz` extension [src/core/database/persistence.rs:load_kmer_database].
- `checksums.txt` lines are `"<sha256-hex>  <filename>"`; parsing splits on spaces (`splitn(3, ' ')`) and treats field 1 as filename, field 0 as checksum [src/core/database/persistence.rs:save_checksums, validate_checksums].
- `validate_checksums` returns `Ok(true)` when `checksums.txt` is absent; a missing listed file or hash mismatch yields `ChecksumError` [src/core/database/persistence.rs:validate_checksums].
- In `save_kmer_database`, checksums are generated before `save_metadata` writes `metadata.json`, and `generate_checksums` skips nonexistent paths — so a first save's manifest covers only the data file [src/core/database/persistence.rs:save_kmer_database, generate_checksums].
- Metadata statistics are recomputed on save/merge: `total_kmers` = sum of counts, `unique_kmers` = map length [src/core/database/persistence.rs:save_kmer_database, merge_databases].

## Side Effects
- Creates the database directory (`fs::create_dir_all`) and writes `data.rkdb`/`data.rkdb.gz`, `checksums.txt`, and `metadata.json` [src/core/database/persistence.rs:save_kmer_database].
- Reads database files from disk; gzip compression/decompression via `flate2` (`GzEncoder`/`GzDecoder`) [src/core/database/persistence.rs:save_kmer_data_compressed, load_kmer_data_compressed].
- SHA256 hashing of file contents via `sha2` [src/core/database/persistence.rs:generate_checksums].
- Calls into `crate::core::metadata::{create_metadata, load_metadata, save_metadata, validate_metadata}` for the JSON sidecar [src/core/database/persistence.rs:use crate::core::metadata].
- No network access, locks, or global state; all functions are synchronous and take paths explicitly.

## Verification
- Run: `cargo test --offline --locked`