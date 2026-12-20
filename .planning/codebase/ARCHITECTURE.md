---
last_mapped_commit: acd9989c42efcd49e9e60cbcc2325f60bdb6247b
last_mapped_at: 2026-12-20
---
<!-- refreshed: 2026-12-20 -->
# Architecture

**Analysis Date:** 2026-12-20

## System Overview

RustKmer is a synchronous Rust library plus a command-line application for local genomic files. The executable parses a subcommand, orchestrates native Rust modules, and writes text, JSON, SVG, or RKDB files. A separate `cdylib` crate exposes a subset of the same storage and counting capabilities to Python; it does not expose the profile or Smudgeplot analysis APIs (`pyo3/src/lib.rs:17-53`).

```text
┌──────────────────────────────────────────────────────────────────────────┐
│                            Public entry surfaces                         │
├───────────────────────┬───────────────────────┬──────────────────────────┤
│ CLI                   │ Rust library          │ Python extension         │
│ `src/main.rs`         │ `src/lib.rs`          │ `pyo3/src/lib.rs`        │
└───────────┬───────────┴───────────┬───────────┴────────────┬─────────────┘
            │                       │                        │
            ▼                       ▼                        ▼
┌──────────────────────────────────────────────────────────────────────────┐
│                     Commands and native domain modules                   │
│ `src/cli/commands/`  `src/hash/`  `src/kmer/`  `src/database/`           │
│ `src/profile/`       `src/smudgeplot/`                                   │
└───────────────────────────────────┬──────────────────────────────────────┘
                                    │
                                    ▼
┌──────────────────────────────────────────────────────────────────────────┐
│                      I/O, reporting, and local persistence               │
│ `src/io/`  `src/report/`  `src/output/`  `src/core/database/`            │
└───────────────────────────────────┬──────────────────────────────────────┘
                                    │
                                    ▼
┌──────────────────────────────────────────────────────────────────────────┐
│ FASTA/FASTQ and compressed input; RKDB, histogram, SMU, JSON, TSV, SVG   │
│                         on the local filesystem                          │
└──────────────────────────────────────────────────────────────────────────┘
```

## Component Responsibilities

| Component | Responsibility | File |
|-----------|----------------|------|
| CLI grammar | Declare all subcommands, typed analysis arguments, argument groups, and k/ploidy parsers. | `src/cli/args.rs` |
| CLI dispatch | Initialize logging, validate query argument combinations, and invoke exactly one command handler. | `src/main.rs` |
| Count orchestration | Resolve input files and thread settings, stream sequence records, update the shared counter, filter, sort, and emit text or RKDB. | `src/cli/commands/count.rs` |
| Native audits | Produce FASTQ statistics, convert RKDB to a full histogram, and cross-check FASTQ/RKDB/histogram lineage. | `src/cli/commands/fastq_stats.rs`, `src/cli/commands/histogram.rs`, `src/cli/commands/lineage_audit.rs` |
| K-mer representation | Encode/decode low-bit DNA values, validate bases, compute reverse complements, and select canonical representatives. | `src/kmer/encoding.rs`, `src/kmer/canonical.rs`, `src/kmer/validation.rs` |
| Concurrent counting | Own dense/wide `DashMap` storage, atomic total observations, count saturation/error behavior, filtering, and counter merging. | `src/hash/table.rs`, `src/hash/filtering.rs` |
| Sequence input | Discover files and expose FASTA/FASTQ readers, extension-based decompression, and an independent mmap utility. | `src/io/discovery.rs`, `src/io/fasta.rs`, `src/io/fastq.rs`, `src/io/mmap.rs` |
| RKDB format | Define the v2 header and entry layout, eager database loading, lookup, compatibility checks, and merge dispatch. | `src/database/format.rs` |
| Query engines | Provide exact disk/preloaded lookup plus prefix, optimized prefix, suffix, and fuzzy-query implementations. | `src/database/query.rs`, `src/database/prefix_query.rs`, `src/database/prefix_query_optimized.rs`, `src/database/suffix_query.rs`, `src/fuzzy/` |
| Merge implementations | Supply in-memory, external streaming, and prefix-cache routes, route configuration, temporary-file management, and stale-temp cleanup. | `src/database/streaming_merge.rs`, `src/database/prefix_cache_merge.rs`, `src/database/merge_config.rs`, `src/database/temp_lifecycle.rs` |
| Genome profile | Parse histograms and implement negative-binomial mixtures, integer-partition topologies, multi-start fitting, uncertainty, estimates, diagnostics, and candidate selection. | `src/profile/` |
| Smudgeplot analysis | Parse sparse SMU tables, extract Hamming-1 pairs, aggregate local peaks, build fishnets, infer lambda, and summarize smudges. | `src/smudgeplot/` |
| Analysis reports | Convert analysis values into deterministic JSON/text/TSV/SVG file maps, hash inputs, and publish complete output directories without overwriting. | `src/report/mod.rs`, `src/report/profile.rs`, `src/report/smudgeplot.rs` |
| Python adapter | Wrap counting, RKDB access, exact/fuzzy/prefix queries, merging, and formatting in `#[pyclass]` types and translate errors to Python. | `pyo3/src/counter.rs`, `pyo3/src/database.rs`, `pyo3/src/fuzzy_query.rs`, `pyo3/src/prefix_query.rs` |
| Secondary support APIs | Provide configuration objects, generic output serializers, metadata/persistence helpers, memory utilities, and feature-gated metrics. | `src/config/`, `src/output/`, `src/core/`, `src/memory/` |

## Pattern Overview

**Overall:** Layered, command-driven pipelines over value-oriented native libraries, with facade modules and filesystem adapters.

**Key Characteristics:**
- Keep CLI parsing and dispatch in `src/cli/args.rs` and `src/main.rs`; keep reusable scientific logic out of those files.
- Expose selected domain APIs through `src/profile/mod.rs` and `src/smudgeplot/mod.rs`; consumers use the facade instead of private implementation modules.
- Transform explicit values: `Histogram` → `AnalysisResult`, and `SmuTable` → `LocalAggregation` → `SmudgeplotAnalysis`.
- Share low-level DNA and RKDB representations across commands instead of converting through strings at every boundary.
- Parallelize CPU-heavy record encoding/counting with Rayon while preserving sequential compressed-input reading (`src/cli/commands/count.rs:423-617`).
- Render reports into `BTreeMap<String, String>` values before touching the destination (`src/report/mod.rs:43-78`).
- Treat RKDB, histogram, SMU, and report JSON as local file contracts; no network service, transactional server, or background worker participates.

## Layers

**Entry and adapter layer:**
- Purpose: Define external argument/Python contracts and translate errors.
- Location: `src/main.rs`, `src/cli/args.rs`, `src/lib.rs`, `pyo3/src/`
- Contains: Clap types, command matching, public module exports, `#[pymodule]`/`#[pyclass]` adapters.
- Depends on: Command handlers and public native modules.
- Used by: Shell users, Rust downstream crates, and Python callers.

**Command orchestration layer:**
- Purpose: Validate command-specific combinations, connect domain stages, choose outputs, and present operator diagnostics.
- Location: `src/cli/commands/`
- Contains: One handler per live subcommand plus command-local argument/result types.
- Depends on: `src/io/`, `src/hash/`, `src/database/`, `src/profile/`, `src/smudgeplot/`, and `src/report/`.
- Used by: `src/main.rs`; selected parsing helpers are also reused by `pyo3/src/database.rs`.

**Sequence and counting layer:**
- Purpose: Turn FASTA/FASTQ bases into canonical packed keys and concurrent counts.
- Location: `src/io/`, `src/kmer/`, `src/hash/`
- Contains: Record readers, decompression, low-bit codecs, canonicalization, dense/wide tables, filters.
- Depends on: `src/error.rs` and external parser/concurrency crates declared in `Cargo.toml`.
- Used by: Count orchestration, Python counting, RKDB construction, and Smudgeplot pair extraction.

**Persistence and retrieval layer:**
- Purpose: Read/write RKDB and answer exact, prefix, suffix, fuzzy, statistics, dump, and merge requests.
- Location: `src/database/`, with fuzzy expansion in `src/fuzzy/`
- Contains: Header/entry codecs, eager `RKDatabase`, seekable `DatabaseQuery`, indexes, merge strategies, and temp lifecycle.
- Depends on: `src/kmer/`, `src/error.rs`, local files, and temporary directories.
- Used by: Query-like commands, histogram/lineage readers, Smudgeplot, Python, and merge.

**Scientific analysis layer:**
- Purpose: Perform deterministic genome-profile and coverage-pair inference without CLI or rendering concerns.
- Location: `src/profile/`, `src/smudgeplot/`
- Contains: Serializable options/results, numerical kernels, combinatorics, typed domain errors, and analysis pipelines.
- Depends on: Profile depends on its own modules; Smudgeplot also adapts `RKDatabase` and k-mer canonicalization in `src/smudgeplot/pairs.rs`.
- Used by: `src/cli/commands/profile.rs`, `src/cli/commands/smudgeplot.rs`, integration tests, and Rust library consumers.

**Presentation and support layer:**
- Purpose: Serialize analysis artifacts and provide cross-cutting configuration, metadata, monitoring, and memory helpers.
- Location: `src/report/`, `src/output/`, `src/core/`, `src/config/`, `src/memory/`
- Contains: SVG primitives, report renderers, atomic publication, generic serializers, config objects, metadata, and metrics.
- Depends on: Analysis result types for `src/report/`; general Rust/local filesystem APIs for support modules.
- Used by: Analysis commands use `src/report/`; other support modules are public secondary APIs rather than mandatory stages in every command.

## Data Flow

### Primary Request Path — count sequences into RKDB

1. Clap constructs `Args` and `Commands::Count` (`src/main.rs:8-10`, `src/cli/args.rs:220-240`).
2. `execute_count` validates k, input selection, filters, output, and thread precedence (`src/cli/commands/count.rs:33-162`).
3. Input discovery and extension handling select `FastaProcessor` or `FastqProcessor`; compressed input remains a sequential producer (`src/cli/commands/count.rs:218-275`, `src/io/fastq.rs:49-84`).
4. Records are buffered in chunks of 4096; Rayon workers encode/canonicalize valid windows and call `KmerCounter::increment` through an `Arc` (`src/cli/commands/count.rs:423-617`).
5. `CounterTable` selects `DashMap<u64, u32>` for k ≤ 32 and `DashMap<u128, u32>` for k = 33..=64; per-key entry mutation preserves atomic read-modify-write behavior (`src/hash/table.rs:36-87`, `src/hash/table.rs:241-339`).
6. The command obtains filtered `(u128, u32)` pairs and sorts by encoded key by default; `--no-sort` opts out (`src/cli/commands/count.rs:65-72`, `src/cli/commands/count.rs:692-712`).
7. `DatabaseHeader::write_to` emits the 42-byte v2 header and each `KmerEntry::write_to` emits a 20-byte little-endian record (`src/cli/commands/count.rs:718-759`, `src/database/format.rs:194-299`, `src/database/format.rs:337-389`).
8. Text output follows a separate branch and writes decoded sequence/count rows (`src/cli/commands/count.rs:309-315`, `src/cli/commands/count.rs:639-687`).

### Histogram and genome-profile flow

1. `histogram` streams exactly the declared RKDB entries into `BTreeMap<count, frequency>`, rejects zero counts/trailing bytes, and emits every coverage from 1 through the maximum, including zero-frequency rows (`src/cli/commands/histogram.rs:20-99`, `src/cli/commands/histogram.rs:101-150`).
2. `profile` hashes and parses the two-column histogram, builds `AnalysisOptions`, and maps topology 0/-1/positive to `Full`/`AllExplicit`/`Explicit` (`src/cli/commands/profile.rs:11-35`).
3. `analyze_histogram` preprocesses fitting rows, enumerates deterministic rounds/topologies/peak hypotheses, retains candidates and diagnostics, and requires a converged selectable fit (`src/profile/analysis.rs:543-649`).
4. `fit_histogram` uses at most 2000 fitting points, deterministic starts, analytically profiled linear length, and bounded Levenberg–Marquardt trials (`src/profile/fit.rs:61-150`, `src/profile/optimize.rs`).
5. `analyze_fit` computes standard errors, error cutoff, genome estimates, scores, and warnings against the full original histogram (`src/profile/analysis.rs:315-459`).
6. `src/report/profile.rs:25-59` renders `summary.txt`, `report.json`, `model.tsv`, `candidates.json`, `progress.txt`, `plot.svg`, and `plot.log.svg`.
7. `write_output_directory` syncs all files in a sibling temporary directory and renames the complete directory; an existing output is rejected (`src/report/mod.rs:43-78`).

### Smudgeplot flow

1. Clap requires exactly one of `--database` or `--smu` (`src/cli/args.rs:142-201`).
2. RKDB input is eagerly loaded, canonical classes are merged independently of header flags, oriented Hamming-1 pairs are degree-filtered, and minor/major coverage frequencies become a `SmuTable` (`src/cli/commands/smudgeplot.rs:24-44`, `src/smudgeplot/pairs.rs:42-164`).
3. SMU input bypasses pair extraction and uses checked three-column parsing (`src/cli/commands/smudgeplot.rs:45-60`, `src/smudgeplot/smu.rs`).
4. `local_aggregation` deterministically annotates local peaks and error/unassigned rows (`src/smudgeplot/aggregate.rs:55-70`).
5. `analyze_smudges` either honors fixed lambda or runs coarse/medium/fine centrality grids, builds the fishnet, and reannotates local structures (`src/smudgeplot/inference.rs:82-137`, `src/smudgeplot/inference.rs:209-241`).
6. `src/report/smudgeplot.rs:27-83` renders pair, peak, smudge, summary, JSON, and SVG artifacts; automatic lambda inference also emits `centrality.tsv` and `centrality.svg`.
7. The shared no-clobber temporary-directory publication step completes the flow (`src/cli/commands/smudgeplot.rs:74-85`, `src/report/mod.rs:45-78`).

### Query and merge flows

- **Exact query:** `DatabaseQuery::open` validates the header and optionally preloads entries. Sorted databases support seek-based binary search; unsorted databases require preloading. Canonical mode transforms each encoded query before lookup (`src/database/query.rs:37-70`, `src/database/query.rs:107-209`). Direct, batch, sequence, and interactive selection lives in `src/cli/commands/query.rs`.
- **Prefix/suffix/fuzzy:** CLI adapters call the specialized engines in `src/database/prefix_query.rs`, `src/database/prefix_query_optimized.rs`, `src/database/suffix_query.rs`, and `src/fuzzy/`; keep expansion, normalization, and wildcard behavior there rather than in `src/main.rs`.
- **Merge:** `execute_merge` builds `MergeConfig`, initializes the process-wide Rayon pool when requested, calls `RKDatabase::merge_databases`, and writes the returned `RKDatabase` (`src/cli/commands/merge.rs:300-385`, `src/cli/commands/merge.rs:442-454`). Dispatch honors explicit prefix-cache, explicit streaming, rejected over-budget memory mode, or estimate-driven auto routing (`src/database/format.rs:957-1096`). External chunks and stale-temp handling live in `src/database/streaming_merge.rs` and `src/database/temp_lifecycle.rs`.
- **Lineage audit:** `fastq-stats` supplies independent read/base/window counts; `lineage-audit` compares those counts with RKDB observations and histogram frequency vectors, then writes a structured JSON verdict (`src/cli/commands/fastq_stats.rs`, `src/cli/commands/lineage_audit.rs:73-124`).

**State Management:**
- `KmerCounter` is the shared mutable counting state; `Arc` shares it across Rayon workers and `DashMap` shards protect per-key updates (`src/hash/table.rs`).
- Profile and Smudgeplot stages return owned, serializable result values rather than hiding analysis state in globals (`src/profile/analysis.rs:167-174`, `src/smudgeplot/inference.rs`).
- `RKDatabase` owns an eager `Vec<KmerEntry>`; `DatabaseQuery` owns either a seekable buffered file or an optional entry cache (`src/database/format.rs:414-420`, `src/database/query.rs:15-26`).
- Report generation holds a deterministic filename→contents map; output directories and RKDB files are the durable state.
- No external database, network session, authentication session, or server-side application state exists.

## Key Abstractions

**`KmerCounter`:**
- Purpose: Concurrent canonical k-mer accumulation with a uniform `u128` public API and width-specialized private storage.
- Examples: `src/hash/table.rs`, `src/cli/commands/count.rs`, `pyo3/src/counter.rs`
- Pattern: Shared ownership plus interior mutability; dense/wide enum selected at construction.

**Packed k-mer codecs:**
- Purpose: Represent DNA in two bits per base and apply reverse-complement/canonical operations without string allocation.
- Examples: `src/kmer/encoding.rs`, `src/kmer/canonical.rs`, `src/kmer/mod.rs`
- Pattern: Free functions over `u64`/`u128`, with `Kmer` as a value wrapper.

**`DatabaseHeader` / `KmerEntry` / `RKDatabase`:**
- Purpose: Define RKDB v2 wire metadata, fixed-size records, eager storage, lookup, and merge routing.
- Examples: `src/database/format.rs`, `src/cli/commands/histogram.rs`, `src/smudgeplot/pairs.rs`
- Pattern: Explicit serialization primitives plus an owning aggregate; readers reuse the same record codec.

**`DatabaseQuery`:**
- Purpose: Abstract preloaded versus seek-based exact lookup while retaining header-driven canonical behavior.
- Examples: `src/database/query.rs`, `src/cli/commands/query.rs`
- Pattern: Strategy selection at open time (`preload` boolean), then binary or linear search.

**`Histogram` / `AnalysisOptions` / `AnalysisResult`:**
- Purpose: Separate parsed observations, fit controls, selected candidate, all candidates, and nonfatal diagnostics.
- Examples: `src/profile/histogram.rs`, `src/profile/analysis.rs`, `src/cli/commands/profile.rs`
- Pattern: Immutable stage inputs and serializable value results behind `src/profile/mod.rs`.

**`SmuTable` / `LocalAggregation` / `SmudgeplotAnalysis`:**
- Purpose: Represent sparse coverage-pair frequencies, local peak annotations, and final lambda/fishnet/smudge results.
- Examples: `src/smudgeplot/smu.rs`, `src/smudgeplot/aggregate.rs`, `src/smudgeplot/inference.rs`
- Pattern: Checked constructors and deterministic transformations; `PairSearchConfig` and `LocalAggregationConfig` control adapters/stages.

**Report file maps:**
- Purpose: Decouple rendering from filesystem publication and preserve deterministic artifact names/order.
- Examples: `src/report/profile.rs:25-59`, `src/report/smudgeplot.rs:27-83`, `src/report/mod.rs:45-78`
- Pattern: Builder returns `BTreeMap<String, String>`; a shared publisher performs all side effects.

**Domain facades:**
- Purpose: Re-export supported analysis types while hiding internal module layout.
- Examples: `src/profile/mod.rs`, `src/smudgeplot/mod.rs`, `src/database/mod.rs`, `src/lib.rs`
- Pattern: Public `mod.rs` contract; callers import from `crate::profile` or `crate::smudgeplot`, not private child paths.

## Entry Points

**CLI executable:**
- Location: `src/main.rs`
- Triggers: The `rustkmer` binary declared in `Cargo.toml`.
- Responsibilities: Parse arguments, initialize `env_logger`, perform query-specific prevalidation, dispatch every variant in `Commands`, and propagate `anyhow::Result`.

**Rust library:**
- Location: `src/lib.rs`
- Triggers: `rustkmer` path/crate dependency, including `pyo3/Cargo.toml`.
- Responsibilities: Expose all native modules and re-export `KmerCounter` plus core error/result types. Use `rustkmer::profile` and `rustkmer::smudgeplot` for analysis APIs.

**Python extension:**
- Location: `pyo3/src/lib.rs`, built as `pyrustkmer` according to `pyo3/Cargo.toml`.
- Triggers: Python import of the extension module.
- Responsibilities: Register database/counter/fuzzy/prefix/formatter classes and translate adapter failures into `PyResult`; profile and Smudgeplot classes are not registered.

## Architectural Constraints

- **Threading:** Commands are synchronous. Count uses a single sequential reader/decompressor and bounded Rayon record chunks; shared counter updates use `DashMap` entry operations (`src/cli/commands/count.rs`, `src/hash/table.rs`). Profile and Smudgeplot analysis loops are deterministic native CPU pipelines, not async tasks.
- **Process-wide Rayon pool:** `rayon::ThreadPoolBuilder::build_global` can initialize only once. Count, merge, and `PyCounter` must tolerate an existing pool and must not assume a later thread-count request changes it (`src/cli/commands/count.rs:96-103`, `src/cli/commands/merge.rs:340-385`).
- **Global state:** `env_logger` is initialized by the binary (`src/main.rs:12-13`). Profiling-enabled metrics use a `OnceLock<Arc<Mutex<MetricsCollector>>>` (`src/core/monitoring.rs:347-368`); default builds expose no-op monitoring functions. Avoid adding other mutable global analysis state.
- **Circular imports:** No cross-crate cycle exists: `pyo3` depends on `rustkmer`, not the reverse (`pyo3/Cargo.toml:19-25`). Rust facades re-export child items; add dependencies in the direction entry → command → domain → codec/support.
- **K-mer width:** Counting, profile CLI parsing, and Smudgeplot pair search support k = 1..=64. `DatabaseHeader::validate` accepts header values through 127, so do not infer counting/encoding support above 64 from the header alone (`src/database/format.rs:301-325`, `src/kmer/encoding.rs:221-262`).
- **RKDB wire format:** Version 2 requires magic `RKDB`, a 42-byte header, `data_offset == 42`, and 20-byte little-endian `u128`/`u32` records. Preserve these contracts in every reader/writer (`src/database/format.rs:10-14`, `src/database/format.rs:194-389`).
- **Count terminology:** `DatabaseHeader::total_kmers` is the number of stored records; `KmerCounter::total_kmers()` is the sum of observations. Never substitute one for the other in memory estimates, histograms, or lineage checks (`src/database/format.rs:137-160`, `src/hash/table.rs:471`).
- **Query ordering:** Seek-based exact query requires sorted input. Preloading is mandatory for unsorted disk-backed query; `RKDatabase::query_kmer` instead falls back to linear search on its eager vector (`src/database/query.rs:144-191`, `src/database/format.rs:596-642`).
- **Mapping semantics:** `RKDatabase::from_file_path_mapped` delegates to eager file reading; `src/io/mmap.rs` is a separate utility. Do not claim lazy RKDB mapping from the method name (`src/database/format.rs:539-544`).
- **Merge memory:** Admission estimation avoids loading every input during route selection, but `merge_databases_streaming` collects merged pairs and the CLI receives a materialized `RKDatabase`. Do not describe the current CLI merge as constant-memory end to end (`src/database/format.rs:1111-1170`, `src/cli/commands/merge.rs:447-454`).
- **Smudgeplot memory:** RKDB pair extraction starts from `RKDatabase::from_file_path`, so all entries are resident before canonical maps/oriented entries are built (`src/cli/commands/smudgeplot.rs:24-35`, `src/smudgeplot/pairs.rs:69-164`).
- **Filesystem behavior:** Profile/Smudgeplot reports refuse existing destinations and publish by rename; histogram/FASTQ/lineage single-file reports use temporary files plus no-clobber persistence. Count and merge use direct file creation. Apply the contract of the specific command rather than assuming universal no-clobber behavior.
- **Release behavior:** Root and Python release profiles use `panic = "abort"`; cleanup that must survive abrupt termination cannot rely only on `Drop`. Merge stale-temp sweeping addresses this constraint (`Cargo.toml`, `pyo3/Cargo.toml`, `src/database/temp_lifecycle.rs`).

## Anti-Patterns

### Unregistered source modules

**What happens:** `src/cli/commands/benchmark.rs` exists, but `src/cli/commands/mod.rs` does not declare `benchmark` and `src/main.rs` has no benchmark dispatch. Adding a sibling file alone therefore leaves it outside the compiled command surface.

**Why it's wrong:** Unwired Rust source can look implemented while neither building nor receiving test coverage; argument and dispatch drift remain invisible.

**Do this instead:** For every intended command, add its declaration to `src/cli/commands/mod.rs`, its argument/variant definitions to `src/cli/args.rs`, its match arm to `src/main.rs`, and CLI coverage under `tests/`. Treat `src/cli/commands/histogram.rs` plus `tests/histogram_cli.rs` as the wiring example.

### Duplicating complete RKDB readers in consumers

**What happens:** `src/cli/commands/histogram.rs` and `src/cli/commands/lineage_audit.rs` each implement streaming header/entry loops, while `src/database/query.rs` and `src/database/format.rs` contain additional loading/lookup paths.

**Why it's wrong:** Offset validation, declared-length handling, trailing-data policy, arithmetic checks, and error semantics can diverge even when all paths call `KmerEntry::read_from`.

**Do this instead:** Keep wire encoding in `src/database/format.rs`; extract shared streaming iteration/validation there or in a focused database module when another consumer needs the same policy. Leave aggregation and report decisions in `src/cli/commands/`, following the shared-codec usage in `src/cli/commands/histogram.rs:36-99`.

## Error Handling

**Strategy:** Use typed domain errors in reusable modules, add path/stage context at command boundaries, and reserve successful reports for valid complete outputs.

**Patterns:**
- `KmerError`, `ProcessingError`, and `ProcessingResult` serve general counting/storage/I/O code (`src/error.rs`, `src/lib.rs:36-45`).
- `ProfileError` distinguishes malformed histograms, invalid model parameters/topologies, optimizer failures, overflow, and I/O (`src/profile/error.rs`).
- `SmudgeplotError` distinguishes k-mer encoding, pair configuration, SMU parsing, lambda/structure validation, checked-arithmetic overflow, and I/O (`src/smudgeplot/error.rs`).
- CLI handlers use `anyhow::{bail, Context, Result}` to attach filenames and pipeline-stage messages (`src/cli/commands/profile.rs`, `src/cli/commands/smudgeplot.rs`).
- Profile candidate-level fit/analysis failures become `AnalysisDiagnostic` values while other candidates continue; no selectable converged fit produces `ProfileError::FitFailed` (`src/profile/analysis.rs:543-649`).
- Smudgeplot and audit totals use checked arithmetic; histogram conversion rejects zero counts, truncated entries, and trailing data (`src/smudgeplot/pairs.rs`, `src/cli/commands/histogram.rs:36-99`).
- JSON helpers convert non-finite floats to null rather than emitting invalid JSON numbers (`src/report/mod.rs:18-24`).
- Report construction occurs before publication; temporary-directory rename or temporary-file no-clobber persistence prevents partial final artifacts for the analysis/audit commands (`src/report/mod.rs:43-78`, `src/cli/commands/fastq_stats.rs`, `src/cli/commands/histogram.rs`).
- Python adapters convert native failures into `PyErr`/`PyResult`; keep Python-specific exception translation in `pyo3/src/errors.rs` and adapter methods, not native numerical modules.

## Cross-Cutting Concerns

**Logging:** Initialize `env_logger` from `RUST_LOG` with an `info` default in `src/main.rs`. Use `log` for library/merge diagnostics and command-layer stderr for concise progress/results; preserve quiet/verbose behavior in `src/cli/commands/`.

**Validation:** Use Clap parsers and `ArgGroup` for representable constraints in `src/cli/args.rs`, command validation for filesystem/cross-field rules, and domain validation again at public Rust API boundaries. Do not rely only on CLI checks for library callers.

**Authentication:** Not applicable. All identified entry points operate on caller-supplied local files and contain no authentication provider or remote service client.

**Provenance and determinism:** Profile and Smudgeplot hash input files with SHA-256, carry schema version `1.0`, use ordered maps/explicit candidate order, and render report files through `src/report/`. Preserve these fields when extending artifacts.

---

*Architecture analysis: 2026-12-20*
