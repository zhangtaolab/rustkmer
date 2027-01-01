# Bash CLI Examples

## Overview

Five numbered, self-contained Bash scripts demonstrating the `rustkmer` CLI end to end: k-mer counting (`01`), database operations (`02`), querying (`03`), fuzzy search (`04`), and benchmarking (`05`). Each script resolves the CLI from `PATH` or `./target/release/rustkmer`, reads `examples/data/demo_rice_genome.fa.gz`, and writes artifacts into `examples/output/`. All run under `set -e` with colored progress output. Note: the demo data file `examples/data/demo_rice_genome.fa.gz` is not present in the current tree (verified by directory inspection), so each script exits at its data check until that file is supplied. The human-written `examples/README.md` describes the intended suite layout.

## Interface

Every script's entry point is `main "$@"` at end of file; no command-line arguments are parsed.

- `01_counting.sh` — k=7 counting demos: `basic_counting`, `threaded_counting` (1/2/4/8 threads), `canonical_comparison` (`--canonical` vs default), `export_functionality` (`dump`), `performance_summary`, interactive `cleanup`. CLI subcommands exercised: `count`, `stats`, `dump` [examples/bash/01_counting.sh:basic_counting] [examples/bash/01_counting.sh:canonical_comparison] [examples/bash/01_counting.sh:export_functionality].
- `02_database_ops.sh` — `create_databases` builds three configurations (canonical/4 threads, non-canonical/4 threads, single-thread), then `database_statistics`, `export_databases` (dump plus metadata header), `compare_databases`, `database_validation`, `performance_analysis` [examples/bash/02_database_ops.sh:create_databases] [examples/bash/02_database_ops.sh:database_validation].
- `03_querying.sh` — `create_test_database` (reuses an existing `query_test_k7.rkdb`), `create_query_files` (homopolymer/repeat probes plus 50 random k-mers), `single_query_demo`, `batch_query_demo` (per-k-mer `query` loop; the script comments that the CLI has no built-in batch query), `export_query_results`, `performance_testing` [examples/bash/03_querying.sh:create_query_files] [examples/bash/03_querying.sh:batch_query_demo].
- `04_fuzzy_search.sh` — k=5 fuzzy demos: `create_fuzzy_database`, `expand_wildcards` (N→A/T/C/G expansion via a generated Python helper), `wildcard_search_demo`, `mutation_tolerance_demo` with `simulate_mutation_search` (first/middle-base variant simulation), `advanced_fuzzy_patterns`, `performance_testing`, `export_fuzzy_results` [examples/bash/04_fuzzy_search.sh:expand_wildcards] [examples/bash/04_fuzzy_search.sh:simulate_mutation_search].
- `05_benchmarking.sh` — `monitor_memory` (background `ps` RSS sampler), `benchmark_database_creation` (threads 1/2/4 × canonical on/off), `benchmark_query_performance` (single queries plus `query -f` file-based batch), `benchmark_scalability` (threads 1/2/4/6/8), `analyze_memory_usage` (k=5/7/9/11), `generate_performance_report` [examples/bash/05_benchmarking.sh:monitor_memory] [examples/bash/05_benchmarking.sh:benchmark_query_performance].

## Invariants

- All scripts abort (exit 1) when the CLI or the demo data file is missing [examples/bash/01_counting.sh:check_rustkmer] [examples/bash/01_counting.sh:check_demo_data].
- `KMER_SIZE=7` in 01/02/03/05; `KMER_SIZE=5` in 04 [examples/bash/01_counting.sh:KMER_SIZE] [examples/bash/04_fuzzy_search.sh:KMER_SIZE].
- Paths are fixed relative to the script location: `DATA_PATH=${SCRIPT_DIR}/../data/demo_rice_genome.fa.gz`, `OUTPUT_DIR=${SCRIPT_DIR}/../output` [examples/bash/01_counting.sh:DATA_PATH] [examples/bash/01_counting.sh:OUTPUT_DIR].
- 03 and 04 reuse an existing database file instead of recounting [examples/bash/03_querying.sh:create_test_database] [examples/bash/04_fuzzy_search.sh:create_fuzzy_database].
- 04 skips any pattern longer than `KMER_SIZE` [examples/bash/04_fuzzy_search.sh:wildcard_search_demo].
- 01 registers `trap cleanup EXIT` and also calls `cleanup` at the end of `main`; cleanup removes `examples/output` only after an interactive `y/N` confirmation [examples/bash/01_counting.sh:cleanup] [examples/bash/01_counting.sh:main].
- The referenced demo data `examples/data/demo_rice_genome.fa.gz` is absent from the current tree; the data check is the first failure point when running any script.

## Side Effects

- Creates `examples/output/` (`mkdir -p`) in every script [examples/bash/01_counting.sh:create_output_dir].
- 01 writes `demo_k7_basic.rkdb`, `demo_k7_threads_{1,2,4,8}.rkdb`, `demo_k7_noncanonical.rkdb`, `demo_k7_canonical.rkdb`, `demo_k7_export.txt`; writes then removes `/tmp/test_validation.rkdb` during data validation; may `rm -rf` the whole output directory on confirmed cleanup [examples/bash/01_counting.sh:check_demo_data] [examples/bash/01_counting.sh:threaded_counting] [examples/bash/01_counting.sh:cleanup].
- 02 writes `ops_k7_{canonical,noncanonical,single_thread}.rkdb` and `ops_k7_*_export.txt`, prepending a comment metadata header via a `.tmp` file and `mv` [examples/bash/02_database_ops.sh:export_databases].
- 03 writes `query_test_k7.rkdb`, `test_kmers_k7.txt`, `large_test_kmers_k7.txt` (50 `$RANDOM` k-mers), and `query_results_export_k7.txt` [examples/bash/03_querying.sh:create_query_files] [examples/bash/03_querying.sh:export_query_results].
- 04 writes `fuzzy_k5.rkdb`, transient `expanded_<pattern>.txt` files (deleted per pattern), and a generated `expand_wildcards.py` helper into the output directory, executing it with `python3`; the helper is recreated by later stages and remains in the output dir at script exit; writes `fuzzy_search_results_k5.txt` [examples/bash/04_fuzzy_search.sh:expand_wildcards] [examples/bash/04_fuzzy_search.sh:export_fuzzy_results].
- 05 writes `benchmark_k7_t{1,2,4}_c{False,True}.rkdb`, `query_benchmark_k7.rkdb`, transient `batch_queries.txt` and `memory_monitor_$$.tmp`, and `cli_performance_report.md`; deletes `scalability_t*_k7.rkdb` and `memory_test_k{5,7,9,11}.rkdb` after measuring; spawns and kills a background memory-monitor subshell [examples/bash/05_benchmarking.sh:benchmark_database_creation] [examples/bash/05_benchmarking.sh:monitor_memory] [examples/bash/05_benchmarking.sh:generate_performance_report].
- All scripts invoke the `rustkmer` binary as a subprocess; helper tools used include `bc`, `stat`, `awk`, `wc`, `python3` (04), and `ps` (05).

## Verification

- None (illustrative example scripts; run directly)