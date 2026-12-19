---
title: Architecture
---
<!-- generated-by: gsd-doc-writer -->

# Architecture

## System overview

RustKmer is a single-crate Rust library and command-line application for counting k-mers in genomic sequencing data, persisting the counts to an indexed binary database (`.rkdb`), and querying that database through exact, prefix, suffix, and mutation-tolerant (fuzzy) lookups. It additionally derives genome-profile and Smudgeplot analyses from k-mer frequency histograms and emits deterministic text, JSON, and SVG reports. Primary inputs are FASTA/FASTQ files (optionally gzip/bzip2/xz-compressed, optionally memory-mapped) plus query strings or query files; primary outputs are `.rkdb` databases, query result streams, and analysis reports. The architectural style is a layered, module-oriented pipeline: an argument-parsing CLI and a separate PyO3 binding crate both act as thin front ends over a shared library whose layers progress from sequence I/O → k-mer encoding → concurrent counting → persistence/indexing → query/analysis → reporting. Parallelism is cross-cutting through Rayon, `Arc`, and sharded concurrent hash maps.

## Component diagram

```
                    ┌────────────────────────┐   ┌────────────────────────┐
                    │ CLI                    │   │ Python bindings        │
                    │ main.rs, cli/          │   │ pyo3/ (pyrustkmer)     │
                    │ count/query/merge/...  │   │ PyCounter/PyDatabase/..│
                    └───────────┬────────────┘   └───────────┬────────────┘
                                │                            │
                                └─────────────┬──────────────┘
                                              v
                                  ┌────────────────────────┐
                                  │ I/O layer (io/)        │
                                  │ FASTA/FASTQ, discovery │
                                  │ compression, mmap      │
                                  └───────────┬────────────┘
                                              v
                                  ┌────────────────────────┐
                                  │ k-mer encoding (kmer/) │
                                  │ canonical, u64, u128   │
                                  └───────────┬────────────┘
                                              v
                                  ┌────────────────────────┐
                                  │ counting (hash/)       │
                                  │ KmerCounter (DashMap)  │
                                  │ + overflow/filtering   │
                                  └───────────┬────────────┘
                                              v
              ┌────────────────────────────────────────────────────────────┐
              │ database/ : RKDB format, index, query, merge               │
              │ format / index / query / prefix_query / suffix_query /      │
              │ streaming_merge / prefix_cache_merge / stats                │
              └────┬─────────────────┬──────────────────┬──────────────────┘
                   v                 v                  v
         ┌─────────────────┐ ┌────────────────┐ ┌────────────────────────┐
         │ fuzzy query     │ │ analysis       │ │ output & report        │
         │ fuzzy/ +        │ │ profile/ +     │ │ output/, report/       │
         │ prefix/suffix   │ │ smudgeplot/    │ │ text, JSON, SVG, .rkdb │
         └─────────────────┘ └────────────────┘ └────────────────────────┘

  Cross-cutting: config/ (configuration), core/ (metadata, monitoring,
                 persistence), memory/ (limits, paging), error/ (shared errors)
```

The arrows indicate the direction of data flow for the typical count → persist → query workflow. Exact and fuzzy query paths read the same on-disk database; analysis commands consume histograms produced by counting.

## Data flow

1. **Command entry** — `src/main.rs` parses arguments via `Args::parse()` from `src/cli/args.rs`, initializes logging, validates query arguments, and dispatches to a handler in `src/cli/commands/` (`count`, `query`, `dump`, `stats`, `fuzzy`, `merge`, `prefix`, `histogram`, `fastq_stats`, `lineage_audit`, `profile`, `smudgeplot`).
2. **Input discovery and reading** — the count handler resolves input files or directories through `src/io/discovery.rs`; `src/io/fasta.rs` and `src/io/fastq.rs` open (possibly compressed) records, using `src/io/mmap.rs` for memory-mapped reads on large files.
3. **Encoding and counting** — each record's sequence is converted to canonical k-mers (`src/kmer/canonical.rs`, `src/kmer/encoding.rs`, u128 encoding for k ≤ 64) inside Rayon worker tasks; `KmerCounter` in `src/hash/table.rs` increments counts in a `DashMap<u64,u32>` / `DashMap<u128,u32>` with overflow handling in `src/hash/overflow.rs`.
4. **Persistence** — counts are assembled into `KmerEntry` records with a `DatabaseHeader` (magic `RKDB`, version `2`) and written to an `.rkdb` file by `RKDatabase` in `src/database/format.rs`; `src/database/index.rs` can build a `DatabaseIndex` over sorted entries for fast lookup. Alternate serializations go through `src/output/binary.rs` and `src/output/text.rs`.
5. **Querying** — `DatabaseQuery::open()` in `src/database/query.rs` loads the database (optionally preloading an index) and resolves exact counts with `query_kmer` / `query_multiple`. Prefix (`src/database/prefix_query.rs`), suffix (`src/database/suffix_query.rs`), and wildcard/mutation-tolerant (`src/fuzzy/`) queries route to specialized paths that expand or normalize the query before lookup.
6. **Merging** — multiple databases are combined either through the streaming external merge in `src/database/streaming_merge.rs` (`ExternalMerger`, `StreamingMergeIterator`, `TempFileManager`) or the prefix-cache merge in `src/database/prefix_cache_merge.rs` (`ExternalSortMerger`), with temporary files managed by `src/database/temp_lifecycle.rs`.
7. **Analysis and reporting** — k-mer frequency histograms feed the GenomeScope 2.0 model fitting in `src/profile/` and the coverage-pair aggregation/inference in `src/smudgeplot/`; `src/report/` writes deterministic text, JSON, and SVG artifacts through an atomic temp-directory-and-rename strategy.

The PyO3 crate in `pyo3/` mirrors steps 3–5: `PyCounter`, `PyDatabase`, `PyFuzzyQuery`, `PyPrefixQuery`, and `PyFormatter` wrap the same library modules and are registered on the `pyrustkmer` module in `pyo3/src/lib.rs`.

## Key abstractions

- **`KmerCounter`** (`src/hash/table.rs`) — the primary counting engine, re-exported at the crate root in `src/lib.rs`; backed by a private `CounterTable` (`DashMap<u64,u32>` / `DashMap<u128,u32>`) and constructible via `KmerCounterBuilder`.
- **`Kmer` and encoding functions** (`src/kmer/mod.rs`, `src/kmer/encoding.rs`, `src/kmer/canonical.rs`) — 2-bit k-mer representation and canonicalization for k sizes 1–64, with u128 encoding as the canonical form and legacy u64 helpers retained for k ≤ 32.
- **`RKDatabase`, `DatabaseHeader`, `KmerEntry`, `DatabaseFormat`** (`src/database/format.rs`) — the on-disk `.rkdb` binary format; the header carries the `RKDB` magic and version `2`.
- **`DatabaseIndex`** (`src/database/index.rs`) — an in-memory lookup structure built from sorted entries, offering `query(kmer) -> Option<u32>` and memory-usage reporting.
- **`DatabaseQuery`** (`src/database/query.rs`) — the exact-query facade over a database, with `open`, `query_kmer`, `query_multiple`, and `get_info`.
- **`FuzzyQueryEngine` / `FuzzyQuery`** (`src/fuzzy/query.rs`) — mutation- and wildcard-tolerant query engine, together with expansion, normalization, and mutation modules in `src/fuzzy/`.
- **`Histogram`, `Model`, and fitters** (`src/profile/`) — a self-contained Rust implementation of GenomeScope 2.0 mathematics, including integer partitions, model selection, and Levenberg–Marquardt fitting (`src/profile/optimize.rs`).
- **`Fishnet` / `SmudgeplotAnalysis`** (`src/smudgeplot/`) — sparse coverage-pair histograms and deterministic Smudgeplot inference (`src/smudgeplot/inference.rs`, `src/smudgeplot/pairs.rs`).
- **`Args` / `Commands`** (`src/cli/args.rs`) — the CLI surface; each variant dispatches to a handler under `src/cli/commands/`.
- **`ConfigManager`, `KmerError` / `ProcessingResult`, and Python classes** — configuration (`src/config/manager.rs`), shared error handling (`src/error.rs`), and the Python API (`PyCounter`, `PyDatabase`, `PyFuzzyQuery`, etc. in `pyo3/src/lib.rs`).

## Directory structure rationale

The repository is a single Rust crate (`Cargo.toml` defines one library target at `src/lib.rs` and one binary at `src/main.rs`) with a separate PyO3 sub-crate. `src/` is organized by capability so that each layer has one home:

- **`src/cli/`** — argument definitions (`args.rs`) and one module per command under `commands/`, keeping the binary thin.
- **`src/core/`** — cross-cutting infrastructure: metadata schemas, monitoring/timers, and database persistence helpers.
- **`src/io/`** — sequence file parsing (FASTA/FASTQ), compression handling, file discovery, and memory mapping.
- **`src/kmer/`** — k-mer representation, encoding, canonicalization, and validation.
- **`src/hash/`** — concurrent counting (`KmerCounter`), hash tables, overflow storage, and count filtering.
- **`src/database/`** — the `.rkdb` format, indexing, exact/prefix/suffix query paths, merging strategies, and statistics.
- **`src/fuzzy/`** — wildcard expansion, length normalization, mutation generation, and fuzzy query execution.
- **`src/profile/`** and **`src/smudgeplot/`** — independent implementations of genome profiling (GenomeScope 2.0) and coverage-pair analysis.
- **`src/output/`** and **`src/report/`** — serialization formats and deterministic report generation.
- **`src/memory/`**, **`src/config/`**, **`src/error.rs`** — memory limits/paging, configuration management, and shared error types used across layers.

Supporting directories at the repository root:

- **`pyo3/`** — the separate PyO3 crate producing the `pyrustkmer` Python module, with its own tests under `pyo3/tests/`.
- **`tests/`** — Rust integration, contract, consistency, property, and golden-file tests (including `.rkdb` fixtures).
- **`docs/`** — MkDocs documentation source organized into getting-started, user-guide, API-reference, tutorials, deployment, guides, and implementation sections.
- **`examples/`**, **`test_data/`**, **`data/`** — runnable examples/sample FASTAs, test-data generators, and a worked analysis dataset.
- **`scripts/`**, **`tools/`**, **`.github/workflows/`** — benchmarking/version/test helper scripts, an auxiliary tool crate, and CI/docs/performance-regression workflows.
