---
last_mapped_commit: acd9989c42efcd49e9e60cbcc2325f60bdb6247b
last_mapped_at: 2026-12-20
---
# Coding Conventions

**Analysis Date:** 2026-12-20

This document describes the current working tree, including uncommitted and untracked Rust sources. It separates enforced gates from observed style; existing legacy modules are examples, not automatic permission to expand their patterns.

## Naming Patterns

| Layer | Convention | Example | Evidence |
|---|---|---|---|
| Rust files/modules | `snake_case.rs`; module directories use `mod.rs` | `fastq_stats.rs`, `profile/mod.rs` | `src/cli/commands/fastq_stats.rs`, `src/profile/mod.rs`, `src/smudgeplot/mod.rs` |
| Types, structs, enums | `PascalCase`; preserve established domain acronyms rather than inventing another casing | `Histogram`, `ModelParameters`, `SmuTable`, `RKDatabase` | `src/profile/histogram.rs`, `src/profile/model.rs`, `src/smudgeplot/smu.rs`, `src/database/format.rs` |
| Functions and variables | `snake_case`; use domain verbs such as `parse`, `fit`, `analyse`, and `extract_pairs` | `analyse_histogram`, `find_optimum`, `parse_str` | `src/profile/analysis.rs`, `src/profile/optimize.rs`, `src/smudgeplot/smu.rs` |
| Constants | `SCREAMING_SNAKE_CASE` | `MAGIC`, `VERSION`, `MAX_KMER_SIZE` | `src/database/format.rs`, `src/kmer/validation.rs` |
| Tests | Descriptive `snake_case` behavior names; a `test_` prefix is common in older tests but not required | `profile_histogram_rejects_duplicate_and_decreasing_coverage` | `tests/profile_histogram.rs`, `tests/smudgeplot_smu.rs`, `tests/merge_routing_tests.rs` |
| CLI commands/flags | Clap-derived `kebab-case`; keep user-facing names stable | `fastq-stats`, `lineage-audit`, `--expected-kmers` | `src/cli/args.rs`, `src/cli/commands/mod.rs` |
| Serialized fields | `snake_case`; use explicit Serde defaults/skip rules where absence has meaning | `unique_count`, `weak_peak`, `expected_kmers` | `src/report/profile.rs`, `src/report/lineage_audit.rs`, `src/report/smudgeplot/mod.rs` |
| Python API/tests | PyO3 classes use `PascalCase`; Python methods and pytest methods use `snake_case`/`test_*` | `PyCounter`, `PyDatabase`, `test_create_counter_default_params` | `pyo3/src/counter.rs`, `pyo3/src/database.rs`, `pyo3/tests/test_counter.py` |

Use `kmer` in identifiers and `k-mer` in prose/messages, matching `src/kmer/validation.rs` and `src/profile/histogram.rs`. Do not rename established public types solely to normalize acronym casing.

## Code Style

### Rust formatting

- `Cargo.toml` selects Rust 2021. No `rustfmt.toml` or `.rustfmt.toml` exists, so rustfmt defaults apply: four-space indentation and standard rustfmt wrapping.
- Run `cargo fmt --all --check` from the repository root before submitting Rust changes. This is a stable-toolchain CI gate in `.github/workflows/ci.yml`.
- `pyo3/Cargo.toml` is a separate manifest, not a root workspace member. For binding edits, also run `cd pyo3 && cargo fmt --check`; the root formatting job in `.github/workflows/ci.yml` does not itself check that separate crate.
- Keep generated fixture content and hand-built expected strings readable, but let rustfmt format the surrounding Rust. Examples include `tests/smudgeplot_smu.rs` and `tests/profile_cli.rs`.

### Linting and source restrictions

- Root CI runs `cargo clippy --all-targets -- -D warnings`; the binding job runs the same command from `pyo3/` (`.github/workflows/ci.yml`). There is no `clippy.toml` with project-specific thresholds.
- `src/lib.rs` and `pyo3/src/lib.rs` deny `clippy::print_stdout` and `clippy::print_stderr`. `src/cli/commands/mod.rs` explicitly allows them because terminal output belongs at the CLI boundary. Use the `log` facade in library/binding code instead of bypassing this restriction.
- `tests/cjk_check.rs` denies CJK/CJK-punctuation string and character literals in non-CLI code under `src/` and `pyo3/`. `src/cli/commands/` is exempt, and comments/docstrings are excluded by that test. Keep new library error and log messages English; do not disable the gate for a shortcut.
- Python formatting is configured for Black with line length 88 and Python 3.11 in `pyo3/pyproject.toml`. Run `cd pyo3 && black tests/` for Python test edits; no Black check currently runs in `.github/workflows/ci.yml`.
- The Black, isort, pydocstyle, and docformatter hooks in `.pre-commit-config.yaml` are scoped to `python/`, which is absent from the current tree. Mypy settings exist in `pyo3/pyproject.toml`, but no mypy hook or CI command is configured. These are configuration remnants, not evidence of an active gate.

## Import Organization

Use three ordered groups in new Rust files: standard library, external crates, then crate/local imports. Separate groups with a blank line and keep `use` lists brace-grouped by source. This is the clear pattern in `src/cli/commands/profile.rs` and `src/profile/analysis.rs`:

```rust
use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::profile::{Histogram, ModelSpec};
```

Within a private submodule, `super::...` is used for sibling implementation details and `crate::...` for other domains; see `src/profile/fit.rs` and `src/smudgeplot/pairs.rs`. Some older files order groups differently, and rustfmt does not provide a project import-sorting policy, so do not rewrite unrelated imports just to make them uniform.

Module exposure follows two observed forms:

- A curated facade: `src/profile/mod.rs` keeps implementation modules private and re-exports the supported API with `pub use`.
- Public submodule APIs plus convenience re-exports: `src/smudgeplot/mod.rs` and the root `src/lib.rs`.

Choose the facade form for new internal algorithms. Add only the intended public types/functions to `pub use`; do not make every implementation module public merely to avoid an import change.

## Error Handling

### Library and domain errors

- Define domain-specific enums with `thiserror::Error` and a local `Result<T>` alias for new subsystems. `src/profile/error.rs` uses `ProfileError`/`Result`, while `src/smudgeplot/mod.rs` uses `SmudgeplotError`/`SmudgeplotResult`.
- Preserve structured variants for malformed rows, invalid parameters, overflow, I/O, and non-finite numerical results. Callers can then use `matches!` and display useful diagnostics; examples are `ProfileError::MalformedRow` and `SmudgeplotError::NumericOverflow` in `src/profile/error.rs` and `src/smudgeplot/mod.rs`.
- Propagate with `?`; attach the coverage, row, path, or parameter to the error at the point it is known. Parsing in `src/profile/histogram.rs` and `src/smudgeplot/smu.rs` demonstrates this context-first style.
- The root crate also retains `KmerError` in `src/error.rs`, `ProcessingError`/`ProcessingResult` in `src/core/error.rs`, and `RustKmerError` in `src/core/errors.rs`. Use the local domain error for new profile/smudgeplot work rather than adding another variant to every legacy hierarchy.
- Use `Option` for ordinary absence or an infeasible trial, not to hide malformed input. `src/profile/optimize.rs` returns `Option<LmFit>` for failed trial fits while hard optimization failures remain `ProfileError`.

### CLI and bindings

- CLI `execute` functions return `anyhow::Result<()>`. Use `bail!` for argument/contract violations and `.with_context(...)` for fallible operations, as in `src/cli/commands/profile.rs`, `src/cli/commands/smudgeplot.rs`, and `src/cli/commands/lineage_audit.rs`.
- Do not `unwrap()` user input, filesystem operations, parsing, or numerical conversion in production paths. Reserve `expect()` for an invariant already established by the surrounding code; tests may use `unwrap()` freely.
- PyO3 translates errors at the Python boundary instead of panicking across FFI. `pyo3/src/counter.rs`, `pyo3/src/database.rs`, and `pyo3/src/io.rs` map invalid values/format problems to `PyValueError`, missing files to `PyFileNotFoundError`, and operational core failures to `PyRuntimeError`. Match the existing method's exception contract when extending it.

## Logging

- Initialize logging only in the executable: `src/main.rs` builds an `env_logger` from `RUST_LOG`, defaulting to `info`, with timestamped stderr records.
- Library code emits structured events through `log::{debug, info, warn, error}`. Count/merge progress examples are in `src/cli/commands/count.rs` and `src/database/streaming_merge.rs`.
- Keep machine-readable report data out of log messages. New commands write reports through `src/report/` and reserve stderr for diagnostics; see `src/cli/commands/profile.rs` and `src/cli/commands/smudgeplot.rs`.
- `pyo3/src/lib.rs` initializes classes but not a global logger, and `pyo3/Cargo.toml` has no `env_logger` dependency. Binding code must not assume its `log` records are visible unless the embedding application installs a logger.

## Comments

- Start modules with `//!` docs that state the format, algorithm, or public responsibility. Document public structs/functions and non-obvious invariants with `///`; representative current modules are `src/profile/fit.rs`, `src/smudgeplot/pairs.rs`, and `src/database/format.rs`.
- Explain *why* for numerical stability, compatibility, determinism, and safety decisions. For example, document why an arithmetic operation is checked or why a comparison uses a tolerance, rather than repeating the next line of code.
- Clap argument doc comments become user-facing help, so write them as concise CLI documentation. See `src/cli/args.rs` and the option structs in `src/cli/commands/profile.rs`.
- Existing older code and tests contain phase/plan narration. New comments should describe the current contract, not the implementation chronology. No `missing_docs` lint or rustdoc CI gate is configured in `Cargo.toml` or `.github/workflows/ci.yml`.
- Python tests use module/class/method docstrings (`pyo3/tests/test_counter.py`). Black is active configuration; the Google-style pydocstyle settings in `.pydocstylerc` are not wired to a current hook because of the `python/` path filter noted above.

## Function Design

No numeric function-length or file-length limit is configured. New code should keep public entry points readable and extract coherent numerical, parsing, or routing steps:

- `analyse_histogram` delegates optimization and peak detection in `src/profile/analysis.rs`.
- `src/smudgeplot/pairs.rs` separates pair extraction from neighbor aggregation.
- `src/cli/commands/smudgeplot.rs` leaves CLI orchestration in `execute` and uses private helpers for aggregation/output.

Do not use long legacy command modules as a target size. Add a helper when a block has an independent contract that can be tested directly. Keep tightly coupled linear parsing/report-building logic together when extraction would only pass large bundles of mutable state.

## Module Design

The current dependency direction is:

1. CLI definitions and dispatch: `src/cli/args.rs`, `src/cli/commands/mod.rs`, and `src/main.rs`.
2. Domain logic: `src/profile/`, `src/smudgeplot/`, `src/database/`, `src/kmer/`, and related library modules.
3. Report/serialization and atomic publication: `src/report/profile.rs`, `src/report/lineage_audit.rs`, and `src/report/smudgeplot/`.

For a new CLI capability, put argument types in `src/cli/args.rs` or the command module, register the variant/module/dispatch in `src/cli/commands/mod.rs` and `src/main.rs`, and keep reusable computation in the library rather than in `execute`.

Use explicit options/configuration structs with `Default` for algorithms (`FitOptions`, `AnalysisOptions`, `PairSearchConfig`, `LocalAggregationConfig`, and `MergeConfig` in `src/profile/`, `src/smudgeplot/`, and `src/database/merge.rs`). Prefer borrowed slices, `&Path`, and `BufRead`/`Write` boundaries where practical, returning owned result structures at the API edge.

Preserve deterministic behavior at boundaries: ordered `BTreeMap`s and explicit sorts appear in `src/smudgeplot/local_aggregation.rs`, `src/report/profile.rs`, and `src/cli/commands/count.rs`. For file reports, write a temporary sibling and persist it only after successful serialization, following `src/report/profile.rs` and `src/report/lineage_audit.rs`; do not truncate an existing output before computation succeeds.

For parallel library work, accept a thread count and use a local Rayon pool rather than mutating process-global pool state. The scoped/local-pool approach is visible in `src/cli/commands/count.rs` and exercised by `tests/parallel_count_tests.rs`.

## Aspirational vs. Enforced

- **Enforced in CI:** root rustfmt, root/binding Clippy with warnings denied, root debug/release tests, and the PyO3 wheel build in `.github/workflows/ci.yml`.
- **Enforced by the Rust test suite:** non-CLI CJK literals through `tests/cjk_check.rs` when `cargo test` runs.
- **Configured but not CI-enforced:** Black/mypy/coverage settings in `pyo3/pyproject.toml` and the currently path-dormant Python hooks in `.pre-commit-config.yaml`.
- **Not configured:** a project import sorter, Ruff configuration, documentation coverage gate, or numeric function-size limit. Do not cite editor cache directories or old task documents as lint configuration.

---

*Convention analysis: 2026-12-20*
