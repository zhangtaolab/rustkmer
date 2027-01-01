# Output Formats (`src/output`)

## Overview
Writer-based serializers for k-mer counting results: a compact `RSK1` binary
container, a human-readable TAB-separated text format, a streaming JSON format,
and a summary renderer. All functions take a caller-supplied `impl Write` and
`(u64 kmer, u32 count)` pairs plus `CounterStats` metadata; they own no files,
paths, or buffering policy. Distinct from the RKDB v2/v3 database containers in
`src/database` — this is the legacy/simple result-output layer.

## Interface
- `mod.rs` declares `pub mod binary; pub mod text;` (no re-exports) [src/output/mod.rs:pub mod].
- Binary (`binary.rs`):
  - `BinaryHeader { magic: [u8; 4], version: u32, kmer_length: u32, unique_kmers: u64, total_kmers: u64, canonical_mode: u8, reserved: [u8; 7] }` with `new(stats: &CounterStats)`, `to_bytes() -> Vec<u8>`, `from_bytes(&[u8]) -> ProcessingResult<Self>` [src/output/binary.rs:BinaryHeader] [src/output/binary.rs:BinaryHeader::new] [src/output/binary.rs:BinaryHeader::to_bytes] [src/output/binary.rs:BinaryHeader::from_bytes].
  - `write_binary_format<W: Write>(writer, kmer_counts: &[(u64, u32)], stats: &CounterStats) -> ProcessingResult<()>` [src/output/binary.rs:write_binary_format].
  - `calculate_file_size(num_kmers: usize) -> usize` [src/output/binary.rs:calculate_file_size].
- Text/JSON (`text.rs`):
  - `write_text_format<W: Write>(writer, kmer_counts: &[(u64, u32)], kmer_length: usize, include_header: bool) -> ProcessingResult<()>` [src/output/text.rs:write_text_format].
  - `write_json_format<W: Write>(writer, kmer_counts: &[(u64, u32)], kmer_length: usize, stats: &CounterStats) -> ProcessingResult<()>` [src/output/text.rs:write_json_format].
  - `write_summary<W: Write>(writer, stats: &CounterStats) -> ProcessingResult<()>` [src/output/text.rs:write_summary].

## Invariants
- Binary layout is frozen: magic `RSK1`, version 1, 36-byte little-endian header (4 magic + 4 version + 4 kmer_length + 8 unique + 8 total + 1 canonical + 7 reserved), then one 12-byte record per k-mer (u64 LE key + u32 LE count); `calculate_file_size(n) == 36 + 12*n` [src/output/binary.rs:BinaryHeader::new] [src/output/binary.rs:BinaryHeader::to_bytes] [src/output/binary.rs:write_binary_format] [src/output/binary.rs:calculate_file_size].
- `from_bytes` rejects inputs shorter than 36 bytes, wrong magic, or any version other than 1; `new()` zero-fills the reserved bytes [src/output/binary.rs:BinaryHeader::from_bytes] [src/output/binary.rs:BinaryHeader::new].
- Text rows are `sequence<TAB>count`, sequences decoded via `crate::kmer::encoding::decode_kmer`; the optional header is exactly four `#` comment lines starting `# rustkmer text format v1` [src/output/text.rs:write_text_format].
- JSON output is hand-streamed (no serde): object with `"format": "rustkmer-json"`, `"version": 1`, metadata from `CounterStats`, and a `kmers` array of `{"sequence", "count"}` objects; commas are emitted between elements only (last-element special case) [src/output/text.rs:write_json_format].
- `write_summary` prints the average count per k-mer only when `total_kmers > 0` (avoids division on empty results) [src/output/text.rs:write_summary].
- Input pairs are written in the caller's order; these writers never sort, filter, or deduplicate [src/output/binary.rs:write_binary_format] [src/output/text.rs:write_text_format].

## Side Effects
- Writes only to the caller-provided writer (file, stdout, or in-memory buffer); every I/O failure is wrapped with `ProcessingError::with_context` and returned, never panics on write errors [src/output/binary.rs:write_binary_format] [src/output/text.rs:write_text_format] [src/output/text.rs:write_json_format] [src/output/text.rs:write_summary].
- No disk access, environment reads, locks, or global state of its own; `to_bytes`/`calculate_file_size` are pure allocations/computation [src/output/binary.rs:BinaryHeader::to_bytes] [src/output/binary.rs:calculate_file_size].

## Verification
- Run: `cargo test --offline --locked`
