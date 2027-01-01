# Migrating from Jellyfish (and KMC) to rustkmer

This guide summarizes parameter, format, and exit-code differences between
Jellyfish (`JF`) / KMC workflows and `rustkmer` (`RK`) **`1.0.0`** (`count`,
`convert`, `query`, `histogram`, `stats`, `info`, `dump`, `fastq-stats`,
`profile`, `smudgeplot`, `lineage-audit`). Every parameter difference in the
tables below is pinned to an executable CLI test assertion in
`tests/migration_table_contract_tests.rs` (offline-first; requires no external
`jellyfish` or `kmc` binary to run).

Companion reference: [`docs/cli-contract.md`](cli-contract.md).

---

## 1. Quick command mapping

| Jellyfish / KMC command | rustkmer equivalent | Notes / caveat | CLI 测试断言 |
|---|---|---|---|
| `jellyfish count -k 31 -C -s 10G -o out.jf reads.fq` | `rustkmer count -k 31 -C -o out.rkdb reads.fq` | Output is RKDB (`.rkdb`); `-s` in RK means `--select`, not slots (see §2) | `row01_hash_sizing_select_flag_and_size_hint` |
| `jellyfish histo out.jf` | `rustkmer histogram --database out.rkdb -o sample.hist` | Also reads `.jf` directly via `--db-format auto` (§5) | `row06_db_format_values_and_scope` |
| `jellyfish histo <(reads)` / count from reads | `rustkmer histogram -i reads.fq -k 31 -C -o sample.hist` | Streams FASTA/FASTQ directly and writes two-column `coverage<TAB>frequency` (`rk-jf`) | `row13_histogram_format_and_column_order_guard` |
| `jellyfish dump -c -t out.jf` | `rustkmer dump out.rkdb -f text` (or `convert` for lossless exchange) | `dump -f text` emits `#` comment header lines then `seq<TAB>count`; `dump -f fasta` writes `>count\nseq` (sequence-level, not lossless for counts) | `row12_dump_text_and_fasta_non_lossless` |
| `jellyfish query -i out.jf kmer1 kmer2` | `rustkmer query out.rkdb kmer1 kmer2` (or `query out.jf ... --db-format auto`) | `query` is **non-preloaded by default** in all modes (mmap/index/disk point lookup; add `-l`/`--load` to pre-load into RAM). `query -L` / `--no-load` explicitly disables pre-load (`-L` prints a deprecation warning), never minimum count (§3) | `row04_l_option_meaning_by_subcommand` |
| `jellyfish query -s reads.fq -i out.jf` (per-k-mer hits) / read-level sharing | `rustkmer query out.rkdb --per-read -s reads.fq -f tsv` | Emits per-read summary: `read_id`, `total_valid_windows`, `matched_windows`, `matched_fraction`, `mean_count` (§7) | `row11_query_per_read_contract` |
| `kmc` / `kmc_tools transform db dump` (read existing KMC DB) | `rustkmer convert -i db_prefix -o out.rkdb` (`--db-format auto` or `kmc`) | Reads KMC `.kmc_pre/.kmc_suf` (`kmc_version` `0` and `0x200`, canonical and `-b` non-canonical); **KMC writing is not in 1.0** (§5) | `row08_kmc_read_and_convert` |

---

## 2. Hash sizing (`-s`) and hard memory budgets (`--memory`)

| Topic | Jellyfish | rustkmer (`1.0.0`) | Practical migration note | CLI 测试断言 |
|---|---|---|---|---|
| Hash slot preallocation | `-s` / `--size` takes a slot count (e.g. `-s 10G` = 10 billion slots; on 64-bit machines preallocating 10G slots can demand tens of GiB of RAM, up to ~88 GiB with hashing overhead) | `count --size <SIZE>` (**long option only**, default `1000000`) is a **hash-table capacity hint**, not a hard RAM cap. Compact core floor is `lsize >= 2k - 32` for `k <= 32`; below that (or for `k > 32`) `count` falls back to the sharded DashMap engine with a stderr warning, or errors with **`rc=4`** when `--strict-engine` is set. | **Do not write `rustkmer count -s 10G`**: in RK `count -s` is the boolean flag `--select` (interactive directory selection), so `count -s 10G` fails with clap `rc=2` (`unexpected argument '10G' found`). Use long-only `--size <S>` only if you want to tune slot capacity. | `row01_hash_sizing_select_flag_and_size_hint` |
| Hard memory budget | Not supported by JF `-s` (only pre-sizes hash table); JF memory cap requires external OS limits | **`count --memory <SIZE>` IS supported** (units `KiB/MiB/GiB/TiB`, `K/M/G/T` = powers of 1024, `KB/MB/GB/TB` = powers of 1000, bare bytes, or `N%` of `min(available RAM, cgroup memory.max)`). Giving `--memory` **automatically selects the external budget bucket executor** (equivalent to `--engine bucket`; default budget when omitted on `--engine bucket` is `min(available*0.5, cgroup_max*0.8)`). **Minimum budget is `4 MiB` (`4194304` bytes)**; smaller values fail with `rc=2` (`USAGE_ERROR`). External counting always writes sorted binary RKDB and **rejects `--engine compact`** and `--no-sort` with `rc=2`. | Use `count --memory 512MiB -k 31 -C -i reads.fq -o out.rkdb` for RAM-bounded counting (works in strict Linux cgroups). Use `count --memory-report report.json` to archive leaf/budget statistics. For merge budgets use `merge --max-memory`. | `row02_hard_memory_budget_minimum_and_conflicts` |
| Canonical k-mers | `-C` / `--canonical` | `-C` / `--canonical` on `count` and `histogram -i` (also accepted on `query` where applicable; database queries read the header's canonical bit) | Match the database header's canonical flag when comparing histograms or running `lineage-audit` / `smudgeplot`. | `row09_magic_sniffing_and_zst_and_disguised_extensions` |

---

## 3. Short-option collisions and `-k` / `-L` rules

Never assume a short flag from Jellyfish has the same meaning in rustkmer:

| Short flag / param | Jellyfish | rustkmer per-subcommand meaning | Migration pitfall & expected exit code | CLI 测试断言 |
|---|---|---|---|---|
| `-s` | `count -s`: hash slot count (`-s 10G`) | `count -s`: boolean `--select`; `query -s` / `fuzzy-query-batch -s`: `--sequence` | `rustkmer count -s 10G` fails with `rc=2`. Use `query -s seq.fa` only for sequence-query mode. | `row01_hash_sizing_select_flag_and_size_hint` |
| `-k` | `count -k`: k-mer size (required); `.hist` does not prove `k` | `count -k` and `histogram -i -k` range **`1..=256`** (`count -k` required; `k > 64` writes native `RKDBK1` large-k container); `fastq-stats` requires explicit `-k` (`1..=64`); `profile` requires explicit `-k` (`--kmer-length`, `1..=64`) and `-p` (`--ploidy`) | `count -k 0` or `-k 257` exits **`rc=2`** with range text `1..=256` (`count -k 65` is valid and writes `RKDBK1`). `profile` given a histogram without `-k` exits **`rc=2`** — `k` is never guessed from a `.hist` file. | `row03_kmer_length_range_and_no_hist_self_proof` |
| `-L` | Filters or lower bound depending on JF subcommand | **`count -L` / `--min-count`**: drop k-mers with `count < L` (aliases `--lower-count`, `--low-count`). **`query` RAM pre-load default**: **off by default in all modes** (uses non-preloaded mmap/index/disk lookup); `-l`/`--load` explicitly forces pre-loading. **`query -L`**: **deprecated short alias of `--no-load`** (disable pre-loading DB into RAM, which is already the default); **does NOT filter minimum count**. **`smudgeplot -L`**: `--lower-count` (minimum canonical k-mer count, requires `--database` unless `--auto-lower-count` is given). **`prefix-query -L`**: `--min-count`. | `query -L` on a `count=1` k-mer still returns `count=1` and prints a deprecation warning on stderr to use `--no-load`. Combining `-L` with `-l` (`--load`) fails with **`rc=2`**. New scripts can simply omit load flags (non-preloaded by default) or write `--no-load` explicitly; use `-l` only when pre-loading is desired. | `row04_l_option_meaning_by_subcommand` |
| `-i` | Input file (`jf count -i reads.fq`) | `count`/`histogram`/`fastq-stats`/`merge`: `--input`; `convert -i`: `--input` (also required on convert); **`query -i`**: `--interactive` (database is **positional**); `profile -i`: histogram file | Run `rustkmer query <db> <kmer>` or `query <db> -s file.fa` — do not pass `query -i db ...` expecting Jellyfish `-i`. | `row06_db_format_values_and_scope` |
| `-t` | Threads | `count -t` / `merge -t`: `--threads`; **`profile -t`**: `--topology` (`profile` threads is long-only `--threads`) | Use long `--threads` in scripts to avoid ambiguity. | `row01_hash_sizing_select_flag_and_size_hint` |

---

## 4. Output overwrite and `no-clobber` policy (per command)

Unlike Jellyfish (which uses `-o` overwrite and an explicit `--no-clobber` flag on some tools), rustkmer's overwrite policy depends on the subcommand. **Do not pass `--overwrite` to commands that do not list it — clap rejects unknown flags with `rc=2`.**

| Command / target | Default when `-o` (or `-o` directory) already exists | Overwrite opt-in / no-clobber flag | Notes | CLI 测试断言 |
|---|---|---|---|---|
| `count -o file.rkdb` | **Overwrites** existing output file (`rc=0`) | Neither `--overwrite` nor `--no-clobber` is accepted (passing either exits `rc=2`) | Snakemake/Nextflow runners that clean target files first work out of the box. | `row05_overwrite_and_no_clobber_matrix` |
| `query -o file` | **Overwrites** existing output file (`rc=0`) | No `--overwrite` flag (passing it exits `rc=2`) | If `-o` is omitted, results go to stdout. | `row05_overwrite_and_no_clobber_matrix` |
| `convert -o file` | **Overwrites** existing output file (`rc=0`) | **`--no-clobber`** refuses to overwrite with **`rc=3`** (`OUTPUT_EXISTS`); there is no `--overwrite` flag | Use `convert --no-clobber` in pipelines where accidental overwrite of `.jf`/`.rkdb` must fail closed. | `row05_overwrite_and_no_clobber_matrix` |
| `histogram -o file.hist` | **Rejects with `rc=3`** (`error_code: OUTPUT_EXISTS`); pre-existing file is byte-identical untouched | **No `--overwrite` flag** (passing it exits `rc=2`) — remove or rename the old file first | Same for `histogram --database` output. | `row05_overwrite_and_no_clobber_matrix`, `row14_exit_code_table_core_codes` |
| `fastq-stats -o file.json`, `lineage-audit -o file.json` | **Reject with `rc=3`** (`OUTPUT_EXISTS`) | **`--overwrite`** atomically replaces (`rc=0`) | Render to temp sibling then atomic publish. | `row05_overwrite_and_no_clobber_matrix` |
| Report directories (`profile`, `smudgeplot`) | Missing dir created atomically; **existing empty dir is reusable**; **existing non-empty dir rejected with `rc=3`** and all pre-existing files preserved | **`--overwrite`** atomically replaces the directory (on success and on `rc=6`/`rc=8` diagnostic paths) | Pre-flight `rc=3` runs before model fitting; `report.json` is never half-written. | `row05_overwrite_and_no_clobber_matrix` |

stdout is reserved for command result data; progress, warnings, memory summaries and errors go to **stderr** (see `docs/cli-contract.md` §1).

---

## 5. Jellyfish `.jf` and KMC interoperability, `--db-format` vs `--output-format`

### 5.1 Flag roles (easy to confuse — read carefully)

- **`--db-format auto|rkdb|jf|kmc|kff`** describes the **INPUT database container**:
  - `auto` (**default**): sniffs input bytes — RKDB v2/v3 magic, Jellyfish `.jf` header (`binary/sorted` JSON header), KMC `.kmc_pre/.kmc_suf` (`KMCP`/`KMCS` markers), or KFF `.kff` signature. Works by content, so renaming a `.jf` file to `.rkdb` still works under `auto`.
  - `rkdb` / `jf` / `kmc` / `kff`: force that container format and fail (`rc != 0`) if the input is not of that kind.
  - Accepted on seven subcommands: **`convert`, `query`, `histogram`, `stats`, `dump`, `info`, `pan-matrix`**.
  - Subcommands that consume sequence inputs (`count`) or `.rkdb`-specific lineage/report flows (`profile`, `smudgeplot`, `lineage-audit`, `fastq-stats`) **do not** take `--db-format`: convert the database to `.rkdb` first with `rustkmer convert` before running them.
- **`--output-format auto|rkdb|jf|kff`** is a **`convert`-only OUTPUT container selector** (`kff` writes KFF v1 readable by `kmc_tools`, auto-selected when `-o` ends with `.kff`):
  - `auto` (**default**): writes `.jf` when `-o` ends with `.jf`, otherwise writes `.rkdb` (uncompressed v3 by default, or v2/gzip archive per `--format-version`/`--compress`).
  - `rkdb` / `jf`: force `.rkdb` or Jellyfish `binary/sorted` `.jf` output regardless of extension.
  - **KMC output is not supported in 1.0** (`--output-format kmc` is a clap value error, `rc=2`). To produce a KMC database, export text (`kmc_tools` simple format `kmer count` after filtering `#` lines from `dump -f text`, or `convert` to `.rkdb` and export) and run KMC's `meryl`/`kmc_tools` external converter.
  - Jellyfish `.jf` files written by rustkmer are read natively by Jellyfish 2.x (`jellyfish dump -c -t`, `jellyfish histo`, `jellyfish query`).

| CLI 测试断言（§5 表格全部行） | `row06_db_format_values_and_scope`, `row07_jf_roundtrip_and_direct_read`, `row08_kmc_read_and_convert` |
|---|---|

### 5.2 Common interop recipes

| Goal | Command | Notes | CLI 测试断言 |
|---|---|---|---|
| Convert `.jf` to `.rkdb` | `rustkmer convert -i sample.jf -o sample.rkdb` | `--db-format auto` sniffs `.jf`; keys and 64-bit counts preserved losslessly | `row07_jf_roundtrip_and_direct_read` |
| Convert `.rkdb` to `.jf` | `rustkmer convert -i sample.rkdb -o sample.jf` (or explicit `--output-format jf`) | Output is sorted by Jellyfish's internal `(pos, kv)` order so real `jellyfish dump/histo/query` read every key and count exactly | `row07_jf_roundtrip_and_direct_read` |
| Query / histogram / stats / info directly on `.jf` | `rustkmer query sample.jf ACGT...`; `rustkmer histogram --database sample.jf -o s.hist`; `rustkmer info sample.jf` | Note `histogram` requires `--database <db>` (passing `<db>` positionally to `histogram` is a `rc=2` usage error), whereas `query`, `info`, `stats`, `dump` take `<DATABASE>` as a positional argument | `row06_db_format_values_and_scope`, `row07_jf_roundtrip_and_direct_read` |
| Convert KMC database to `.rkdb` | `rustkmer convert -i sample_prefix -o sample.rkdb` (or pass `.kmc_pre` path explicitly with `--db-format kmc`) | Supports KMC2/3 (`kmc_version=0x200`) and KMC1 (`0`), canonical and `-b` non-canonical, custom LUT prefix lengths and `min_count` filters applied like `kmc_tools dump` | `row08_kmc_read_and_convert` |
| Round-trip `.rkdb` → `.jf` → `.rkdb` | Two `convert` calls | Key set and counts match 100% (note: RK's `-L`/`-U` filters at count time and KMC's `min_count` header setting are respected by readers) | `row07_jf_roundtrip_and_direct_read` |

---

## 6. Sequence input compression, magic sniffing, lists, and stdin

### 6.1 Compression and record format sniffing

rustkmer's `SequenceStream` / `DefaultCompressedFileReader` **sniffs compression by magic bytes first**, not by filename extension:

| Compression container | Magic bytes | Pure-Rust decoder | Multi-member / multi-frame | Notes | CLI 测试断言 |
|---|---|---|---|---|---|
| Plain text (FASTA or FASTQ) | First non-blank byte `>` (FASTA) or `@` (FASTQ) | std | Streamed | Sequence format (`FASTA` vs `FASTQ`) is also **content-sniffed from the first non-blank record byte**, even when a FASTQ file is named `.fa` or compressed bytes are named `.fa`. | `row09_magic_sniffing_and_zst_and_disguised_extensions` |
| gzip (`.gz`, or misnamed) | `1f 8b` | `flate2` (`zlib-rs` pure-Rust backend, `runtime_detection`) | Multi-member supported | Works with stdin `-` and `histogram -i` / `fastq-stats -i`. | `row09_magic_sniffing_and_zst_and_disguised_extensions` |
| bzip2 (`.bz2`, or misnamed) | `42 5a 68` (`BZh`) | `bzip2` (`libbz2-rs-sys` pure-Rust backend) | Multi-stream supported | No C library linked (`check_zero_c.py` enforces pure-Rust graph). | `row09_magic_sniffing_and_zst_and_disguised_extensions` |
| xz (`.xz`, or misnamed) | `fd 37 7a 58 5a` | `lzma-rust2` | Multi-stream supported | No `liblzma` C dependency. | `row09_magic_sniffing_and_zst_and_disguised_extensions` |
| **zstd (`.zst`/`.zstd`, or misnamed)** | `28 b5 2f fd` **plus skippable frame magic `50 2a 4d 18`..`5f 2a 4d 18`** | `ruzstd 0.9` (`KillingSpark/zstd-rs`, MIT, pure Rust) wrapped by RK's multi-frame reader | **Multi-frame concatenation and skippable-frame skipping supported**; max window capped at 64 MiB | **Reading zstd only — `.zst` compressed output is NOT provided in 1.0.** Truncated streams or trailing non-zstd garbage fail non-zero without leaving a partial output `.rkdb`. Plain parallel fast paths also exclude zstd/skippable magic so misnamed `.fq` zstd files never get scanned as raw text. | `row09_magic_sniffing_and_zst_and_disguised_extensions` |

### 6.2 File lists (`@list`, `--file-list`), comma lists, and stdin `-`

| Syntax / flag | Supported on | Exact resolution rules (in order) | Error codes | CLI 测试断言 |
|---|---|---|---|---|
| `-i a.fq b.fq` or repeated `-i a.fq -i b.fq` | `count`, `histogram -i`, `fastq-stats -i` | Standard clap multi-value append. | Standard clap `rc=2` on malformed usage. | `row10_list_comma_and_stdin_input_contract` |
| `--file-list <FILE>` (repeatable / long-only) | `count` (incl. `--engine compact` and `--engine bucket`/`--memory`), `histogram`, `fastq-stats`, `query` (**`query` requires `--per-read`**) | List-file entries are processed first in argument order, followed by `-i` tokens. Lines are trimmed; blank lines and `#` comment lines are ignored. **Relative paths inside the list file resolve relative to the list file's parent directory.** Entries inside a list file are **literal** (no nested `@` expansion or comma splitting). A `-` line in a list file denotes stdin. | Missing/unreadable list file or missing `@list` target → **`rc=4`**. `count` with `-d`/`--directory` together with `--file-list` → clap conflict **`rc=2`**. `query --file-list` without `--per-read` → **`rc=4`** (`--file-list with query requires --per-read`). | `row10_list_comma_and_stdin_input_contract`, `row11_query_per_read_contract` |
| `-i @list.txt` | `count`, `histogram -i`, `fastq-stats -i` | Handled like `--file-list` inline among `-i` tokens, **unless** a literal regular file named `@list.txt` exists (literal existing file path always wins). | Non-existent `@list.txt` fails with **`rc=4`** (never silently treated as a sequence filename). Bare `-i @` is usage error `rc=2`. | `row10_list_comma_and_stdin_input_contract` |
| Comma-separated `-i a.fq,b.fq` | `count`, `histogram -i`, `fastq-stats -i` | **If the whole token is an existing regular file path, it is used literally (handles filenames containing commas).** Otherwise split on `,`, trim each segment, skip empty segments. | Non-existent resulting paths fail downstream input checks (`rc=4` for `count`). | `row10_list_comma_and_stdin_input_contract` |
| stdin `-` | `count -i -`, `histogram -i -`, `fastq-stats -i -`, `query --per-read -s -` | Raw stdin bytes are spooled once to an RAII-managed temporary regular file, then fed to the exact same decompression + sequence parser. **Global constraint: at most ONE `-` across all `-i`, comma, and list sources.** | Two or more `-` tokens → **`rc=2`** (`USAGE_ERROR`). | `row10_list_comma_and_stdin_input_contract` |

**Determinism guarantee**: RKDB v3 `input_digests` store only `(size, sha256)` of each input file (sorted by `(sha256, size)`, **not file paths**). Therefore:
- The same set of input files passed as comma list, `@list`, `--file-list`, or in permuted `-i` order produces **byte-identical** v3 `.rkdb` files;
- Piping file `F`'s exact raw bytes via `count -i -` produces a v3 `.rkdb` **byte-identical** to `count -i F`;
- Comparing a single whole file vs splitting it into 3 shard files yields identical k-mer counts but different `input_digests` lengths (1 vs 3 provenance entries), which is expected and intentional provenance behavior.

---

## 7. `query --per-read` and `dump` export formats

| Feature | Flags & output contract | Limitations / non-goals | CLI 测试断言 |
|---|---|---|---|
| `query --per-read` (per-read hit-rate, e.g. contamination or sample-sharing screen) | `rustkmer query <db> --per-read (-s reads.fa [or positional seq file] [--file-list list.txt]) [-f tsv\|json\|csv] [--per-read-min-count N] [-o out]` | **Input**: `-s` (supports `-` stdin and compressed/plain sequence files), or a single positional sequence file when no k-mer query is given, or `--file-list` (repeatable). **Output columns (exact names and order)**: `read_id`, `total_valid_windows`, `matched_windows`, `matched_fraction`, `mean_count`. `tsv` (default) includes a header line; `json` is an array of objects; `csv` is CSV. **Window rules**: only windows of length `k` containing exclusively `A/C/G/T` (case-insensitive) are valid; windows overlapping `N` or any non-ACGT byte are skipped; reads shorter than `k` yield `total_valid_windows = 0`. When `total_valid_windows == 0`, both `matched_fraction` and `mean_count` are `0.0`. `matched_windows` counts valid windows whose database count `>= --per-read-min-count` (default `1`); `mean_count` is `sum(window counts) / total_valid_windows`. | `-f plain` is **rejected with `rc=2`** (`--per-read` supports only `tsv`, `json`, `csv`). `--file-list` without `--per-read` fails with **`rc=4`**. | `row11_query_per_read_contract` |
| `dump --format text` (`text` is default) | `rustkmer dump <db> [-f text] [-o out]` | Writes `# rustkmer database dump` metadata comment lines (`# k: ...`, `# total_kmers: ...`, `# sorted: ...`) followed by `kmer<TAB>count` data lines. Use `--db-format auto|rkdb|jf|kmc` to dump `.jf` or KMC databases directly. | The `#` header lines mean naive tab parsing without skipping `#` will choke; strip lines starting with `#` before feeding `kmc_tools` or simple text parsers. | `row12_dump_text_and_fasta_non_lossless` |
| `dump --format fasta` | `rustkmer dump <db> -f fasta [-o out]` | Writes Jellyfish `dump` default-compatible FASTA: `>count` line then `sequence` line for every distinct k-mer in the database. | **NOT lossless for count re-ingestion**: every record in FASTA appears with a multiplicity header, but if you feed that FASTA to `count` (which counts sequence occurrences, not FASTA headers) you get count = 1 per emitted record unless multiplicities are handled. **`dump --help` explicitly states `NOT lossless`**; use `rustkmer convert` for lossless `.rkdb` ↔ `.jf` exchange. | `row12_dump_text_and_fasta_non_lossless` |

---

## 8. `histogram` output format and `profile` input guardrails

- `rustkmer histogram -i reads.fq -k 31 -C -o sample.hist` streams sequence files directly (FASTA/FASTQ in plain, `.gz`, `.bz2`, `.xz`, `.zst`) and writes two-column `coverage<TAB>frequency` (`rk-jf` format). `histogram --database sample.rkdb -o sample.hist` converts an existing database and produces the same two-column format. Frequencies sum to the exact distinct k-mer count in the database (`row13_histogram_format_and_column_order_guard`).
- Existing `histogram -o` targets are rejected with **`rc=3`** (see §4).
- **`profile` histogram format and `--hist-format rk-jf|meryl` (Phase 18)**:

| `--hist-format` | Column order expected | Column-order reversal guard |
|---|---|---|
| `rk-jf` (**default**) | `coverage<TAB>frequency` (coverage increasing) | Feeding a `meryl` file (`frequency<TAB>count`) without `--hist-format meryl` makes the first column non-monotonic; `profile` rejects it with **`rc=4`** (`INPUT_INVALID`) and a stderr hint to check `--hist-format meryl`. |
| `meryl` | `frequency<TAB>count` (distinct-mer frequency first, coverage second) | `--hist-format meryl` parses the columns in meryl order; hand-transposed `rk-jf` yields identical fits. |

- **Histogram truncation detection**: `profile` detects FastK-style clipping/pile-up at **32,767** coverage and terminal overflow spikes (such as `jellyfish histo` default tail cut). It sets `histogram_truncation_suspected = true` in `report.json` and `report.json.histogram_input` and prints a `WARNING` on stderr. Do not use `jellyfish histo` default-truncated tail sums as ground-truth total k-mer observations.

---

## 9. `profile` lambda semantics, reliability grades, and exit codes

### `--lambda` physical meaning

`--lambda` is the **initial haploid effective k-mer coverage `lambda0`** (monoploid effective coverage initial guess), **NOT the homozygous peak mean depth** (for a diploid the homozygous peak sits near `2 * lambda`). Omit `--lambda` for automatic deterministic multi-peak multi-start search.

- `report.json` reports `lambda_meaning` and `recommended_smudgeplot_lambda` (monoploid effective coverage suitable as `smudgeplot --lambda` reference).
- `summary.txt` prints `Haploid effective k-mer coverage (lambda)` and explains it is not the homozygous peak mean depth.
- Remember `profile` requires `-p/--ploidy` and `-k/--kmer-length` explicitly (`row03_kmer_length_range_and_no_hist_self_proof`).

### Reliability grades and exit codes (no legacy aliases)

`report.json` carries `schema_version`, `grade`, `reliability` (G1–G8), and `selected` with `round_index` (0-based) and `round_number` (1-based); legacy `round` is a deprecated alias equal to `round_index`.

Hard statistical identifiability guardrails downgrade `grade` to `low` (or `degenerate` for non-positive length):
- Jacobian rank-deficiency or unavailable/non-finite SEs;
- missing/`null` confidence intervals, or CI width bounds exceeded (`haploid_length` relative CI width `> 15%·L` caps `high` to at most `medium`; `> 25%·L` forces `low`);
- `multi_start_disagreement` (comparably supported basins disagree in `L` by a ~2× folding factor);
- cross-round parameter CV exceeding 5%;
- `error_kmer_fraction > 0.10`;
- start failure fraction `> 0.40`.

Biological priors (`repetitiveness >= 0.95`, `heterozygosity >= 0.2`, `unique_length / L < 0.1`) are **advisory** (`high -> medium`) unless `--strict-bio` is passed.

| Outcome | Default flags | With `--write-low-confidence` |
|---|---|---|
| `grade` in `{high, medium}` | `rc = 0` (full report written) | `rc = 0` (identical grade and outputs) |
| `grade` in `{low, degenerate}` or all-start fit failure | `rc = 6` (**complete atomic diagnostic report still written**) | `rc = 8` (**same complete atomic report as `rc=6`**) |

- There is **no `--allow-low-confidence` alias** (passing it is a clap usage error, `rc = 2`).
- Non-empty `-o` without `--overwrite` returns `rc = 3` before fitting (see §4).

---

## 10. Exit code table (verified by CLI tests)

| `rc` | Meaning / `error_code` (when printed on stderr as `error_code: ...`) | Where documented in tests |
|---|---|---|
| `0` | Success | `row14_exit_code_table_core_codes` |
| `1` | Generic runtime error (no specialized code matched) | `exit_codes_and_atomic_output_tests.rs` |
| `2` | CLI usage / argument error (`USAGE_ERROR` or clap exit `2` on unknown flag such as `--overwrite` on `histogram`, `-k` outside `1..=256` on `count`/`histogram -i` (`1..=64` on `u128`-only subcommands), `count -s 10G`, conflicting flags `-d`+`--file-list` or `-l`+`-L`, multiple stdin `-`, `query --per-read -f plain`, `--output-format kmc`) | `row01`, `row02`, `row03`, `row04`, `row05`, `row10`, `row11`, `row12`, `row14` |
| `3` | Output target already exists / non-empty / non-directory (`OUTPUT_EXISTS` — e.g. `histogram -o` existing file, `fastq-stats -o` without `--overwrite`, non-empty `profile`/`smudgeplot` directory without `--overwrite`, or `convert --no-clobber` on existing output) | `row05_overwrite_and_no_clobber_matrix`, `row14_exit_code_table_core_codes` |
| `4` | Invalid input, missing/unreadable sequence or database input, corrupt/truncated compressed stream, incompatible config (`--strict-engine` below compact `lsize` floor), `query --file-list` without `--per-read`, missing `@list` file (`rc=4` via input-spec validation), `profile` histogram suspected reversed column order (`INPUT_INVALID`), or `lineage-audit` content/metadata mismatch | `row01`, `row08`/`row09` (corrupt inputs non-zero), `row10`, `row11`, `row13`, `row14` |
| `5` | Numeric overflow — fail-closed (`OVERFLOW`, e.g. `u32` count overflow) | `p21` overflow tests |
| `6` | Model failed reliability/convergence criteria; complete diagnostic report written (`LOW_CONFIDENCE`) | `profile_reliability_guardrail_tests.rs` |
| `7` | Partial failure with complete diagnostic output written (`PARTIAL_FAILURE`, e.g. fuzzy batch partial failures unless `--allow-partial`) | `exit_codes_and_atomic_output_tests.rs` |
| `8` | Low-confidence diagnostic report written (`DIAGNOSTIC_REPORT`, requested via `--write-low-confidence` on `rc=6` outcome) | `profile_reliability_guardrail_tests.rs` |
| `141` | Broken pipe (`128 + SIGPIPE`), e.g. `rustkmer dump db.rkdb \| head` closes stdout early | `row14_exit_code_table_core_codes` (Unix) |

---

## 11. `lineage-audit` and content identity

`lineage-audit` performs three layers:
1. **Budget conservation**: reads, bases, valid k-mer windows vs database/histogram weighted observations, with `--expected-reads` / `--expected-bases` independent anchors and `--allow-min-count-filter` for `-L` filtering semantics.
2. **Metadata consistency**: `k`, header `canonical`, histogram minimum nonzero bin vs `-L`.
3. **Content identity**: `fastq-stats` JSON `input_file_sha256` plus fixed-seed KMV sampled candidate keys/counts (Wilson 95% lower bound on canonical-normalized presence and `count_exact_fraction` thresholds). It catches A/B sample swaps with identical read counts and read-length distributions by returning **`rc = 4`**, while a positive control with correct `--expected-*` returns `0`. It reads `.rkdb` databases (`convert` a `.jf` or KMC database to `.rkdb` first before running `lineage-audit`).

---

## 12. Complete migration-table parameter → CLI test assertion map (A2)

Every row below is asserted by running the real compiled `rustkmer` binary in `tests/migration_table_contract_tests.rs` (offline, cross-platform):

| § | Parameter / semantic difference | Test function (`cargo test --test migration_table_contract_tests`) |
|---|---|---|
| §2 | JF `-s` slot preallocation vs RK long-only `--size` hint vs RK `-s` (`--select`) boolean flag | `row01_hash_sizing_select_flag_and_size_hint` |
| §2 | Hard budget `count --memory` (minimum 4 MiB, auto external executor, `--engine compact` / `--no-sort` conflicts, budget vs RAM count identity) | `row02_hard_memory_budget_minimum_and_conflicts` |
| §3 | `count -k` / `histogram -i -k` range `1..=256` (`rc=2` and `1..=256` stderr outside `0`/`257`+) and `profile` cannot prove `-k` from a histogram file (`rc=2` when `-k` omitted with `-p` supplied) | `row03_kmer_length_range_and_no_hist_self_proof` |
| §3 | `-L` collision: `count -L` min-count filter vs `query -L` `--no-load` deprecation warning, unchanged counts, and `-L -l` conflict | `row04_l_option_meaning_by_subcommand` |
| §4 | Overwrite and no-clobber matrix across `count`, `query`, `convert`, `histogram`, `fastq-stats`, `profile` | `row05_overwrite_and_no_clobber_matrix` |
| §5 | `--db-format` values (`auto/rkdb/jf/kmc`) and 6-command scope (`convert`/`query`/`histogram`/`stats`/`dump`/`info`); positional `<db>` vs `--database`. The added `pan-matrix` command and `kff` value (§5.1) are pinned by `tests/p27_pan_matrix_tests.rs` and `tests/kff_interop_tests.rs`, not row06 | `row06_db_format_values_and_scope` |
| §5 | `.jf` → `.rkdb` → `.jf` lossless round-trip, direct query/histogram/info on `.jf`, `--output-format kmc` rejected | `row07_jf_roundtrip_and_direct_read` |
| §5 | KMC `.kmc_pre/.kmc_suf` reading and conversion (KMC2/3, `-b` non-canonical, KMC1) | `row08_kmc_read_and_convert` |
| §6 | Magic-byte sniffing (gzip/bz2/xz/zst and skippable frames), extension disguise, sequence-kind content sniffing, corrupt zstd non-zero exit with no partial output | `row09_magic_sniffing_and_zst_and_disguised_extensions` |
| §6 | Comma `-i`, `@list` (list-relative paths, `#` comments), `--file-list` (v3 byte identity), stdin `-` (v3 byte identity to file input), duplicate `-` (`rc=2`), missing `@list` (`rc=4`), `-d` + `--file-list` (`rc=2`), `.zst` on `histogram -i`/`fastq-stats --file-list` | `row10_list_comma_and_stdin_input_contract` |
| §7 | `query --per-read` exact TSV header, `total_valid_windows`/`matched_windows`/`matched_fraction`/`mean_count` semantics on N/short/non-host windows, JSON format, `-f plain` (`rc=2`), `--file-list` without `--per-read` (`rc=4`), `--per-read-min-count` | `row11_query_per_read_contract` |
| §7 | `dump` default `text` (`#` comments + `seq\tcount`) and `-f fasta` (`>count` + k-mer lines covering all keys), `NOT lossless` help note, `--format json` (`rc=2`) | `row12_dump_text_and_fasta_non_lossless` |
| §8 | `histogram -i` two-column `rk-jf` sum-of-frequencies invariant and `profile` reversed-column `rc=4` guard | `row13_histogram_format_and_column_order_guard` |
| §10 | Exit codes `0`, `2`, `3`, `4` and Unix broken-pipe `141` | `row14_exit_code_table_core_codes` |
