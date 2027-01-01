# IO — Genomic Input, Compression, and File Utilities

## Overview

`src/io` is rustkmer's input/output layer: a unified compression-aware
`SequenceStream` reader (FASTA/FASTQ/SAM/BAM), format-specific processors and
validators (FASTA, FASTQ, BAM), magic-byte compression sniffing with
transparent multi-member decompression (gzip, bzip2, xz, zstd), input
token/list expansion with stdin spooling, directory discovery of sequence
files, atomic staged file writing, memory-mapped reads, and system
memory/disk probing. All modules are declared public in
[src/io/mod.rs:pub mod]. Error types come from `crate::error`
(`ProcessingError`, `ProcessingResult`, `KmerError`); the disk precheck in
`src/hash`'s bucketed sort consumes `aggregate_free_disk_bytes` from this
package (see `src/hash/EGM.md`).

## Interface

### Unified sequence streaming (`sequence_stream.rs`)
- [src/io/sequence_stream.rs:SequenceStream] Streaming FASTA/FASTQ/SAM/BAM reader over compression-aware buffered bytes.
- [src/io/sequence_stream.rs:SequenceStream::open] Sniffs compression and format; default hint Fasta for empty files.
- [src/io/sequence_stream.rs:SequenceStream::open_with_hint] Open with a format hint used only for empty input.
- [src/io/sequence_stream.rs:SequenceStream::from_reader] / [src/io/sequence_stream.rs:SequenceStream::from_reader_with_hint] Wrap an already-decompressed `Box<dyn BufRead>` with Fasta / caller hint.
- [src/io/sequence_stream.rs:SequenceStream::next_into] Reads the next record reusing caller buffers; `Ok(false)` at clean EOF.
- [src/io/sequence_stream.rs:SequenceStream::next_record] Owned-record convenience wrapper.
- [src/io/sequence_stream.rs:SequenceStream::format] Sniffed `SequenceFormat` (BAM/SAM streams report `Fastq`).
- [src/io/sequence_stream.rs:SequenceStream::compression_type] Detected compression wrapper (BAM streams report `Gzip`).
- [src/io/sequence_stream.rs:SequenceFormat] `pub enum {Fasta, Fastq}` (Debug/Clone/Copy/PartialEq/Eq).
- [src/io/sequence_stream.rs:SequenceRecord] Owned record with crate-private `id`/`desc`/`seq`/`qual`/`is_fastq` fields; `new_fasta`, `new_fastq`, `id()`, `desc()`, `seq()`, `qual()`, `is_empty()`, `check()`.
- [src/io/sequence_stream.rs:is_bam_or_sam_path] True on `.bam`/`.sam` extension (case-insensitive) or BGZF "BC" extra-field magic.

### Compression sniffing and FASTQ (`fastq.rs`)
- [src/io/fastq.rs:CompressionType] `pub enum {None, Gzip, Bzip2, Xz, Zstd}`; `from_path` by extension (gz/bz2/xz/zst|zstd, case-insensitive, default None), `name()`.
- [src/io/fastq.rs:CompressedFileReader] Trait: `open_compressed(path) -> ProcessingResult<(Box<dyn io::BufRead>, CompressionType)>`.
- [src/io/fastq.rs:DefaultCompressedFileReader] Magic-byte sniffing + transparent multi-member decompression implementation.
- [src/io/fastq.rs:FastqProcessor] Per-file processor: `new`, `compression_type`, `is_compressed`, `process_file`, `process_file_with_progress`, `read_all`, `file_path`, `file_exists`, `file_size`, `filter_by_quality`.
- [src/io/fastq.rs:FastqRecord] Type alias = `SequenceRecord`.
- [src/io/fastq.rs:validate_fastq_file] Checks existence, FASTQ format, and up to 10 records.
- [src/io/fastq.rs:count_sequences] / [src/io/fastq.rs:total_sequence_length] / [src/io/fastq.rs:average_quality] Record count, summed sequence length, mean raw Phred+33 ASCII quality byte.

### FASTA (`fasta.rs`)
- [src/io/fasta.rs:FastaRecord] Type alias = `SequenceRecord`.
- [src/io/fasta.rs:FastaProcessor] `new` (lossy path string), `process_file` (per-record `FnMut`), `read_all`, `file_path`, `file_exists`, `file_size`.
- [src/io/fasta.rs:validate_fasta_file] Existence + FASTA format + valid records check.
- [src/io/fasta.rs:count_sequences] / [src/io/fasta.rs:total_sequence_length] FASTA record count / summed sequence length (compressed inputs supported via `SequenceStream`).

### BAM (`bam.rs`)
- [src/io/bam.rs:BamReader] Reader over a decompressed BAM byte stream: `open(path)`, `from_decompressed_reader(Box<dyn BufRead>)`, `header_text`, `n_ref`, `next_into(&mut Vec<u8>, &mut SequenceRecord) -> ProcessingResult<bool>`.
- [src/io/bam.rs:has_bgzf_bc_magic] Tests BGZF gzip header plus "BC" extra subfield.
- [src/io/bam.rs:complement_base] IUPAC DNA complement of an ASCII base.
- [src/io/bam.rs:reverse_complement_seq_inplace] In-place reverse complement.

### Zstandard (`zstd.rs`)
- [src/io/zstd.rs:MAX_ZSTD_WINDOW_SIZE] `pub const u64 = 64 MiB` decoder window cap.
- [src/io/zstd.rs:ZstdMultiFrameReader] Streaming decoder over concatenated and skippable zstd frames; `new(inner)`, `Read` impl decoding across frame boundaries.

### Input specifications (`input_specs.rs`)
- [src/io/input_specs.rs:InputExpansion] `{paths: Vec<PathBuf>, stdin_guard: Option<tempfile::TempDir>}` — expanded paths plus the temp dir keeping spooled stdin alive.
- [src/io/input_specs.rs:resolve_input_tokens] Pure resolution of `-i` tokens and `--file-list` paths to `(paths, stdin_requested)`; reads list files only.
- [src/io/input_specs.rs:expand_inputs] Resolves inputs and spools stdin bytes to an RAII temp file when `-` is requested.

### File discovery (`discovery.rs`)
- [src/io/discovery.rs:FileType] `pub enum {Fasta, Fastq}`; `from_extension` (fa/fasta/fna/ffn → Fasta, fq/fastq → Fastq), `extensions()`.
- [src/io/discovery.rs:FileInfo] `path`, `size`, `file_type`, `extension`, `is_compressed`; `from_entry(DirEntry)`, `display_name`.
- [src/io/discovery.rs:DiscoveryConfig] `recursive`, `max_depth`, `follow_symlinks`, `min_size`, `max_size`; Default: recursive, unlimited depth, no symlinks, no size bounds.
- [src/io/discovery.rs:FileDiscovery] `new(config)`, `discover(dir)` (path-sorted `Vec<FileInfo>`), `get_summary`.
- [src/io/discovery.rs:FileSummary] `total_files`, `total_size`, `file_counts: HashMap<FileType, usize>`, `compressed_count`.

### Atomic output (`atomic.rs`)
- [src/io/atomic.rs:OverwritePolicy] `pub enum {AllowOverwrite, NoClobber}`.
- [src/io/atomic.rs:LARGE_BUFFER_CAPACITY] `pub const` 16 MiB buffer for large database streaming writers.
- [src/io/atomic.rs:AtomicFileWriter] Buffered staging writer: `new` (64 KiB buffer), `with_capacity`, `duplicate_file_handle`, `commit`; `Write` impl forwards to the staged `BufWriter`; `Drop` removes the uncommitted temp file.

### Memory-mapped reads (`mmap.rs`)
- [src/io/mmap.rs:MemoryMappedFile] `memmap2::Mmap` wrapper: `open`, `as_slice`, `len`, `is_empty`, `lines`, `read_to_string`.
- [src/io/mmap.rs:read_file_to_string] mmap read with fallback to regular `File::read_to_string`.
- [src/io/mmap.rs:file_size] File length via `std::fs::metadata`.

### System info (`system_info.rs`)
- [src/io/system_info.rs:MemoryInfoBytes] Copy struct: `total_bytes`, `available_bytes`.
- [src/io/system_info.rs:memory_info_bytes] Current physical memory totals, or `None` if total is zero.
- [src/io/system_info.rs:aggregate_free_disk_bytes] Summed `available_space` across enumerated disks, or `None` if no disks.

## Invariants

### Format detection and record parsing
- [src/io/sequence_stream.rs:from_reader_inner] Format sniffed from the first non-blank line's first byte: `>` → Fasta, `@` → Fastq; any other byte → SAM when `is_sam_alignment_line` matches, else invalid_input "Unrecognized sequence format". The hint applies only when the input has zero non-blank lines; sniffed content always wins.
- [src/io/sequence_stream.rs:from_reader_inner] A `@` first line is SAM when it matches a SAM header line (`@`-first lines are never alignments), otherwise FASTQ; non-ASCII bytes in the first non-blank/header line → invalid_input.
- [src/io/sequence_stream.rs:is_sam_header_line] SAM headers restricted to `@HD\t`, `@SQ\t`, `@RG\t`, `@PG\t`, `@CO\t` or bare `@CO`.
- [src/io/sequence_stream.rs:is_sam_alignment_line] Alignment sniff: first byte not `>`/`@`, >= 11 tab fields, non-empty ASCII QNAME, FLAG parseable as u16, non-empty SEQ.
- [src/io/sequence_stream.rs:open_with_hint] `.bam` extension must open via `BamReader::open` or error; BGZF "BC" magic attempts BAM and silently falls back to text if that fails.
- [src/io/sequence_stream.rs:strip_crlf] Lines CRLF-normalized (trailing `\n` + optional `\r`, or lone trailing `\r`); [src/io/sequence_stream.rs:is_blank] all-whitespace lines ignored for headers/continuation/accumulation.
- [src/io/sequence_stream.rs:validate_printable_ascii] FASTA/FASTQ sequence lines and SAM SEQ must be ASCII with every byte in `0x21..=0x7e`.
- [src/io/sequence_stream.rs:next_into] Multi-line FASTA accumulates until a `>` header (kept pending) or EOF; FASTQ sequence accumulates until a `+` line (EOF first → truncated-record error); quality accumulates until `qual.len() >= seq.len()` (EOF first → error; bytes must be `0x21..=0x7e`); records without trailing newline accepted; record state reset each call; clean EOF only via `Ok(false)`.
- [src/io/sequence_stream.rs:parse_header] Header must start with the expected sigil; id = text before first ASCII whitespace; desc trimmed, no control chars (`<0x20` or `0x7f`), valid UTF-8.
- [src/io/sequence_stream.rs:next_sam_into] SAM records need >= 11 tab fields, valid u16 FLAG, non-empty ASCII QNAME; SEQ `*` skipped, empty SEQ error, SEQ uppercased; QUAL `*` synthesizes `b'I'` × seq.len(), else must match seq length with bytes `0x21..=0x7e`; [src/io/sequence_stream.rs:from_sam_reader] all non-header lines scanned for the first alignment must be ASCII.
- [src/io/sequence_stream.rs:SequenceRecord::check] FASTQ requires `qual.len() == seq.len()`; mismatch errors with both lengths.

### Compression sniffing and decoding
- [src/io/fastq.rs:DefaultCompressedFileReader] Magic sniffing on the buffered prefix consumes no bytes: `1f 8b` → Gzip, `BZh` → Bzip2, `FD 37 7A 58 5A 00` → Xz, `28 b5 2f fd` → Zstd, zstd skippable-frame magic (`0x50..=0x5F` + `2A 4D 18`) → Zstd; unknown magic falls back to extension so a non-gzip `.gz` fails loudly.
- [src/io/fastq.rs:DefaultCompressedFileReader] Decoders are multi-member: `MultiGzDecoder` (trailing non-gzip bytes surface as mid-stream errors), `MultiBzDecoder`, `XzReader(allow_multiple_streams=true)`, `ZstdMultiFrameReader` (rejects trailing garbage and truncation).
- [src/io/fastq.rs:FastqProcessor::new] Compression type derived solely from path extension.
- [src/io/zstd.rs:MAX_ZSTD_WINDOW_SIZE] Window capped at 64 MiB via `set_max_window_size` to reject memory-bomb headers.
- [src/io/zstd.rs:read] Empty output slice → `Ok(0)` without touching inner; skippable frames skipped by exactly `length` bytes (short read → UnexpectedEof "truncated zstd skippable frame payload"); other header/block errors → `io::Error InvalidData` (bad magic/trailing garbage surfaced, never silently stopped); after a frame with no buffered output, non-empty inner re-initializes the next frame, empty inner → clean EOF; > 65,536 blocks without output → InvalidData "zstd decoder made no output progress (corrupt stream)".

### FASTQ/FASTQ processing and validation
- [src/io/fastq.rs:FastqProcessor::process_file_with_progress] Stream format must equal `SequenceFormat::Fastq` else invalid_input; progress `total_size` is Some only for uncompressed input; processor/callback error aborts and is returned.
- [src/io/fastq.rs:FastqProcessor::filter_by_quality] Threshold compared against the RAW Phred+33 ASCII byte (e.g. 55 == Q20) via `all()` on `record.qual()`, not a decoded Phred score.
- [src/io/fastq.rs:validate_fastq_file] Missing path → error; format != Fastq → error; empty id/seq only `log::warn`; validation stops after 10 records; zero records → "No valid FASTQ records found in file".
- [src/io/fastq.rs:count_sequences] / [src/io/fastq.rs:total_sequence_length] / [src/io/fastq.rs:average_quality] Format != Fastq → invalid_input; `average_quality` errors when total_positions == 0, else returns total_quality/total_positions.
- [src/io/fasta.rs:FastaProcessor::process_file] Stream format must be Fasta else invalid_input; first callback error stops iteration and is returned (logged).
- [src/io/fasta.rs:validate_fasta_file] Errors on missing path, non-FASTA format, or zero valid records; stops after 10 records; empty IDs/sequences warn only.
- [src/io/fasta.rs:count_sequences] / [src/io/fasta.rs:total_sequence_length] Reject non-Fasta stream format.

### BAM framing and semantics
- [src/io/bam.rs:BamReader::from_decompressed_reader] First 4 bytes must equal `BAM_MAGIC` `b"BAM\x01"` (clean EOF or mismatch → invalid input); `open()` maps file-open failure to exit_code 4 INPUT_INVALID.
- [src/io/bam.rs:BamReader::from_decompressed_reader] Size caps: `l_text` in `0..=64 MiB` (`MAX_HEADER_TEXT_LEN`), `n_ref` in `0..=10_000_000`, per-ref `l_name` in `1..=16 MiB`; header text kept raw.
- [src/io/bam.rs:read_exact_or_eof] `Ok(false)` only when 0 bytes filled before EOF; `Ok(true)` when fully filled; partial fill → Err "Truncated BAM stream...".
- [src/io/bam.rs:BamReader::next_into] `block_size` must be >= `BAM_CORE_LEN` (32) and <= `MAX_BLOCK_SIZE` (64 MiB); negative `l_seq` rejected; computed `qual_end` must not exceed `block_size`.
- [src/io/bam.rs:BamReader::next_into] KMC-parity inclusion: records with `flag & 0x0900` (secondary/supplementary) or `l_seq == 0` skipped; unmapped (0x4), QC-fail (0x200), duplicate (0x400) kept when `l_seq > 0`.
- [src/io/bam.rs:BamReader::next_into] QNAME trimmed at first NUL, must be valid UTF-8; SEQ decoded from packed nibbles via `SEQ_NIBBLE_TABLE` `b"=ACMGRSVTWYHKDBN"` (even index high nibble, odd low), `=` emitted as `N`; all-0xFF QUAL → missing quality encoded as `b'I'` × l_seq, else each byte mapped to `33 + min(q, 93)`; reverse-strand reads (flag 0x0010) reverse-complemented in place with QUAL reversed; `rec.is_fastq = true`, `rec.desc = None`.
- [src/io/bam.rs:has_bgzf_bc_magic] Requires gzip magic `1f 8b`, CM == 8, FEXTRA set, xlen in `6..=65535`, well-formed extra-subfield walk, and subfield SI1='B', SI2='C', SLEN == 2; any open/read error or short read → false.
- [src/io/bam.rs:complement_base] A↔T, C↔G, M↔K, R↔Y, S→S, W→W, B↔V, D↔H, N→N; any other byte → `b'N'`; [src/io/bam.rs:reverse_complement_seq_inplace] pairwise complement swap, middle element complemented when odd length.

### Input expansion
- [src/io/input_specs.rs:resolve_input_tokens] `--file-list` entries expanded in argument order before `-i` tokens; stdin `-` allowed at most once across all tokens/lists (second → usage error); an `-i` token that is an existing regular file is always literal (commas/spaces/leading `@` protected); `@` with empty name → usage error, `@` naming a non-file → invalid_input (rc=4); empty token → usage error; comma-containing non-file tokens split on `,` with segments trimmed and empties dropped.
- [src/io/input_specs.rs:read_list_entries] Lines trimmed; empty lines and `#` comments skipped; relative entries resolve against the list file's parent (`.` if none); lines literal (no recursive `@` or comma splitting).
- [src/io/input_specs.rs:expand_inputs] Usage error when no paths result and stdin not requested; spooled stdin lands at `stdin_input.bin` inside a `rustkmer-stdin-` prefixed tempdir kept alive by the returned `stdin_guard`.

### Discovery, atomic writes, mmap, system info
- [src/io/discovery.rs:FileDiscovery::discover] Missing directory → FileNotFound; non-directory → InvalidArgument; skips non-files, hidden (leading `.`) files, unsupported/invalid entries; inclusive min/max size filters; results sorted by path.
- [src/io/discovery.rs:FileInfo::from_entry] Rejects non-file metadata, non-UTF8/invalid filenames, missing/unsupported extensions; double extension `.gz` (e.g. `.fa.gz`) → `is_compressed=true` using the pre-`.gz` extension; bare `.gz` errors; only `.gz` recognized (not `.bz2`/`.xz`).
- [src/io/atomic.rs:AtomicFileWriter::with_capacity] Destination parent (or `.`) must exist else invalid_input; NoClobber fails output_exists if destination exists at creation; temp named `.{base_name}.tmp.{pid}.{seq}` in the destination parent, `create_new(true)`, retried up to 128 times on AlreadyExists.
- [src/io/atomic.rs:AtomicFileWriter::commit] Flushes, `sync_data`, closes the OS handle before moving; NoClobber uses `hard_link(tmp, dest)` (atomic non-replacing) then removes tmp, mapping AlreadyExists → output_exists; AllowOverwrite renames (Windows: remove destination first).
- [src/io/atomic.rs:AtomicFileWriter::duplicate_file_handle] Caller must drop all returned/cloned handles before `commit()` (Windows rename constraint); writes after commit fail "writer already committed"; [src/io/atomic.rs:Drop] removes the uncommitted staging file, leaving any pre-existing destination untouched.
- [src/io/mmap.rs:read_file_to_string] UTF-8 errors propagated with path context; mmap open failure falls back to plain File read.
- [src/io/system_info.rs:memory_info_bytes] `None` rather than zero totals when reported total memory is 0; values in bytes; [src/io/system_info.rs:aggregate_free_disk_bytes] `None` when no filesystems enumerated so callers skip the precheck.

## Side Effects

- [src/io/fastq.rs:DefaultCompressedFileReader::open_compressed] Opens files (`File::open`), sniffs via `BufReader::fill_buf`, wraps in `MultiGzDecoder` / `MultiBzDecoder` / `XzReader` / `ZstdMultiFrameReader`.
- [src/io/fastq.rs:FastqProcessor] Streams via `SequenceStream::open_with_hint`; `log::error` on processor/progress errors; `file_exists`/`file_size` query the filesystem.
- [src/io/fastq.rs:validate_fastq_file] / [src/io/fastq.rs:count_sequences] / [src/io/fastq.rs:total_sequence_length] / [src/io/fastq.rs:average_quality] Open/decompress and read the whole file; validation emits `log::warn` for empty id/seq.
- [src/io/fasta.rs:FastaProcessor::process_file] File IO through `SequenceStream`; `log::error` on callback failure; validators/counters read the entire file; `file_exists`/`file_size` filesystem queries.
- [src/io/bam.rs:BamReader::open] Opens the path, wraps in `MultiGzDecoder` + 64 KiB/256 KiB BufReaders, streaming BGZF member-by-member with CRC32/ISIZE verification; `next_into` reuses caller scratch Vec; [src/io/bam.rs:has_bgzf_bc_magic] reads the 12-byte gzip header + XLEN extra bytes.
- [src/io/sequence_stream.rs:open_with_hint] Probes extension, calls `has_bgzf_bc_magic` and `BamReader::open`, opens via `DefaultCompressedFileReader`; `from_reader_inner` reads only the supplied reader.
- [src/io/input_specs.rs:read_list_entries] Opens and reads each list file line-by-line; [src/io/input_specs.rs:resolve_input_tokens] `Path::is_file` metadata queries; [src/io/input_specs.rs:expand_inputs] creates `rustkmer-stdin-` tempdir + spool file, locks process stdin and reads it in 1 MiB chunks.
- [src/io/discovery.rs:FileDiscovery::discover] WalkDir traversal + entry metadata reads; `log::info` summary of counts/types/size.
- [src/io/atomic.rs:AtomicFileWriter] Creates staging temp files (`create_new`), reads `std::process::id()`, bumps global `TMP_COUNTER` (`AtomicU64`, Relaxed); `commit` fsyncs (`sync_data`) and renames/hard-links/removes on disk; `Drop` deletes uncommitted temp files; `duplicate_file_handle` flushes and clones the OS handle.
- [src/io/mmap.rs:MemoryMappedFile::open] Opens the file and creates an OS memory mapping (unsafe `MmapOptions::map`); `read_file_to_string` may read via mmap or regular File; `file_size` metadata query.
- [src/io/system_info.rs:memory_info_bytes] Queries system memory via `sysinfo::System::new` + `refresh_memory`; [src/io/system_info.rs:aggregate_free_disk_bytes] enumerates filesystems via `Disks::new_with_refreshed_list`.
- [src/io/zstd.rs:ZstdMultiFrameReader::read] Reads only the wrapped `BufRead`; no global or OS state.

## Verification

- Run: `cargo test --offline --locked`
