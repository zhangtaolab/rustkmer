---
title: Configuration
---
<!-- generated-by: gsd-doc-writer -->

# Configuration

RustKmer is configured primarily through command-line flags on the `rustkmer` binary. Runtime behaviour can additionally be influenced by environment variables, and the library exposes a file-based configuration API for consumers that embed RustKmer. This page documents the environment variables, the optional configuration file, all built-in defaults, and the precedence rules between them.

> **Note:** The `ConfigManager` configuration file and most `RUSTKMER_*` variables are a **library-level API** (`rustkmer::config`, exported from `src/lib.rs:22`). The CLI binary does not call `ConfigManager::load()`, so those settings do not change CLI behaviour. The variables that actually affect the `rustkmer` executable are `RUST_LOG`, `RUSTKMER_THREADS`, and `RAYON_NUM_THREADS`, described first below.

## Environment variables

### Effective for the CLI binary

| Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `RUST_LOG` | Optional | `info` | Sets the `env_logger` filter for log output. Read at startup by `env_logger::Builder::from_env` in `src/main.rs:13`; supports standard filter syntax such as `RUST_LOG=debug` or `RUST_LOG=rustkmer=trace`. |
| `RUSTKMER_THREADS` | Optional | auto (all cores) | Overrides the Rayon worker-thread count for the `count` and `merge` commands when `--threads` is not supplied. Non-numeric values and values below 1 are ignored. See `src/cli/commands/count.rs:841`. |
| `RAYON_NUM_THREADS` | Optional | auto (all cores) | Fallback thread count used when neither `--threads` nor `RUSTKMER_THREADS` is set. Non-numeric values and values below 1 are ignored. See `src/cli/commands/count.rs:844` and `src/cli/commands/merge.rs:365`. |

The effective thread-count precedence is:

```text
--threads  >  RUSTKMER_THREADS  >  RAYON_NUM_THREADS  >  rayon::current_num_threads()
```

`--threads` is a per-command CLI flag; the two environment tiers let you set a process-wide default without editing each invocation. The resolver is implemented in `src/cli/commands/count.rs:804-849`.

### Consumed by the library `ConfigManager`

These are read by `ConfigManager::apply_env_overrides` in `src/config/manager.rs:294-400` when library code calls `load()`. They are **not** read by the CLI binary.

| Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `HOME` | Optional | — | Used to locate `$HOME/.rustkmerrc` when no config file path is given (`src/config/manager.rs:221`). |
| `XDG_CONFIG_HOME` | Optional | — | Used to locate `$XDG_CONFIG_HOME/rustkmer/.rustkmerrc` (`src/config/manager.rs:229`). |
| `RUSTKMER_MEMORY_LIMIT` | Optional | `1073741824` (1 GiB) | Memory limit in bytes. |
| `RUSTKMER_MMAP_THRESHOLD` | Optional | `104857600` (100 MiB) | Size threshold in bytes above which memory mapping is used. |
| `RUSTKMER_PAGE_SIZE` | Optional | `10000` | Page size for query results. |
| `RUSTKMER_ADAPTIVE` | Optional | `true` | Enable adaptive memory management. |
| `RUSTKMER_FORCE_MMAP` | Optional | `false` | Force memory mapping regardless of thresholds. |
| `RUSTKMER_DEFAULT_K` | Optional | `31` | Default k-mer size. |
| `RUSTKMER_CANONICAL` | Optional | `true` | Use canonical k-mers. |
| `RUSTKMER_THREADS` | Optional | `0` (auto) | ConfigManager thread count; also used by the CLI thread chain above. |
| `RUSTKMER_HASH_SIZE` | Optional | `1000000` | Hash table size. |
| `RUSTKMER_SORT_OUTPUT` | Optional | `true` | Sort output by k-mer. |
| `RUSTKMER_MIN_COUNT` | Optional | unset | Minimum count filter. |
| `RUSTKMER_MAX_COUNT` | Optional | unset | Maximum count filter. |
| `RUSTKMER_PROGRESS` | Optional | `true` | Enable progress reporting. |
| `RUSTKMER_FORMAT` | Optional | `text` | Default output format. |
| `RUSTKMER_TIMESTAMPS` | Optional | `true` | Include timestamps in output. |
| `RUSTKMER_STATISTICS` | Optional | `true` | Include statistics in output. |
| `RUSTKMER_VERBOSE` | Optional | `false` | Verbose output. |
| `RUSTKMER_QUIET` | Optional | `false` | Suppress output. |
| `RUSTKMER_LOG_LEVEL` | Optional | `info` | Log level. |
| `RUSTKMER_LOG_FILE` | Optional | unset | Log file path. |
| `RUSTKMER_STRUCTURED` | Optional | `false` | Enable structured logging. |

Invalid values are handled defensively: numeric variables that fail to parse are ignored and the current value is kept, while boolean variables fall back to their built-in defaults (`true` for adaptive, canonical, sort_output, progress, timestamps, statistics; `false` for force_mmap, verbose, quiet, structured).

## Config file format

The library `ConfigManager` uses a single TOML file named `.rustkmerrc` (`DEFAULT_CONFIG_FILE` in `src/config/manager.rs:16`). When constructed with `ConfigManager::new()`, the first existing file in this search order is used:

1. `./.rustkmerrc` (current working directory)
2. `$HOME/.rustkmerrc` (via the `HOME` environment variable)
3. `$XDG_CONFIG_HOME/rustkmer/.rustkmerrc` (via the `XDG_CONFIG_HOME` environment variable)

To load a specific file instead, use `ConfigManager::with_config_file(path)`. `ConfigManager::save()` serializes the current configuration back to the selected file with `toml::to_string_pretty`.

The file is deserialized into `GlobalConfig` and has five top-level tables: `[memory]`, `[kmer_counting]`, `[database]`, `[output]`, and `[logging]`. All fields are optional, so a partial file is valid. A complete example with built-in defaults is:

```toml
[memory]
memory_limit = 1073741824      # 1 GiB, in bytes
mmap_threshold = 104857600     # 100 MiB, in bytes
page_size = 10000
adaptive = true
force_mmap = false

[kmer_counting]
default_k = 31
canonical = true
threads = 0                    # 0 = auto-detect
hash_size = 1000000
sort_output = true
# min_count = 5                # unset by default
# max_count = 100              # unset by default
progress = true

[database]
extension = "rkdb"
format_version = "2"
compression = true
indexing = "auto"

[output]
format = "text"
timestamps = true
statistics = true
verbose = false
quiet = false

[logging]
level = "info"
# file_path = "/path/to/rustkmer.log"  # unset by default
structured = false
```

## Required vs optional settings

No environment variable or configuration file is required to run RustKmer — every setting has a working default, and the CLI operates entirely from command-line arguments. The `ConfigManager` validation rules in `src/config/manager.rs:426-475` define the accepted ranges:

| Setting | Rule |
| --- | --- |
| `memory_limit` | Must not be zero |
| `mmap_threshold` | Must not be zero |
| `page_size` | Must not be zero |
| `default_k` | Must be between 1 and 64 |
| `threads` | Must not exceed 256 |
| `hash_size` | Must not be zero |
| `database.extension` | Must not be empty |

Validation errors are returned as a list of messages and can be inspected via `ConfigManager::generate_report()`. The CLI itself validates command arguments (for example, query arguments via `validate_query_args` in `src/main.rs:16-23`) and exits with status 1 on error.

## Defaults

All defaults originate from the `Default` implementations in `src/config/manager.rs:128-186`.

| Group | Setting | Default |
| --- | --- | --- |
| Memory | `memory_limit` | `1073741824` bytes (1 GiB) |
| Memory | `mmap_threshold` | `104857600` bytes (100 MiB) |
| Memory | `page_size` | `10000` |
| Memory | `adaptive` | `true` |
| Memory | `force_mmap` | `false` |
| K-mer counting | `default_k` | `31` |
| K-mer counting | `canonical` | `true` |
| K-mer counting | `threads` | `0` (auto-detect) |
| K-mer counting | `hash_size` | `1_000_000` |
| K-mer counting | `sort_output` | `true` |
| K-mer counting | `min_count` | unset (`None`) |
| K-mer counting | `max_count` | unset (`None`) |
| K-mer counting | `progress` | `true` |
| Database | `extension` | `rkdb` |
| Database | `format_version` | `2` |
| Database | `compression` | `true` |
| Database | `indexing` | `auto` |
| Output | `format` | `text` |
| Output | `timestamps` | `true` |
| Output | `statistics` | `true` |
| Output | `verbose` | `false` |
| Output | `quiet` | `false` |
| Logging | `level` | `info` |
| Logging | `file_path` | unset (`None`) |
| Logging | `structured` | `false` |

Logging defaults to `info` independently for the CLI via `env_logger`'s `default_filter_or("info")` in `src/main.rs:13`. Temporary merge files use the process temporary directory from `std::env::temp_dir()` (`src/database/merge_config.rs:49`).

## Per-environment overrides

### Precedence

`ConfigManager::load()` (`src/config/manager.rs:242-258`) merges settings in this order, with later sources overriding earlier ones:

```text
built-in defaults  <  config file (.rustkmerrc)  <  RUSTKMER_* environment variables
```

For the CLI thread count, the chain is `--threads` > `RUSTKMER_THREADS` > `RAYON_NUM_THREADS` > all available cores. `RUST_LOG` is read fresh at each process start and can therefore be set per invocation.

`ConfigManager::create_operation_config()` applies per-operation overrides on top of the global configuration, and `apply_env_overrides_to_config()` re-applies environment overrides to an existing configuration object. `ConfigManager::set_env_var()` / `remove_env_var()` can set or remove `RUSTKMER_*` variables for the current process.

There are no `.env.example` or per-environment `.env.*` files in this repository; there is no dotenv loading mechanism.

### Build-time configuration

The following settings are fixed at compile time rather than runtime:

- **Cargo features** (`Cargo.toml:134-138`): `default` (empty), `profiling`, and `disable-zstd`.
- **Release profile** (`Cargo.toml:116-119`): `lto = true`, `codegen-units = 1`, `panic = "abort"`.
- **Cargo target configuration** (`.cargo/config.toml`): per-target `rustflags` entries for `aarch64-apple-darwin`, `x86_64-apple-darwin`, and `x86_64-unknown-linux-gnu` are present but empty by default. The file notes that `PYTHON_LIB_DIR` may be set when Python linking fails; this is a suggestion in comments, not a value read by the build scripts.
- **Python bindings** (`pyo3/build.rs`, `pyo3/build_with_python.sh`): `PYO3_BUILD_CONFIG` is watched as a rebuild trigger, and `PYO3_PYTHON` is exported in the helper script to select the interpreter used for linking.
