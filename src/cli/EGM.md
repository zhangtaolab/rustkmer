# CLI Layer (`src/cli`)

## Overview
Clap-based command-line contract for rustkmer: the top-level `Args` parser, the
`Commands` subcommand enum, per-command argument structs, and shared k-mer-size
constants/parsers. This layer defines flags, defaults, conflicts, and validation
helpers; execution lives in the `commands` child package, which delegates to the
counting/database/algebra subsystems.

## Interface
- `Args` (`#[derive(Parser)]`, command name `rustkmer`, version from `CARGO_PKG_VERSION`) with `pub command: Commands` [src/cli/args.rs:Args].
- `Commands` (`#[derive(Subcommand)]`) variants: `Histogram`, `FastqStats`, `LineageAudit`, `Profile`, `Smudgeplot`, `SmudgeplotCutoff` (name `smudgeplot-cutoff`), `PanMatrix` (name `pan-matrix`, visible alias `shared-matrix`), `Count`, `Query`, `Dump`, `FuzzyQuery`, `FuzzyQueryBatch`, `Merge`, `Algebra`, `Filter`, `Convert`, `Info`, `Stats`, `PrefixQuery`, `FilterReads` [src/cli/args.rs:Commands].
- Argument structs defined here: `HistogramArgs`, `FastqStatsArgs`, `LineageAuditArgs`, `ProfileArgs`, `SmudgeplotArgs` [src/cli/args.rs:HistogramArgs] [src/cli/args.rs:FastqStatsArgs] [src/cli/args.rs:LineageAuditArgs] [src/cli/args.rs:ProfileArgs] [src/cli/args.rs:SmudgeplotArgs]. Command-specific structs (`MergeArgs`, `AlgebraArgs`, `FilterArgs`, `ConvertArgs`, `InfoArgs`, `FilterReadsArgs`, `SmudgeplotCutoffArgs`, `PanMatrixArgs`) live in the child package [src/cli/commands/EGM.md](./commands/EGM.md).
- Value enums: `EngineArg` (`Countengine` default, `Compact`, `Bucket`), `PresetArg` (`Kmc`, `Jf`), `SmuInputFormat` (`Auto` default, `Smu3`, `Official`) [src/cli/args.rs:EngineArg] [src/cli/args.rs:PresetArg] [src/cli/args.rs:SmuInputFormat].
- `Commands` helper methods: `apply_preset(&mut self)`, `create_count_filter() -> Option<CountFilter>`, `validate_filtering() -> Result<(), Vec<String>>`, `has_filtering() -> bool`, `validate_input() -> Result<(), Vec<String>>`, `is_directory_mode()`, `get_directory()`, `is_select_mode()`, `is_recursive()` [src/cli/args.rs:Commands::apply_preset] [src/cli/args.rs:Commands::create_count_filter] [src/cli/args.rs:Commands::validate_filtering] [src/cli/args.rs:Commands::has_filtering] [src/cli/args.rs:Commands::validate_input] [src/cli/args.rs:Commands::is_directory_mode] [src/cli/args.rs:Commands::get_directory] [src/cli/args.rs:Commands::is_select_mode] [src/cli/args.rs:Commands::is_recursive].
- `common_args` shared contract: constants `MIN_K = 1`, `MAX_K = 64`, `COMPACT_MAX_K = 32`, `LARGE_MAX_K = 256`, `K_RANGE_DISPLAY = "1..=64"`, `LARGE_K_RANGE_DISPLAY = "1..=256"`; functions `is_valid_k`, `k_range_error_message`, `parse_k_1_64`, `k_1_256_range_error_message`, `parse_k_1_256` [src/cli/common_args.rs:MIN_K] [src/cli/common_args.rs:MAX_K] [src/cli/common_args.rs:COMPACT_MAX_K] [src/cli/common_args.rs:LARGE_MAX_K] [src/cli/common_args.rs:is_valid_k] [src/cli/common_args.rs:parse_k_1_64] [src/cli/common_args.rs:parse_k_1_256] [src/cli/common_args.rs:k_range_error_message] [src/cli/common_args.rs:k_1_256_range_error_message].
- Module declarations: `pub mod args; pub mod commands; pub mod common_args;` [src/cli/mod.rs:pub mod].
- Subdirectories:
  - `commands`: [./commands/EGM.md](./commands/EGM.md) — per-subcommand `execute_*` implementations, dispatch, and output rendering.

## Invariants
- `common_args` defines the canonical k bounds: u128 paths accept `1..=64`, the compact core `k <= 32`, large-k (`BigKmer`) paths `1..=256`; count/histogram clap help and value parsers use these constants/messages (`parse_k_1_64`/`parse_k_1_256`), while profile/algebra `-k` parsers and `validate_input` currently hardcode the same bounds rather than referencing the constants [src/cli/common_args.rs:MIN_K] [src/cli/common_args.rs:parse_k_1_64] [src/cli/common_args.rs:parse_k_1_256] [src/cli/args.rs:parse_profile_kmer_length].
- `count -k` parses `1..=256`; `k > 64` selects the large-k RKDBK1 container at execution time [src/cli/args.rs:Commands::Count] [src/cli/commands/count.rs:execute_count].
- Count flag contract: `-i/--input` conflicts with `--directory`; `--select` requires `--directory`; `--no-recursive` conflicts with `--recursive` (default true); `--output` is required (`-` = stdout); `--sort` is a retained no-op alias (default true, D-09) and `--no-sort` conflicts with it; `--format-version` restricted to 2..=3; `--file-list` conflicts with `--directory` [src/cli/args.rs:Commands::Count].
- `validate_input` requires at least one of `-i`/`-d`/`--file-list`, rejects `k == 0 || k > 256`, and rejects `--threads < 1` (D-07); `validate_filtering` rejects `max_count == 0` and `min_count > max_count` (min_count 0 allowed) [src/cli/args.rs:Commands::validate_input] [src/cli/args.rs:Commands::validate_filtering].
- `apply_preset` only fills fields the user did not set (explicit flags win) and is a strict no-op (no writes, no stderr) when `--preset` is absent; `kmc` sets canonical=true + min-count=2 without KMC counter saturation, `jf` sets min-count=1 [src/cli/args.rs:Commands::apply_preset].
- Histogram source group `hist-source` is required and single-select across `database`/`input`/`file_list`; `-k` is `required_unless_present = "database"` and parses 1..=256; `--sample-bits` 1..=40, `--resolution-bits` 12..=28, `--threads` 1..=1024 [src/cli/args.rs:HistogramArgs].
- Smudgeplot input group `smudge-input` is required and single-select across `database`/`smu`; `--lower-count` and `--auto-lower-count` require `--database` and conflict with each other; `--canonical-pairs`/`--legacy-exclude-minor-500` require `--database`; `--refine-lambda` requires `--lambda` [src/cli/args.rs:SmudgeplotArgs].
- Profile parsers: `-k` 1..=64, `--ploidy` 1..=6; `--topology` defaults 0 with `allow_hyphen_values` (-1 = all explicit); `--threads` default 0 (auto), `--rounds` default 4, `--start-shift` default 5, `--transform-exp` default 1.0; `--hist-format` default `rk-jf`; `--write-low-confidence` switches the low-grade exit code 6 → 8 without changing report files [src/cli/args.rs:parse_profile_kmer_length] [src/cli/args.rs:parse_profile_ploidy] [src/cli/args.rs:ProfileArgs].
- Query contract: `--sequence` conflicts with kmers and batch; `--batch` conflicts with kmers and sequence; `--no-load` conflicts with `--load`; formats `tsv|plain|json|csv` (default tsv); `--invalid-key-policy` `zero|error|skip` (default zero); `--per-read-min-count` default 1 [src/cli/args.rs:Commands::Query].
- PrefixQuery: `--prefix` conflicts with `--pattern`; `--hybrid` requires `--pattern`; formats `table|json|csv|tsv` [src/cli/args.rs:Commands::PrefixQuery].
- Stats: `--freq-output` is `required_if_eq("split_output", "true")`; `--max-bins` default 1000 [src/cli/args.rs:Commands::Stats].
- FastqStats/LineageAudit/Profile/Smudgeplot output paths refuse existing files/directories with exit code 3 unless `--overwrite` (documented in flag help and enforced in the command implementations) [src/cli/args.rs:FastqStatsArgs] [src/cli/args.rs:LineageAuditArgs] [src/cli/args.rs:ProfileArgs] [src/cli/args.rs:SmudgeplotArgs].
- `--memory` budget grammar (count): KiB/MiB/GiB and K/M/G use 1024 powers, KB/MB/GB use 1000 powers, bare number = bytes, `N%` (1..=100) = percent of min(available RAM, cgroup memory.max) [src/cli/args.rs:Commands::Count].

## Side Effects
- `Commands::apply_preset` mutates the `Count` variant's `canonical`/`min_count` fields in place and prints a preset notice to stderr when a preset is active [src/cli/args.rs:Commands::apply_preset].
- All other items in this directory are declarative (clap derives) or pure helpers (`create_count_filter`, validators, `common_args` parsers); they perform no I/O. Runtime I/O, thread-pool initialization, and environment reads happen in the child command implementations [src/cli/commands/EGM.md](./commands/EGM.md).
- `mod.rs` lifts the crate's stdout/stderr print lints for this module tree (`#![allow(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]`) [src/cli/mod.rs:allow].

## Verification
- Run: `cargo test --offline --locked`
