# rustkmer CLI Contract v1

This document specifies the stable command-line interface contract for rustkmer
(`0.6.0`, Phase 18 `P2-1` / `P2-2` / §3.5). It is verified by automated tests
(`tests/p18_cli_contract_tests.rs`, `tests/profile_reliability_guardrail_tests.rs`,
`tests/exit_codes_and_atomic_output_tests.rs`, and the `audit contract ratchet` CI job).

## 1. stdout vs stderr contract

- **stdout** carries **command result data only** (query hits, dump sequences, stats
  tables/JSON when output is stdout). Diagnostics, progress, warnings, summaries,
  profile statistics and error messages **never go to stdout**.
- **stderr** carries human-readable progress/warnings and error messages. When a
  `ProcessingError` carries a machine-readable code, stderr also prints a line:
  `error_code: <CODE>` (e.g. `error_code: OUTPUT_EXISTS`).
- **Broken pipe** (`dump | head`, etc.): exits silently with `rc = 141` (`128 + SIGPIPE`)
  without printing a spurious backtrace/error block.

## 2. Exit code and `error_code` table

| `rc` | `error_code` (when present) | Meaning |
|---|---|---|
| `0` | — | Success |
| `1` | — | Unclassified runtime failure |
| `2` | `USAGE_ERROR` | CLI usage/argument error (also clap's exit `2` on unknown flag, missing required argument, invalid integer/value or out-of-range `-k`) |
| `3` | `OUTPUT_EXISTS` | Anti-overwrite protection: output file already exists (where single-file no-clobber applies) or existing **non-empty** `-o` report directory without `--overwrite`, or output path is not a directory |
| `4` | `INPUT_INVALID` | Invalid input file (missing/unreadable/corrupt/truncated `.rkdb`), incompatible settings (e.g. `--strict-engine` when compact core cannot be used), or `profile` histogram suspected reversed column order (`--hist-format meryl` hint). Also `lineage-audit` content/metadata mismatch interception (`rc=4`) and A/B sample-swap interception |
| `5` | `OVERFLOW` | Numeric overflow (fail-closed; e.g. `u32` count overflow in `merge`/counting paths — explicit `rc=5` rather than silent wrap/saturate unless documented saturation mode) |
| `6` | `LOW_CONFIDENCE` | `profile`/`smudgeplot` model failed reliability/convergence criteria (`grade` in `{low, degenerate}` or no usable lambda); full diagnostic output is **still written** |
| `7` | `PARTIAL_FAILURE` | Partial failure with complete diagnostic output written (e.g. `fuzzy-query` batch partial failures without `--allow-partial`) |
| `8` | `DIAGNOSTIC_REPORT` | Low-confidence diagnostic report written (`--write-low-confidence` passed to `profile` on `low`/`degenerate` grade; produces the **byte-identical** complete report bundle as `rc=6`) |
| `141` | — | Broken pipe on stdout (Unix SIGPIPE convention; non-error) |

### No legacy flag aliases

- `profile` has `--write-low-confidence` only (no low-confidence allow flag alias).
- `merge` keeps `--num-threads` as a deprecated alias of `-t/--threads` (`batch_size` default
  is uniformly `100000` across all merge paths).
- `query -L` keeps its historical meaning `--no-load` (disabling pre-load into memory)
  during transition and prints a **deprecation warning on stderr** telling the user to
  prefer `--no-load`; its meaning is **never** silently changed to min-count. `--no-load`
  produces no deprecation warning. `-l/--load` and `-L/--no-load` conflict (`clap` usage error).

## 3. File and directory overwrite policy

| Target kind | Default (no `--overwrite`) | With `--overwrite` |
|---|---|---|
| Report directory (`profile`, `smudgeplot`) | Missing path created; **existing empty directory reusable**; **existing non-empty directory `rc=3` `OUTPUT_EXISTS`** with pre-existing files preserved | Atomically replaced (sibling temp dir + rename); applies on success **and** on `rc=6`/`rc=8` failure diagnostics |
| Single output file (`histogram`, `fastq-stats`, `lineage-audit` JSON, etc.) | Existing file rejected with `rc=3` (or `OUTPUT_EXISTS`) | Explicit `--overwrite` required to atomically replace existing report file (`lineage-audit`, `fastq-stats`) |

All report writers render complete output into a temporary sibling location and
publish atomically only after rendering succeeds. `rc=6` and `rc=8` therefore never
leave a half-written report directory, and `rc=3` never modifies pre-existing content.

## 4. K-mer size and engine constants (`P2-1`)

- `MIN_K = 1`, `MAX_K = 64`, `COMPACT_MAX_K = 32` are defined once in
  `src/cli/common_args.rs` and shared by clap value parsers, `--help` strings and runtime
  validation error text. Display range string is `1..=64` (`between 1 and 64` also present
  in runtime error text).
- `count -k 65` (or `-k 0`) fails (`rc=2` usage/value parse error) with range text `1..=64`
  consistent with `count --help` (`K-mer size` `1..=64`).
- Compact backend (`--engine compact`): supported natively only for `k <= 32` and mapped
  slots `lsize >= 2k - 32` (`--size` hint). Below that floor `count` falls back to the sharded
  engine and **always prints a stderr fallback warning** naming the requested engine, actual
  engine, `lsize` and minimum `--size` required; `--strict-engine` turns fallback into an
  error exit instead.

## 5. Multi-input and thread flags

- `count -i a -i b` and `count -i a b`: both accepted (`num_args=1..`, `ArgAction::Append`).
- `merge -i a -i b` and `merge -i a b`: both accepted (`num_args=1..`, `ArgAction::Append`),
  backed by a single `MergeArgs` definition (`src/cli/commands/merge.rs`).
- `-t, --threads`: shared parallel thread flag (`count`, `merge`, etc.; `0` = auto all CPU
  cores). `profile -t` is **topology** (see table below — `profile` threads flag is
  long-only `--threads`). `merge --num-threads` is a deprecated alias of `-t/--threads`.
- `merge --batch-size` default is `100000` (consistent across all merge strategies).

## 6. Short-option quick-reference table (per subcommand)

Never assume a short option means the same thing across subcommands. This table is
generated from `rustkmer <subcommand> --help`:

| Subcommand | Short options (`-s` → `--long`) |
|---|---|
| `count` | `-k/--k`, `-i/--input`, `-d/--directory`, `-s/--select`, `-o/--output`, `-C/--canonical`, `-q/--quiet`, `-v/--verbose`, `-t/--threads`, `-L/--min-count`, `-U/--max-count`, `-h/--help` |
| `query` | `-s/--sequence`, `-b/--batch`, `-o/--output`, `-i/--interactive`, `-l/--load`, `-L/--no-load` (deprecated short; stderr warning), `-f/--format`, `-h/--help` |
| `histogram` | `-i/--input`, `-k/--kmer-length`, `-C/--canonical`, `-o/--output`, `-h/--help` (`histogram --database <db>` uses long `--database`, mutually exclusive with `-i`) |
| `fastq-stats` | `-i/--input`, `-k/--kmer-length`, `-o/--output`, `-h/--help` |
| `lineage-audit` | `-o/--output`, `-h/--help` (long flags `--fastq-stats`, `--database`, `--histogram`, `--expected-reads`, `--expected-bases`, etc.) |
| `profile` | `-i/--input`, `-o/--output-dir`, `-k/--kmer-length`, `-p/--ploidy`, `-t/--topology`, `-h/--help` (`--threads`, `--lambda`, `--write-low-confidence`, `--strict-bio`, `--hist-format`, `--overwrite` are long-only) |
| `smudgeplot` | `-o/--output-dir`, `-L/--lower-count` (min canonical count threshold, requires `--database`), `-h/--help` |
| `dump` | `-o/--output`, `-h/--help` |
| `fuzzy-query` | `-m/--mutations`, `-M/--max-variants`, `-b/--batch-size`, `-f/--format`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-h/--help` |
| `fuzzy-query-batch` | `-s/--sequence`, `-b/--batch-size`, `-f/--format`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-h/--help` |
| `merge` | `-i/--input`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-t/--threads` (alias `--num-threads`), `-h/--help` |
| `stats` | `-f/--format`, `-o/--output`, `-p/--progress`, `-h/--help` |
| `prefix-query` | `-p/--pattern`, `-x/--prefix`, `-f/--format`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-L/--min-count`, `-U/--max-count`, `-h/--help` |

### High-collision short options to double-check

| Short flag | Meaning varies by command |
|---|---|
| `-L` | `count`/`prefix-query`: `--min-count`; `query`: `--no-load` (deprecated short, stderr warning); `smudgeplot`: `--lower-count` |
| `-t` | `count`/`merge`: `--threads`; `profile`: `--topology` |
| `-p` | `profile`: `--ploidy`; `stats`/`prefix-query`: `--progress`/`--pattern` |
| `-i` | `count`/`merge`/`histogram`/`fastq-stats`/`profile`: `--input`; `query`: `--interactive` (database is positional!) |
| `-s` | `count`: `--select`; `query`: `--sequence`; `fuzzy-query-batch`: `--sequence` |
| `-b` | `query`: `--batch` (file); `fuzzy-query`/`fuzzy-query-batch`: `--batch-size` |
| `-f` | `query`/`prefix-query`/`stats`: `--format` |

## 7. `profile` and `query` notes for scripts

- Prefer positional/long unambiguous flags in scripts (`--no-load`, `--threads`, `--format`).
- `profile` exit codes: `0` for `grade` in `{high, medium}`; `6` for `low`/`degenerate`/fit
  failure (complete report written); `8` when `--write-low-confidence` is given; `3` when
  `-o` non-empty without `--overwrite` (checked before fitting). Never parse human prose
  to infer grade; read `report.json["grade"]` and `report.json["schema_version"]`.
- `query` supports `-f/--format {tsv,plain,json,csv}` and `--invalid-key-policy {zero,error,skip}`
  plus `--unique-keys`. JSON output is serialized with `serde_json` (valid escaping on all
  platforms including Windows paths). `-s` sequence mode writes `valid_windows=` and
  `skipped_windows=` diagnostics to stderr and skips `N`-containing windows.
