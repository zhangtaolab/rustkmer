# Database (`src/database`)

## Overview

`src/database` is the k-mer storage and querying subsystem of rustkmer. It defines the
native binary database formats and their readers/writers, adapters for external k-mer counter
formats, the unified query surface, and the database merge engines.

- **RKDB v2** (`format.rs`): 42-byte little-endian header (`RKDB` magic, version 2) followed by
  fixed 20-byte records (u128 LE key + u32 LE count); in-memory `RKDatabase` with binary/linear
  search and the merge entry points that route between in-memory, streaming, and prefix-cache
  strategies [src/database/format.rs:DatabaseHeader] [src/database/format.rs:RKDatabase].
- **RKDB V3** (`format_v3.rs`): 64-byte fixed header, `RKMT` TLV metadata section, bucketed data
  blocks, and an `RKIX` bucket directory with per-block relative offsets; codecs for uncompressed,
  whole-file gzip, and per-block delta+zlib storage; mmap point/range reads and parallel positional
  writes [src/database/format_v3.rs:V3Header] [src/database/format_v3.rs:V3FileReader].
- **External formats**: Jellyfish `.jf` (`jf_format.rs`, `external_index.rs`), KMC
  `.kmc_pre`/`.kmc_suf` (`kmc_format.rs`), KFF (`kff_format.rs`), and the headered text format
  (`text_reader.rs`); container kind is detected from magic bytes, never bare extensions
  [src/database/text_reader.rs:detect_database_file_kind].
- **Querying**: `DatabaseQuery` (v2), `DatabaseReader` (v2/v3 with preload/mmap/lazy load modes),
  `UnifiedQueryReader` (all formats incl. LargeK), `QueryService` (batch token validation and
  row formatting), and prefix/suffix/wildcard pattern queries
  [src/database/query.rs:UnifiedQueryReader] [src/database/reader.rs:DatabaseReader]
  [src/database/query_service.rs:QueryService].
- **Merging**: `RKDatabase::merge_databases*` route selection (`merge_config.rs`,
  `merge_error.rs`), headerless-chunk external sort (`streaming_merge.rs`), and 256-bucket
  prefix external sort (`prefix_cache_merge.rs`); temp artifacts are governed by
  `temp_lifecycle.rs` and memory admission by `format.rs` (`estimated_bytes_for_route` / `resolve_merge_route`); `memory.rs` provides monitoring/constraint utilities referenced only by tests
  [src/database/format.rs:merge_databases] [src/database/streaming_merge.rs:ExternalMerger]
  [src/database/prefix_cache_merge.rs:ExternalSortMerger].
- **Support**: fixed-stride sorted-slice probing (`probe.rs`), in-memory indexing/statistics
  helpers (`index.rs`, `stats.rs`), and cross-format pair/summary loading (`pairs_io.rs`)
  [src/database/probe.rs:probe_sorted_slice] [src/database/index.rs:DatabaseIndex]
  [src/database/stats.rs:DatabaseStatistics] [src/database/pairs_io.rs:read_db_pairs_u64].

K-mer encoding/canonicalization lives in `src/kmer` and atomic file replacement in `src/io`
(outside this directory; contracts reconciled at the repository root).

## Interface

### Module root (`mod.rs`)

- Declares public database modules external_index, format, format_v3, index, jf_format, kff_format, kmc_format. [src/database/mod.rs:external_index]
- Declares public modules memory, merge_config, merge_error, pairs_io, pattern, prefix_cache_merge, prefix_query, prefix_query_optimized. [src/database/mod.rs:memory]
- Declares public modules probe, query, query_service, reader, stats, streaming_merge, suffix_query, temp_lifecycle, text_reader. [src/database/mod.rs:probe]
- Re-exports DatabaseFormat, DatabaseHeader, DatabaseIndex, MergeConfig, MergeStats, MergeStrategy. [src/database/mod.rs:DatabaseFormat]
- Re-exports ExternalSortMerger, probe_sorted_slice, ProbeIndexStats (alias of probe::IndexStats), and KeyByteOrder. [src/database/mod.rs:probe_sorted_slice]
- Re-exports DatabaseQuery, UnifiedQueryReader, InvalidKeyPolicy, QueryFormat, QueryService, DatabaseReader, ReaderEntry, ReaderLoadMode, ReaderPrefixResult. [src/database/mod.rs:DatabaseQuery]
- Re-exports DatabaseStreamIterator, ExternalMerger, StreamingMergeIterator, TempFileManager, detect_database_file_kind, resolve_db_kind, DatabaseFileKind, DbFormatArg, TextDbReader. [src/database/mod.rs:DatabaseStreamIterator]

### RKDB v2 core (`format.rs`)

- pub const DATABASE_MAGIC: &[u8; 4] = b"RKDB" — magic bytes identifying rustkmer database files [src/database/format.rs:DATABASE_MAGIC]
- pub const DATABASE_VERSION: u16 = 2 — supported .rkdb format version [src/database/format.rs:DATABASE_VERSION]
- pub const RKDB_V2_RECORD_SIZE: u64 = 20 — canonical v2 record width (u128 LE key + u32 LE count) [src/database/format.rs:RKDB_V2_RECORD_SIZE]
- pub const fn record_size(_version: u16, _kmer_size: u8) -> u64 — always returns 20 for v2 regardless of k-mer size [src/database/format.rs:record_size]
- pub struct DatabaseHeader — serializable header metadata: magic, version, kmer_size, total_kmers, sorted [src/database/format.rs:DatabaseHeader]
- pub struct DatabaseHeader — also holds data_offset, index_offset, canonical, unique_kmers, file_size [src/database/format.rs:DatabaseHeader]
- impl Default for DatabaseHeader — defaults magic RKDB, version 2, zero counts/offsets/flags [src/database/format.rs:DatabaseHeader]
- DatabaseHeader::new(kmer_size, total_kmers, canonical) -> Self — data_offset=42, sorted=false [src/database/format.rs:DatabaseHeader::new]
- DatabaseHeader::new initializes unique_kmers=total_kmers [src/database/format.rs:DatabaseHeader::new]
- DatabaseHeader::write_to<W: Write>(&self, &mut W) -> IoResult<()> — writes the header [src/database/format.rs:DatabaseHeader::write_to]
- DatabaseHeader::write_to writes a 42-byte little-endian header including flag bits [src/database/format.rs:DatabaseHeader::write_to]
- DatabaseHeader::read_from<R: Read>(&mut R) -> IoResult<Self> — reads 42-byte header [src/database/format.rs:DatabaseHeader::read_from]
- DatabaseHeader::read_from checks magic and version==2 and decodes flags [src/database/format.rs:DatabaseHeader::read_from]
- DatabaseHeader::validate(&self) -> Result<(), String> — checks kmer_size 1..=127 and data_offset==42 [src/database/format.rs:DatabaseHeader::validate]
- DatabaseHeader::validate also checks index_offset validity [src/database/format.rs:DatabaseHeader::validate]
- pub struct KmerEntry { pub kmer: u128, pub count: u32 } — one packed k-mer and u32 count record [src/database/format.rs:KmerEntry]
- KmerEntry::new(kmer: u128, count: u32) -> Self — constructs a KmerEntry [src/database/format.rs:KmerEntry::new]
- KmerEntry::write_to<W: Write>(&self, &mut W) -> IoResult<()> — writes 16-byte LE u128 key [src/database/format.rs:KmerEntry::write_to]
- KmerEntry::write_to writes a 4-byte LE u32 count after the key [src/database/format.rs:KmerEntry::write_to]
- KmerEntry::read_from<R: Read>(&mut R) -> IoResult<Self> — reads 20-byte LE record [src/database/format.rs:KmerEntry::read_from]
- KmerEntry::read_from applies no endianness heuristic [src/database/format.rs:KmerEntry::read_from]
- pub enum DatabaseFormat { Standard, Indexed, Compressed } — database format variants [src/database/format.rs:DatabaseFormat]
- DatabaseFormat::extension(&self) -> &'static str — returns "rkdb" for Standard and Indexed [src/database/format.rs:DatabaseFormat::extension]
- DatabaseFormat::extension returns "rkdbz" for Compressed [src/database/format.rs:DatabaseFormat::extension]
- pub struct MergeSummary — merge output metadata: kmer_size (usize), total_kmers (record count), canonical, sorted [src/database/format.rs:MergeSummary]
- pub struct RKDatabase — in-memory database with pub header, pub entries: Vec<KmerEntry>, pub file_path: Option<PathBuf> [src/database/format.rs:RKDatabase]
- RKDatabase::new(header) -> Self — creates an empty-entries database with the given header [src/database/format.rs:RKDatabase::new]
- RKDatabase::header(&self) -> &DatabaseHeader — borrows the header [src/database/format.rs:RKDatabase::header]
- RKDatabase::from_file_path(path) -> ProcessingResult<Self> — validates header and file length [src/database/format.rs:RKDatabase::from_file_path]
- RKDatabase::from_file_path then loads all v2 records into RAM [src/database/format.rs:RKDatabase::from_file_path]
- RKDatabase::read_header_of(path) -> ProcessingResult<DatabaseHeader> — reads only the 42-byte header [src/database/format.rs:RKDatabase::read_header_of]
- RKDatabase::read_header_of enforces data_offset==42 [src/database/format.rs:RKDatabase::read_header_of]
- RKDatabase::from_file_path_mapped(path) -> ProcessingResult<Self> — loads v2 entries via mmap [src/database/format.rs:RKDatabase::from_file_path_mapped]
- RKDatabase::from_file_path_mapped uses read-only DatabaseReader and rejects version != 2 [src/database/format.rs:RKDatabase::from_file_path_mapped]
- RKDatabase::read_from<R: Read>(&mut R) -> ProcessingResult<Self> — reads header only [src/database/format.rs:RKDatabase::read_from]
- RKDatabase::read_from returns empty entries and no file_path [src/database/format.rs:RKDatabase::read_from]
- RKDatabase::write_to_file(&self, path) -> ProcessingResult<()> — atomic save [src/database/format.rs:RKDatabase::write_to_file]
- RKDatabase::write_to_file stages, fsyncs, and renames database to destination [src/database/format.rs:RKDatabase::write_to_file]
- RKDatabase::write_to<W: Write>(&self, &mut W) -> ProcessingResult<()> — writes header [src/database/format.rs:RKDatabase::write_to]
- RKDatabase::write_to then writes all KmerEntry records in vector order [src/database/format.rs:RKDatabase::write_to]
- RKDatabase::kmer_size(&self) -> usize — header k-mer size as usize [src/database/format.rs:RKDatabase::kmer_size]
- RKDatabase::size(&self) -> Option<u64> — always Some(header.total_kmers) (record count) [src/database/format.rs:RKDatabase::size]
- RKDatabase::query_kmer(&self, kmer: &str) -> Option<u64> — encodes k-mer to u128 and searches [src/database/format.rs:RKDatabase::query_kmer]
- RKDatabase::query_kmer uses binary search if header.sorted else linear search [src/database/format.rs:RKDatabase::query_kmer]
- RKDatabase::all_kmers(&self) -> ProcessingResult<Vec<(u128, u32)>> — copies all (kmer, count) pairs into a Vec [src/database/format.rs:RKDatabase::all_kmers]
- RKDatabase::from_kmer_pairs(pairs, kmer_size, canonical, sorted) — builds database [src/database/format.rs:RKDatabase::from_kmer_pairs]
- RKDatabase::from_kmer_pairs sorts entries by key when sorted=true [src/database/format.rs:RKDatabase::from_kmer_pairs]
- RKDatabase::from_sorted_kmer_pairs(pairs, kmer_size, canonical) — sets sorted=true [src/database/format.rs:RKDatabase::from_sorted_kmer_pairs]
- RKDatabase::from_sorted_kmer_pairs trusts caller-proven ascending order without sorting [src/database/format.rs:RKDatabase::from_sorted_kmer_pairs]
- RKDatabase::to_file_path(&self, path) -> ProcessingResult<()> — delegates to write_to_file for atomic save [src/database/format.rs:RKDatabase::to_file_path]
- RKDatabase::kmer_size_u8(&self) -> u8 — returns header.kmer_size [src/database/format.rs:RKDatabase::kmer_size_u8]
- RKDatabase::total_kmers(&self) -> u64 — returns header.total_kmers (record count, not sum of counts) [src/database/format.rs:RKDatabase::total_kmers]
- RKDatabase::is_canonical(&self) -> bool — returns header.canonical [src/database/format.rs:RKDatabase::is_canonical]
- RKDatabase::validate_compatibility(databases) -> ProcessingResult<(usize, bool)> [src/database/format.rs:RKDatabase::validate_compatibility]
- RKDatabase::validate_compatibility checks non-empty input and matching kmer_size/canonical [src/database/format.rs:RKDatabase::validate_compatibility]
- RKDatabase::validate_compatibility_verbose — runs compatibility validation [src/database/format.rs:RKDatabase::validate_compatibility_verbose]
- RKDatabase::validate_compatibility_verbose verbose adds log::info and error hints [src/database/format.rs:RKDatabase::validate_compatibility_verbose]
- RKDatabase::estimate_total_kmers(path) — header-only total_kmers estimate [src/database/format.rs:RKDatabase::estimate_total_kmers]
- RKDatabase::estimate_total_kmers falls back to (file_len-42)/20 when unreadable or zero [src/database/format.rs:RKDatabase::estimate_total_kmers]
- RKDatabase::estimated_bytes_for_route(route: MergeStrategy, total_kmers: u64) -> u64 [src/database/format.rs:RKDatabase::estimated_bytes_for_route]
- RKDatabase::estimated_bytes_for_route returns saturating admission byte estimate per route [src/database/format.rs:RKDatabase::estimated_bytes_for_route]
- pub RKDatabase::merge_databases_to_path(inputs, config, output_path) -> ProcessingResult<MergeSummary>: [src/database/format.rs:merge_databases_to_path]
- runs shared prologue/route selection and writes merged .rkdb output directly via the selected route [src/database/format.rs:merge_databases_to_path]
- pub RKDatabase::merge_databases(inputs, config) -> ProcessingResult<Self>: materializing merge returning an in-RAM RKDatabase; [src/database/format.rs:merge_databases]
- non-in-memory routes delegate through a temporary file [src/database/format.rs:merge_databases]

### RKDB V3 format (`format_v3.rs`)

- pub const V3_VERSION: u16 = 3; database format version [src/database/format_v3.rs:V3_VERSION]
- pub const FIXED_HEADER_SIZE: usize = 64; fixed v3 header byte size [src/database/format_v3.rs:FIXED_HEADER_SIZE]
- pub const DEFAULT_BLOCK_KEYS: u32 = 512; maximum/default keys per block [src/database/format_v3.rs:DEFAULT_BLOCK_KEYS]
- pub const PREFIX_BITS_DEFAULT: u8 = 14; default bucket prefix bit count [src/database/format_v3.rs:PREFIX_BITS_DEFAULT]
- pub const CODEC_NONE: u8 = 0; uncompressed block codec id [src/database/format_v3.rs:CODEC_NONE]
- pub const CODEC_GZIP: u8 = 1; whole-file gzip archive codec id [src/database/format_v3.rs:CODEC_GZIP]
- pub const CODEC_ZLIB_BLOCKS: u8 = 2; per-block delta+zlib compressed codec id [src/database/format_v3.rs:CODEC_ZLIB_BLOCKS]
- pub const BLOCK_ZLIB_COMPRESS_PARAM: &str = "block-delta-zlib"; compress_param marker for block-zlib [src/database/format_v3.rs:BLOCK_ZLIB_COMPRESS_PARAM]
- pub const V3_FLAG_SORTED: u8 = 1; header flag bit for globally sorted keys [src/database/format_v3.rs:V3_FLAG_SORTED]
- pub const V3_FLAG_CANONICAL: u8 = 2; header flag bit for canonical k-mers [src/database/format_v3.rs:V3_FLAG_CANONICAL]
- pub const V3_BLOCK_HEADER_SIZE: usize = 8; block header byte size (followed by first_key) [src/database/format_v3.rs:V3_BLOCK_HEADER_SIZE]
- pub const V3_DIR_HEADER_SIZE: usize = 16; RKIX directory header byte size [src/database/format_v3.rs:V3_DIR_HEADER_SIZE]
- pub const V3_DIR_ENTRY_SIZE: usize = 48; bucket directory entry byte size [src/database/format_v3.rs:V3_DIR_ENTRY_SIZE]
- pub const V3_META_HEADER_SIZE: usize = 12; RKMT TLV section header byte size [src/database/format_v3.rs:V3_META_HEADER_SIZE]
- pub const TAG_*: u16 = 0x0001..0x0021; frozen Meta TLV tag ids [src/database/format_v3.rs:TAG_BUCKET_COUNT]
- TAG_* ids cover bucket/split/skew/empty, version/git/k/canonical/strand/compress/min/max/digests/build, archive size/sha256 [src/database/format_v3.rs:TAG_BUCKET_COUNT]
- pub fn key_bytes_for_k(kmer_size: u16) -> ProcessingResult<u8>; ceil(2k/8) key width for k in 1..=64 [src/database/format_v3.rs:key_bytes_for_k]
- pub fn prefix_bits_for_k(kmer_size: u16) -> ProcessingResult<u8>; bucket prefix bits min(2k, 14, max(k,2)) for k in 1..=64 [src/database/format_v3.rs:prefix_bits_for_k]
- pub fn bucket_id_of(key: u128, kmer_size: u16, prefix_bits: u8) -> u32; top prefix_bits bits of 2k-bit key [src/database/format_v3.rs:bucket_id_of]
- pub fn count_width_for_max(max_count: u64) -> u8; minimal byte width 1, 2, 4, or 8 fitting max_count [src/database/format_v3.rs:count_width_for_max]
- pub struct V3Header { kmer_size, flags, key_bytes, codec, prefix_bits, default_block_keys, bucket_count, data_offset, index_offset, ... } [src/database/format_v3.rs:V3Header]
- V3Header remaining fields: meta_offset, file_size, total_distinct, total_observations, split_tree_hash, bucket_skew_max_mean [src/database/format_v3.rs:V3Header]
- V3Header::new(kmer_size: u16, canonical: bool) -> ProcessingResult<Self>; default sorted v3 header with offsets at 64 [src/database/format_v3.rs:V3Header]
- V3Header::is_canonical(&self) -> bool; V3Header::is_sorted(&self) -> bool; test flag bits [src/database/format_v3.rs:V3Header]
- V3Header::validate_fixed(&self) -> ProcessingResult<()>; check key_bytes, prefix_bits, sorted flag [src/database/format_v3.rs:V3Header]
- validate_fixed also checks reserved flag bits, default_block_keys, and codec byte [src/database/format_v3.rs:V3Header]
- V3Header::encode_fixed(&self) -> [u8; 64]; serialize fixed header little-endian [src/database/format_v3.rs:V3Header]
- V3Header::decode_fixed(bytes: &[u8]) -> ProcessingResult<Self>; parse and validate 64-byte header [src/database/format_v3.rs:V3Header]
- decode_fixed initializes bucket_count, split_tree_hash, and bucket_skew_max_mean to 0 [src/database/format_v3.rs:V3Header]
- pub struct V3BucketEntry { bucket_id: u32, block_count: u32, record_count: u64, data_offset: u64, byte_len: u64, first_key: u128 } [src/database/format_v3.rs:V3BucketEntry]
- V3BucketEntry provides to_bytes() and from_slice() for the 48-byte directory entry [src/database/format_v3.rs:V3BucketEntry]
- pub struct V3InputDigest { pub size: u64, pub sha256: [u8; 32] }; input file size and digest [src/database/format_v3.rs:V3InputDigest]
- pub struct V3Metadata fields (part 1): kmer_size, canonical, rustkmer_version, git_commit, strand, compress_param, min_count, max_count [src/database/format_v3.rs:V3Metadata]
- V3Metadata fields (part 2): producer, input_digests, bucket_count, split_tree_hash, bucket_skew_max_mean, empty_bucket_count [src/database/format_v3.rs:V3Metadata]
- V3Metadata remaining fields: archive_uncompressed_size, archive_uncompressed_sha256, extra_tags [src/database/format_v3.rs:V3Metadata]
- V3Metadata::new(kmer_size: u16, canonical: bool) -> ProcessingResult<Self>; defaults strand "both"/"forward" [src/database/format_v3.rs:V3Metadata]
- V3Metadata::new also defaults compress_param "none" and producer "count" [src/database/format_v3.rs:V3Metadata]
- V3Metadata::build_params_json -> ProcessingResult<String>; V3Metadata::build_params_value -> serde_json::Value [src/database/format_v3.rs:V3Metadata]
- build_params_json/value produce canonical sorted-key JSON of content-determining params [src/database/format_v3.rs:V3Metadata]
- pub fn validate_v3_slice(data: &[u8]) -> ProcessingResult<()>; validate uncompressed v3 structure without panicking [src/database/format_v3.rs:validate_v3_slice]
- validate_v3_slice checks header, TLV, directory, and all block headers/offsets structurally [src/database/format_v3.rs:validate_v3_slice]
- pub use crate::database::probe::IndexStats as V3IndexStats; re-export of probe IndexStats [src/database/format_v3.rs:V3IndexStats]
- pub(crate) CBlockCache: 16-slot decoded compressed-block cache using a Mutex and round-robin AtomicUsize replacement [src/database/format_v3.rs:CBlockCache]
- CBlockCache: Default delegates to new [src/database/format_v3.rs:CBlockCache]
- pub fn CBlockCache::new() -> Self: constructs an empty 16-slot cache with counter zero [src/database/format_v3.rs:CBlockCache::new]
- CBlockCache::new is a pub method on a pub(crate) type [src/database/format_v3.rs:CBlockCache::new]
- pub(crate) V3SliceView<'a>: borrowed view over bytes, header, buckets, relative block offsets and bucket tables [src/database/format_v3.rs:V3SliceView]
- V3SliceView also borrows bucket block starts/prefix counts, optional stats and cache [src/database/format_v3.rs:V3SliceView]
- V3SliceView pub fields: data, data_base_offset, header, buckets, block_rel_offsets [src/database/format_v3.rs:V3SliceView]
- V3SliceView pub fields: bucket_block_start, bucket_prefix_distinct, stats, cblock_cache [src/database/format_v3.rs:V3SliceView]
- pub fn V3SliceView::probe(&self, key: u128) -> ProcessingResult<Option<u64>>: bucket/block binary-search point lookup [src/database/format_v3.rs:V3SliceView::probe]
- V3SliceView::probe uses uncompressed slices or decoded compressed blocks [src/database/format_v3.rs:V3SliceView::probe]
- pub fn V3SliceView::entry_at(&self, global_index: u64) -> ProcessingResult<(u128,u64)>: random record access by global sorted index [src/database/format_v3.rs:V3SliceView::entry_at]
- V3SliceView::entry_at uses bucket prefixes and block offsets [src/database/format_v3.rs:V3SliceView::entry_at]
- pub fn V3SliceView::for_each_range<F: FnMut(u128,u64)->ProcessingResult<()> >(&self, start:u64, end:u64, visit:&mut F) [src/database/format_v3.rs:V3SliceView::for_each_range]
- V3SliceView::for_each_range returns ProcessingResult<()> and streams records in global [start,end) block-by-block [src/database/format_v3.rs:V3SliceView::for_each_range]
- pub struct V3FileReader: read-only mmap reader retaining File, parsed header/metadata, bucket tables and offset tables [src/database/format_v3.rs:V3FileReader]
- V3FileReader also retains DatabaseHeader view, atomic stats and block cache, and implements Debug [src/database/format_v3.rs:V3FileReader]
- pub fn V3FileReader::open(path:&Path) -> ProcessingResult<Self>: opens/stats/maps a v3 file read-only and parses its complete structure [src/database/format_v3.rs:V3FileReader::open]
- pub fn V3FileReader::index_stats(&self) -> V3IndexStats: snapshots collected index/probe counters [src/database/format_v3.rs:V3FileReader::index_stats]
- pub fn V3FileReader::reset_index_stats(&self): resets collected index/probe counters [src/database/format_v3.rs:V3FileReader::reset_index_stats]
- pub(crate) fn V3FileReader::slice_view<'a>(&'a self, data:&'a [u8], data_base_offset:u64, stats:Option<&'a IndexStatsAtomic>) [src/database/format_v3.rs:V3FileReader::slice_view]
- V3FileReader::slice_view returns V3SliceView<'a> over supplied bytes with this reader's tables/cache [src/database/format_v3.rs:V3FileReader::slice_view]
- pub(crate) fn V3FileReader::mmap_slice_view<'a>(&'a self, stats:Option<&'a IndexStatsAtomic>) -> V3SliceView<'a> [src/database/format_v3.rs:V3FileReader::mmap_slice_view]
- V3FileReader::mmap_slice_view builds a view over the whole mmap with base offset 0 [src/database/format_v3.rs:V3FileReader::mmap_slice_view]
- pub fn V3FileReader::header(&self) -> &V3Header: borrows the parsed v3 header [src/database/format_v3.rs:V3FileReader::header]
- pub fn V3FileReader::metadata(&self) -> &V3Metadata: borrows parsed metadata [src/database/format_v3.rs:V3FileReader::metadata]
- pub fn V3FileReader::info_header(&self) -> &DatabaseHeader: borrows DatabaseHeader-compatible view preserving version 3 [src/database/format_v3.rs:V3FileReader::info_header]
- pub fn V3FileReader::buckets(&self) -> &[V3BucketEntry]: borrows directory bucket entries [src/database/format_v3.rs:V3FileReader::buckets]
- pub fn V3FileReader::block_header_at(&self, b_idx:usize, block_idx:usize) -> ProcessingResult<(usize,u8,u16)> [src/database/format_v3.rs:V3FileReader::block_header_at]
- V3FileReader::block_header_at performs O(1) lookup of block absolute offset, count_width byte and u16 record count [src/database/format_v3.rs:V3FileReader::block_header_at]
- pub fn V3FileReader::entry_at(&self, global_index:u64) -> ProcessingResult<(u128,u64)>: mmap-backed global-index record lookup [src/database/format_v3.rs:V3FileReader::entry_at]
- pub fn V3FileReader::probe(&self, key:u128) -> ProcessingResult<Option<u64>>: mmap-backed numeric point query recording stats [src/database/format_v3.rs:V3FileReader::probe]
- pub fn V3FileReader::probe_str(&self, kmer:&str) -> ProcessingResult<Option<u64>>: validates/uppercases ACGT DNA and encodes it [src/database/format_v3.rs:V3FileReader::probe_str]
- V3FileReader::probe_str canonicalizes when enabled, then probes [src/database/format_v3.rs:V3FileReader::probe_str]
- pub fn V3FileReader::for_each_entry<F:FnMut(u128,u64)->ProcessingResult<()>>(&self, visit:F) -> ProcessingResult<()> [src/database/format_v3.rs:V3FileReader::for_each_entry]
- V3FileReader::for_each_entry visits all records in global index order [src/database/format_v3.rs:V3FileReader::for_each_entry]
- pub fn V3FileReader::collect_sorted_pairs(&self) -> ProcessingResult<Vec<(u128,u64)>>: materializes all records in iteration order [src/database/format_v3.rs:V3FileReader::collect_sorted_pairs]
- pub fn V3FileReader::all_block_count_widths(&self) -> Vec<u8>: returns count_width bytes in bucket/block order [src/database/format_v3.rs:V3FileReader::all_block_count_widths]
- V3FileReader::all_block_count_widths silently skips lookup failures [src/database/format_v3.rs:V3FileReader::all_block_count_widths]
- pub fn read_v3_header_and_meta(path:&Path) -> ProcessingResult<(V3Header,V3Metadata)> [src/database/format_v3.rs:read_v3_header_and_meta]
- read_v3_header_and_meta reads only fixed header and RKMT TLV meta via File seeks/reads; supports uncompressed and gzip outer headers [src/database/format_v3.rs:read_v3_header_and_meta]
- pub struct V3Writer<W:Write+Seek>: streaming v3 writer buffering one block and retaining bucket directory/relative offsets in memory [src/database/format_v3.rs:V3Writer]
- pub fn V3Writer::new(w:W, kmer_size:u16, canonical:bool, meta:V3Metadata) -> ProcessingResult<Self> [src/database/format_v3.rs:V3Writer::new]
- V3Writer::new writes placeholder header, fixed-length Meta TLV and zero padding to aligned data start [src/database/format_v3.rs:V3Writer::new]
- pub fn V3Writer::push(&mut self, key:u128, count:u64) -> ProcessingResult<()>: appends a validated strictly ascending record [src/database/format_v3.rs:V3Writer::push]
- V3Writer::push opens buckets and flushes full blocks as needed [src/database/format_v3.rs:V3Writer::push]
- pub fn V3Writer::finish(self) -> ProcessingResult<(W,V3Header,V3Metadata)>: flushes data and writes RKIX directory/entries/u32 offsets [src/database/format_v3.rs:V3Writer::finish]
- V3Writer::finish seeks to 0 to backfill header/meta, flushes and returns writer [src/database/format_v3.rs:V3Writer::finish]
- pub(crate) fn pos_write_all(file:&File, data:&[u8], offset:u64) -> ProcessingResult<()>: writes all bytes at an explicit position [src/database/format_v3.rs:pos_write_all]
- pos_write_all works on Unix/Windows and errors on other targets [src/database/format_v3.rs:pos_write_all]
- pub trait V3CountVal: Copy+Send+Sync: conversion trait with to_count_u64(self)->u64 for count types [src/database/format_v3.rs:V3CountVal]
- V3CountVal is implemented for u16, u32 and u64 [src/database/format_v3.rs:V3CountVal]
- pub fn write_sorted_u64_runs_v3_to_file<V:V3CountVal>(file:&File, kmer_size:u16, canonical:bool, meta:V3Metadata) [src/database/format_v3.rs:write_sorted_u64_runs_v3_to_file]
- write_sorted_u64_runs_v3_to_file continues with runs:&[(Vec<u64>,Vec<V>)], threads:usize -> ProcessingResult<V3Header> [src/database/format_v3.rs:write_sorted_u64_runs_v3_to_file]
- write_sorted_u64_runs_v3_to_file: parallel range merge/write producing canonical RKDB v3 bytes [src/database/format_v3.rs:write_sorted_u64_runs_v3_to_file]
- pub(crate) fn encode_v3_block_pairs: encode plain v3 block (header + BE keys + LE counts) into out [src/database/format_v3.rs:encode_v3_block_pairs]
- encode_v3_block_pairs returns the encoded block byte length [src/database/format_v3.rs:encode_v3_block_pairs]
- pub(crate) fn encode_v3_pairs_into_buffer: encode bucket-aligned blocks from sorted pairs [src/database/format_v3.rs:encode_v3_pairs_into_buffer]
- encode_v3_pairs_into_buffer fills reused buffers, bucket entries, rel offsets and returns (distinct, obs) [src/database/format_v3.rs:encode_v3_pairs_into_buffer]
- pub(crate) fn prepare_v3_write_meta: wrapper for normalize_meta_for_write [src/database/format_v3.rs:prepare_v3_write_meta]
- prepare_v3_write_meta returning (base_meta, prefix_bytes, local_data_offset) [src/database/format_v3.rs:prepare_v3_write_meta]
- pub(crate) fn write_v3_index_header_meta: write RKIX index, fixed header and final Meta TLV [src/database/format_v3.rs:write_v3_index_header_meta]
- write_v3_index_header_meta writes at absolute offsets for pre-positioned blocks, then syncs [src/database/format_v3.rs:write_v3_index_header_meta]
- pub fn write_v3_parallel_from_sorted_ranges: encode and write v3 across sorted ranges [src/database/format_v3.rs:write_v3_parallel_from_sorted_ranges]
- write_v3_parallel_from_sorted_ranges runs in parallel using a dedicated rayon pool, merging partial buckets [src/database/format_v3.rs:write_v3_parallel_from_sorted_ranges]
- pub fn write_v3_sorted_to_file: stream sorted unique pairs into an atomically committed v3 file [src/database/format_v3.rs:write_v3_sorted_to_file]
- write_v3_sorted_to_file uses AllowOverwrite [src/database/format_v3.rs:write_v3_sorted_to_file]
- pub fn write_v3_sorted_to_file_with_policy: same as write_v3_sorted_to_file [src/database/format_v3.rs:write_v3_sorted_to_file_with_policy]
- write_v3_sorted_to_file_with_policy takes explicit OverwritePolicy (e.g. NoClobber) [src/database/format_v3.rs:write_v3_sorted_to_file_with_policy]
- pub fn write_v3_from_pairs: sort, dedup (checked count sums) and write pairs as a v3 file [src/database/format_v3.rs:write_v3_from_pairs]
- write_v3_from_pairs uses default V3Metadata [src/database/format_v3.rs:write_v3_from_pairs]
- pub fn v3_bytes_from_sorted_pairs: encode sorted unique pairs into an in-memory Vec<u8> [src/database/format_v3.rs:v3_bytes_from_sorted_pairs]
- v3_bytes_from_sorted_pairs produces canonical v3 byte stream via V3Writer [src/database/format_v3.rs:v3_bytes_from_sorted_pairs]
- pub(crate) fn decode_zlib_block_bytes: decode and validate one physical compressed/raw v3 block [src/database/format_v3.rs:decode_zlib_block_bytes]
- decode_zlib_block_bytes returns (u128 key, u64 count) pairs [src/database/format_v3.rs:decode_zlib_block_bytes]
- pub struct V3CompressedBlockWriter<W: Write + Seek>: streaming writer for codec=2 zlib-block v3 files [src/database/format_v3.rs:V3CompressedBlockWriter]
- V3CompressedBlockWriter pub methods new, push, finish; pub(crate) push_encoded_block [src/database/format_v3.rs:V3CompressedBlockWriter]
- pub fn write_v3_zlib_blocks_to_file_with_policy: atomically write sorted pairs [src/database/format_v3.rs:write_v3_zlib_blocks_to_file_with_policy]
- write_v3_zlib_blocks_to_file_with_policy writes a compressed-block v3 file under an OverwritePolicy [src/database/format_v3.rs:write_v3_zlib_blocks_to_file_with_policy]
- pub fn transcode_v3_to_zlib_blocks_file: stream codec=0 or codec=2 v3 to compressed-block v3 [src/database/format_v3.rs:transcode_v3_to_zlib_blocks_file]
- transcode_v3_to_zlib_blocks_file writes atomically (parallel for plain v3) [src/database/format_v3.rs:transcode_v3_to_zlib_blocks_file]
- pub fn sha256_and_size_of_files: compute SHA-256 and byte size of raw files on disk in parallel [src/database/format_v3.rs:sha256_and_size_of_files]
- sha256_and_size_of_files returns digests sorted by (sha256, size) [src/database/format_v3.rs:sha256_and_size_of_files]
- pub fn write_gzip_archive_from_file: compress plain v3 file into a codec=gzip archive [src/database/format_v3.rs:write_gzip_archive_from_file]
- write_gzip_archive_from_file records uncompressed size and SHA-256 in archive metadata [src/database/format_v3.rs:write_gzip_archive_from_file]
- pub fn decompress_gzip_archive_to_file: stream-decompress codec=gzip archive to disk [src/database/format_v3.rs:decompress_gzip_archive_to_file]
- decompress_gzip_archive_to_file is atomic, verifying exact uncompressed size and SHA-256 [src/database/format_v3.rs:decompress_gzip_archive_to_file]
- pub fn decompress_gzip_archive_to_bytes: decompress codec=gzip archive into memory [src/database/format_v3.rs:decompress_gzip_archive_to_bytes]
- decompress_gzip_archive_to_bytes capped at declared size + 1, verifying size and SHA-256 [src/database/format_v3.rs:decompress_gzip_archive_to_bytes]

### Unified database reader (`reader.rs`)

- Re-exported probe_sorted_slice: binary search over fixed-stride sorted record byte slices [src/database/reader.rs:31]
- Re-exported IndexStats: probe statistics type from database::probe [src/database/reader.rs:31]
- Re-exported KeyByteOrder: key endianness selector (LittleEndian for v2, BigEndian for v3 probes) [src/database/reader.rs:31]
- ReaderPrefixResult: prefix matches plus start/end indices, block_size, and is_sorted metadata [src/database/reader.rs:41]
- ReaderPrefixResult::matches: matching (DNA string, u64 count) rows [src/database/reader.rs:42]
- ReaderPrefixResult::start_index / end_index: candidate global index interval bounds [src/database/reader.rs:43]
- ReaderPrefixResult::block_size: candidate interval length (end_idx - start_idx) [src/database/reader.rs:45]
- ReaderPrefixResult::is_sorted: whether the database header reports sorted records [src/database/reader.rs:46]
- ReaderLoadMode: byte-supply strategy enum shared by query paths [src/database/reader.rs:51]
- ReaderLoadMode::Preload: copy data records into an in-memory Vec<u8> slice [src/database/reader.rs:53]
- ReaderLoadMode::MemoryMapped: query directly from read-only OS mmap pages [src/database/reader.rs:55]
- ReaderLoadMode::Lazy: on-demand mmap page access using the mmap path [src/database/reader.rs:57]
- ReaderLoadMode::Pread: positional pread/seek_read slices without query-time mmap [src/database/reader.rs:59]
- ReaderEntry: exact decoded entry with u128 kmer and lossless u64 count [src/database/reader.rs:64]
- ReaderEntry::kmer: encoded u128 key [src/database/reader.rs:65]
- ReaderEntry::count: exact u64 count (v2 u32 widened, v3 u64) [src/database/reader.rs:66]
- DatabaseReader: unified read-only handle over RKDB v2/v3 plus external sorted-pair formats [src/database/reader.rs:92]
- Debug impl for DatabaseReader: formats header, file_size, and is_preloaded flag [src/database/reader.rs:101]
- DatabaseReader::open (line 224): open v2/v3 database with Preload when preload=true, else MemoryMapped [src/database/reader.rs:open]
- DatabaseReader::open_with_mode (line 234): dispatch open by detected file kind and ReaderLoadMode (line 234) [src/database/reader.rs:open_with_mode]
- DatabaseReader::header (line 447): borrow the DatabaseHeader [src/database/reader.rs:header]
- DatabaseReader::file_size (line 451): return recorded file size in bytes [src/database/reader.rs:file_size]
- DatabaseReader::is_preloaded (line 455): whether preloaded_bytes is populated [src/database/reader.rs:is_preloaded]
- DatabaseReader::kmer_size (line 459): k-mer length from header.kmer_size [src/database/reader.rs:kmer_size]
- DatabaseReader::index_stats (line 463): snapshot V3IndexStats counters from atomic stats [src/database/reader.rs:index_stats]
- DatabaseReader::reset_index_stats (line 467): reset atomic index/probe statistics counters [src/database/reader.rs:reset_index_stats]
- DatabaseReader::entry_at (line 544): bounds-checked global-index lookup returning ReaderEntry (line 544) [src/database/reader.rs:entry_at]
- DatabaseReader::for_each_entry (line 793): stream all entries in file order without materializing (line 793) [src/database/reader.rs:for_each_entry]
- DatabaseReader::for_each_entry_range (line 801): stream global index range [start, end) clamped to total_kmers [src/database/reader.rs:for_each_entry_range]
- DatabaseReader::for_each_page (line 814): stream paginated (index, ReaderEntry) visits and return count visited [src/database/reader.rs:for_each_page]
- DatabaseReader::dump_pairs (line 842): return paginated (DNA string, u64 count) Vec in file order [src/database/reader.rs:dump_pairs]
- DatabaseReader::query_encoded (line 929): exact lookup by encoded u128 key on storage strand, returning Option<u64> [src/database/reader.rs:query_encoded]
- DatabaseReader::query_kmer (line 1083): validated DNA string lookup, canonicalizing if header.canonical [src/database/reader.rs:query_kmer]
- DatabaseReader::query_prefix_stream (line 1181): stream prefix-matching (DNA, count) rows via callback and return match count [src/database/reader.rs:query_prefix_stream]
- DatabaseReader::query_prefix (line 1203): prefix search returning ReaderPrefixResult [src/database/reader.rs:query_prefix]
- DatabaseReader::query_pattern (line 1236): wildcard/hybrid PatternAst query returning sorted (DNA, count) matches [src/database/reader.rs:query_pattern]
- DatabaseReader::fuzzy_query (line 1281): fuzzy query delegating to execute_fuzzy_with_lookup over query_encoded [src/database/reader.rs:fuzzy_query]

### Query engines (`query.rs`)

- pub struct DatabaseQuery: BufReader-backed RKDB query engine with header and optional preloaded KmerEntry cache [src/database/query.rs:DatabaseQuery]
- pub fn DatabaseQuery::open(path, preload) -> ProcessingResult<Self>: opens, validates header/file length, and optionally preloads entries [src/database/query.rs:DatabaseQuery::open]
- pub fn DatabaseQuery::query_kmer(&mut self, kmer_seq: &str) -> ProcessingResult<Option<u32>>: looks up one k-mer in memory or on disk [src/database/query.rs:DatabaseQuery::query_kmer]
- pub fn DatabaseQuery::query_multiple(&mut self, kmer_seqs: &[String]) -> ProcessingResult<Vec<(String, u32)>>: batch lookup returning 0 for misses [src/database/query.rs:DatabaseQuery::query_multiple]
- pub fn DatabaseQuery::get_info(&self) -> &DatabaseHeader: returns the parsed database header [src/database/query.rs:DatabaseQuery::get_info]
- pub fn DatabaseQuery::size_bytes(&self) -> u64: computes data_offset plus total_kmers times version/k-dependent record size [src/database/query.rs:DatabaseQuery::size_bytes]
- pub enum UnifiedQueryReader: dispatch enum over Binary, BinaryV3, Text, ExternalIndex, SortedExternal{info,pairs}, and LargeK readers [src/database/query.rs:UnifiedQueryReader]
- pub fn UnifiedQueryReader::open(path: &str, preload: bool) -> ProcessingResult<Self>: opens a database using Auto format detection [src/database/query.rs:UnifiedQueryReader::open]
- pub fn UnifiedQueryReader::open_with_format(path, preload, db_format) -> ProcessingResult<Self>: resolves format and constructs matching binary, text, external, or LargeK variant [src/database/query.rs:UnifiedQueryReader::open_with_format]
- pub fn UnifiedQueryReader::get_info(&self) -> &DatabaseHeader: returns the header/info metadata for any reader variant [src/database/query.rs:UnifiedQueryReader::get_info]
- pub fn UnifiedQueryReader::kmer_size_usize(&self) -> usize: returns exact k length, using LargeKReader::k for large-k databases [src/database/query.rs:UnifiedQueryReader::kmer_size_usize]
- pub fn UnifiedQueryReader::query_kmer(&mut self, kmer: &str) -> ProcessingResult<Option<u64>>: dispatches single-kmer lookup with u64 counts [src/database/query.rs:UnifiedQueryReader::query_kmer]
- pub fn UnifiedQueryReader::query_multiple(&mut self, kmers: &[String]) -> ProcessingResult<Vec<(String, u64)>>: dispatches batch lookup with 0 for misses [src/database/query.rs:UnifiedQueryReader::query_multiple]
- pub struct QueryResult { pub kmer: String, pub count: u32, pub found: bool }: single-query result container [src/database/query.rs:QueryResult]
- pub fn QueryResult::new(kmer: String, count: u32, found: bool) -> Self: constructs a QueryResult [src/database/query.rs:QueryResult::new]
- pub struct KmerQuery<'a>: sequential query facade borrowing an RKDatabase and reopening its file path per query [src/database/query.rs:KmerQuery]
- pub fn KmerQuery::new(database: &'a RKDatabase) -> Self: constructs a KmerQuery over an RKDatabase reference [src/database/query.rs:KmerQuery::new]
- pub fn KmerQuery::query(&mut self, kmer: &str) -> ProcessingResult<QueryResult>: validates encoding, reopens file_path, and returns uppercase-kmer result [src/database/query.rs:KmerQuery::query]
- pub fn KmerQuery::query_multiple(&mut self, kmers: &[String]) -> ProcessingResult<Vec<QueryResult>>: runs query sequentially for each input k-mer [src/database/query.rs:KmerQuery::query_multiple]

### Batch query service (`query_service.rs`)

- InvalidKeyPolicy enum (Zero, Error, Skip): policy for invalid non-ACGT/wrong-length query tokens [src/database/query_service.rs:InvalidKeyPolicy]
- InvalidKeyPolicy::parse(name:&str): parses "zero"/"error"/"skip", else usage error [src/database/query_service.rs:InvalidKeyPolicy::parse]
- QueryFormat enum (Tsv, Plain, Json, Csv): output row serialization format [src/database/query_service.rs:QueryFormat]
- QueryFormat::parse(name: &str): parses "tsv"/"plain"/"json"/"csv", else usage error [src/database/query_service.rs:QueryFormat::parse]
- QueryBatchStats struct: pub fields total_tokens, valid_keys, invalid_keys [src/database/query_service.rs:QueryBatchStats]
- QueryTokenResult struct: pub output Vec<u8> and stats QueryBatchStats [src/database/query_service.rs:QueryTokenResult]
- is_valid_kmer_token(token: &str, k: usize) -> bool: true iff byte length == k and only ASCII A/C/G/T/a/c/g/t [src/database/query_service.rs:is_valid_kmer_token]
- RowFormatter struct: incremental serializer with pub new, start, push_row, finish methods for tsv/plain/csv/json output [src/database/query_service.rs:RowFormatter]
- QueryService<'a> struct: wraps &'a mut UnifiedQueryReader; pub new, query_valid_upper, run_tokens [src/database/query_service.rs:QueryService]
- QueryService::query_valid_upper(&mut self, &[String]) -> ProcessingResult<Vec<u64>>: batched query mapping counts back to input order [src/database/query_service.rs:QueryService::query_valid_upper]
- QueryService::run_tokens(&mut self, tokens, policy, only_present, format) -> ProcessingResult<QueryTokenResult>: validates, queries, and formats one batch atomically [src/database/query_service.rs:QueryService::run_tokens]

### Text format & kind detection (`text_reader.rs`)

- pub const TEXT_MAGIC_PREFIX: &str = "# rustkmer-text v1": magic prefix of text database header line [src/database/text_reader.rs:TEXT_MAGIC_PREFIX]
- pub enum DatabaseFileKind { Binary, BinaryV3, Text, Jellyfish, Kmc, Kff, LargeK }: content-detected database container kind [src/database/text_reader.rs:DatabaseFileKind]
- pub enum DbFormatArg { Auto, Rkdb, Jf (alias jellyfish), Kmc, Kff }: clap ValueEnum for --db-format selector [src/database/text_reader.rs:DbFormatArg]
- pub fn resolve_db_kind(path: &Path, hint: DbFormatArg) -> ProcessingResult<DatabaseFileKind>: detects kind and enforces format hint [src/database/text_reader.rs:resolve_db_kind]
- pub fn detect_database_file_kind(path: &Path) -> ProcessingResult<DatabaseFileKind>: detects container by leading magic bytes, never bare extension [src/database/text_reader.rs:detect_database_file_kind]
- pub struct TextDbReader: strictly validated in-memory text database with DatabaseHeader, Vec<KmerEntry>, and HashMap<u128,u32> index [src/database/text_reader.rs:TextDbReader]
- TextDbReader::from_file(path: &Path) -> ProcessingResult<Self>: opens and strictly validates headered text database [src/database/text_reader.rs:from_file]
- TextDbReader::get_info(&self) -> &DatabaseHeader: returns synthesized database header [src/database/text_reader.rs:get_info]
- TextDbReader::entries(&self) -> &[KmerEntry]: returns all entries in original file order [src/database/text_reader.rs:entries]
- TextDbReader::query_kmer(&self, kmer: &str) -> ProcessingResult<Option<u32>>: looks up case-sensitive ACGT k-mer (canonicalized if canonical=1) [src/database/text_reader.rs:query_kmer]
- TextDbReader::query_multiple(&self, kmers: &[String]) -> ProcessingResult<Vec<(String, u32)>>: batch lookup mapping missing keys to count 0 [src/database/text_reader.rs:query_multiple]

### Cross-format pair/summary IO (`pairs_io.rs`)

- DbSummaryInfo exposes kmer_size, canonical, sorted, total_distinct, and format_version metadata. [src/database/pairs_io.rs:DbSummaryInfo]
- read_db_summary_info and read_db_summary_info_with_format return header-level metadata from auto-detected or explicitly constrained database formats. [src/database/pairs_io.rs:read_db_summary_info]
- read_db_pairs_u64 and read_db_pairs_u64_with_format return all pairs as sorted, deduplicated Vec<(u128,u64)> with positive counts. [src/database/pairs_io.rs:read_db_pairs_u64]

### Sorted-slice probing (`probe.rs`)

- KeyByteOrder selects LittleEndian or BigEndian decoding of record keys. [src/database/probe.rs:KeyByteOrder]
- probe_sorted_slice binary-searches fixed-stride records for target and returns the matching record's byte offset or None. [src/database/probe.rs:probe_sorted_slice]
- IndexStats is a Copy snapshot with public u64 fields probe_calls, bucket_comparisons, block_offset_lookups, block_header_reads, sequential_block_scans, probe_sorted_slice_calls. [src/database/probe.rs:IndexStats]
- pub(crate) IndexStatsAtomic holds Relaxed AtomicU64 lookup counters; provides inc_probe_calls, inc_bucket_comparisons, inc_block_offset_lookups, inc_block_header_reads, inc_probe_sorted_slice_calls. [src/database/probe.rs:IndexStatsAtomic]
- pub(crate) IndexStatsAtomic::snapshot and reset load or zero all six counters; there is no increment method for sequential_block_scans. [src/database/probe.rs:snapshot]

### In-memory index & statistics helpers (`index.rs`)

- DatabaseIndex wraps a HashMap<u128,u32>; provides new/Default, build_from_entries, query, len, is_empty, and memory_usage_bytes. [src/database/index.rs:DatabaseIndex]
- KmerSorter provides sort_entries (by packed kmer) and is_sorted (nondecreasing packed kmer check). [src/database/index.rs:KmerSorter]
- DatabaseStats::calculate_stats computes count totals, extrema, mean, median, and percentiles over KmerEntry slices. [src/database/index.rs:DatabaseStats]
- DatabaseStatistics exposes unique_kmers, total_kmers, min/max/avg/median counts, and p25/p75/p90/p95/p99; provides format and write_to_file. [src/database/index.rs:DatabaseStatistics]

### External mmap index readers (`external_index.rs`)

- JfIndexReader: memory-mapped point-query reader over a sorted Jellyfish .jf container [src/database/external_index.rs:JfIndexReader]
- JfIndexReader::open(path): reads and validates the .jf header, maps the file read-only, and samples bucket-position monotonicity [src/database/external_index.rs:JfIndexReader::open]
- JfIndexReader::header(&self): returns the synthesized DatabaseHeader metadata [src/database/external_index.rs:JfIndexReader::header]
- JfIndexReader::query_str(&self, kmer): normalizes the query and binary-searches bucket positions to return a positive count [src/database/external_index.rs:JfIndexReader::query_str]
- ExternalIndexReader: pub enum wrapper for external random-access readers; currently only variant Jf(JfIndexReader) [src/database/external_index.rs:ExternalIndexReader]
- ExternalIndexReader::header(&self): delegates to the wrapped reader's DatabaseHeader [src/database/external_index.rs:ExternalIndexReader::header]
- ExternalIndexReader::query_str(&self, kmer): delegates point lookup to the wrapped reader [src/database/external_index.rs:ExternalIndexReader::query_str]

### Jellyfish format (`jf_format.rs`)

- pub struct JfHeader with pub fields k, canonical, key_bits, key_bytes, counter_bytes, distinct, data_offset, file_size: decoded .jf metadata [src/database/jf_format.rs:JfHeader]
- pub fn is_jf_magic(head: &[u8]) -> bool: content sniffs 9 ASCII digits + '{' with hsize in 1..=64 MiB [src/database/jf_format.rs:is_jf_magic]
- pub fn read_jf_header(path: &Path) -> ProcessingResult<JfHeader>: reads and validates .jf JSON header without records [src/database/jf_format.rs:read_jf_header]
- pub(crate) fn decode_key_and_count(rec: &[u8], hdr: &JfHeader) -> (u128, u64): decodes LE masked key and LE count from record [src/database/jf_format.rs:decode_key_and_count]
- pub fn read_jf_pairs(path: &Path) -> ProcessingResult<(JfHeader, Vec<(u128, u64)>)>: loads all records, merges duplicates, drops zeros [src/database/jf_format.rs:read_jf_pairs]
- pub fn matrix_times(kv: u128, columns: &[u64]) -> u64: GF(2) matrix-vector product matching Jellyfish times_loop [src/database/jf_format.rs:matrix_times]
- pub fn write_jf_file(path: &Path, k: u16, canonical: bool, pairs: &[(u128, u64)], policy: OverwritePolicy) -> ProcessingResult<()>: writes .jf atomically [src/database/jf_format.rs:write_jf_file]
- pub fn jf_database_header(hdr: &JfHeader, sorted_pairs_len: u64) -> DatabaseHeader: synthesizes rustkmer header with sorted=true [src/database/jf_format.rs:jf_database_header]

### KMC format (`kmc_format.rs`)

- KmcHeader struct: pub k, canonical, counter_size, lut_prefix_len, signature_len, min_count, max_count, total_kmers, kmc_version, suf_size [src/database/kmc_format.rs:KmcHeader]
- is_kmc_magic(head: &[u8]) -> bool: true iff head starts with b"KMCP" [src/database/kmc_format.rs:is_kmc_magic]
- resolve_kmc_paths(path: &Path) -> ProcessingResult<(PathBuf,PathBuf)>: strips .kmc_pre/.kmc_suf suffix and returns existing pair or error [src/database/kmc_format.rs:resolve_kmc_paths]
- kmc_files_exist(path: &Path) -> bool: checks both resolved .kmc_pre and .kmc_suf files exist [src/database/kmc_format.rs:kmc_files_exist]
- read_kmc_header(path: &Path) -> ProcessingResult<KmcHeader>: reads and validates KMC header parameters without loading LUT/suffixes [src/database/kmc_format.rs:read_kmc_header]
- parse_kmc_layout_for_path(path: &Path) -> ProcessingResult<(KmcHeader,u64,u64)> (pub(crate)): validates pair and returns header, whole_lut_size, header position hpos [src/database/kmc_format.rs:parse_kmc_layout_for_path]
- read_kmc_pairs(path: &Path) -> ProcessingResult<(KmcHeader,Vec<(u128,u64)>)>: reads all KMC records into sorted unique internal pairs [src/database/kmc_format.rs:read_kmc_pairs]

### KFF format (`kff_format.rs`)

- pub struct KffHeader: decoded KFF header and aggregate section metadata (version, encoding, U/C flags, k, counter_size, ordered, min/max_count, first_index, total_blocks, total_kmers, file_size) [src/database/kff_format.rs:KffHeader]
- pub fn is_kff_magic(head: &[u8]) -> bool: cheap content sniff returning true when bytes start with 'KFF' [src/database/kff_format.rs:is_kff_magic]
- pub fn read_kff_header(path: &Path) -> ProcessingResult<KffHeader>: validates and scans KFF sections to return header/aggregate metadata without decoding pairs [src/database/kff_format.rs:read_kff_header]
- pub fn read_kff_pairs(path: &Path) -> ProcessingResult<(KffHeader, Vec<(u128, u64)>)>: decodes all non-zero (key, count) pairs, sorted unique with merged counts [src/database/kff_format.rs:read_kff_pairs]
- pub fn write_kff_file(path: &Path, k: u16, canonical: bool, pairs: &[(u128, u64)], policy: OverwritePolicy) -> ProcessingResult<()>: serializes pairs as KMC-compatible KFF v1 atomically [src/database/kff_format.rs:write_kff_file]
- pub fn kff_database_header(hdr: &KffHeader, sorted_pairs_len: u64) -> DatabaseHeader: builds version=2, sorted=true DatabaseHeader with KFF k/canonical/file_size [src/database/kff_format.rs:kff_database_header]

### Wildcard patterns (`pattern.rs`)

- PatternAst: compiled pattern with pub expanded, wildcard_positions, prefix, and suffix fields over ACGTN symbols [src/database/pattern.rs:PatternAst]
- PatternAst::expanded: pub String of expanded ACGTN symbols, e.g. {N2} becomes NN [src/database/pattern.rs:PatternAst]
- PatternAst::wildcard_positions: pub Vec<usize> of every expanded position containing N [src/database/pattern.rs:PatternAst]
- PatternAst::prefix / PatternAst::suffix: pub leading/trailing fixed ACGT runs around wildcards [src/database/pattern.rs:PatternAst]
- PatternAst::compile(pattern): parses ACGT, N, and {N}/{Nm} groups into a validated PatternAst [src/database/pattern.rs:PatternAst::compile]
- PatternAst::len / is_empty: report expanded pattern length and emptiness [src/database/pattern.rs:PatternAst::len]
- PatternAst::matches(&self, kmer): exact predicate where N matches any byte and fixed symbols must match [src/database/pattern.rs:PatternAst::matches]
- PatternAst::coarse_interval(kmer_size): closed u128 key interval from the leading prefix, or unbounded bounds [src/database/pattern.rs:PatternAst::coarse_interval]
- matches_pattern(kmer, pattern): compiles once and applies exact matching, returning false on invalid patterns [src/database/pattern.rs:matches_pattern]

### Prefix queries (`prefix_query.rs`)

- PrefixQueryResult contains matches Vec<(String,u64)>, total_matches, prefix, and query_time_ms. [src/database/prefix_query.rs:PrefixQueryResult]
- extract_kmers_by_prefix validates one prefix and extracts matching k-mer strings/counts using sorted or unsorted search. [src/database/prefix_query.rs:extract_kmers_by_prefix]
- extract_kmers_by_multiple_prefixes extracts uppercase-prefix matches in batch into HashMap<String,PrefixQueryResult>. [src/database/prefix_query.rs:extract_kmers_by_multiple_prefixes]

### Optimized prefix/pattern queries (`prefix_query_optimized.rs`)

- OptimizedPrefixResult struct: pub matches Vec<(String,u64)>, memory_block MemoryBlockInfo, total_matches usize, query_time_ms u64 [src/database/prefix_query_optimized.rs:OptimizedPrefixResult]
- MemoryBlockInfo struct: pub start_index, end_index (exclusive), block_size, is_sorted [src/database/prefix_query_optimized.rs:MemoryBlockInfo]
- encode_prefix_to_range(prefix: &str, kmer_size: usize) -> ProcessingResult<(u128,u128)> (pub(crate)): inclusive numeric bounds for a fixed prefix [src/database/prefix_query_optimized.rs:encode_prefix_to_range]
- extract_prefix_optimized(database: &RKDatabase, prefix: &str) -> ProcessingResult<OptimizedPrefixResult>: prefix query using sorted binary-search bounds or unsorted scan [src/database/prefix_query_optimized.rs:extract_prefix_optimized]
- extract_pattern_optimized(database: &RKDatabase, ast: &PatternAst) -> ProcessingResult<OptimizedPrefixResult>: coarse-interval scan filtered by exact PatternAst predicate [src/database/prefix_query_optimized.rs:extract_pattern_optimized]
- extract_hybrid_optimized(database: &RKDatabase, pattern: &str, _n_positions: &[usize]) -> ProcessingResult<OptimizedPrefixResult>: compiles pattern to PatternAst and delegates to extract_pattern_optimized [src/database/prefix_query_optimized.rs:extract_hybrid_optimized]
- HybridPattern struct: pub prefix, suffix String, n_count, total_length usize, n_positions Vec<usize> [src/database/prefix_query_optimized.rs:HybridPattern]
- parse_hybrid_pattern(pattern: &str) -> ProcessingResult<HybridPattern>: parses {N}/{Nm}/bare N/prefix patterns via PatternAst::compile [src/database/prefix_query_optimized.rs:parse_hybrid_pattern]
- extract_hybrid_by_pattern(database: &RKDatabase, pattern: &str) -> ProcessingResult<OptimizedPrefixResult>: dispatches wildcard-free patterns to prefix scan, else AST scan [src/database/prefix_query_optimized.rs:extract_hybrid_by_pattern]

### Suffix & smart wildcard queries (`suffix_query.rs`)

- SuffixQueryResult: pub result with matches: Vec<(String,u64)>, total_matches, suffix, and query_time_ms [src/database/suffix_query.rs:SuffixQueryResult]
- extract_kmers_by_suffix(database, suffix): case-insensitive ACGT suffix filter over database entries returning sorted matches [src/database/suffix_query.rs:extract_kmers_by_suffix]
- SmartWildcardResult: pub result with matches, strategy_used: QueryStrategy, total_matches, pattern, and query_time_ms [src/database/suffix_query.rs:SmartWildcardResult]
- StrategyType: pub enum { PrefixMatching, SuffixMatching, HybridMatching, VariantGeneration } strategy descriptor [src/database/suffix_query.rs:StrategyType]
- QueryStrategy: pub metadata struct with strategy_type, efficiency_rating, description, and estimated_variants [src/database/suffix_query.rs:QueryStrategy]
- smart_wildcard_query(database, pattern): exact lookup for wildcard-free patterns or exact PatternAst scan over entries [src/database/suffix_query.rs:smart_wildcard_query]

### Merge configuration (`merge_config.rs`)

- MergeConfig holds merge memory/chunk/temp/thread/mode flags and paths; use_streaming is explicitly accepted and ignored. [src/database/merge_config.rs:MergeConfig]
- MergeStrategy variants are InMemory, Streaming, PrefixCache, and Hybrid. [src/database/merge_config.rs:MergeStrategy]
- MergeStats records input/output k-mer counts, paths, duration, peak memory, and strategy; provides Default/new, add_input_database, set_output_stats, complete. [src/database/merge_config.rs:MergeStats]
- MergeStats::total_input_kmers, compression_ratio, and throughput compute aggregate inputs, unique/output ratio, and input k-mers per second. [src/database/merge_config.rs:total_input_kmers]

### Merge errors (`merge_error.rs`)

- MergeError variants EmptyInput, IncompatibleDatabase, IOError, InsufficientMemory, CountOverflow describe input, compatibility, I/O, memory, and overflow failures. [src/database/merge_error.rs:MergeError]
- MergeError variants InvalidFormat, Interrupted, TempFileError, ConcurrentModification, Configuration describe format, interruption, temp-file, concurrency, and config failures. [src/database/merge_error.rs:MergeError]
- MergeError methods is_recoverable, recovery_suggestions, and user_friendly_message classify errors and render recovery guidance. [src/database/merge_error.rs:is_recoverable]
- MergeResult<T> aliases Result<T, MergeError>; From conversions map ProcessingError and std::io::Error into MergeError. [src/database/merge_error.rs:MergeResult]

### Streaming external merge (`streaming_merge.rs`)

- pub const RECORD_SIZE: u64 = 20: pinned on-disk width of a KmerEntry record (16-byte u128 plus 4-byte u32) [src/database/streaming_merge.rs:RECORD_SIZE]
- pub struct DatabaseStreamIterator: chunked Iterator yielding Result<Vec<KmerEntry>, ProcessingError> over database records [src/database/streaming_merge.rs:DatabaseStreamIterator]
- pub fn DatabaseStreamIterator::new(path: &Path, chunk_size: usize) -> Result<Self, ProcessingError>: opens header-bearing database, validates offset, seeks to data [src/database/streaming_merge.rs:DatabaseStreamIterator::new]
- pub fn DatabaseStreamIterator::header(&self) -> DatabaseHeader: synthesizes a placeholder header using current remaining count [src/database/streaming_merge.rs:DatabaseStreamIterator::header]
- impl Iterator for DatabaseStreamIterator (type Item = Result<Vec<KmerEntry>, ProcessingError>): next yields up to chunk_size entries and decrements remaining on success [src/database/streaming_merge.rs:DatabaseStreamIterator]
- pub struct TempFileManager: tracks uniquely named .chunk files and optionally auto-deletes them [src/database/streaming_merge.rs:TempFileManager]
- pub fn TempFileManager::new(temp_dir: PathBuf, operation: &str) -> Self: creates manager with pid/operation prefix and auto_cleanup=true (directory not created) [src/database/streaming_merge.rs:TempFileManager::new]
- pub fn TempFileManager::with_cleanup(mut self, auto_cleanup: bool) -> Self: sets whether Drop removes tracked files [src/database/streaming_merge.rs:TempFileManager::with_cleanup]
- pub fn TempFileManager::create_temp_file(&mut self) -> Result<(PathBuf, BufWriter<File>), ProcessingError>: creates/truncates a .chunk file and tracks its path [src/database/streaming_merge.rs:TempFileManager::create_temp_file]
- pub fn TempFileManager::cleanup(&self): attempts remove_file on all tracked paths, ignoring failures [src/database/streaming_merge.rs:TempFileManager::cleanup]
- pub fn TempFileManager::take_files(&mut self) -> Vec<PathBuf>: drains tracked paths out so manager Drop will no longer delete them [src/database/streaming_merge.rs:TempFileManager::take_files]
- pub struct ExternalMerger: sorts input databases into temporary runs and merges them via k-way merge [src/database/streaming_merge.rs:ExternalMerger]
- pub fn ExternalMerger::new(chunk_size: usize, temp_dir: PathBuf) -> Self: constructs merger with empty tracked chunk list and default stats [src/database/streaming_merge.rs:ExternalMerger::new]
- pub fn ExternalMerger::sort_database(&mut self, db_path: &Path) -> Result<(), ProcessingError>: streams input, sorts chunks by kmer key, and writes headerless chunk files [src/database/streaming_merge.rs:ExternalMerger::sort_database]
- pub fn ExternalMerger::merge_sorted_chunks(&mut self) -> Result<StreamingMergeIterator, ProcessingError>: validates chunks and initializes heap/readers for k-way merge [src/database/streaming_merge.rs:ExternalMerger::merge_sorted_chunks]
- pub fn ExternalMerger::stats(&self) -> &StreamingMergeStats: returns accumulated timing and count statistics [src/database/streaming_merge.rs:ExternalMerger::stats]
- pub struct StreamingMergeStats { total_kmers_read, unique_kmers, chunks_created, read_time, sort_time, merge_time, write_time }: public merge counters and durations [src/database/streaming_merge.rs:StreamingMergeStats]
- pub struct MergeItem: private-field {kmer,count,file_index} heap item with kmer-only Eq and reverse-kmer Ord for min-heap behavior [src/database/streaming_merge.rs:MergeItem]
- pub struct StreamingMergeIterator: k-way merging Iterator of Result<(u128,u32), ProcessingError> that sums equal keys [src/database/streaming_merge.rs:StreamingMergeIterator]
- pub fn StreamingMergeIterator::new(heap, file_readers, temp_files) -> Self: builds iterator owning chunk readers and paths slated for cleanup [src/database/streaming_merge.rs:StreamingMergeIterator::new]
- pub fn StreamingMergeIterator::empty() -> Self: builds an iterator that immediately yields None [src/database/streaming_merge.rs:StreamingMergeIterator::empty]
- impl Iterator for StreamingMergeIterator (type Item = Result<(u128,u32), ProcessingError>): next refills heap before emitting aggregated keys [src/database/streaming_merge.rs:StreamingMergeIterator]

### Prefix-bucket external sort merge (`prefix_cache_merge.rs`)

- pub struct ExternalSortMerger — external-sort/shard merger using 8-bit prefix buckets and a merge temp subdir [src/database/prefix_cache_merge.rs:ExternalSortMerger]
- ExternalSortMerger pub fields: prefix_bits, num_buckets, merge_buffer_mb, temp_dir, input_files, kmer_size, canonical, total_kmers, estimated_kmers_per_file, num_threads, merge_mode, keep_intermediate [src/database/prefix_cache_merge.rs:ExternalSortMerger]
- pub fn new(input_files, temp_dir, merge_buffer_mb, num_threads, merge_mode, keep_intermediate) -> ProcessingResult<Self> — validates headers, folds canonical flag, creates temp subdir [src/database/prefix_cache_merge.rs:ExternalSortMerger::new]
- pub fn merge_temp_subdir_path(&self) -> Option<&Path> — returns current process-unique merge temp subdir path, or None if taken [src/database/prefix_cache_merge.rs:ExternalSortMerger::merge_temp_subdir_path]
- pub fn external_sort_merge(&mut self, output_path: &Path) -> ProcessingResult<()> — runs 3 phases: prefix split, bucket merge, final concatenation [src/database/prefix_cache_merge.rs:ExternalSortMerger::external_sort_merge]
- impl Drop for ExternalSortMerger — RAII cleanup of tracked shard files and TempDir unless keep_intermediate [src/database/prefix_cache_merge.rs:Drop]

### Memory monitoring (`memory.rs`)

- MemoryStats exposes peak_usage, current_usage, and timestamp (Instant). [src/database/memory.rs:MemoryStats]
- MemoryMonitor tracks initial/peak usage and start time; provides new, Default, current_stats, record_reading, initial_usage, peak_usage, elapsed, and increase. [src/database/memory.rs:MemoryMonitor]
- get_current_memory_usage returns process RSS-derived or estimated memory in bytes. [src/database/memory.rs:get_current_memory_usage]
- MemoryConstraint exposes max_usage, relative_to_input, warning_threshold and methods new, is_exceeded, is_near_warning, max_allowed. [src/database/memory.rs:MemoryConstraint]
- Public module constraints provides consts SMALL (100MB/10x/0.8), MEDIUM (500MB/5x/0.8), and LARGE (2GB/3x/0.9). [src/database/memory.rs:constraints]
- format_bytes formats byte counts as B, KB, MB, or GB strings. [src/database/memory.rs:format_bytes]

### Database statistics (`stats.rs`)

- DatabaseStatistics: serializable stats with pub file, kmer_size, canonical, sorted, count, min/max/mean/median, optional distribution, duration, and memory fields [src/database/stats.rs:DatabaseStatistics]
- DatabaseStatistics::frequency_distribution / processing_time: optional (count,frequency) bins and Duration serialized as milliseconds [src/database/stats.rs:DatabaseStatistics]
- StatsConfiguration: pub config with output_format, detailed, max_bins, approximate, show_progress, output_path, split_output, freq_output_path [src/database/stats.rs:StatsConfiguration]
- OutputFormat: pub enum { Text, Json, Csv, Tsv } selecting statistics output rendering [src/database/stats.rs:OutputFormat]
- StatsError: pub error enum for not found, format, empty DB, memory limit, I/O, serialization, CSV, and JSON failures [src/database/stats.rs:StatsError]
- Result<T>: pub alias std::result::Result<T, StatsError> [src/database/stats.rs:Result]
- StreamingStatsProcessor: streaming accumulator using TDigest, running totals, u128 sum, and bounded-count histogram [src/database/stats.rs:StreamingStatsProcessor]
- StreamingStatsProcessor::new(config): initializes empty running stats with min_count = u64::MAX and the given config [src/database/stats.rs:StreamingStatsProcessor::new]
- StreamingStatsProcessor::add_count(count): records total count sum, unique entry, min/max, median sample, and bounded histogram bin [src/database/stats.rs:StreamingStatsProcessor::add_count]
- StreamingStatsProcessor::median / mean: quantile-0.5 estimate (0.0 fallback) and arithmetic mean (0.0 when empty) [src/database/stats.rs:StreamingStatsProcessor::median]
- StreamingStatsProcessor::frequency_distribution: returns dense or sparse sorted bins when detailed and nonempty, else None [src/database/stats.rs:StreamingStatsProcessor::frequency_distribution]
- StreamingStatsProcessor::finalize(...): consumes processor into DatabaseStatistics with metadata, computed metrics, and memory_peak_bytes = 0 [src/database/stats.rs:StreamingStatsProcessor::finalize]

### Merge temp lifecycle (`temp_lifecycle.rs`)

- MERGE_TEMP_PREFIX: pub const "rustkmer-merge-", naming and sweep selector for merge temp directories [src/database/temp_lifecycle.rs:MERGE_TEMP_PREFIX]
- CHUNK_FILE_PREFIXES: pub const ["rustkmer_sort_", "rustkmer_merge_"], loose chunk filename prefixes [src/database/temp_lifecycle.rs:CHUNK_FILE_PREFIXES]
- CHUNK_FILE_SUFFIX: pub const ".chunk", required suffix of swept loose chunk files [src/database/temp_lifecycle.rs:CHUNK_FILE_SUFFIX]
- DEFAULT_MERGE_TEMP_TTL: pub const 7-day Duration default orphan age threshold [src/database/temp_lifecycle.rs:DEFAULT_MERGE_TEMP_TTL]
- create_merge_temp_subdir(parent): creates a uniquely randomized TempDir with MERGE_TEMP_PREFIX inside an existing parent [src/database/temp_lifecycle.rs:create_merge_temp_subdir]
- sweep_stale_merge_dirs(temp_dir, ttl): removes qualifying stale merge dirs and loose chunk files without failing on errors [src/database/temp_lifecycle.rs:sweep_stale_merge_dirs]

## Invariants

### RKDB v2 core (`format.rs`)

- File magic is b"RKDB"; version must equal DATABASE_VERSION (2) or read_from rejects with InvalidData [src/database/format.rs:DatabaseHeader::read_from]
- Header layout: magic(4), version u16 LE(2), kmer_size u8(1), 3 pad bytes, total_kmers u64 LE(8) [src/database/format.rs:DatabaseHeader::write_to]
- Header layout (cont.): flags u8(1: bit0=sorted, bit1=canonical), 7 pad bytes, then data_offset u64 LE(8) [src/database/format.rs:DatabaseHeader::write_to]
- Header layout (end): index_offset u64 LE(8) at bytes 34..42, completing the 42-byte header [src/database/format.rs:DatabaseHeader::write_to]
- data_offset must equal 42 (the sole canonical v2 header size) [src/database/format.rs:DatabaseHeader::validate]
- data_offset values other than 42 are rejected by validate() and readers rather than clamped [src/database/format.rs:DatabaseHeader::validate]
- validate() requires 1 <= kmer_size <= 127 and, when index_offset > 0, index_offset > data_offset [src/database/format.rs:DatabaseHeader::validate]
- KmerEntry disk record: 16-byte little-endian u128 kmer + 4-byte little-endian u32 count (20 bytes) [src/database/format.rs:KmerEntry::read_from]
- KmerEntry counts are never byte-swapped heuristically [src/database/format.rs:KmerEntry::read_from]
- record_size(version, kmer_size) always returns RKDB_V2_RECORD_SIZE (20) [src/database/format.rs:record_size]
- header.total_kmers (and RKDatabase::total_kmers/size) is the record count (entries.len()) [src/database/format.rs:DatabaseHeader]
- header.total_kmers is NOT the sum of entry count fields [src/database/format.rs:DatabaseHeader]
- from_file_path checks file length before allocation with checked arithmetic [src/database/format.rs:RKDatabase::from_file_path]
- from_file_path expects file_len == 42 + 20*total_kmers when index_offset==0, else file_len >= expected [src/database/format.rs:RKDatabase::from_file_path]
- from_file_path_mapped supports RKDB v2 only (u32 counts) [src/database/format.rs:RKDatabase::from_file_path_mapped]
- from_file_path_mapped rejects other versions and counts exceeding u32::MAX [src/database/format.rs:RKDatabase::from_file_path_mapped]
- RKDatabase::read_from(reader) does not populate entries even for seekable readers [src/database/format.rs:RKDatabase::read_from]
- RKDatabase::read_from always returns an empty entries vec [src/database/format.rs:RKDatabase::read_from]
- from_sorted_kmer_pairs guarantees no re-sort and marks sorted=true [src/database/format.rs:RKDatabase::from_sorted_kmer_pairs]
- from_sorted_kmer_pairs debug_assert checks non-decreasing keys [src/database/format.rs:RKDatabase::from_sorted_kmer_pairs]
- from_sorted_kmer_pairs key order is a pure caller contract in release builds [src/database/format.rs:RKDatabase::from_sorted_kmer_pairs]
- from_kmer_pairs sorts entries by kmer key iff sorted=true [src/database/format.rs:RKDatabase::from_kmer_pairs]
- query_kmer binary search relies on header.sorted matching actual entry order [src/database/format.rs:RKDatabase::query_kmer]
- estimate_total_kmers fallback computes saturating_sub(42)/20 from file size [src/database/format.rs:RKDatabase::estimate_total_kmers]
- estimate_total_kmers fallback over-estimates entry count and logs a warning [src/database/format.rs:RKDatabase::estimate_total_kmers]
- estimated_bytes_for_route charges 96 B/kmer for InMemory and Hybrid [src/database/format.rs:RKDatabase::estimated_bytes_for_route]
- estimated_bytes_for_route charges 32 B/kmer (diagnostic only) for Streaming and PrefixCache [src/database/format.rs:RKDatabase::estimated_bytes_for_route]
- estimated_bytes_for_route multiplication uses saturating_mul [src/database/format.rs:RKDatabase::estimated_bytes_for_route]
- Both public entry points run merge_prologue first and dispatch through one resolve_merge_route decision, [src/database/format.rs:merge_prologue]
- preventing budget-based divergence between file and RAM results [src/database/format.rs:merge_prologue]
- merge_prologue rejects an empty input list and reads every input header before routing, [src/database/format.rs:merge_prologue]
- so missing/corrupt inputs fail before merge bodies are materialized [src/database/format.rs:merge_prologue]
- All routes require identical kmer_size across headers; compatibility errors identify the 1-based database index [src/database/format.rs:validate_header_compatibility]
- and include extra diagnostics when verbose [src/database/format.rs:validate_header_compatibility]
- Unless use_prefix_cache is set, canonical flags must all match the first input; [src/database/format.rs:merge_prologue]
- prefix-cache merging is the sole route permitting mixed canonical modes [src/database/format.rs:merge_prologue]
- validate_header_compatibility permits mixed canonical modes and returns final_canonical=true iff any header is canonical, [src/database/format.rs:validate_header_compatibility]
- otherwise false [src/database/format.rs:validate_header_compatibility]
- Route selection first sums header total_kmers estimates with saturating u64 addition [src/database/format.rs:resolve_merge_route]
- and computes in-memory route cost via estimated_bytes_for_route [src/database/format.rs:resolve_merge_route]
- use_prefix_cache has highest route precedence and returns PrefixCache before any memory-budget or merge_mode='memory' rejection [src/database/format.rs:resolve_merge_route]
- Without prefix cache, merge_mode='memory' is rejected iff estimated in-memory bytes strictly exceed max_memory_usage [src/database/format.rs:resolve_merge_route]
- Explicit merge_mode='streaming' always selects Streaming; [src/database/format.rs:resolve_merge_route]
- otherwise over-budget selection also uses strict estimated_memory > max_memory_usage [src/database/format.rs:resolve_merge_route]
- Under auto or unrecognized non-memory modes, within-budget estimates select InMemory and over-budget estimates select Streaming; [src/database/format.rs:resolve_merge_route]
- resolve_merge_route never returns Hybrid [src/database/format.rs:resolve_merge_route]
- merge_databases_to_path treats InMemory and hypothetical Hybrid identically: [src/database/format.rs:merge_databases_to_path]
- build in RAM, write once with to_file_path, and summarize header fields [src/database/format.rs:merge_databases_to_path]
- Streaming output uses the first input's header kmer_size and canonical flag [src/database/format.rs:merge_databases_streaming_to_path]
- and records sorted=true [src/database/format.rs:merge_databases_streaming_to_path]
- Streaming placeholder header has 42-byte magic/version header fields, total_kmers=0, unique_kmers=0, sorted=true, [src/database/format.rs:merge_databases_streaming_to_path]
- data_offset=42, index_offset=0, file_size=0 [src/database/format.rs:merge_databases_streaming_to_path]
- Streaming header file_size remains 0 in the written header value; [src/database/format.rs:merge_databases_streaming_to_path]
- after streaming, total_kmers and unique_kmers are both rewritten to the number of entries written [src/database/format.rs:merge_databases_streaming_to_path]
- Streaming consumes merge_sorted_chunks once and writes each pair directly as a KmerEntry [src/database/format.rs:merge_databases_streaming_to_path]
- without collecting intermediate k-mer vectors [src/database/format.rs:merge_databases_streaming_to_path]
- In-memory merging sums duplicate k-mer counts with u32 checked_add [src/database/format.rs:merge_databases_inmemory]
- and returns an overflow error rather than wrapping above u32::MAX [src/database/format.rs:merge_databases_inmemory]
- In-memory output sorts merged (key,count) pairs by ascending u128 key [src/database/format.rs:merge_databases_inmemory]
- and calls from_kmer_pairs with sorted=true [src/database/format.rs:merge_databases_inmemory]
- Prefix-cache buffer size is max_memory_usage/1024/1024 MB, [src/database/format.rs:merge_databases_prefix_cache_to_path]
- raised to at least PREFIX_CACHE_MIN_BUFFER_MB [src/database/format.rs:merge_databases_prefix_cache_to_path]
- Prefix-cache MergeSummary is read back from the published output file header [src/database/format.rs:merge_databases_prefix_cache_to_path]
- rather than inferred from route-local counters [src/database/format.rs:merge_databases_prefix_cache_to_path]

### RKDB V3 format (`format_v3.rs`)

- Fixed 64B header LE: magic[0..4]=DATABASE_MAGIC, u16 ver=3 @4, u16 k @6, flags @8, key_bytes @9, codec @10, prefix_bits @11 [src/database/format_v3.rs:V3Header]
- Fixed header continued: u32 default_block_keys @12, u64 data/index/meta/file_size @16/24/32/40 [src/database/format_v3.rs:V3Header]
- Fixed header end: u64 total_distinct @48, u64 total_observations @56 [src/database/format_v3.rs:V3Header]
- validate_fixed: k in 1..=64, key_bytes==ceil(2k/8), prefix_bits==min(2k,14,max(k,2)), sorted bit set [src/database/format_v3.rs:V3Header]
- validate_fixed also enforces flags only 0b11, default_block_keys in 1..=512, codec in {0,1,2} [src/database/format_v3.rs:V3Header]
- decode_fixed checks DATABASE_MAGIC and version==3 [src/database/format_v3.rs:V3Header]
- bucket_count, split_tree_hash, bucket_skew_max_mean are materialized from Meta TLV not fixed header [src/database/format_v3.rs:V3Header]
- Bucket entry 48B LE: u32 bucket_id @0, u32 block_count @4, u64 record_count @8, u64 data_offset @16 [src/database/format_v3.rs:V3BucketEntry]
- Bucket entry continued: u64 byte_len @24, u128 first_key LE @32 [src/database/format_v3.rs:V3BucketEntry]
- TLV section: "RKMT" @0, u16 META_VERSION=1 @4, u16 entry_count @6, u32 total_bytes @8 [src/database/format_v3.rs:decode_tlv_map]
- TLV entries are (u16 tag LE, u32 val_len LE, bytes) with strictly ascending unique tags and exact total_bytes [src/database/format_v3.rs:decode_tlv_map]
- TLV input_digests encoded as 40B records (u64 size LE + 32B sha256) sorted by sha256 then size [src/database/format_v3.rs:V3Metadata]
- build_params JSON must match recomputed params with format_version=3 and sorted BTreeMap keys [src/database/format_v3.rs:V3Metadata]
- TLV common meta: k and canonical match header, canonical byte 0/1, min_count<=max_count, digests len %40==0 [src/database/format_v3.rs:decode_common_meta]
- extra_tags must not collide with known tags on encode [src/database/format_v3.rs:V3Metadata]
- Section order: meta_offset>=64, meta_offset<=data_offset<=index_offset<=file_size, index_offset!=0, file_size==slice len [src/database/format_v3.rs:parse_v3_structure]
- Padding bytes between Meta TLV end and data_offset must all be zero [src/database/format_v3.rs:parse_v3_structure]
- codec==CODEC_GZIP (1) rejected for direct slice/mmap open with 'convert --decompress' hint [src/database/format_v3.rs:parse_v3_structure]
- Directory header 16B: "RKIX" @0, u16 version=1 @4, u16 entry_bytes=48 @6 [src/database/format_v3.rs:parse_v3_structure]
- Directory header continued: u32 bucket_count @8 (==TLV bucket_count), u32 index_total_bytes @12 (==file_size-index_offset) [src/database/format_v3.rs:parse_v3_structure]
- Directory layout: 16B header + bucket_count*48B entries + total_blocks*u32 LE relative offsets filling to EOF [src/database/format_v3.rs:parse_v3_structure]
- Index section ends at file_size [src/database/format_v3.rs:parse_v3_structure]
- Bucket entries non-empty (record_count, byte_len, block_count >0) [src/database/format_v3.rs:parse_v3_structure]
- block_count==ceil(record_count/default_block_keys); bucket_id and first_key strictly increasing [src/database/format_v3.rs:parse_v3_structure]
- Sum of bucket record_count == header total_distinct [src/database/format_v3.rs:parse_v3_structure]
- Bucket first_key within 2k bits and bucket_id_of(first_key)==bucket_id [src/database/format_v3.rs:parse_v3_structure]
- Bucket data contiguous from data_offset to index_offset (empty buckets require data_offset==index_offset and total_distinct==0) [src/database/format_v3.rs:parse_v3_structure]
- Block rel offsets per bucket start at 0, strictly increasing, <bucket byte_len [src/database/format_v3.rs:parse_v3_structure]
- Blocks are contiguous and last end == bucket byte_len; sum block rec_cnt == bucket record_count [src/database/format_v3.rs:parse_v3_structure]
- Plain block (8B header + key_bytes first_key BE): byte0 count_width in {1,2,4,8}, byte1==0 [src/database/format_v3.rs:parse_v3_structure]
- Plain block continued: u16 rec_cnt @2 in 1..=default_block_keys, u32 block_bytes @4 == 8+rec_cnt*(key_bytes+cw) [src/database/format_v3.rs:parse_v3_structure]
- Non-final blocks in a bucket must have rec_cnt == default_block_keys; first_key stored big-endian at byte offset 8 [src/database/format_v3.rs:parse_v3_structure]
- Zlib-block codec (2) blocks: bh[0]==0, bh[1] in {1=delta-zlib, 2=raw}, body_len u32 @4 >= 1+rec_cnt [src/database/format_v3.rs:parse_v3_structure]
- Zlib-block subver 2 physical span==8+kb+body_len [src/database/format_v3.rs:parse_v3_structure]
- Zlib-block first_key ascending (block0==bucket first_key) and inside bucket prefix [src/database/format_v3.rs:parse_v3_structure]
- Keys are ceil(2k/8) big-endian with k<=64 (k=64 uses 16 bytes; max_key_exclusive sentinel 0 means 2^128) [src/database/format_v3.rs:key_in_k_range]
- Counts are little-endian per module format contract [src/database/format_v3.rs:key_in_k_range]
- Uncompressed block layout has 8-byte header [count_width:u8, 0:u8, record_count:u16 LE, block_bytes:u32 LE] [src/database/format_v3.rs:V3Writer::flush_block]
- Uncompressed block header is followed by fixed-stride records [src/database/format_v3.rs:V3Writer::flush_block]
- Record key is low key_bytes of 16-byte big-endian u128; count is unsigned little-endian of width 1, 2, 4 or 8 [src/database/format_v3.rs:decode_v3_record_at]
- Other count widths and stored count 0 are errors [src/database/format_v3.rs:decode_v3_record_at]
- Count width uses count_width_for_max on block maximum count; stride is key_bytes+count_width [src/database/format_v3.rs:V3SliceView::block_record_span]
- Block byte span must be an exact multiple of stride [src/database/format_v3.rs:V3SliceView::block_record_span]
- Block records and relative offsets are contiguous: block span runs from rel_offsets[j] to rel_offsets[j+1] [src/database/format_v3.rs:V3SliceView::decode_cblock]
- Last block span runs to bucket byte_len [src/database/format_v3.rs:V3SliceView::decode_cblock]
- CODEC_ZLIB_BLOCKS spans decode via decode_zlib_block_bytes using key_bytes and default_block_keys [src/database/format_v3.rs:V3SliceView::decode_cblock]
- Decoded compressed blocks may be cached by global block index [src/database/format_v3.rs:V3SliceView::decode_cblock]
- probe rejects out-of-k-range keys as Ok(None) and binary-searches bucket first_key then block first_key [src/database/format_v3.rs:V3SliceView::probe]
- Uncompressed probe calls probe_sorted_slice with KeyByteOrder::BigEndian on exactly one block [src/database/format_v3.rs:V3SliceView::probe]
- probe_str requires exact k ASCII A/C/G/T characters after uppercase conversion [src/database/format_v3.rs:V3FileReader::probe_str]
- Canonical databases canonicalize the encoded probe_str key before probing [src/database/format_v3.rs:V3FileReader::probe_str]
- entry_at requires global_index < header.total_distinct [src/database/format_v3.rs:V3SliceView::entry_at]
- entry_at maps within-bucket index to block/in-block positions by integer div/rem of default_block_keys [src/database/format_v3.rs:V3SliceView::entry_at]
- for_each_range clamps end to total_distinct and treats [start,end) as half-open [src/database/format_v3.rs:V3SliceView::for_each_range]
- for_each_range invokes callbacks in bucket, block and record order [src/database/format_v3.rs:V3SliceView::for_each_range]
- V3FileReader::open requires at least 64 file bytes and maps read-only [src/database/format_v3.rs:V3FileReader::open]
- V3FileReader::open relies on parse_v3_structure validation plus bounds-checked slice access [src/database/format_v3.rs:V3FileReader::open]
- read_v3_header_and_meta requires header file_size to equal actual length and meta_offset>=64 [src/database/format_v3.rs:read_v3_header_and_meta]
- meta_offset must be below min(data_offset,index_offset) and file_size [src/database/format_v3.rs:read_v3_header_and_meta]
- read_v3_header_and_meta requires RKMT magic and TLV total_bytes within section bounds [src/database/format_v3.rs:read_v3_header_and_meta]
- V3Writer::push requires key_in_k_range, count>=1 and key strictly greater than last_key [src/database/format_v3.rs:V3Writer::push]
- bucket_id must increase when bucket changes and empty buckets cannot close [src/database/format_v3.rs:V3Writer::push]
- Blocks flush at header.default_block_keys (512 default) [src/database/format_v3.rs:V3Writer::flush_block]
- Bucket/relative offsets, record counts and total_distinct/observations use checked arithmetic [src/database/format_v3.rs:V3Writer::flush_block]
- Data starts at align8(64+meta_len) with zero padding [src/database/format_v3.rs:V3Writer::new]
- finish leaves empty data section empty (index_offset=data_offset) [src/database/format_v3.rs:V3Writer::finish]
- Final Meta TLV length must equal placeholder length [src/database/format_v3.rs:V3Writer::finish]
- Directory header: RKIX, DIR_VERSION at 4, entry size at 6, bucket_count at 8, total index bytes at 12 [src/database/format_v3.rs:V3Writer::finish]
- Directory is followed by 48-byte entries then LE u32 relative block offsets, with index size <4GiB [src/database/format_v3.rs:V3Writer::finish]
- Metadata digests sort by sha256 then size; default strand is both when canonical else forward [src/database/format_v3.rs:V3Writer::new]
- Final metadata backfills bucket_count, FNV-1a layout hash, skew=max/mean record count and empty_bucket_count [src/database/format_v3.rs:compute_layout_hash_and_skew]
- write_sorted_u64_runs_v3_to_file expects k<=32 and ascending runs [src/database/format_v3.rs:write_sorted_u64_runs_v3_to_file]
- Cross-run equal keys merge with checked_add; a duplicate within one run reaches V3Writer::push and fails strict ordering [src/database/format_v3.rs:write_sorted_u64_runs_v3_to_file]
- Parallel range splits fall on bucket_unit boundaries and process in bounded waves preserving global order [src/database/format_v3.rs:write_sorted_u64_runs_v3_to_file]
- Plain block header: [0]=count_width (1/2/4/8), [1]=0, [2..4]=rec_n u16 LE, [4..8]=block_bytes u32 LE [src/database/format_v3.rs:encode_v3_block_pairs]
- Plain block records are kb-byte BE key (low kb bytes of u128 BE) + LE count [src/database/format_v3.rs:encode_v3_block_pairs]
- Plain block rec_n must be 1..=min(DEFAULT_BLOCK_KEYS, u16::MAX) [src/database/format_v3.rs:encode_v3_block_pairs]
- Plain block counts >= 1; count width chosen from max count via count_width_for_max [src/database/format_v3.rs:encode_v3_block_pairs]
- Blocks never cross bucket_id boundaries and chunk by DEFAULT_BLOCK_KEYS [src/database/format_v3.rs:encode_v3_pairs_into_buffer]
- rel offsets are relative to bucket start, data_offset absolute/buffer-relative [src/database/format_v3.rs:encode_v3_pairs_into_buffer]
- Index layout: RKIX magic, u16 DIR_VERSION @4, u16 entry size @6, u32 bucket_count @8 [src/database/format_v3.rs:write_v3_index_header_meta]
- Index u32 total bytes @12 (must fit u32); then bucket entries and u32 LE relative block offsets [src/database/format_v3.rs:write_v3_index_header_meta]
- Parallel range write requires boundaries on bucket_id or block boundaries [src/database/format_v3.rs:write_v3_parallel_from_sorted_ranges]
- Adjacent partial entries for same bucket merge with checked offset rebasing [src/database/format_v3.rs:write_v3_parallel_from_sorted_ranges]
- Parallel write total rel offsets must equal sum of block_counts [src/database/format_v3.rs:write_v3_parallel_from_sorted_ranges]
- dedup_and_sort_pairs sorts ascending by key and sums duplicate counts with checked u64 arithmetic [src/database/format_v3.rs:dedup_and_sort_pairs]
- dedup_and_sort_pairs retains only entries with summed count > 0 [src/database/format_v3.rs:dedup_and_sort_pairs]
- Compressed block header: [0]=0, [1]=CBLK_SUBVER or CBLK_SUBVER_RAW, [2..4]=rec_n u16 LE [src/database/format_v3.rs:decode_zlib_block_bytes]
- Compressed block [4..8]=body_len u32 LE (<=64 MiB); kb BE first_key bytes at offset 8, then payload [src/database/format_v3.rs:decode_zlib_block_bytes]
- Compressed body: byte 0 = cw (1/2/4/8), first count in cw-byte LE [src/database/format_v3.rs:decode_zlib_block_bytes]
- Compressed body then has rec_n-1 (u128 varint delta > 0) + cw-byte LE count pairs [src/database/format_v3.rs:decode_zlib_block_bytes]
- Varint <=18*7+1 bits without overflow; counts >= 1 and no trailing bytes [src/database/format_v3.rs:decode_zlib_block_bytes]
- Compressed encoder stores raw body (CBLK_SUBVER_RAW) when zlib level-3 output is not smaller [src/database/format_v3.rs:encode_zlib_block_bytes]
- Compressed blocks packed contiguously without alignment padding [src/database/format_v3.rs:encode_zlib_block_bytes]
- V3CompressedBlockWriter requires keys in 2k range, count >= 1, strictly increasing unique keys [src/database/format_v3.rs:V3CompressedBlockWriter]
- V3CompressedBlockWriter requires increasing bucket ids and 8-byte aligned data_offset [src/database/format_v3.rs:V3CompressedBlockWriter]
- V3CompressedBlockWriter final Meta TLV length must equal placeholder [src/database/format_v3.rs:V3CompressedBlockWriter]
- V3CompressedBlockWriter meta: codec=CODEC_ZLIB_BLOCKS, compress_param=BLOCK_ZLIB_COMPRESS_PARAM [src/database/format_v3.rs:V3CompressedBlockWriter]
- V3CompressedBlockWriter meta sorts input_digests, defaults strand 'both'/'forward', clears archive_* [src/database/format_v3.rs:V3CompressedBlockWriter]
- Gzip outer header: codec=CODEC_GZIP, meta_offset=FIXED_HEADER_SIZE [src/database/format_v3.rs:write_gzip_archive_from_file]
- Gzip data_offset=index_offset=payload_offset (after fixed header + archive TLV) [src/database/format_v3.rs:write_gzip_archive_from_file]
- Gzip outer file_size backfilled to total archive bytes [src/database/format_v3.rs:write_gzip_archive_from_file]
- Gzip decompression requires archive_uncompressed_size and archive_uncompressed_sha256 in TLV [src/database/format_v3.rs:decompress_gzip_archive_to_file]
- Gzip decompression refuses commit unless exact size and SHA-256 match (no extra bytes for file) [src/database/format_v3.rs:decompress_gzip_archive_to_file]

### Unified database reader (`reader.rs`)

- v2 open validates header (version 2, data_offset==42 via header.validate per module doc), computes expected_min=data_offset+total_kmers*record_size with checked math, requires exact length when index_offset==0 and at least expected_min otherwise [src/database/reader.rs:open_v2]
- v2 records are fixed 20-byte stride: 16-byte u128 LE key at [0..16] and 4-byte u32 LE count at [16..20] widened to u64, decoded via from_le_bytes on checked slices [src/database/reader.rs:decode_record_bytes]
- v2 pread point lookups binary-search 64-record windows (1280 bytes) and route using window last_key; unsorted v2 falls back to full linear scan returning the first match [src/database/reader.rs:v2_pread_point_probe]
- v2 slice probes use probe_sorted_slice with stride 20, key width 16, KeyByteOrder::LittleEndian [src/database/reader.rs:v2_slice_point_probe]
- v3 structure validation is delegated to V3FileReader::open (64B header, TLV, bucket directory, block offsets/headers; codec none, gzip rejected with decompress hint per doc/comments) [src/database/reader.rs:open_v3]
- v3 Pread mode is only selected when codec != CODEC_ZLIB_BLOCKS; otherwise v3 Pread falls back to the V3Mmap backend [src/database/reader.rs:open_v3]
- v3 pread block records start at block_header_offset + 8; byte 0 of block header is count_width and must be 1, 2, 4, or 8; record span must be a non-negative multiple of kb+cw [src/database/reader.rs:pread_v3_block_span]
- v3 pread keys are big-endian u128 (left-padded to 16 bytes from kb bytes); counts are little-endian for cw=2/4/8 (single byte for cw=1) and must be >=1 [src/database/reader.rs:decode_v3_key_count]
- v3 pread block buffers are capped at V3_MAX_BLOCK_REC_BYTES = 512*(16+8) = 12288 bytes; larger spans are rejected [src/database/reader.rs:V3_MAX_BLOCK_REC_BYTES]
- v3 point queries do O(log B) bucket binary search on first_key, O(log blocks) binary search on block first key using relative-offset subtable (abs_rec0 = data_offset+rel+8), then one BigEndian probe_sorted_slice [src/database/reader.rs:pread_v3_point_probe]
- v3 pread entry_at maps global index via bucket_prefix_distinct partition_point and block/in-block offsets using default_block_keys (idx_in_bucket/dbk and %dbk) [src/database/reader.rs:pread_v3_entry_at]
- External .jf/.kmc/.kff backends wrap pre-sorted unique (u128,u64) pairs in a synthetic version=2, sorted=true header and use binary search for query_encoded [src/database/reader.rs:open_sorted_external]
- open_with_mode rejects text databases (directs to TextDbReader) and large-k k>64 databases (usage error; directs to UnifiedQueryReader/query) [src/database/reader.rs:open_with_mode]
- entry_at rejects index >= header.total_kmers before backend access; for_each_range_inner and for_each_page clamp bounds to [0, total_kmers] and treat start>=end or limit==Some(0) as empty [src/database/reader.rs:entry_at]
- query_kmer uppercases ASCII, requires byte length == k and only A/C/G/T, encodes u128 and applies canonical_kmer_u128 iff header.canonical; query_encoded itself performs no canonicalization [src/database/reader.rs:query_kmer]
- prefix_bounds trims prefix, treats empty trimmed prefix and prefix length > k as empty results; longer-than-k non-empty prefixes are not matched; invalid non-ACGT bytes error [src/database/reader.rs:prefix_bounds]
- Unsorted query_prefix sorts matches lexicographically, whereas query_prefix_stream preserves file/range order; query_pattern always sorts its output lexicographically and enforces ast.len()==k for wildcard patterns [src/database/reader.rs:query_prefix]

### Query engines (`query.rs`)

- DatabaseHeader::validate must pass; expected_min_len=data_offset+total_kmers*record_size checked arithmetic; index_offset==0 requires file_len==expected_min_len, otherwise file_len>=expected_min_len [src/database/query.rs:DatabaseQuery::open]
- DatabaseQuery disk binary search seeks to data_offset + index*20 and binary-searches only when header.sorted; unsorted databases use linear scan [src/database/query.rs:DatabaseQuery]
- Query strings must have byte length header.kmer_size for DatabaseQuery; keys are encoded and canonicalized iff header.canonical [src/database/query.rs:DatabaseQuery]
- query_multiple preserves input order and duplicates and uses 0 for missing keys; unsorted non-preloaded batches use one scan with HashMap of needed keys [src/database/query.rs:DatabaseQuery::query_multiple]
- UnifiedQueryReader SortedExternal expects pairs sorted by encoded u128 key; wrong length or invalid ACGT encoding returns Ok(None), and canonicalization follows info.canonical [src/database/query.rs:UnifiedQueryReader::query_kmer]
- UnifiedQueryReader LargeK checks exact r.k() byte length, parses BigKmer ACGT bytes (invalid -> Ok(None)), and applies canonical_key when r.canonical() [src/database/query.rs:UnifiedQueryReader::query_kmer]
- KmerQuery::query fails if database.file_path is None; returns kmer.to_uppercase() with found=true/count on hit and count=0/found=false on miss [src/database/query.rs:KmerQuery::query]

### Batch query service (`query_service.rs`)

- Valid tokens are uppercased for output; run_tokens Error policy and any zero-valid-key batch return Err (exit_code=4) before producing output bytes [src/database/query_service.rs:QueryService::run_tokens]
- Zero policy emits raw invalid token with count 0 unless only_present filters it; Skip omits invalid tokens; --only-present also drops valid count==0 rows [src/database/query_service.rs:QueryService::run_tokens]
- query_valid_upper sorts and dedups probe keys, requires query_multiple result count == unique count, and maps back to original order/multiplicity (missing -> 0) [src/database/query_service.rs:QueryService::query_valid_upper]
- RowFormatter emits CSV header key,count\n once, quotes CSV fields containing , " \n \r (doubling quotes), and finishes JSON as [...]\n even when empty [src/database/query_service.rs:RowFormatter]

### Text format & kind detection (`text_reader.rs`)

- Text header must be 6 space-separated tokens '# rustkmer-text v1 k=<1..=64> canonical=<0|1> total=<u64>'; bare headerless TSV is rejected [src/database/text_reader.rs:parse_header_line]
- Text body rules: no NUL, every line LF-terminated (one trailing CR stripped), no blank/'#' lines, one TAB, seq k uppercase ACGT, count digits fitting u32 [src/database/text_reader.rs:from_file]
- Text keys globally unique; canonical=1 requires canonical_kmer==encoded key; actual row count must equal total and never exceed it [src/database/text_reader.rs:from_file]
- Text estimated memory (total * (4*k+48)) must not exceed 8 GiB budget; failure advises convert to .rkdb [src/database/text_reader.rs:from_file]
- TextDbReader synthesized header has magic DATABASE_MAGIC, version DATABASE_VERSION, sorted=false, data_offset=42, index_offset=0 [src/database/text_reader.rs:from_file]
- query_kmer returns Ok(None) on wrong length or non-ACGT input; canonicalizes query when header.canonical is true [src/database/text_reader.rs:query_kmer]
- detect_database_file_kind checks 8-byte LargeK magic before 4-byte RKDB; RKDB u16 LE version at 4..6 == 3 gives BinaryV3 else Binary; RKDB never falls back to text [src/database/text_reader.rs:detect_database_file_kind]
- resolve_db_kind hint Rkdb accepts Binary, BinaryV3, and LargeK; Jf/Kmc/Kff require exact match; mismatch returns invalid_input error [src/database/text_reader.rs:resolve_db_kind]

### Cross-format pair/summary IO (`pairs_io.rs`)

- Summary format_version is 2 for v2, 3 for v3, source version for text, 0 for Jellyfish/KMC/KFF, and LARGEK_FORMAT_VERSION for LargeK; Jellyfish/KMC report sorted=false. [src/database/pairs_io.rs:read_db_summary_info_with_format]
- read_db_pairs_u64 widens v2 u32 counts to u64, sorts by key if needed, merges duplicate keys with checked u64 addition (overflow errors), and removes zero counts. [src/database/pairs_io.rs:read_db_pairs_u64_with_format]
- read_db_pairs_u64 rejects LargeK with a usage error and relies on V3FileReader to reject compressed v3 archives with a decompression hint. [src/database/pairs_io.rs:read_db_pairs_u64_with_format]

### Sorted-slice probing (`probe.rs`)

- probe_sorted_slice requires stride>0, key_bytes in 1..=16, and stride>=key_bytes; bytes contain headerless fixed-stride records with the key first. [src/database/probe.rs:probe_sorted_slice]
- probe_sorted_slice decodes exactly key_bytes in BigEndian or LittleEndian order, ignores trailing record bytes, and uses floor(bytes.len()/stride) records. [src/database/probe.rs:probe_sorted_slice]
- probe_sorted_slice assumes ascending keys and returns the first matching record's checked start offset (lo*stride), or None on miss/invalid parameters/truncated access. [src/database/probe.rs:probe_sorted_slice]
- IndexStatsAtomic counter updates and snapshots use Ordering::Relaxed; reset stores zero to all six counters. [src/database/probe.rs:IndexStatsAtomic]

### In-memory index & statistics helpers (`index.rs`)

- DatabaseIndex::build_from_entries inserts into a HashMap, so later entries with the same kmer overwrite earlier counts; query is exact-key lookup. [src/database/index.rs:build_from_entries]
- KmerSorter sorts by entry.kmer ascending; is_sorted permits equal adjacent keys (windows w[0].kmer <= w[1].kmer). [src/database/index.rs:KmerSorter]
- calculate_stats returns default all-zero statistics for empty input; even-count median is integer-averaged and percentiles use integer floor indices. [src/database/index.rs:calculate_stats]

### External mmap index readers (`external_index.rs`)

- .jf layout: first 9 bytes are ASCII decimal JSON-header byte length, followed by JSON; body records have stride key_bytes+counter_bytes at data_offset [src/database/external_index.rs:JfIndexReader::open]
- .jf header validation requires integer size that is nonzero power of two and nonempty integer array matrix1.columns [src/database/external_index.rs:JfIndexReader::open]
- .jf body bounds require data_offset + distinct*stride <= mmap.len() with checked multiplication [src/database/external_index.rs:JfIndexReader::open]
- .jf bucket position is matrix_times(key, columns) & (size-1); sampled positions must be nondecreasing or open errors [src/database/external_index.rs:JfIndexReader::pos_at]
- .jf query requires kmer byte length == k and valid encoding; canonicalizes if hdr.canonical, sums cnt>0 in target bucket, and returns None when total is 0 [src/database/external_index.rs:JfIndexReader::query_str]
- build_info sets DatabaseHeader.version = 2, sorted = true, total = distinct, and canonical from header [src/database/external_index.rs:build_info]

### Jellyfish format (`jf_format.rs`)

- .jf layout: 9-byte ASCII decimal hsize then hsize-byte JSON padded with NUL; body at 9+hsize of key_bytes LE key (right-aligned 2*k bits, A=0,C=1,G=2,T=3) + counter_bytes LE count [src/database/jf_format.rs:JfHeader]
- read_jf_header validation: hsize in 2..=64 MiB, data_offset <= file_size, format=="binary/sorted", key_len even 2..=128, counter_len 1..=8, canonical bool, body_len % stride == 0 [src/database/jf_format.rs:read_jf_header]
- read_jf_pairs returns strictly ascending unique internal u128 keys, skips zero counts, merges duplicate keys with checked u64 addition (overflow errors) [src/database/jf_format.rs:read_jf_pairs]
- matrix_times XORs columns[c-1-b] for each set bit b of kv, matching Jellyfish RectangularBinaryMatrix::times_loop [src/database/jf_format.rs:matrix_times]
- write_jf_file: k in 1..=64, masks keys to 2k bits, merges via BTreeMap with checked u64 add, omits zeros, counter width 4 if max<=u32::MAX else 8 [src/database/jf_format.rs:write_jf_file]
- write_jf_file sorts records by (pos, kv) with pos=matrix_times & (size-1), size=next_pow2(max(2n,1024)), and NUL-pads header so 9+hsize is 8-byte aligned [src/database/jf_format.rs:write_jf_file]

### KMC format (`kmc_format.rs`)

- KMC markers: .kmc_pre first/last 4 bytes "KMCP", .kmc_suf first/last 4 bytes "KMCS"; minimum file sizes pre>=80, suf>=8 [src/database/kmc_format.rs:parse_kmc_layout_for_path]
- KMC trailer at pre_len-12 holds u32 LE kmc_version (0 or 0x200 only) and header_offset byte at trailer[4]; header_offset>=37 and hpos=pre_len-(header_offset+8) [src/database/kmc_format.rs:parse_kmc_layout_for_path]
- KMC parameter header fields are little-endian u32 (u64 total_kmers; u8 both_raw); signature_len present only for 0x200; version 0 reads extra u32 high word of max_count; canonical = both_raw==0 [src/database/kmc_format.rs:parse_kmc_layout_for_path]
- KMC parameter validation: k in 1..=64, mode==0, counter_size<=8, lut_prefix_len<=k with (k-lut_prefix_len)%4==0 and <31; suf_size=(k-lut_prefix_len)/4 [src/database/kmc_format.rs:parse_kmc_layout_for_path]
- KMC suffix check: total_kmers*(suf_size+counter_size) <= suf_len-8; for 0x200 signature_len<31 and LUT size derived from pre_len-12 minus sig_map ((1<<2*sig_len)+1)*4 bytes minus (header_offset+8), divided by 8; for v0 LUT size = 1<<(2*lut_prefix_len) [src/database/kmc_format.rs:parse_kmc_layout_for_path]
- KMC LUT sits at byte offset 12 as u64 LE entries and lut_end<=pre_len; v0 overwrites last LUT entry with total_kmers [src/database/kmc_format.rs:read_kmc_pairs]
- KMC records read from suf_mmap[4..total*rec_size+4]: suffix bytes assembled big-endian into u128, ORed with (lut_pos & pre_mask)<<suf_bits; counter is counter_size LE bytes (default 1 if counter_size==0) [src/database/kmc_format.rs:read_kmc_pairs]
- KMC filtering keeps cnt in [min_count,max_count] (when counter_size!=0) and cnt>0; output pairs sorted ascending by key with duplicates summed via checked u64 add (overflow errors) [src/database/kmc_format.rs:read_kmc_pairs]

### KFF format (`kff_format.rs`)

- File header is 12 bytes: 'KFF' (3B), major=1 (1B), minor (1B), encoding (1B, 0x1b=A:0,C:1,G:2,T:3), U flag (1B), C flag (1B), free_size u32 BE + free block bytes; all multi-byte ints big-endian [src/database/kff_format.rs:scan_kff]
- File minimum size is 15 bytes and last 3 bytes must be trailing 'KFF' marker; data_end = file_size - 3 and section stream must end exactly at data_end [src/database/kff_format.rs:scan_kff]
- Encoding byte bits 7..6,5..4,3..2,1..0 hold codes for A,C,G,T and must be a permutation of 0..=3; decoding maps 2-bit symbols to A=0,C=1,G=2,T=3 [src/database/kff_format.rs:validate_encoding]
- 'v' section: 'v' + nb_vars u64 BE + (name NUL-terminated up to 4096 bytes UTF-8 + value u64 BE); replaces current scope; first k must be 1..=64 [src/database/kff_format.rs:scan_kff]
- 'r' raw section requires scope k (1..=64, single k across file), max>0, data_size<=8; nb_blocks u64 BE; block n omitted (=1) when max<=1 else BE uint width 1/2/4/8 by max, with 1<=n<=max [src/database/kff_format.rs:scan_kff]
- Raw block seq is n+k-1 bases 2-bit packed right-aligned in ceil(2*(n+k-1)/8) bytes (kmer j at bases j..j+k), followed by n*data_size BE count bytes; zero counts skipped [src/database/kff_format.rs:scan_kff]
- 'i' index section: 'i' + nb_sections u64 BE + nb_sections*(u8 section_type + i64 BE delta relative to index end) + i64 BE next_index; skipped via checked 9*nb_sections+8 size [src/database/kff_format.rs:scan_kff]
- Only 'v', 'r', 'i' sections supported: 'm' minimizer sections and unknown section tags are rejected with invalid-input errors [src/database/kff_format.rs:scan_kff]
- read_kff_pairs keys are right-aligned low 2*k bits u128 (A=0,C=1,G=2,T=3); duplicates merged via checked u64 add (overflow errors), strictly ascending after parallel sort, zero counts omitted [src/database/kff_format.rs:scan_kff]
- read_kff_pairs preserves file's canonicality: C=1 yields min(s,rc(s)) canonical keys and C=0 yields forward-strand keys; flags U and C come from header bytes !=0 [src/database/kff_format.rs:read_kff_pairs]
- write_kff_file requires k in 1..=64; masks keys to 2*k bits (or rejects out-of-range in fast path), canonicalizes min(kmer,revcomp) when canonical=true, merges duplicates with checked_add, omits zero counts [src/database/kff_format.rs:write_kff_file]
- write_kff_file uses counter width cw=4 when max_count<=u32::MAX else 8; empty output writes min_count=1, max_count=u32::MAX, footer_max_count=u32::MAX; writes max=1 blocks with U=1 and ordered=1 [src/database/kff_format.rs:write_kff_file]

### Wildcard patterns (`pattern.rs`)

- Pattern compile uppercases and trims input; rejects empty patterns, invalid chars, unclosed/nested braces, non-N groups, and nonpositive or nondigit counts [src/database/pattern.rs:PatternAst::compile]
- Brace repeat count and total expanded length are each capped at 4096; bare braces {N} mean count 1 [src/database/pattern.rs:PatternAst::compile]
- PatternAst prefix is before first N and suffix after last N; when no N exists prefix == expanded and suffix is empty [src/database/pattern.rs:PatternAst::compile]
- PatternAst::matches checks kmer byte length equals expanded length and every non-N pattern byte equals the kmer byte [src/database/pattern.rs:PatternAst::matches]
- coarse_interval is Unbounded for empty prefix or shift >= 128; for prefix.len() >= kmer_size it encodes expanded; otherwise bounds are prefix_code << shift through start | (2^shift - 1) [src/database/pattern.rs:PatternAst::coarse_interval]

### Optimized prefix/pattern queries (`prefix_query_optimized.rs`)

- encode_prefix_to_range requires 1<=prefix.len()<=kmer_size; bounds are inclusive: start=enc<<(2*(k-len)), end=start|((1<<2*(k-len))-1), or (enc,enc) when remaining_bits==0 [src/database/prefix_query_optimized.rs:encode_prefix_to_range]
- extract_prefix_optimized trims/uppercases prefix, rejects non-ACGT with Err, returns empty Ok for empty or overlong prefix, and sorts unsorted-DB matches lexicographically [src/database/prefix_query_optimized.rs:extract_prefix_optimized]
- extract_pattern_optimized errors if ast.len() != database.kmer_size() and always returns matches sorted lexicographically by decoded k-mer string [src/database/prefix_query_optimized.rs:extract_pattern_optimized]
- Sorted-DB scans use binary-search slice bounds [lo,hi) honoring Included/Excluded bounds; unsorted DBs scan [0,entries.len()) and sort matches [src/database/prefix_query_optimized.rs:extract_pattern_optimized]

### Suffix & smart wildcard queries (`suffix_query.rs`)

- Suffix query rejects empty, non-ACGT (case-insensitive), or suffix longer than database kmer_size [src/database/suffix_query.rs:extract_kmers_by_suffix]
- Suffix and wildcard scan results are sorted lexicographically by decoded kmer string and total_matches equals matches.len() [src/database/suffix_query.rs:smart_wildcard_query]
- smart_wildcard_query requires ast.len() == kmer_size; no-wildcard queries call database.query_kmer while wildcard queries always scan all entries with ast.matches [src/database/suffix_query.rs:smart_wildcard_query]
- Strategy metadata chooses VariantGeneration for total_variants <= 16, then trailing-N PrefixMatching, leading-N SuffixMatching, interior HybridMatching, else scattered VariantGeneration [src/database/suffix_query.rs:decide_query_strategy]

### Merge configuration (`merge_config.rs`)

- MergeConfig::use_streaming has no routing effect; routing uses merge_mode or use_prefix_cache, with num_threads=0 meaning all cores per field docs. [src/database/merge_config.rs:MergeConfig]
- MergeConfig::default sets chunk_size=50_000_000, use_streaming=false, use_prefix_cache=false, num_threads=0, merge_mode="auto", and keep_intermediate/verbose=false. [src/database/merge_config.rs:MergeConfig]
- MergeStats::compression_ratio returns 1.0 when output_kmers==0; throughput returns 0.0 when merge_time is zero; total_input_kmers sums u64 counts. [src/database/merge_config.rs:MergeStats]

### Merge errors (`merge_error.rs`)

- MergeError recoverable variants are IncompatibleDatabase, IOError, InsufficientMemory, Interrupted, TempFileError, and Configuration; all others are non-recoverable. [src/database/merge_error.rs:is_recoverable]
- From<ProcessingError> maps to InvalidFormat and From<std::io::Error> to IOError, both with path="unknown"; the I/O conversion preserves source and message. [src/database/merge_error.rs:MergeError]

### Streaming external merge (`streaming_merge.rs`)

- Canonical .rkdb v2 data_offset is exactly 42; load_entries and DatabaseStreamIterator reject any other value instead of clamping [src/database/streaming_merge.rs:DatabaseStreamIterator::new]
- On-disk KmerEntry width is RECORD_SIZE=20 bytes: 16-byte little-endian u128 kmer followed by 4-byte little-endian u32 count [src/database/streaming_merge.rs:RECORD_SIZE]
- DatabaseStreamIterator yields min(chunk_size, remaining) records per successful next; remaining/current_pos update only after all records in the chunk read successfully [src/database/streaming_merge.rs:DatabaseStreamIterator]
- DatabaseStreamIterator::header returns a synthetic DatabaseHeader (magic/version constants, kmer_size=0, sorted=false, offsets=0, total_kmers=unique_kmers=remaining), not the source header [src/database/streaming_merge.rs:DatabaseStreamIterator::header]
- Temp file names are {prefix}_{micros_timestamp}_{next_file_id}.chunk where prefix is rustkmer_{operation}_{pid}; monotonic next_file_id prevents same-process name collisions [src/database/streaming_merge.rs:TempFileManager::create_temp_file]
- ExternalMerger chunk files contain bare records with no header or count; merge_sorted_chunks rejects any file length not divisible by RECORD_SIZE and rejects zero-record/unreadable-first-record chunks [src/database/streaming_merge.rs:ExternalMerger::merge_sorted_chunks]
- StreamingMergeIterator relies on chunk runs sorted by kmer and min-heap via reversed MergeItem::cmp to emit keys in ascending order, summing duplicates with checked u32 addition [src/database/streaming_merge.rs:StreamingMergeIterator]
- On u32 count overflow StreamingMergeIterator clears heap and current aggregate and returns Err; on non-UnexpectedEof refill read error it returns Err immediately without emitting partial current_kmer, and popped item is not requeued [src/database/streaming_merge.rs:StreamingMergeIterator]
- UnexpectedEof during StreamingMergeIterator refill is treated as normal end-of-run after whole-record chunk length validation [src/database/streaming_merge.rs:StreamingMergeIterator]

### Prefix-bucket external sort merge (`prefix_cache_merge.rs`)

- On-disk record is 20 bytes: u128 kmer LE (16B) + u32 count LE (4B); trailing bytes shorter than one record are ignored [src/database/prefix_cache_merge.rs:RECORD_SIZE]
- read_record_at decodes u128::from_le_bytes and u32::from_le_bytes at offset..offset+20 with no endianness fallback [src/database/prefix_cache_merge.rs:read_record_at]
- prefix_bits=8 and num_buckets=256; bucket index is high 8 bits of right-aligned key: (kmer >> 2*kmer_size.saturating_sub(4)) & 0xFF, monotone in key [src/database/prefix_cache_merge.rs:get_prefix_4mer]
- All inputs must share identical kmer_size (else Err); output canonical = OR of all input header canonical flags; total_kmers read from first header [src/database/prefix_cache_merge.rs:ExternalSortMerger::new]
- When output canonical, each record is canonicalized via canonical_kmer_u128 BEFORE bucketing so bucket key == sort key == stored key [src/database/prefix_cache_merge.rs:split_files_by_prefix]
- Mixed-canonical inputs (folded canonical=true with >=1 non-canonical header) force merge_mode to 'memory' so hashmap writer guarantees sorted output [src/database/prefix_cache_merge.rs:ExternalSortMerger::new]
- Hashmap writer sums counts via checked_add (u32 overflow -> ProcessingError::overflow) and writes unique kmers sorted ascending [src/database/prefix_cache_merge.rs:merge_single_prefix_hashmap]
- Streaming writer requires each shard non-decreasing (rejects kmer < prev, equal keys allowed) and merges duplicate runs with checked_add [src/database/prefix_cache_merge.rs:merge_single_prefix_streaming]
- Bucket writer choice: 'streaming' forces streaming, 'memory' forces hashmap, else hashmap iff total shard bytes <= merge_buffer_mb*1_000_000 [src/database/prefix_cache_merge.rs:merge_prefix_buckets]
- Shards removed after bucket merge iff !keep_intermediate && result.is_ok(); failed bucket shards are always preserved [src/database/prefix_cache_merge.rs:should_remove_shards]
- Any bucket failure aborts merge before concatenation; overflow errors (exit code 5) are converted to ProcessingError::overflow [src/database/prefix_cache_merge.rs:merge_prefix_buckets]
- Streaming batch reader keeps sub-record tail across 4_000_000-byte batches and returns Err on mid-shard IO error rather than treating as EOF [src/database/prefix_cache_merge.rs:read_batch_from_file_sync]
- Concatenation verifies writer-emitted record count equals copied record count and merged prefix set equals buckets_seen, else Err [src/database/prefix_cache_merge.rs:concatenate_final_output]
- Output header: magic RKDB, version 2, data_offset 42, index_offset 0, sorted=true, total_kmers=unique_kmers=data_size/20, file_size=42+data_size [src/database/prefix_cache_merge.rs:concatenate_final_output]

### Memory monitoring (`memory.rs`)

- MemoryConstraint allowed usage is max(max_usage, input_size*relative_to_input); exceeded and warning checks use strict >, with warning limit scaled by warning_threshold. [src/database/memory.rs:MemoryConstraint]
- MemoryMonitor::record_reading only raises stored peak; current_stats reports max(stored peak,current) without mutating stored peak, and increase is current minus initial. [src/database/memory.rs:MemoryMonitor]

### Database statistics (`stats.rs`)

- Duration serde format is u64 milliseconds; deserialize reconstructs Duration::from_millis [src/database/stats.rs:serialize_duration]
- add_count adds count to total_kmers, increments unique_kmers by 1, accumulates sum_counts in u128, and records histogram when count <= 1000 or histogram.len() < max_bins [src/database/stats.rs:StreamingStatsProcessor::add_count]
- frequency_distribution returns None unless detailed and unique_kmers > 0; if max-min > max_bins it returns sorted observed bins, else zero-filled min..=max [src/database/stats.rs:StreamingStatsProcessor::frequency_distribution]
- finalize sets min_count = 0 when no counts exist and memory_peak_bytes = 0; mean is 0.0 for empty input [src/database/stats.rs:StreamingStatsProcessor::finalize]

### Merge temp lifecycle (`temp_lifecycle.rs`)

- Merge subdirs use MERGE_TEMP_PREFIX plus 8 random bytes; loose chunk selection requires both a CHUNK_FILE_PREFIXES prefix and CHUNK_FILE_SUFFIX [src/database/temp_lifecycle.rs:create_merge_temp_subdir]
- Sweep cutoff is now - ttl clamped to UNIX_EPOCH; entries with mtime >= cutoff are skipped and mtime must be strictly older than cutoff [src/database/temp_lifecycle.rs:sweep_stale_merge_dirs]
- Sweep uses entry.file_type() so only real files (chunk branch) or real dirs (prefix branch) qualify; symlinks and other types are refused [src/database/temp_lifecycle.rs:sweep_stale_merge_dirs]

## Side Effects

### RKDB v2 core (`format.rs`)

- from_file_path opens the file, reads metadata and seeks to data_offset [src/database/format.rs:RKDatabase::from_file_path]
- from_file_path performs buffered disk reads of all entries [src/database/format.rs:RKDatabase::from_file_path]
- read_header_of opens path and reads exactly the 42-byte header from disk without reading entry data [src/database/format.rs:RKDatabase::read_header_of]
- from_file_path_mapped opens a read-only memory-mapped DatabaseReader on path [src/database/format.rs:RKDatabase::from_file_path_mapped]
- from_file_path_mapped reads entries through page mappings [src/database/format.rs:RKDatabase::from_file_path_mapped]
- write_to_file uses AtomicFileWriter with staging creation, flush/fsync, and atomic rename [src/database/format.rs:RKDatabase::write_to_file]
- write_to_file allows overwrite and cleans staging files on error [src/database/format.rs:RKDatabase::write_to_file]
- estimate_total_kmers queries filesystem metadata on fallback [src/database/format.rs:RKDatabase::estimate_total_kmers]
- estimate_total_kmers emits log::warn! when header is unusable or total_kmers==0 [src/database/format.rs:RKDatabase::estimate_total_kmers]
- validate_compatibility_verbose emits log::info! messages [src/database/format.rs:RKDatabase::validate_compatibility_verbose]
- validate_compatibility_verbose logs info messages when verbose=true [src/database/format.rs:RKDatabase::validate_compatibility_verbose]
- KmerEntry write_to/read_from perform direct I/O on the caller-supplied writer/reader [src/database/format.rs:KmerEntry::write_to]
- DatabaseHeader write_to/read_from also perform direct I/O on caller-supplied reader/writer [src/database/format.rs:KmerEntry::write_to]
- merge_prologue calls sweep_stale_merge_dirs on config.temp_dir using DEFAULT_MERGE_TEMP_TTL [src/database/format.rs:merge_prologue]
- before creating current-merge shards [src/database/format.rs:merge_prologue]
- Route selection and validation emit log warnings/info; [src/database/format.rs:resolve_merge_route]
- prefix-cache use with merge_mode!='auto' logs a warning that merge_mode does not choose the route [src/database/format.rs:resolve_merge_route]
- Streaming merge loads inputs via ExternalMerger::sort_database with config.chunk_size and config.temp_dir, [src/database/format.rs:merge_databases_streaming_to_path]
- creating sorted external chunks before merging [src/database/format.rs:merge_databases_streaming_to_path]
- Streaming output is staged as '.rkdb-merge-*' in output_path's parent (or '.'), flushed, header-rewritten, sync_data'd, [src/database/format.rs:merge_databases_streaming_to_path]
- and atomically persisted via persist [src/database/format.rs:merge_databases_streaming_to_path]
- On streaming error, staging-file Drop cleanup removes the temporary file [src/database/format.rs:merge_databases_streaming_to_path]
- and leaves any pre-existing output_path unchanged [src/database/format.rs:merge_databases_streaming_to_path]
- Materializing shim writes non-in-memory output to 'merge_databases_materialized.rkdb' inside a fresh RAII merge temp subdir [src/database/format.rs:merge_databases]
- and reloads it once [src/database/format.rs:merge_databases]
- If temp-subdir creation fails, materializing shim writes a PID/timestamp-named file directly under config.temp_dir [src/database/format.rs:compat_materialization_target]
- and best-effort removes it after loading [src/database/format.rs:compat_materialization_target]
- In-memory route reads all input databases fully into RAM and may display indicatif progress bars when config.verbose is true [src/database/format.rs:merge_databases_inmemory]
- Prefix-cache route writes intermediate output as external_sort_merge_output.tmp inside its process-unique rustkmer-merge subdir when available [src/database/format.rs:merge_databases_prefix_cache_to_path]
- Prefix-cache intermediate is handed to output_path with std::fs::rename [src/database/format.rs:merge_databases_prefix_cache_to_path]
- while the merger and its TempDir remain alive [src/database/format.rs:merge_databases_prefix_cache_to_path]
- If prefix-cache rename fails (e.g. cross-device), it copies to a '.rkdb-merge-pc-*' staging file in the destination directory, [src/database/format.rs:merge_databases_prefix_cache_to_path]
- sync_data's, persists it, and removes temp_output [src/database/format.rs:merge_databases_prefix_cache_to_path]
- Prefix-cache ExternalSortMerger receives config.temp_dir, num_threads, merge_mode, and keep_intermediate, [src/database/format.rs:merge_databases_prefix_cache_to_path]
- which govern shard location and retention [src/database/format.rs:merge_databases_prefix_cache_to_path]

### RKDB V3 format (`format_v3.rs`)

- V3Metadata::new reads compile-time env CARGO_PKG_VERSION (env!) and optional RUSTKMER_GIT_SHA (option_env!) [src/database/format_v3.rs:V3Metadata]
- No runtime disk or mmap IO occurs in lines 1-1321; parsing and encoding are slice-only [src/database/format_v3.rs:V3Metadata]
- V3FileReader::open opens and stats the path and creates an unsafe read-only mmap of the whole file [src/database/format_v3.rs:V3FileReader::open]
- V3FileReader keeps File and Mmap alive together [src/database/format_v3.rs:V3FileReader::open]
- read_v3_header_and_meta opens/stats the file and performs seek/read_exact for header and TLV bytes [src/database/format_v3.rs:read_v3_header_and_meta]
- read_v3_header_and_meta allocates the TLV buffer [src/database/format_v3.rs:read_v3_header_and_meta]
- V3Writer::new writes placeholder 64-byte header, encoded Meta TLV and alignment zeros to target, then calls flush [src/database/format_v3.rs:V3Writer::new]
- V3Writer::flush_block and finish write block, directory, entry and offset bytes sequentially to W [src/database/format_v3.rs:V3Writer::flush_block]
- V3Writer::finish seeks to offset 0, overwrites header/meta and flushes but does not call sync_data [src/database/format_v3.rs:V3Writer::finish]
- pos_write_all uses FileExt::write_all_at on Unix and seek_write retry loop on Windows (error on 0-byte write) [src/database/format_v3.rs:pos_write_all]
- pos_write_all returns an error on unsupported targets [src/database/format_v3.rs:pos_write_all]
- write_sorted_u64_runs_v3_to_file writes prefix, data ranges, index and backfilled header/meta positionally, then sync_data [src/database/format_v3.rs:write_sorted_u64_runs_v3_to_file]
- Empty input writes a sequential in-memory v3 image at offset 0 then calls sync_data [src/database/format_v3.rs:write_sorted_u64_runs_v3_to_file]
- Parallel writing uses Rayon threads, clamping threads to 1..=64 for wave size and up to 64*8 target ranges [src/database/format_v3.rs:write_sorted_u64_runs_v3_to_file]
- CBlockCache locks a shared Mutex; first-lock poisoning is a miss, second-lock poisoning errors [src/database/format_v3.rs:CBlockCache]
- CBlockCache advances its AtomicUsize with Relaxed ordering [src/database/format_v3.rs:CBlockCache]
- V3SliceView::probe and uncompressed span/first-key paths mutate IndexStatsAtomic counters when stats are supplied [src/database/format_v3.rs:V3SliceView::probe]
- write_v3_index_header_meta performs positional disk writes of index, header at 0 and Meta TLV [src/database/format_v3.rs:write_v3_index_header_meta]
- write_v3_index_header_meta calls file.sync_data() after writing [src/database/format_v3.rs:write_v3_index_header_meta]
- write_v3_parallel_from_sorted_ranges creates a rayon ThreadPool with threads.max(1) threads [src/database/format_v3.rs:write_v3_parallel_from_sorted_ranges]
- write_v3_parallel_from_sorted_ranges writes wave batches in parallel via pos_write_all and syncs [src/database/format_v3.rs:write_v3_parallel_from_sorted_ranges]
- write_v3_parallel_from_sorted_ranges num_ranges==0 writes an empty V3Writer file [src/database/format_v3.rs:write_v3_parallel_from_sorted_ranges]
- Sorted and zlib-block file writers write via AtomicFileWriter and 4 MiB BufWriters [src/database/format_v3.rs:write_v3_sorted_to_file_with_policy]
- File writers duplicate handles and commit atomically (respecting NoClobber) [src/database/format_v3.rs:write_v3_sorted_to_file_with_policy]
- V3CompressedBlockWriter::new writes placeholder header/TLV/padding and flushes [src/database/format_v3.rs:V3CompressedBlockWriter]
- V3CompressedBlockWriter::finish seeks to 0, rewrites header and final Meta TLV, flushes [src/database/format_v3.rs:V3CompressedBlockWriter]
- transcode_v3_to_zlib_blocks_file opens V3FileReader with mmap_slice_view [src/database/format_v3.rs:transcode_v3_to_zlib_blocks_file]
- transcode_v3_to_zlib_blocks_file compresses 128-bucket batches on global rayon pool [src/database/format_v3.rs:transcode_v3_to_zlib_blocks_file]
- transcode_v3_to_zlib_blocks_file writes via AtomicFileWriter with 4 MiB BufWriter [src/database/format_v3.rs:transcode_v3_to_zlib_blocks_file]
- sha256_and_size_of_files opens and reads each file in parallel via rayon with 4 MiB buffers [src/database/format_v3.rs:sha256_and_size_of_files]
- sha256_and_size_of_files turns open/read failures into invalid_input errors [src/database/format_v3.rs:sha256_and_size_of_files]
- write_gzip_archive_from_file reads source twice (SHA-256 pass and gzip pass, 1 MiB buffers) [src/database/format_v3.rs:write_gzip_archive_from_file]
- write_gzip_archive_from_file backfills header via seek/write and atomically commits [src/database/format_v3.rs:write_gzip_archive_from_file]
- decompress_gzip_archive_to_file uses 256 KiB BufReader + MultiGzDecoder [src/database/format_v3.rs:decompress_gzip_archive_to_file]
- decompress_gzip_archive_to_file streams 1 MiB chunks into AtomicFileWriter, commits after verification [src/database/format_v3.rs:decompress_gzip_archive_to_file]

### Unified database reader (`reader.rs`)

- open_with_mode probes file kind on disk and invokes read_jf_pairs, read_kmc_pairs, or read_kff_pairs which read external database files [src/database/reader.rs:open_with_mode]
- open_v2 opens file read-only, reads exactly 42 header bytes, stats metadata, and for non-Pread modes creates an unsafe read-only Mmap over the file retaining the File handle [src/database/reader.rs:open_v2]
- open_v2 in Preload mode allocates and copies the mmap data slice [data_offset .. data_offset+expected record bytes] into a new Vec<u8> [src/database/reader.rs:open_v2]
- open_v3 calls V3FileReader::open (mmap-backed open) and in Preload mode copies mmap[data_offset..index_offset] into Vec<u8>; non-zlib Pread drops mmap and retains File only [src/database/reader.rs:open_v3]
- read_exact_at performs positional File::read_at on Unix or seek_read on Windows, retrying Interrupted and looping until full; zero-byte read yields an Unexpected EOF error [src/database/reader.rs:read_exact_at]
- v2 pread entry_at/range reads issue positional file reads: 20-byte records for entry_at and up to 1280-byte (64-record) heap windows per range batch [src/database/reader.rs:for_each_range_inner]
- v2_pread_point_probe performs binary search over 64-record windows, issuing one positional read per probe window into a stack buffer [src/database/reader.rs:v2_pread_point_probe]
- pread_v3_block_span reads 1 byte at block header to obtain count_width on each span lookup; pread_v3_entry_at then reads one record, and range scans read whole block slices [src/database/reader.rs:pread_v3_block_span]
- pread_v3_point_probe reads kb key bytes per block binary-search step plus target block record span from disk via read_exact_at [src/database/reader.rs:pread_v3_point_probe]
- Query methods and reset_index_stats mutate shared IndexStatsAtomic counters via interior mutability even through &self references [src/database/reader.rs:reset_index_stats]

### Query engines (`query.rs`)

- DatabaseQuery::open opens file read-only, reads header, stats file metadata, and reads all entries when preload=true [src/database/query.rs:DatabaseQuery::open]
- DatabaseQuery disk queries seek and read from the underlying file, mutating file cursor position [src/database/query.rs:DatabaseQuery::query_kmer]
- UnifiedQueryReader::open_with_format opens binary/text/LargeK files, an external-index mmap for JF (with fallback full pair reads for JF), and full pair reads for KMC/KFF (KMC has no mmap index path — it always materializes all pairs) [src/database/query.rs:UnifiedQueryReader::open_with_format]
- KmerQuery::query reopens and reads the database file from disk for every individual k-mer query, including inside query_multiple [src/database/query.rs:KmerQuery::query]

### Batch query service (`query_service.rs`)

- query_valid_upper and run_tokens issue database probe reads via self.reader.query_multiple on UnifiedQueryReader [src/database/query_service.rs:QueryService::query_valid_upper]

### Text format & kind detection (`text_reader.rs`)

- detect_database_file_kind checks path.is_file(), resolves KMC .kmc_pre paths when needed, and opens/reads leading bytes and first line from disk [src/database/text_reader.rs:detect_database_file_kind]
- TextDbReader::from_file opens and reads the entire text file from disk via BufReader and calls std::fs::metadata for file_size [src/database/text_reader.rs:from_file]

### Cross-format pair/summary IO (`pairs_io.rs`)

- read_db_summary_info_with_format opens/reads database files or headers for all supported formats, including text readers and LargeKReader::open. [src/database/pairs_io.rs:read_db_summary_info_with_format]
- read_db_pairs_u64_with_format reads full database contents via RKDatabase::from_file_path/all_kmers, V3FileReader, TextDbReader, format pair readers, or rejects LargeK. [src/database/pairs_io.rs:read_db_pairs_u64_with_format]

### Sorted-slice probing (`probe.rs`)

- IndexStatsAtomic methods mutate shared AtomicU64 counters via Relaxed fetch_add/store operations and read them via load. [src/database/probe.rs:IndexStatsAtomic]

### In-memory index & statistics helpers (`index.rs`)

- DatabaseStatistics::write_to_file creates/truncates the target file with File::create and writes the formatted statistics, mapping failures to FileWriteError. [src/database/index.rs:write_to_file]

### External mmap index readers (`external_index.rs`)

- map_ro_file opens a file and creates a read-only memory map via unsafe MmapOptions::new().map(&file) [src/database/external_index.rs:map_ro_file]
- JfIndexReader::open opens .jf twice, reads 9-byte and JSON header buffers with read_exact, seeks to start, and mmaps the whole file [src/database/external_index.rs:JfIndexReader::open]

### Jellyfish format (`jf_format.rs`)

- read_jf_header opens file, stats metadata, and reads 9-byte prefix plus hsize JSON bytes from disk [src/database/jf_format.rs:read_jf_header]
- read_jf_pairs reopens the file, seeks to hdr.data_offset, and reads records via 4 MiB BufReader in chunks of 65,536 records [src/database/jf_format.rs:read_jf_pairs]
- write_jf_file writes via AtomicFileWriter (4 MiB capacity) with caller OverwritePolicy and calls commit() for atomic disk replacement [src/database/jf_format.rs:write_jf_file]

### KMC format (`kmc_format.rs`)

- resolve_kmc_paths and kmc_files_exist stat the filesystem via Path::is_file to verify .kmc_pre and .kmc_suf exist [src/database/kmc_format.rs:resolve_kmc_paths]
- parse_kmc_layout_for_path (also via read_kmc_header) stats and opens .kmc_pre/.kmc_suf read-only and performs seek + read_exact header/trailer/LUT-bound reads [src/database/kmc_format.rs:parse_kmc_layout_for_path]
- read_kmc_pairs opens .kmc_pre/.kmc_suf, allocates LUT buffer from pre file offset 12, and creates an unsafe read-only memmap2 mapping of .kmc_suf; sorts pairs in parallel with rayon [src/database/kmc_format.rs:read_kmc_pairs]

### KFF format (`kff_format.rs`)

- scan_kff opens file read-only, stats it, seeks to end/start and section offsets via BufReader (1 MiB buffer), and reads sequentially; read_kff_header/read_kff_pairs trigger these disk reads [src/database/kff_format.rs:scan_kff]
- read_kff_pairs and write_kff_file use rayon parallel sorting (par_sort_unstable_by_key) for large pairsets (write threshold >=65,536) [src/database/kff_format.rs:write_kff_file]
- write_kff_file writes via AtomicFileWriter::with_capacity (4 MiB buffer) honoring OverwritePolicy (NoClobber -> exitcode 3), buffers records in 4 MiB Vec chunks, and calls atomic.commit() on success [src/database/kff_format.rs:write_kff_file]

### Prefix queries (`prefix_query.rs`)

- extract_kmers_by_prefix and extract_kmers_by_multiple_prefixes call database.all_kmers(), materializing database records before filtering. [src/database/prefix_query.rs:extract_kmers_by_prefix]

### Merge configuration (`merge_config.rs`)

- MergeConfig::default reads std::env::temp_dir() and get_default_memory_limit reads /proc/meminfo on Unix (50% MemTotal, else 32 GiB fallback). [src/database/merge_config.rs:MergeConfig]

### Merge errors (`merge_error.rs`)

- MergeError::recovery_suggestions performs string formatting/allocations only; user_friendly_message joins bullets into a new message without I/O. [src/database/merge_error.rs:user_friendly_message]

### Streaming external merge (`streaming_merge.rs`)

- DatabaseStreamIterator::new opens the input file and seeks to data_offset; Iterator::next performs sequential buffered disk reads [src/database/streaming_merge.rs:DatabaseStreamIterator::new]
- TempFileManager::create_temp_file calls File::create in temp_dir (creating or truncating the file); temp_dir itself is not created and must exist [src/database/streaming_merge.rs:TempFileManager::create_temp_file]
- TempFileManager::cleanup removes tracked files ignoring errors; Drop also removes them when auto_cleanup is true (default); with_cleanup(false) disables Drop removal [src/database/streaming_merge.rs:TempFileManager]
- ExternalMerger::sort_database writes and flushes sorted chunk files to temp_dir, then take_files transfers ownership of paths into self.temp_files so TempFileManager Drop does not delete them [src/database/streaming_merge.rs:ExternalMerger::sort_database]
- ExternalMerger::merge_sorted_chunks opens and stats every tracked chunk file before constructing StreamingMergeIterator [src/database/streaming_merge.rs:ExternalMerger::merge_sorted_chunks]
- StreamingMergeIterator::Drop clears file readers to close them and removes every path in _temp_files, emitting log::warn (not stdout) on removal failure [src/database/streaming_merge.rs:StreamingMergeIterator]

### Prefix-bucket external sort merge (`prefix_cache_merge.rs`)

- Constructor reads 42-byte headers via RKDatabase::read_header_of for each input and creates rustkmer-merge-<rand>/ subdir via create_merge_temp_subdir [src/database/prefix_cache_merge.rs:ExternalSortMerger::new]
- Phase 1 streams inputs via DatabaseStreamIterator and appends to ext_sort_<DNA>_file_<idx>.tmp shards via create+append OpenOptions [src/database/prefix_cache_merge.rs:split_files_by_prefix]
- Phase 2 runs rayon parallel bucket merges writing ext_sort_<DNA>_merged.tmp, deletes successful bucket shards unless keep_intermediate, flushes stdout [src/database/prefix_cache_merge.rs:merge_prefix_buckets]
- Uses AtomicU64/AtomicUsize SeqCst counters and Mutex<BTreeSet> (poison-recovering lock) for progress and integrity tracking [src/database/prefix_cache_merge.rs:merge_prefix_buckets]
- Merge and concatenation query system RAM via memory_info_bytes and log warnings when estimated memory exceeds available [src/database/prefix_cache_merge.rs:merge_single_prefix_hashmap]
- Hashmap and streaming writers call File::sync_all on merged bucket outputs; concatenation syncs temp data file [src/database/prefix_cache_merge.rs:merge_single_prefix_hashmap]
- Phase 3 writes ext_sort_final_data.tmp, removes merged buckets and temp data file if !keep_intermediate, writes output_path and <output_stem>.json metadata with SystemTime::now timestamps [src/database/prefix_cache_merge.rs:concatenate_final_output]
- Drop removes tracked shards and closes (recursively deletes) TempDir, or calls TempDir::keep to persist directory when keep_intermediate=true [src/database/prefix_cache_merge.rs:Drop]

### Memory monitoring (`memory.rs`)

- get_current_memory_usage on Unix reads /proc/self/status and parses VmRSS (multiplying KiB by 1024), falling back to a 10 MiB estimate. [src/database/memory.rs:get_current_memory_usage]
- MemoryMonitor construction and queries call get_current_memory_usage; record_reading mutates the monitor's peak field. [src/database/memory.rs:MemoryMonitor]

### Merge temp lifecycle (`temp_lifecycle.rs`)

- create_merge_temp_subdir creates a directory on disk in parent via tempfile::Builder; dropping the returned TempDir recursively removes it [src/database/temp_lifecycle.rs:create_merge_temp_subdir]
- sweep_stale_merge_dirs reads temp_dir entries and metadata, deletes stale chunk files with remove_file and stale dirs with remove_dir_all [src/database/temp_lifecycle.rs:sweep_stale_merge_dirs]
- sweep_stale_merge_dirs emits log::debug, log::warn, and log::info messages for skipped paths, stat/removal failures, and reclaimed artifacts [src/database/temp_lifecycle.rs:sweep_stale_merge_dirs]

## Verification

- Run: `cargo test --offline --locked`
