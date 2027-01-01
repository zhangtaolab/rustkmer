# Examples Blueprint

## System Overview

Illustrative examples demonstrating rustkmer through the CLI, the `pyrustkmer` PyO3 API, application prototypes, a Nextflow pipeline, and a Snakemake workflow. These are teaching/demo scripts, not production code. Several demo fixtures referenced by the scripts (`examples/data/demo_rice_genome.fa.gz`, `test_data/databases/small_test.rkdb`) are absent in the current tree; the bash/utils scripts guard on them and exit at their prerequisite checks, while the Python demos fail at database load time, until the data is supplied.

## Local Interface & Invariants

Direct files in `examples/`:

- `[examples/engine_probe.rs:main]` Cargo example: a producer/worker timing probe for the shared counting engine, compiled only with the `profiling` feature. Counts one file at k=21 canonical via `CountEngine`/`EngineConfig`, calls `finish`, and prints one JSON object (`input`, `threads`, `wall_nanos`, `producer_nanos`, per-worker `batches`/`busy_nanos`). Without the feature it prints a build hint to stderr and exits 2; bad arguments/format/threads also exit 2.
- `examples/README.md` is the human-written suite guide (preserved; this contract is `EGM.md`).

Invariants:
- `engine_probe` requires exactly 3 arguments (`<input-path> <fasta|fastq> <threads>`), threads ≥ 1, and the `profiling` feature for diagnostics (`[examples/engine_probe.rs:main]`).

Side Effects:
- `engine_probe` reads one input file and prints JSON to stdout (diagnostics to stderr on error) (`[examples/engine_probe.rs:main]`).

## Subdirectories & System Boundaries

- `application`: [./application/EGM.md](./application/EGM.md) — ten k-mer-driven FASTA N-gap filling / unsupported-base marking scripts (legacy `rustkmer.Database` API and in-repo `pyrustkmer` PyO3; several hardcoded macOS-path prototypes) plus `.fa`/`.fxi` fixtures.
- `bash`: [./bash/EGM.md](./bash/EGM.md) — five numbered self-contained CLI scripts (counting, database ops, querying, fuzzy search, benchmarking); resolve CLI from `PATH` or `./target/release/rustkmer`, write to `examples/output/`.
- `python`: [./python/EGM.md](./python/EGM.md) — eight `pyrustkmer` PyO3 demos (fuzzy, position-constrained mutations, exact/prefix/hybrid, batch, performance); read-only with respect to databases.
- `utils`: [./utils/EGM.md](./utils/EGM.md) — `prepare_data.sh` (decompress demo data) and `verify_consistency.sh` (master verification harness running bash/python examples and emitting a Markdown report).
- `nextflow`: [./nextflow/EGM.md](./nextflow/EGM.md) — DSL2 workflow (`main.nf` + `nextflow.config`) exercising the three `modules/local` processes (count → histogram → query_per_read).
- `snakemake`: [./snakemake/EGM.md](./snakemake/EGM.md) — minimal Snakemake wrapper (`Snakefile` + `config.example.json`) exercising count → histogram → fastq-stats → lineage-audit.

## Global Invariants

- Examples are illustrative; the Python demos are read-only with respect to databases. Some scripts reference the legacy `rustkmer` Python module (not in this repo) or absent fixtures and warn/guard rather than silently succeeding (`[examples/application/process_fasta_gaps_pyo3.py:gap_filling_pyo3]`, `[examples/bash/EGM.md]`).

## Global Side Effects

- bash/utils scripts write artifacts under `examples/output/`; application scripts write filled/marked FASTA outputs; the Nextflow pipeline runs the local modules in task work directories (`[examples/bash/EGM.md]`, `[examples/utils/EGM.md]`, `[examples/nextflow/EGM.md]`).

## System Verification

- Run: `None` (illustrative examples; run individually). `engine_probe`: `cargo build --release --locked --features profiling --example engine_probe`.
