//! Database functionality for k-mer storage and querying
//!
//! Provides efficient storage and retrieval of k-mer counts with
//! support for indexed binary format and high-performance query operations.

pub mod external_index;
pub mod format;
pub mod format_v3;
pub mod index;
pub mod jf_format;
pub mod kff_format;
pub mod kmc_format;
pub mod memory;
pub mod merge_config;
pub mod merge_error;
pub mod pairs_io;
pub mod pattern;
pub mod prefix_cache_merge;
pub mod prefix_query;
pub mod prefix_query_optimized;
pub mod probe;
pub mod query;
pub mod query_service;
pub mod reader;
pub mod stats;
pub mod streaming_merge;
pub mod suffix_query;
pub mod temp_lifecycle;
pub mod text_reader;

pub use format::{DatabaseFormat, DatabaseHeader};
pub use index::DatabaseIndex;
pub use merge_config::{MergeConfig, MergeStats, MergeStrategy};
pub use prefix_cache_merge::ExternalSortMerger;
pub use probe::{probe_sorted_slice, IndexStats as ProbeIndexStats, KeyByteOrder};
pub use query::{DatabaseQuery, UnifiedQueryReader};
pub use query_service::{InvalidKeyPolicy, QueryFormat, QueryService};
pub use reader::{DatabaseReader, ReaderEntry, ReaderLoadMode, ReaderPrefixResult};
pub use streaming_merge::{
    DatabaseStreamIterator, ExternalMerger, StreamingMergeIterator, TempFileManager,
};
pub use text_reader::{
    detect_database_file_kind, resolve_db_kind, DatabaseFileKind, DbFormatArg, TextDbReader,
};
