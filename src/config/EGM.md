# Configuration Management (`src/config`)

## Overview
File-, environment-, and override-based configuration for rustkmer. `ConfigManager`
holds a thread-shared `GlobalConfig` (TOML-serializable sections for memory, k-mer
counting, database, output, logging), discovers a `.rustkmerrc` file in standard
locations, layers `RUSTKMER_*` environment overrides on top, and produces
per-operation override configs and validation reports.

## Interface
- `mod.rs` re-exports: `ConfigManager`, `DatabaseConfig`, `GlobalConfig`, `KmerCountingConfig`, `LoggingConfig`, `MemoryConfig`, `OperationConfig`, `OutputConfig` [src/config/mod.rs:pub use].
- Constants: `DEFAULT_CONFIG_FILE = ".rustkmerrc"`, `ENV_PREFIX = "RUSTKMER"` [src/config/manager.rs:DEFAULT_CONFIG_FILE] [src/config/manager.rs:ENV_PREFIX].
- `ConfigManager` (thread-safe; `Arc<parking_lot::RwLock<GlobalConfig>>` + optional config path): `new()`, `with_config_file(path)`, `load() -> Result<()>`, `save() -> Result<()>`, `get_config() -> GlobalConfig`, `create_operation_config(overrides) -> OperationConfig`, `apply_env_overrides_to_config(&mut GlobalConfig)`, `validate_config(&GlobalConfig) -> Result<Vec<String>>` (associated), `get_config_with_fallback<T: FromStr>(key, fallback) -> T`, `set_env_var(key, value)`, `remove_env_var(key)`, `generate_report() -> ConfigReport`; `Default` delegates to `new()` [src/config/manager.rs:ConfigManager] [src/config/manager.rs:ConfigManager::load] [src/config/manager.rs:ConfigManager::save] [src/config/manager.rs:ConfigManager::create_operation_config] [src/config/manager.rs:ConfigManager::validate_config] [src/config/manager.rs:ConfigManager::get_config_with_fallback] [src/config/manager.rs:ConfigManager::set_env_var] [src/config/manager.rs:ConfigManager::generate_report].
- Config structs (all `Serialize`/`Deserialize` except `OperationConfig`): `GlobalConfig { memory, kmer_counting, database, output, logging }`, `MemoryConfig`, `KmerCountingConfig`, `DatabaseConfig`, `OutputConfig`, `LoggingConfig`, `OperationConfig { memory, kmer_counting, output }` (per-operation overrides) [src/config/manager.rs:GlobalConfig] [src/config/manager.rs:MemoryConfig] [src/config/manager.rs:KmerCountingConfig] [src/config/manager.rs:DatabaseConfig] [src/config/manager.rs:OutputConfig] [src/config/manager.rs:LoggingConfig] [src/config/manager.rs:OperationConfig].
- `ConfigReport { config_file, config, environment_overrides, validation_errors }` with `print()` (log-based) and `is_valid()`; public in `manager` but not re-exported by `mod.rs` [src/config/manager.rs:ConfigReport] [src/config/manager.rs:ConfigReport::print] [src/config/manager.rs:ConfigReport::is_valid].

## Invariants
- Merge precedence: built-in defaults → TOML file (if a config file is set/found) → `RUSTKMER_*` environment overrides; `load()` rebuilds from defaults each call and replaces the shared config under the write lock [src/config/manager.rs:ConfigManager::load] [src/config/manager.rs:ConfigManager::apply_env_overrides].
- Config file discovery order: `./.rustkmerrc`, then `$HOME/.rustkmerrc`, then `$XDG_CONFIG_HOME/rustkmer/.rustkmerrc`; first existing wins [src/config/manager.rs:ConfigManager::find_config_file].
- Built-in defaults: memory limit 1 GiB, mmap threshold 100 MiB, page size 10000, adaptive true, force_mmap false; default_k 31, canonical true, threads 0 (auto), hash_size 1,000,000, sort_output true, progress true; database extension "rkdb", format_version "2", compression true, indexing "auto"; output format "text", timestamps/statistics true, verbose/quiet false; logging level "info", structured false [src/config/manager.rs:MemoryConfig::default] [src/config/manager.rs:KmerCountingConfig::default] [src/config/manager.rs:DatabaseConfig::default] [src/config/manager.rs:OutputConfig::default] [src/config/manager.rs:LoggingConfig::default].
- Environment override keys are `RUSTKMER_<FIELD>` (e.g. `RUSTKMER_MEMORY_LIMIT`, `RUSTKMER_DEFAULT_K`, `RUSTKMER_THREADS`, `RUSTKMER_VERBOSE`, `RUSTKMER_LOG_LEVEL`); numeric values that fail to parse are ignored (file/default value kept), boolean values fall back to the section default via `unwrap_or` [src/config/manager.rs:ConfigManager::apply_env_overrides].
- `validate_config` rejects: zero memory_limit / mmap_threshold / page_size / hash_size, `default_k` outside 1..=64, threads > 256, empty database extension; returns the error list rather than failing on first error [src/config/manager.rs:ConfigManager::validate_config].
- `create_operation_config`: an override section replaces the whole global section (`overrides.x.or(Some(global.x.clone()))`); unset sections fall back to the current global config [src/config/manager.rs:ConfigManager::create_operation_config].
- `save()` errors when no config file is set; it serializes the current shared config as pretty TOML and truncates/creates the file [src/config/manager.rs:ConfigManager::save].
- `get_config_with_fallback` reads `RUSTKMER_<KEY uppercased>` directly (not the stored config) and returns the fallback when unset or unparseable [src/config/manager.rs:ConfigManager::get_config_with_fallback].

## Side Effects
- Disk reads: config file discovery (`Path::exists`) and TOML load via `File::open` + `read_to_string` [src/config/manager.rs:ConfigManager::find_config_file] [src/config/manager.rs:ConfigManager::load_from_file].
- Disk writes: `save()` creates/truncates the config file and writes serialized TOML (non-atomic `File::create` + `write_all`) [src/config/manager.rs:ConfigManager::save].
- Process environment mutation: `set_env_var` / `remove_env_var` call `unsafe { env::set_var / env::remove_var }` on `RUSTKMER_<KEY>` — process-global, visible to all threads [src/config/manager.rs:ConfigManager::set_env_var] [src/config/manager.rs:ConfigManager::remove_env_var].
- Environment reads: `HOME`, `XDG_CONFIG_HOME`, all `RUSTKMER_*` variables (`env::vars` scan in `generate_report`) [src/config/manager.rs:ConfigManager::find_config_file] [src/config/manager.rs:ConfigManager::get_all_env_overrides].
- Locking: `parking_lot::RwLock` write lock during `load()`, read locks for `get_config`/`save`/`create_operation_config`/`generate_report`; the `Arc` makes the manager shareable across threads [src/config/manager.rs:ConfigManager].
- Logging: `ConfigReport::print` emits the report through `log::info!` [src/config/manager.rs:ConfigReport::print].

## Verification
- Run: `cargo test --offline --locked`
