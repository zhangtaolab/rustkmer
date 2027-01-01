# Core

## Overview
Core services shared by the RustKmer toolkit: database metadata schemas and JSON persistence (`metadata.rs`), compile-time-gated performance monitoring (`monitoring.rs`), and the binary database persistence layer (child module `database/`). `mod.rs` re-exports the commonly used symbols of all three so callers can use `crate::core::*` paths.

## Interface
- Module declarations and re-exports: `database`, `metadata`, `monitoring`; re-exports `initialize_monitoring`, `record_metric`, `start_timer`, `MonitoringConfig`, `OperationMetrics`, `PerformanceTimer`, plus `MetricsCollector` and the `if_profiling`/`time_operation` macros only under `feature = "profiling"` [src/core/mod.rs:pub use]
- `DatabaseMetadata` — serde JSON schema: `version`, `created_at`/`modified_at` (epoch seconds), `kmer_size`, `canonical`, `total_kmers`, `unique_kmers`, `source_files`, `parameters`, `performance`, `format`, `custom` map; methods `new`, `update_timestamp`, `add_source_file`, `set_performance_stats`, `add_custom_metadata`, `validate`, `generate_checksum` [src/core/metadata.rs:DatabaseMetadata]
- Supporting schema structs: `DatabaseParameters` (default normalization `"canonical"`, counting mode `"full"`), `CompressionSettings` (default gzip level 6), `ThreadingParameters` (default `available_parallelism`), `MemoryLimits` (default 8 GiB cap, 1 MiB buffer, mmap on), `PerformanceStats` (`calculate_compression_ratio`, `calculate_processing_rate`), `FormatInfo` (default `"rkdb"` v`"1.0"`, little-endian, sha256), `FileLayout` (`metadata.json`, `data.rkdb`, optional `index.rkdb`, `checksums.txt`) [src/core/metadata.rs:DatabaseParameters, CompressionSettings, ThreadingParameters, MemoryLimits, PerformanceStats, FormatInfo, FileLayout]
- `MetadataError` — `IoError`, `SerializationError`, `InvalidMetadata`, `VersionMismatch`, `ChecksumError` [src/core/metadata.rs:MetadataError]
- `MetadataSchema` — version gate; `new`/`default` supports only `"1.0"`; `validate_version`, `current_version` [src/core/metadata.rs:MetadataSchema]
- Free functions: `create_metadata(kmer_size, canonical, source_files)`, `save_metadata` (validates, then pretty-JSON write), `load_metadata` (parse + validate), `validate_metadata` → `ValidationResult`, `get_metadata_path`, `metadata_exists` [src/core/metadata.rs:create_metadata, save_metadata, load_metadata, validate_metadata, get_metadata_path, metadata_exists]
- `ValidationResult` — `is_valid`/`errors`/`warnings` accessors, `add_error` (clears validity), `add_warning` [src/core/metadata.rs:ValidationResult]
- Monitoring (full API under `feature = "profiling"`): `MonitoringConfig` (default all tracking on, `max_samples` 10,000), `OperationMetrics` (`success_rate`, `items_per_second`, `add_custom_metric`), `MemoryUsage` (`update_allocation` tracks peak; `update_deallocation` saturating), `PerformanceTimer` (`new`, `with_collector`, `finish`, `elapsed`; `Drop` records elapsed), `MetricsCollector` (`record_timing`, `record_operation`, `get_average_timing`, `get_operation_stats`, `log_summary`, `export_metrics`), `OperationStats`, `get_global_collector`, `initialize_monitoring`, `start_timer`, `record_metric` [src/core/monitoring.rs:MonitoringConfig, OperationMetrics, MemoryUsage, PerformanceTimer, MetricsCollector, OperationStats, get_global_collector, initialize_monitoring, start_timer, record_metric]
- Monitoring stubs without `profiling`: `MonitoringConfig { enabled }`, `OperationMetrics { operation_name }`, zero-duration `PerformanceTimer`, no-op `start_timer`/`initialize_monitoring`/`record_metric` [src/core/monitoring.rs:cfg(not(feature = "profiling"))]
- Exported macros `time_operation!` and `if_profiling!` (crate-root via `#[macro_export]`; bodies compile out without `profiling`) [src/core/monitoring.rs:time_operation, if_profiling]
- Child contract: [./database/EGM.md](./database/EGM.md) — binary database save/load/merge/checksum layer.

## Invariants
- `DatabaseMetadata::validate` requires: non-empty `version`, `0 < kmer_size <= 127`, `total_kmers >= unique_kmers`, non-empty `format.format_name` [src/core/metadata.rs:DatabaseMetadata::validate].
- `save_metadata` and `load_metadata` both run `validate()`; invalid metadata never round-trips silently [src/core/metadata.rs:save_metadata, load_metadata].
- `MetadataSchema` accepts only version `"1.0"`; anything else is `VersionMismatch` [src/core/metadata.rs:MetadataSchema::validate_version].
- `validate_metadata` reports warnings (not errors) for `kmer_size > 63`, `total_kmers == 0`, and zero creation time [src/core/metadata.rs:validate_metadata].
- `add_source_file` deduplicates entries and bumps `modified_at`; all mutators (`set_performance_stats`, `add_custom_metadata`) refresh the timestamp [src/core/metadata.rs:DatabaseMetadata::add_source_file, set_performance_stats, add_custom_metadata].
- `initialize_monitoring` uses `OnceLock::set`: only the first initialization wins; later calls are ignored. `get_global_collector` lazily creates a default-config collector if none was set [src/core/monitoring.rs:initialize_monitoring, get_global_collector].
- `PerformanceTimer::finish` takes the collector out of the timer, so the `Drop` impl does not record the same timing twice [src/core/monitoring.rs:PerformanceTimer::finish, Drop for PerformanceTimer].
- `MetricsCollector` caps per-operation timing samples and stored operations at `config.max_samples`, evicting the oldest (`remove(0)`); recording is skipped when `config.enabled` is false; a summary is logged every 1,000 samples [src/core/monitoring.rs:MetricsCollector::record_timing, record_operation].
- `record_metric` stores custom metrics under the key `"<operation>.<metric_name>"`, creating an `OperationMetrics` entry if the operation is unknown [src/core/monitoring.rs:record_metric].
- Without the `profiling` feature all monitoring entry points are no-ops returning zero durations — call sites need no cfg guards [src/core/monitoring.rs:cfg(not(feature = "profiling")) stubs].

## Side Effects
- Metadata JSON file writes (`std::fs::write`) and reads (`std::fs::read_to_string`) [src/core/metadata.rs:save_metadata, load_metadata].
- Wall-clock reads (`SystemTime::now`) for timestamps; SHA256 hashing of the serialized metadata in `generate_checksum` [src/core/metadata.rs:DatabaseMetadata::new, update_timestamp, generate_checksum].
- Profiling builds: process-global `OnceLock<Arc<Mutex<MetricsCollector>>>` shared state, mutex locking on every timer finish/drop and metric record, and `log` output (debug timer traces, periodic info summaries) [src/core/monitoring.rs:GLOBAL_COLLECTOR, PerformanceTimer, MetricsCollector::log_summary].
- `export_metrics` serializes collected operations to JSON bytes (in-memory; no disk write) [src/core/monitoring.rs:MetricsCollector::export_metrics].
- Binary database file I/O lives in the child module [src/core/database/persistence.rs:save_kmer_database].

## Verification
- Run: `cargo test --offline --locked`