# Migrating from Jellyfish to rustkmer

This guide summarizes parameter, output, and exit-code differences between
Jellyfish (`JF`) workflows and `rustkmer` (`RK`) v0.6.x (`count`, `query`,
`histogram`, `profile`, `smudgeplot`, `lineage-audit`). All semantics below match
the implemented CLI (`src/cli/`, `src/profile/`, `src/report/`).

## 1. Hash sizing and memory budgets

| Topic | Jellyfish | rustkmer | Practical migration note |
|---|---|---|---|
| Hash table preallocation | `-s` (size hint, e.g. `-s 10G` = 10 billion slots; on a 64-bit machine this preallocates gigabytes to hundreds of GiB — `-s 10G` can demand ~88 GiB of RAM) | `count --size` (default `1000000`) is a **hash-table capacity hint**, **not a hard memory budget** | Never copy JF `-s 10G` verbatim expecting a RAM cap. Omit `--size` for typical datasets or pass a reasonable slot estimate. With `--engine compact` for `k <= 32`, the native compact core needs mapped slots `lsize >= 2k - 32`; smaller `--size` or `k > 32` falls back to sharded DashMap with a stderr warning (or errors with `--strict-engine`). |
| Hard memory budget | Not available via `-s` (`-s` only pre-sizes the hash table) | `merge --max-memory` (e.g. `"32GB"`, defaults to 50% of system RAM) bounds merge memory; `count --memory` is **not** a supported flag | Use `--max-memory` on `merge` for memory-bounded merging; do not assume `count --size` caps peak RSS. |
| Canonical k-mers | `-C` / `--canonical` | `-C` / `--canonical` on `count`, `histogram -i`, `query` canonical handling per database header | Always match the database header's canonical flag when comparing histograms or audit counts. |
| Minimum k-mer count (`-L`) | `jf count` / filters on count threshold | **Different `-L` meanings by subcommand** — read carefully | `count -L` / `--min-count`: drop k-mers with count below threshold (aliases `--lower-count`, `--low-count`; `prefix-query -L` is also `--min-count`). `query -L` / `--no-load`: **disable pre-loading the database into RAM** (`-l` / `--load` forces preload; `-L` does NOT mean min count in `query` — using short `-L` prints a deprecation warning on stderr and `--no-load` is preferred). `smudgeplot -L` / `--lower-count`: minimum canonical k-mer count threshold when extracting pairs with `--database` (not `lineage-audit`, which uses `--expected-*` / flags without `-L`). See `docs/cli-contract.md` for the full per-subcommand short-option table. |
| K-mer length `-k` | `jf count -k <K>`; `.hist` does not carry self-proving `k` | `count -k` required, range **`1..=64`**; `profile -k` (and `--kmer-length`) **explicitly required** (cannot be proven from a 2-column `.hist` file) | `count -k 65` fails with a range message consistent with `--help` (`1..=64`). `profile` echoes final `-k` in `report.json.options.kmer_length` and `summary.txt` (`k = ...`); `-k` is never silently guessed from a histogram file. |

## 2. `histogram` and `profile` input formats

- `rustkmer histogram -i reads.fq -k 31 -C -o sample.hist` streams sequence files
  directly (FASTA/FASTQ, plain/`.gz`/`.bz2`/`.xz`) and writes two-column
  `coverage<TAB>frequency` (`rk-jf`). `histogram --database sample.rkdb -o sample.hist`
  converts an existing `.rkdb` and produces the identical two-column histogram.
- Existing output files for `histogram` are rejected with **exit code 3**
  (anti-overwrite default).

### `--hist-format rk-jf|meryl` (Phase 18)

| `--hist-format` | Column order in file | Example row (coverage 31, 150,000 distinct k-mers) |
|---|---|---|
| `rk-jf` (**default**) | `coverage<TAB>frequency` (distinct-mer count second) | `31\t150000` |
| `meryl` | `frequency<TAB>count` (meryl convention: distinct-mer frequency first, coverage second) | `150000\t31` |

- `#` comments, blank lines and a single leading column-header row (`coverage`,
  `frequency`, `count`, etc.) are tolerated.
- **Column-order guard**: feeding a `meryl` file (`frequency\tcount`) as default
  `rk-jf` makes the first column non-monotonic (it drops from the huge error-bin
  count to peak counts and rises again). `profile` rejects this with **exit code
  4 (`INPUT_INVALID`)** and an explicit stderr hint to check `--hist-format meryl`
  rather than fitting a garbage `L`. `meryl` input and hand-transposed `rk-jf`
  produce identical fit parameters.
- `profile` echoes a histogram summary on stderr (`rows`, `total_distinct`,
  `total_observations`, `coverage_monotonic_increasing`,
  `histogram_truncation_suspected`, `-k`, `--lambda`) and in
  `report.json.histogram_input`.

### Histogram truncation detection

`profile` detects FastK-style clipping/pile-up at **32,767** coverage and isolated
terminal overflow spikes (or high-coverage tail truncation, e.g. JF `histo`
default tail cut which was observed to lose **20,731** k-mer observations).
When triggered:

- `report.json.histogram_truncation_suspected` and
  `report.json.histogram_input.histogram_truncation_suspected` are set to `true`;
- a `WARNING` line is emitted on stderr pointing here.

Do not sum JF `histo` default-truncated columns as ground-truth total
observations; use `jellyfish stats` or an untruncated stream count.

## 3. Output directory and overwrite policy (§3.3-A)

All directory-writing report commands (`profile`, `smudgeplot`) follow one atomic
directory publication policy:

- **Missing output directory**: created and populated atomically (written to a
  sibling temp directory and renamed).
- **Existing empty directory**: **reusable** — outputs are written into it.
- **Existing non-empty directory**: rejected with **exit code 3** and
  `error_code: OUTPUT_EXISTS` on stderr **unless `--overwrite` is passed**.
  Pre-existing files are untouched when `rc=3`.
- **`--overwrite`**: replaces the directory atomically (applies on both success
  and low-confidence / failure report paths).

Jellyfish users familiar with explicit `--no-clobber` flags: **rustkmer is
no-clobber by default** (no separate `--no-clobber` flag is needed); opting out of
no-clobber is done exclusively with `--overwrite`.

stdout is reserved for command data (e.g. `query` results); warnings, summaries,
and profile statistics go to **stderr**.

## 4. `profile` lambda semantics, reliability grades and exit codes

### `--lambda` physical meaning

`--lambda` is the **initial haploid effective k-mer coverage `lambda0`**
(monoploid effective coverage initial guess), **NOT the homozygous peak mean
depth** (for a diploid the homozygous peak sits near `2 * lambda`). Omit
`--lambda` for automatic deterministic multi-peak multi-start search
(`profile` gate mode is zero-tuning with respect to `--lambda`).

- `report.json` reports `lambda_meaning` and `recommended_smudgeplot_lambda`
  (monoploid effective coverage suitable as `smudgeplot --lambda` reference).
- `summary.txt` prints `Haploid effective k-mer coverage (lambda)` and explains
  that it is not the homozygous peak mean depth.

### Reliability grades and exit codes (no legacy aliases)

`report.json` carries `schema_version`, `grade`, `reliability` (G1–G8), and
`selected` with `round_index` (0-based) and `round_number` (1-based); legacy
`round` is kept as a deprecated alias equal to `round_index` for two minor
versions (`selected round =` in `summary.txt` also equals `round_index`). All
three files (`report.json`, `summary.txt`, `candidates.json`) can be cross-checked
by `round_index` (`grep round_index=` on `summary.txt`, `round_index` field in
JSON). `Notes:` and `Warnings:` sections are separated; under `Warnings: none`
no `- ` bullet lines appear.

Hard statistical identifiability guardrails downgrade `grade` to `low` (or
`degenerate` for non-positive length):

- Jacobian rank-deficiency or unavailable/non-finite SEs, or any rank-deficiency warning;
- missing/`null` confidence intervals, or CI width bounds exceeded
  (`haploid_length` relative CI width `> 15%·L` caps `high` to at most `medium`;
  `> 25%·L` forces `low`);
- `multi_start_disagreement`: comparably supported reliable non-pathological
  basins disagree in `L` by a ~2× folding factor (ratio `≥ 1.9` within 5% of 2×);
- cross-round parameter CV exceeding 5%;
- `error_kmer_fraction > 0.10` (`error_kmers / total_kmer_observations` — when
  more than 10% of all k-mer observations are attributed to sequencing errors,
  low-coverage error mass overlaps heterozygous signal; model-identifiability
  guardrail for high-noise spectra such as `err = 0.5%` at `k = 31` where ~14.4%
  of k-mers are erroneous);
- start failure fraction `> 0.40`.

Biological priors (`repetitiveness >= 0.95`, `heterozygosity >= 0.2`,
`unique_length / L < 0.1`) are **advisory** (`high -> medium`, never a standalone
hard rejection) unless `--strict-bio` is passed (which promotes strong prior
violations to `low`). Multi-basin *selection* still prefers non-pathological
basins (tiered selection separates repeat-collapse modes from clean modes without
turning G4 advisory into a hard reject).

| Outcome | Default flags | With `--write-low-confidence` |
|---|---|---|
| `grade` in `{high, medium}` | `rc = 0` (full report written) | `rc = 0` (identical grade and files — flag never changes grade or outputs) |
| `grade` in `{low, degenerate}` or all-start fit failure | `rc = 6` (**complete atomic diagnostic report still written**) | `rc = 8` (**same complete atomic report, byte-identical to the `rc=6` bundle**) |

- There is **no `--allow-low-confidence` alias** (passing it is a clap usage
  error, `rc = 2`).
- Non-empty `-o` without `--overwrite` returns `rc = 3` before fitting.

### Global CLI exit code table

| `rc` | Meaning / `error_code` (when printed on stderr as `error_code: ...`) |
|---|---|
| `0` | Success |
| `1` | Generic runtime error (no specialized code matched) |
| `2` | CLI usage / argument error (`USAGE_ERROR` or clap exit `2`) |
| `3` | Output target already exists / non-empty / non-directory (`OUTPUT_EXISTS`, anti-overwrite protection) |
| `4` | Invalid input, corrupt database, incompatible config, suspected histogram column-order reversal (`INPUT_INVALID`) |
| `5` | Numeric overflow — fail-closed (`OVERFLOW`) |
| `6` | Model failed reliability/convergence criteria; diagnostic report written (`LOW_CONFIDENCE`) |
| `7` | Partial failure with complete diagnostic output written (`PARTIAL_FAILURE`, e.g. fuzzy batch partial failures unless `--allow-partial`) |
| `8` | Low-confidence diagnostic report written, non-success conclusion, requested via `--write-low-confidence` |
| `141` | Broken pipe (`128 + SIGPIPE`), e.g. `rustkmer dump ... \| head` closes stdout early |

## 5. `lineage-audit` and M1 interoperability summary

- `lineage-audit` performs three layers: budget conservation (reads, bases,
  valid k-mer windows vs database/histogram weighted observations, with
  `--expected-reads` / `--expected-bases` independent anchors and
  `--allow-min-count-filter` for `-L` filtering semantics), metadata consistency
  (`k`, header `canonical`, histogram minimum nonzero bin vs `-L`), and content
  identity (M1: `fastq-stats` JSON `input_file_sha256` plus fixed-seed KMV sampled
  candidate keys/counts; Wilson 95% lower bound on canonical-normalized
  presence and `count_exact_fraction` thresholds — catches A/B sample swaps
  with identical read count and read-length distribution by returning `rc = 4`,
  while a positive control with correct `--expected-*` returns `0`). The report
  JSON includes explicit non-identifiability boundary declaration fields.
