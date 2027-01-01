# pyo3/src — PyO3 Bindings (`pyrustkmer`)

## Overview

Rust source of the `pyrustkmer` Python extension module (crate `rustkmer-pyo3`, `crate-type = ["cdylib"]`, built with maturin) [pyo3/Cargo.toml:lib]. Every class is a thin wrapper over the `rustkmer` core crate (path dependency `..`): counting goes through the shared `CountEngine`/`KmerCounter`, all database operations delegate to one unified `Arc<DatabaseReader>`, and algebra functions call `rustkmer::algebra` in-process (no CLI subprocesses) [pyo3/src/database.rs:PyDatabase] [pyo3/src/algebra_py.rs:algebra]. Heavy work runs with the GIL released via `py.detach`; small operations deliberately hold the GIL [pyo3/src/counter.rs:add_kmer]. `utils.rs` is a doc-comment-only placeholder with no symbols [pyo3/src/utils.rs].

## Interface

### Module entry point (`lib.rs`)

- `#[pymodule] fn pyrustkmer` registers 15 classes (`PyDatabase`, `PyDatabaseStats`, `PyQueryResult`, `PyPrefixQueryResult`, `LoadMode`, `PyCounter`, `PyCounterStats`, `PyFuzzyQuery`, `PyFuzzyResult`, `PyFuzzyMatch`, `PyPrefixQuery`, `PyExtendedPrefixQuery`, `PyPrefixQueryMetrics`, `PyFormatter`, `RustKmerError`), 3 functions (`algebra`, `algebra_similarity`, `filter_expr`), and `__version__` from `env!("CARGO_PKG_VERSION")` (stale-`.so` tripwire for the maturin shim star-import) [pyo3/src/lib.rs:pyrustkmer].
- Crate-level `#![deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]` [pyo3/src/lib.rs:deny].
- `#[cfg(panic = "abort")] compile_error!` — the crate refuses to build unless `panic=unwind` so Rust panics become catchable Python exceptions [pyo3/src/lib.rs:compile_error].

### `PyCounter` / `PyCounterStats` (`counter.rs`)

- `PyCounter(kmer_length, canonical=False, initial_capacity=1000, threads=None)` — `kmer_length` validated as `i64` in `1..=64`, `threads < 1` rejected; both raise `ValueError`. `threads=None` resolves via `std::thread::available_parallelism()` (fallback 1) [pyo3/src/counter.rs:PyCounter::new].
- `add_kmer(kmer)` / `get_count(kmer)` — length must equal `kmer_length`, encoding/canonical failures raise `ValueError`; `get_count` returns 0 when absent. GIL held (sub-millisecond workload, documented) [pyo3/src/counter.rs:add_kmer] [pyo3/src/counter.rs:get_count].
- `add_sequence(sequence)` — GIL held; raw bytes fed to the shared `for_each_window` extractor; any length-k window containing a byte outside A/C/G/T (case-insensitive, incl. `N`/whitespace) is skipped and never counted; first `u32::MAX` count overflow aborts the pass as `ValueError` [pyo3/src/counter.rs:add_sequence].
- `add_from_fasta(path)` / `add_from_fastq(path)` — GIL released (`py.detach`); counts through a fresh per-call `CountEngine` (`initial_capacity = 0`) with the strict `bio` parser, then `merge_into` the shared counter; supports `.gz/.bz2/.xz` via core; open/parse errors return before the merge and raise `ValueError` ("Failed to process FASTA/FASTQ: …") [pyo3/src/counter.rs:add_from_fasta] [pyo3/src/counter.rs:add_from_fastq] [pyo3/src/counter.rs:count_file_into_counter].
- `save_database(file_path, *, format_version=None)` — default version 2; only 2 or 3 accepted (`ValueError` otherwise); GIL released for snapshot + single parallel sort + write; empty counter raises `ValueError` "Cannot save empty database. Add k-mers first." [pyo3/src/counter.rs:save_database] [pyo3/src/counter.rs:save_database_on_counter] [pyo3/src/counter.rs:SaveDatabaseError].
- `get_stats()` → `PyCounterStats` with read-only getters `total_kmers`, `unique_kmers`, `kmer_length`, `canonical_mode`, `memory_usage`, `threads` (resolved rayon worker count, WR-02 diagnostic) [pyo3/src/counter.rs:get_stats] [pyo3/src/counter.rs:PyCounterStats].
- Getters `kmer_length`, `canonical`; `is_empty()`; `reset()`; `get_all_counts()` → `dict[str, int]` (decoded k-mer strings, GIL released); `__repr__` [pyo3/src/counter.rs:PyCounter].

### `PyDatabase`, `LoadMode`, result/stats types (`database.rs`)

- `LoadMode` — `#[pyclass(eq, eq_int, from_py_object)]` enum `Preload` / `MemoryMapped` / `Lazy`; memory-residency strategies over the same core reader [pyo3/src/database.rs:LoadMode].
- `PyDatabase(path, load_mode=LoadMode.Preload)` — `path` accepts `str` or `os.PathLike`; missing file → `FileNotFoundError`; reader opened under `py.detach`, open failure → `ValueError` "Failed to load database: …"; holds one `Arc<DatabaseReader>` [pyo3/src/database.rs:PyDatabase::new].
- Exact lookups: `query`/`query_exact(kmer)` → `PyQueryResult` (`kmer` uppercased, `count`, `found = count > 0`); `query_batch`/`query_exact_batch(kmers)` → dict; `exists(kmer)` → bool. All GIL-released [pyo3/src/database.rs:query_exact] [pyo3/src/database.rs:query_result_inner].
- Prefix/pattern: `extract_by_prefix(prefix)`, `query_prefix`/`query_prefix_optimized(prefix)` → `PyPrefixQueryResult`, `query_prefix_batch(prefixes)`, `extract_by_pattern`/`query_hybrid(pattern)`, `query_hybrid_batch(patterns)`, `parse_pattern`/`parse_pattern_string(pattern)` → dict with keys `prefix`, `suffix`, `n_count`, `total_length`, `n_positions` (via core `parse_hybrid_pattern` on the uppercased pattern) [pyo3/src/database.rs:extract_by_prefix] [pyo3/src/database.rs:pattern_info_map].
- Fuzzy: `fuzzy_query`/`query_fuzzy(pattern, max_mutations=0)` → `PyFuzzyResult`; pattern length must equal database k and alphabet is A/T/C/G/N only (`ValueError` otherwise); core `FuzzyQuery::with_params` with `max_variants = 1_000_000` [pyo3/src/database.rs:fuzzy_result_inner].
- Dump/paging: `get_all_kmers`/`dump`/`export_all_kmers(limit=None, offset=0)` → list of `PyQueryResult`; `page_bounds` clamps offset/limit to `header.total_kmers`; row fetch GIL-released [pyo3/src/database.rs:dump_list] [pyo3/src/database.rs:page_bounds].
- Introspection: `get_stats()` → `PyDatabaseStats` (`kmer_size`, `total_kmers`, `unique_kmers`, `file_size` from `reader.file_size()`, `is_sorted`, `canonical`); `get_memory_usage()`, `database_info()` → string dicts; getters `kmer_size`, `path`, `load_mode`, `is_loaded` (always true), `total_kmers`, `unique_kmers`, `canonical`; `__repr__` [pyo3/src/database.rs:get_stats] [pyo3/src/database.rs:PyDatabaseStats].
- `force_lazy_mode()` — deprecated no-op; emits `warnings.warn` and changes nothing [pyo3/src/database.rs:force_lazy_mode].
- `PyDatabase.merge(databases, output, *, max_memory=None, merge_mode="auto", format_version=None)` (staticmethod) — empty list / invalid `merge_mode` (must be `auto|memory|streaming`) / invalid `max_memory` / `format_version` ∉ {2,3} → `ValueError`; missing input → `FileNotFoundError`; merge runs GIL-released, failure → `RuntimeError` "Merge operation failed: …". `format_version=3` routes through algebra `Sum` + `execute_to_path` (`AllowOverwrite`, producer `pyrustkmer-merge`); v2 output down-converts v3 inputs through temp files and `RKDatabase::merge_databases_to_path`; v3 counts exceeding `u32` raise an overflow error telling the caller to pass `format_version=3` [pyo3/src/database.rs:merge] [pyo3/src/database.rs:run_py_merge].
- Exports: `export_to_file` (TSV) / `export_to_json` / `export_to_csv(output_path, limit=None, offset=0, progress_callback=None)` → exported row count (`u64`). Without callback: whole export GIL-released (`export_pairs_sync`); with callback: GIL-held loop invoking `callback(exported, total)` per row. Output-create failure → `PermissionError` (`OPEN:` prefix convention); write/flush failure → `RuntimeError`; entry-read failure → `ValueError` [pyo3/src/database.rs:export_to_file] [pyo3/src/database.rs:export_pairs_sync] [pyo3/src/database.rs:py_export_str].
- Result formatting: `PyQueryResult.to_json/to_csv/to_tsv/to_dict`; `PyPrefixQueryResult.to_json/to_csv/to_tsv/to_table` (matches sorted by k-mer key for deterministic output; getters `matches`, `total_matches`, `query_time_ms`, `start_index`, `end_index`, `block_size`, `is_sorted`); `PyDatabaseStats.to_json/to_csv/to_tsv` [pyo3/src/database.rs:PyQueryResult] [pyo3/src/database.rs:PyPrefixQueryResult] [pyo3/src/database.rs:PyDatabaseStats].

### `PyFuzzyQuery`, `PyFuzzyResult`, `PyFuzzyMatch` (`fuzzy_query.rs`)

- `PyFuzzyQuery(source)` — accepts a `PyDatabase` (shares its `Arc<DatabaseReader>` via `shared_reader()`), a `str` path, or `os.PathLike` (opens a preloaded reader under `py.detach`; failure → `ValueError` "Failed to load database for fuzzy queries: …"); anything else → `TypeError` [pyo3/src/fuzzy_query.rs:PyFuzzyQuery::new].
- `fuzzy_query`/`query_fuzzy(pattern, max_mutations=0, max_results=None)` and `fuzzy_query_with_position_mutations`/`query_fuzzy_position(pattern, max_mutations, position_mutations, max_results=None)` — invalid `PositionMutationConfig` text, pattern length ≠ k, or non-{A,T,C,G,N} characters → `ValueError`; query execution GIL-released; kernel failure → `ValueError` "Fuzzy query failed: …"; `max_variants` capped at 1,000,000 [pyo3/src/fuzzy_query.rs:run_query].
- `fuzzy_data_to_py` (shared with `PyDatabase.query_fuzzy`): `match_type` strings `exact|wildcard|substitution`; `mutation_positions` exclude query `N` positions; `exact_match` set only when the query contains no `N`; `total_matches` = unique matched key count (before `max_results` truncation), `total_count` = database count sum [pyo3/src/fuzzy_query.rs:fuzzy_data_to_py].
- `PyFuzzyMatch` getters: `kmer`/`sequence`, `count`, `distance`/`hamming_distance`, `match_type`, `mutation_positions`, `effective_mutations`; `PyFuzzyResult` getters plus `get_matches_by_distance(distance)`, `get_top_matches(limit)` (count-descending), `to_json/to_csv/to_tsv` (exact-match row deduplicated in CSV/TSV) [pyo3/src/fuzzy_query.rs:PyFuzzyMatch] [pyo3/src/fuzzy_query.rs:PyFuzzyResult].

### `PyPrefixQuery`, `PyExtendedPrefixQuery`, `PyPrefixQueryMetrics` (`prefix_query.rs`)

- `PyPrefixQuery(database_path)` — opens a preloaded `DatabaseReader` under `py.detach` (`open_reader`); failure → `ValueError` [pyo3/src/prefix_query.rs:open_reader].
- `query_prefix(prefix)` → `dict[str, int]`; whitespace-only prefix returns an empty map (no error). `query_hybrid(pattern)` → dict; empty pattern → `ValueError` "Pattern cannot be empty". `parse_pattern(pattern)`, `database_info()`, `is_loaded()` (always true), `kmer_size()`, `__repr__`. Query bodies GIL-released [pyo3/src/prefix_query.rs:prefix_map] [pyo3/src/prefix_query.rs:hybrid_map].
- `PyExtendedPrefixQuery(database_path)` — wraps a `PyPrefixQuery` engine; `query_with_metrics` / `query_with_metrics_string` / `query_prefix_metrics` / `query_prefix_metrics_string(prefix)` and `query_hybrid_with_metrics` / `query_hybrid_metrics(pattern)` → `PyPrefixQueryMetrics`; `batch_query` / `query_prefix_batch_metrics(prefixes)` → dict of per-prefix metrics (sequential loop) [pyo3/src/prefix_query.rs:PyExtendedPrefixQuery].
- `PyPrefixQueryMetrics` getters: `results`, `execution_time_ms`, `total_matches`, `start_index`, `end_index`, `block_size`; `metrics_from` clamps `end_index ≥ start_index` and computes `block_size` with saturating subtraction [pyo3/src/prefix_query.rs:PyPrefixQueryMetrics] [pyo3/src/prefix_query.rs:metrics_from].

### Module-level algebra functions (`algebra_py.rs`)

- `algebra(expr, output, *, format_version=None, overwrite=False, k=None, canonical=None, threads=None)` → dict `{distinct_keys, k, canonical, format_version}`; `parse_expr` + `execute_to_path` under `py.detach` (producer `pyrustkmer-algebra`); output written atomically [pyo3/src/algebra_py.rs:algebra].
- `filter_expr(expr, input, output, *, format_version=None, overwrite=False)` → same summary dict; unary pipeline via `parse_filter_expr` bound to the input leaf (producer `pyrustkmer-filter`) [pyo3/src/algebra_py.rs:filter_expr].
- `algebra_similarity(left, right, metric="jaccard", *, k=None, canonical=None, threads=None)` → dict `{num: str, den: str, value: float}` (exact reduced fraction; `value = 0.0` when `den == 0`); metric must be `jaccard|weighted-jaccard|containment-a-in-b|containment-b-in-a` else `ValueError`; both expressions parsed and computed under `py.detach` [pyo3/src/algebra_py.rs:algebra_similarity].
- Error mapping `py_algebra_err`: core `ProcessingError::exit_code()` 3 → `FileExistsError`, 2|4 → `ValueError`, 5 → `OverflowError`, anything else → `RuntimeError` [pyo3/src/algebra_py.rs:py_algebra_err].
- Config guards: `threads > 65_536` → `ValueError` (`threads=None` → 0 = available parallelism); `format_version` ∉ {2,3} → `ValueError`; `overwrite=False` → `OverwritePolicy::NoClobber`, `True` → `AllowOverwrite` [pyo3/src/algebra_py.rs:exec_config] [pyo3/src/algebra_py.rs:output_config].

### Legacy/utility types

- `PyFormatter(canonical, format_style)` — legacy compatibility formatter; `format_kmer(kmer)` uppercases when `canonical` is set (code behavior; the inline comment says "lowercase" but the implementation calls `to_uppercase`), `format_count(count)` renders `json` / `verbose` / compact styles; getter/setter pairs `canonical` and `format_style` [pyo3/src/formatter.rs:PyFormatter].
- `RustKmerError(message, error_type)` — `#[pyclass]` error carrier (plain class, not a Python exception subclass) with `message`/`error_type` getters, `__str__` = `"{error_type}: {message}"`, `__repr__`; registered in the module but the bindings raise standard `PyValueError`/`PyFileNotFoundError`/etc. for actual failures [pyo3/src/errors.rs:RustKmerError] [pyo3/src/lib.rs:pyrustkmer].
- `utils.rs` — doc comments only; no public symbols [pyo3/src/utils.rs].

## Invariants

- **GIL-release discipline**: every heavy operation (`add_from_fasta/fastq`, `save_database`, `get_all_counts`, database open/query/dump/merge/export, fuzzy and prefix queries, algebra execution) runs inside a `py.detach` closure. All Python arguments are converted to owned `Send` Rust types *before* entering the closure; capturing `Bound<T>`/`&PyString`/`PyObject` is a compile error under pyo3's `Ungil` bound [pyo3/src/counter.rs:add_from_fasta] [pyo3/src/database.rs:query_exact] [pyo3/src/algebra_py.rs:algebra].
- **No `PyErr` without the GIL**: detached bodies return `String` or private `Send` error enums (`SaveDatabaseError`), mapped to the exact user-visible exception type/message after reacquisition (`py_invalid_str`, `py_export_str`, `py_algebra_err`) [pyo3/src/counter.rs:SaveDatabaseError] [pyo3/src/database.rs:py_export_str] [pyo3/src/algebra_py.rs:py_algebra_err].
- **GIL deliberately held** for sub-millisecond work (`add_kmer`, `add_sequence`) and for callback-driven exports, where `progress_callback` must be invoked with the GIL [pyo3/src/counter.rs:add_kmer] [pyo3/src/database.rs:export_to_file].
- **panic=unwind is mandatory**: `compile_error!` under `cfg(panic = "abort")`; release profile keeps unwind so panics surface as catchable Python `PanicException` instead of aborting the interpreter [pyo3/src/lib.rs:compile_error] [pyo3/Cargo.toml:profile.release].
- **Parameter validation precedes construction**: k ∈ 1..=64 and threads ≥ 1 checked before the counter exists; `WindowError::InvalidK` in `add_sequence` is unreachable by construction [pyo3/src/counter.rs:PyCounter::new] [pyo3/src/counter.rs:add_sequence].
- **Global rayon pool configured once per process**: `build_global` `Err` on repeat construction is deliberately discarded (logged via `log::warn!`, visible under `RUST_LOG=warn`); a second `PyCounter` cannot change the pool size [pyo3/src/counter.rs:PyCounter::new].
- **Skip-N semantics**: any length-k window containing a non-ACGT byte is skipped and never advances `total_kmers`, in both string and file paths (shared core extractor) [pyo3/src/counter.rs:add_sequence] [pyo3/src/counter.rs:count_file_into_counter].
- **Atomicity of failed file counts**: open/parse errors return before `merge_into`, so a failed `add_from_*` leaves the shared counter unchanged [pyo3/src/counter.rs:count_file_into_counter].
- **Save-path ordering**: exactly one in-place `par_sort_unstable_by_key` on the save path; unique keys give a strict total order, so emitted bytes are thread-count independent; the snapshot is lock-free (internally consistent file, but no point-in-time guarantee under concurrent `add_*`/`reset`); final `flush` failure is never silent [pyo3/src/counter.rs:save_database_on_counter].
- **`format_version` restricted to {2, 3}** at every write surface: `save_database`, `PyDatabase.merge`, algebra `output_config` [pyo3/src/counter.rs:save_database] [pyo3/src/database.rs:merge] [pyo3/src/algebra_py.rs:output_config].
- **Single shared reader**: all `LoadMode`s delegate to one `Arc<DatabaseReader>` — no divergent private copies; internal Rust helpers live outside `#[pymethods]` so Python `dir()` never exposes `*_impl`/helper names; `LoadMode` changes residency, not results [pyo3/src/database.rs:PyDatabase] [pyo3/src/database.rs:LoadMode].
- **Fuzzy pattern contract**: uppercased pattern length must equal database k; alphabet {A,T,C,G,N}; variant enumeration capped at 1,000,000 [pyo3/src/database.rs:fuzzy_result_inner] [pyo3/src/fuzzy_query.rs:run_query].
- **No-clobber default for algebra outputs**: `overwrite=False` → `OverwritePolicy::NoClobber`; an existing destination surfaces as `FileExistsError` via exit-code-3 mapping [pyo3/src/algebra_py.rs:output_config] [pyo3/src/algebra_py.rs:py_algebra_err].
- **Lint gate**: stdout/stderr/dbg printing denied crate-wide [pyo3/src/lib.rs:deny].

## Side Effects

- **Disk reads**: FASTA/FASTQ files incl. compressed streams (core reader), `.rkdb` opens and OS memory-mapping via `DatabaseReader`, 6-byte magic/version sniff in `is_v3_rkdb_file` [pyo3/src/counter.rs:count_file_into_counter] [pyo3/src/database.rs:PyDatabase::new] [pyo3/src/database.rs:is_v3_rkdb_file].
- **Disk writes**: `save_database` v2 `File::create` (truncates/overwrites) + buffered write + explicit flush; v3 atomic staging with `OverwritePolicy::AllowOverwrite` and producer metadata `pyrustkmer`; merge output files; TSV/JSON/CSV export files; algebra/filter atomic `.rkdb` outputs [pyo3/src/counter.rs:save_database_on_counter] [pyo3/src/database.rs:run_py_merge] [pyo3/src/database.rs:export_pairs_sync] [pyo3/src/algebra_py.rs:algebra].
- **Temp files**: v2 merge with v3 inputs creates `pyrustkmer-merge-v2in-{pid}-{seq}.rkdb` under `std::env::temp_dir()`; `TempFileCleanup::drop` removes them on every exit path [pyo3/src/database.rs:run_py_merge] [pyo3/src/database.rs:TempFileCleanup].
- **Process-global state**: `rayon::ThreadPoolBuilder::build_global` installs the global thread pool (once); `log::warn!` emits diagnostics when pool configuration fails [pyo3/src/counter.rs:PyCounter::new].
- **Python-visible effects**: `warnings.warn` from `force_lazy_mode`; user `progress_callback(exported, total)` invoked per row during callback exports; `__version__` added to module `__all__` by the maturin shim [pyo3/src/database.rs:force_lazy_mode] [pyo3/src/database.rs:export_to_file] [pyo3/src/lib.rs:pyrustkmer].
- **Counter mutation**: `add_kmer`/`add_sequence`/`add_from_*` increment the shared `DashMap`-backed counter (interior mutability through `&self`, sound under rayon workers); `reset` clears it [pyo3/src/counter.rs:PyCounter].
- No network calls in any binding.

## Verification

- Run (Rust core): `cargo test --offline --locked`
- Run (Python bindings, from `pyo3/`): `pytest` (testpaths `tests`, configured in [pyo3/pyproject.toml:tool.pytest.ini_options])

Commands recorded for the reader; not executed during documentation bootstrap.