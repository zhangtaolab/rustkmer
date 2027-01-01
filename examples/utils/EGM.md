# Example Utilities

## Overview

Two helper scripts for the example suite. `prepare_data.sh` decompresses the demo dataset so CLI and Python examples can use a plain FASTA path. `verify_consistency.sh` is a master verification harness that runs the bash and python examples, checks expected output files, and generates a Markdown verification report. Both target `examples/data/demo_rice_genome.fa.gz` and `examples/output/`; the data file is not present in the current tree (verified by directory inspection), so verification aborts at its prerequisite check until the file is supplied.

## Interface

- `prepare_data.sh` — sourceable or executable (guarded by `BASH_SOURCE[0] == $0`); `prepare_demo_data` decompresses `examples/data/demo_rice_genome.fa.gz` into `examples/temp/demo_rice_genome.fa` and echoes the prepared path (empty string when no compressed data is found); helpers `print_info`, `print_success` [examples/utils/prepare_data.sh:prepare_demo_data].
- `verify_consistency.sh` — flags `--quick` (skip benchmarking), `--verbose`, `--report-only`, `--help`; pipeline `check_prerequisites` → `run_example_tests` → `validate_consistency` → `check_output_files` → `generate_summary_report` → `print_console_summary`; `run_test` wraps each command with `timeout` when available and records `name:PASS:<duration>` / `name:FAIL:<reason>` rows (third field is duration on PASS, a failure reason such as `timeout`/`error` on FAIL); entry point `main "$@"`; exit status equals the failed-test count [examples/utils/verify_consistency.sh:parse_arguments] [examples/utils/verify_consistency.sh:run_test] [examples/utils/verify_consistency.sh:main].

## Invariants

- `KMER_SIZE=7`; fixed paths `DATA_PATH=examples/data/demo_rice_genome.fa.gz`, `OUTPUT_DIR=examples/output` [examples/utils/verify_consistency.sh:KMER_SIZE] [examples/utils/verify_consistency.sh:DATA_PATH].
- Prerequisites: the demo data file, `python3`, the `rustkmer` CLI (PATH or `./target/release/rustkmer`), and an importable Python `rustkmer` module; any missing prerequisite exits 1 [examples/utils/verify_consistency.sh:check_prerequisites].
- The suite invokes `examples/bash/01..05_*.sh` plus `examples/python/01_counting.py` … `05_benchmarking.py` and `examples/python/utils/result_validator.py`; the numbered Python scripts and `python/utils/` do not exist in the current tree (verified by directory inspection), so those tests fail as missing commands [examples/utils/verify_consistency.sh:run_example_tests] [examples/utils/verify_consistency.sh:validate_consistency].
- `check_output_files` expects `count_test_k7_1thread.rkdb`, `count_test_k7_4threads.rkdb`, `query_test_k7.rkdb`, `database_export_k7.txt`, `query_results_k7.txt`, `fuzzy_search_results_k5.txt`, `fuzzy_k5.rkdb` (plus `cli_performance_report.md` and `python_performance_report.md` in full mode); several of these names differ from what the current bash scripts actually produce [examples/utils/verify_consistency.sh:check_output_files].
- `prepare_data.sh` only decompresses when the temp file is missing or older than the `.gz` (`-nt` check), and echoes the existing path otherwise [examples/utils/prepare_data.sh:prepare_demo_data].

## Side Effects

- `prepare_data.sh`: `mkdir -p examples/temp`; `gunzip -c` writes `examples/temp/demo_rice_genome.fa`; prints the prepared path for use in CLI commands [examples/utils/prepare_data.sh:prepare_demo_data].
- `verify_consistency.sh`: `mkdir -p examples/output`; executes the example scripts as subprocesses (timeout-wrapped); appends per-test records to `examples/output/test_results_$$.tmp`; writes `examples/output/verification_report.md`; removes the temporary results file at the end; returns the failed-test count as its exit status [examples/utils/verify_consistency.sh:check_prerequisites] [examples/utils/verify_consistency.sh:generate_summary_report] [examples/utils/verify_consistency.sh:main].

## Verification

- None (illustrative example scripts; run directly)