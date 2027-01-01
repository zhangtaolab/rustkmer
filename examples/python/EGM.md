# Python PyO3 API Examples

## Overview

Eight standalone demo scripts for the `pyrustkmer` PyO3 binding (built from `pyo3/`; lib and module name `pyrustkmer` per `pyo3/Cargo.toml`). They demonstrate fuzzy queries, position-constrained mutations, exact/prefix/hybrid queries, batch APIs, and performance measurement against an existing `.rkdb` database. The scripts are read-only with respect to databases. The default fixture `test_data/databases/small_test.rkdb` (repo root) is not present in the current tree (verified by directory inspection), so a database must be supplied via `argv[1]` or `RUSTKMER_EXAMPLE_DB` where supported.

## Interface

- `demo_fuzzy.py` — top-level script: `pyrustkmer.PyDatabase(db_path, pyrustkmer.LoadMode.Preload)`, `db.get_stats()`, `db.kmer_size`, `pyrustkmer.PyFuzzyQuery(db)` with `query_fuzzy(pattern, max_mutations=1)`; reads `result.total_matches` and `result.matches[].kmer/.count` [examples/python/demo_fuzzy.py:db_path] [examples/python/demo_fuzzy.py:fuzzy].
- `demo_fuzzy_enhanced.py` — seven `test_cases` spanning mutation budgets 0/1/2 and an N-wildcard tail; aggregates `match.match_type` counts and per-query timing [examples/python/demo_fuzzy_enhanced.py:test_cases].
- `demo_performance.py` — three timed `Preload` loads (`load_times`), query timing over five patterns × mutations {0,1,2}, a five-pattern batch loop (`batch_patterns`), and throughput computed from `Path(db_path).stat().st_size` [examples/python/demo_performance.py:load_times] [examples/python/demo_performance.py:batch_patterns].
- `demo_position_mutations_fixed.py` — `fuzzy.query_fuzzy_position(pattern, max_mutations, position_mutations)` with configs `"3:1"`, `"3,4,5:2"`, range notation, and multi-group `;` configurations; reads `result.has_position_mutations` and `match.mutation_positions`; falls back to `query_fuzzy` when no position constraint is set [examples/python/demo_position_mutations_fixed.py:test_cases].
- `demo_pyo3_binding.py` — functions `create_test_database`, `demo_basic_usage`, `demo_command_equivalence`, `demo_pattern_syntax`, `main`; exercises `pyrustkmer.PyPrefixQuery(db_path)` (`database_info`, `query_prefix_string`, `kmer_size()`, `parse_pattern`, `query_hybrid`) and `pyrustkmer.PyExtendedPrefixQuery.query_prefix_metrics` (`execution_time_ms`, `total_matches`, `block_size`); guarded by `PYO3_AVAILABLE` [examples/python/demo_pyo3_binding.py:create_test_database] [examples/python/demo_pyo3_binding.py:demo_basic_usage].
- `simple_prefix_query.py` — `argv[1]` database, `argv[2]` pattern (default `"A{N<k-2>}C"`); `pyrustkmer.PyDatabase(db_path, LoadMode.MemoryMapped)` with `query_hybrid`, `query_prefix`, `database_info`, `parse_pattern`, `query_hybrid_batch` [examples/python/simple_prefix_query.py:engine] [examples/python/simple_prefix_query.py:batch_patterns].
- `unified_query_example.py` — class `UnifiedQueryExample` (`demo_exact_query`, `demo_prefix_query`, `demo_hybrid_query`, `demo_fuzzy_query`, `demo_memory_usage`, `run_all_demos`) covering `query_exact`/`query_exact_batch`, `query_prefix`/`query_prefix_batch`, `parse_pattern`/`query_hybrid`/`query_hybrid_batch`, `get_memory_usage`, and `PyFuzzyQuery.query_fuzzy` (`query_time_ms`, `mutation_tolerance`, `match.distance`); `main` selects the first existing of `tiny/small/medium/large_test.rkdb` [examples/python/unified_query_example.py:UnifiedQueryExample] [examples/python/unified_query_example.py:main].
- `validate_position_mutations.py` — `create_test_database`, `test_position_mutation_config`, `test_fuzzy_query_interface`, `main`; exits 0 on all-pass, 1 otherwise [examples/python/validate_position_mutations.py:main].

## Invariants

- Hybrid/fuzzy pattern total length must equal the database k-mer size; demos derive patterns from `db.kmer_size` (prefix length + N count + suffix length = k) [examples/python/simple_prefix_query.py:pattern] [examples/python/unified_query_example.py:demo_hybrid_query].
- Position-mutation positions are 0-based and must stay within `[0, k)`; groups are separated by `;`, positions by `,` or `-` ranges, with the mutation limit after `:` [examples/python/demo_position_mutations_fixed.py:test_cases].
- Database path precedence: `argv[1]` > `RUSTKMER_EXAMPLE_DB` env var > repo fixture `test_data/databases/small_test.rkdb` (demo_fuzzy, demo_fuzzy_enhanced, demo_performance, demo_position_mutations_fixed); `simple_prefix_query.py` uses `argv[1]` > fixture; `unified_query_example.py` picks the first existing fixture [examples/python/demo_fuzzy.py:db_path] [examples/python/simple_prefix_query.py:db_path] [examples/python/unified_query_example.py:main].
- The default fixtures under repo-root `test_data/databases/` are absent from the current tree; without a user-supplied database the demos fail at load time.
- `pyrustkmer` must be importable: `unified_query_example.py` exits 1 with build instructions on ImportError; `demo_pyo3_binding.py` sets `PYO3_AVAILABLE=False` and skips the live demos [examples/python/demo_pyo3_binding.py:PYO3_AVAILABLE].
- `validate_position_mutations.py` validates configuration strings locally (split on `;`/`:`, digit checks); its "interface availability" check prints method names without introspecting the module, and its temporary database file is created empty [examples/python/validate_position_mutations.py:test_position_mutation_config] [examples/python/validate_position_mutations.py:test_fuzzy_query_interface] [examples/python/validate_position_mutations.py:create_test_database].

## Side Effects

- All scripts print progress and results to stdout and open the database read-only (`Preload` or `MemoryMapped`); no persistent output files are written.
- `demo_pyo3_binding.py` creates a temporary FASTA and `.rkdb` via `tempfile`, builds the database by invoking `target/release/rustkmer count -i <fasta> -o <db> -k 19` through `subprocess.run`, then unlinks the FASTA (in `finally`) and the database (after the demos) [examples/python/demo_pyo3_binding.py:create_test_database] [examples/python/demo_pyo3_binding.py:demo_basic_usage].
- `validate_position_mutations.py` creates an empty `tempfile.NamedTemporaryFile(suffix=".rkdb", delete=False)` and unlinks it during cleanup [examples/python/validate_position_mutations.py:create_test_database] [examples/python/validate_position_mutations.py:main].

## Verification

- None (illustrative example scripts; run directly)