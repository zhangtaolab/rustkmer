# rustkmer CLI Contract v1

This document specifies the stable command-line interface contract for rustkmer
(`1.0.0`, updated through Phase 27). It is verified by automated tests
(`tests/p18_cli_contract_tests.rs`, `tests/profile_reliability_guardrail_tests.rs`,
`tests/exit_codes_and_atomic_output_tests.rs`,
`tests/migration_table_contract_tests.rs`, `tests/interop_jf_kmc_tests.rs`,
`tests/input_extensions_tests.rs`, and the audit `contract ratchet` CI job).

## 1. stdout vs stderr contract

- **stdout** carries **command result data only** (query hits, per-read rows, dump
  sequences, stats/info tables or JSON when output is stdout). Diagnostics,
  progress, warnings, memory budget summaries, and error messages **never go to
  stdout**.
- **stderr** carries human-readable progress/warnings and error messages. When a
  `ProcessingError` carries a machine-readable code, stderr also prints a line:
  `error_code: <CODE>` (e.g. `error_code: OUTPUT_EXISTS`).
  External memory-budget counting also emits a single-line `RUSTKMER_MEMORY_JSON={...}`
  summary on stderr.
- **Broken pipe** (`dump | head`, etc.): exits silently with `rc = 141` (`128 + SIGPIPE`)
  without printing a spurious backtrace/error block on Unix.

## 2. Exit code and `error_code` table

| `rc` | `error_code` (when present) | Meaning |
|---|---|---|
| `0` | — | Success |
| `1` | — | Unclassified runtime failure |
| `2` | `USAGE_ERROR` | CLI usage/argument error (unknown flag, missing required argument, `-k` outside `1..=256` for `count`/`histogram -i` or `1..=64` for `u128`-only subcommands, conflicting flags, `count -s 10G`, `count --memory < 4MiB` or with `--engine compact`/`--no-sort`, multiple stdin `-`, `query --per-read -f plain`, `--output-format kmc`, `pan-matrix` with <2 inputs / duplicate or mismatched `--labels` / `--no-header` with `--format json`) |
| `3` | `OUTPUT_EXISTS` | Anti-overwrite protection: `histogram -o` target file already exists; `fastq-stats`/`lineage-audit` output exists without `--overwrite`; `profile`/`smudgeplot` `-o` directory non-empty without `--overwrite`; `convert --no-clobber` output already exists; `pan-matrix -o` or `--tree-output` target file exists without `--overwrite` |
| `4` | `INPUT_INVALID` | Invalid input file (missing/unreadable sequence file or `@list`, corrupt/truncated `.rkdb`/`.jf`/KMC/compressed input), `--strict-engine` unmet compact capacity floor, `query --file-list` without `--per-read`, incompatible settings, `profile` suspected histogram column-order reversal (`--hist-format meryl` hint), `smudgeplot-cutoff` missing/unreadable histogram or spectrum with no valid data rows / coverage span too large, `pan-matrix` missing/unreadable input database, and `lineage-audit` metadata/content mismatch interception |
| `5` | `OVERFLOW` | Numeric overflow (fail-closed; e.g. `u32` count overflow in `merge`/counting paths) |
| `6` | `LOW_CONFIDENCE` | `profile`/`smudgeplot` model failed reliability/convergence criteria (`grade` in `{low, degenerate}` or no usable lambda); full diagnostic output is **still written** |
| `7` | `PARTIAL_FAILURE` | Partial failure with complete diagnostic output written (e.g. `fuzzy-query` batch partial failures without `--allow-partial`) |
| `8` | `DIAGNOSTIC_REPORT` | Low-confidence diagnostic report written (`--write-low-confidence` on `profile` `low`/`degenerate` outcome; produces the **byte-identical** report bundle as `rc=6`) |
| `141` | — | Broken pipe on stdout (Unix `128 + SIGPIPE`) |

### Flag aliases and no-legacy-alias rules

- `profile` has `--write-low-confidence` only (no low-confidence allow alias), and requires explicit `-k` (`--kmer-length`) and `-p` (`--ploidy`).
- `merge` keeps `--num-threads` as a deprecated alias of `-t/--threads` (`batch_size` default `100000` across all merge paths).
- `count -L/--min-count` also accepts the long aliases `--lower-count`/`--low-count`; `-U/--max-count` accepts `--upper-count`/`--high-count`.
- **`query` preload default**: all query modes (positional k-mers, `-b`, `-s`, interactive, `--per-read`) default to **non-preloaded** lookup (`preload=false`, mmap/index/disk point lookup) so memory is decoupled from database size. Only explicit `-l/--load` forces pre-loading into memory.
- `query -L` is a deprecated short alias of `--no-load` (disable pre-loading into memory, now already the default) and prints a deprecation warning on stderr; its meaning is **never** changed to minimum count (`count -L` IS `--min-count`). `-l/--load` and `-L/--no-load` conflict (clap `rc=2`). `--no-load` produces no warning.
- `smudgeplot-cutoff` takes optional positional boundary `L` (default) or `U`, and `-f/--format {text,json}`.

## 3. File and directory overwrite policy (exact per command)

`--overwrite` is **not** a global flag; only the commands listed with `Yes` below accept it.
Passing `--overwrite` or `--no-clobber` to a command that does not define it fails with clap `rc=2`.

| Target / command | Default on existing target | `--overwrite` supported? | `--no-clobber` supported? |
|---|---|---|---|
| `count -o <db>` | **Overwrites** (`rc=0`) | No (`rc=2` if passed) | No (`rc=2` if passed) |
| `query -o <file>` | **Overwrites** (`rc=0`) | No (`rc=2` if passed) | No |
| `convert -o <file>` | **Overwrites** (`rc=0`) | No (`rc=2` if passed) | **Yes** — existing target returns **`rc=3`** |
| `histogram -o <file>` (`--database` or `-i`/`--file-list`) | **Rejects with `rc=3`** (`OUTPUT_EXISTS`), original file untouched | **No** (`rc=2` if passed) — delete or choose a fresh path | No |
| `pan-matrix -o <file>` and `pan-matrix --tree-output <file>` | **Reject with `rc=3`** (`OUTPUT_EXISTS`), checked before computation | **Yes** (`rc=0`) | No (`rc=2`) |
| `smudgeplot-cutoff` | Writes only to **stdout** (`text` or `json`); no output file flag | No (`rc=2`) | No (`rc=2`) |
| `fastq-stats -o`, `lineage-audit -o` (single report files) | **Reject with `rc=3`** | **Yes** (atomic replace, `rc=0`) | No |
| Report directory (`profile`, `smudgeplot` `-o`) | Missing created; **existing empty dir reusable**; **non-empty dir `rc=3`** with pre-existing files preserved | **Yes** (atomically replaced via sibling temp dir + rename on both success and `rc=6`/`rc=8` report paths) | No |

All report writers render complete output into a temporary sibling location and publish atomically.

## 4. K-mer size and engine constants

- Constants defined in `src/cli/common_args.rs`: `MIN_K = 1`, `MAX_K = 64` (maximum for `u128`-encoded subsystems), `COMPACT_MAX_K = 32` (compact lock-free table core), `LARGE_MAX_K = 256` (large-k `BigKmer` path), `LARGE_K_RANGE_DISPLAY = "1..=256"`.
- `count -k` and `histogram -i -k` use `parse_k_1_256` and accept `1..=256` (`LARGE_K_RANGE_DISPLAY`): `k <= 64` uses the `u128` engine and `.rkdb` containers; `k = 65..=256` automatically dispatches to the large-k engine and writes/reads the `RKDBK1` container. `-k 0` or `-k > 256` exits `rc=2` (`USAGE_ERROR`) with `1..=256` in stderr.
- `u128`-only subcommands (`profile -k` via its own parser, `fuzzy-query` database k, etc.) retain their `1..=64` (`K_RANGE_DISPLAY`) limits; `profile -k` explicitly accepts `1..=64`.
- Compact backend (`--engine compact`): native only for `k <= 32` and mapped slots `lsize >= 2k - 32` derived from `--size`. Below the floor it falls back to the sharded engine with a stderr warning; `--strict-engine` converts this into an error exit (`rc=4` preflight).
- Memory budget (`count --memory <SIZE>`): automatically routes counting to the external budget executor (same path as `--engine bucket`). Minimum budget is `4 MiB` (`4194304` bytes). Incompatible with `--engine compact` and `--no-sort` (`rc=2`), and writes binary sorted RKDB.

## 5. Multi-input, `--file-list`, stdin, and thread flags

- `count -i a -i b` and `count -i a b` are both accepted (`num_args=1..`, `ArgAction::Append`).
- `merge -i a -i b` and `merge -i a b` are both accepted (`num_args=1..`, `ArgAction::Append`).
- **Input-spec expansion** (`count`, `histogram`, `fastq-stats`, and `query --per-read`):
  - **Expansion order**: `--file-list` entries first (in flag order), then `-i` tokens in order. Full frozen rules in `src/io/input_specs.rs` and `docs/migration-from-jellyfish.md` §6.2:
    1. `--file-list` / `@list` lines: trim whitespace, skip empty and `#`-leading lines; **relative paths resolve relative to the list file's directory**; entries are literal (no recursive `@` or comma split); `-` line means stdin. Missing list file returns **`rc=4`**.
    2. Each `-i` token: `-` means stdin (at most **one** `-` globally; second occurrence returns **`rc=2`**). A token naming an existing regular file is literal (so filenames with commas or leading `@` work). Otherwise `@<name>` expands list `<name>` (`rc=4` if missing). Otherwise tokens containing `,` split on commas (trimmed, empty segments skipped). Plain tokens pass through.
  - **stdin `-`** is spooled to an RAII temporary regular file, so every engine, streaming reader and background SHA-256 provenance worker sees identical bytes. For `count --format-version 3` (default v3), `input_digests` store `(size, sha256)` only (sorted, no paths), so stdin carrying file `F`'s bytes produces a v3 `.rkdb` **byte-identical** to `-i F`, and permutations of the same file set via `-i`, comma, `@list`, or `--file-list` are byte-identical.
  - `count` conflicts `-d`/`--directory` with `--file-list` (`rc=2`).
  - `histogram` sources (`--database`, `-i`, `--file-list`) are mutually exclusive via clap `ArgGroup("hist-source")` (passing more than one is `rc=2`).
  - `fastq-stats -i` and `histogram -i` also accept `.zst` and magic-sniffed misnamed files.
- **Compression and sequence format sniffing**: `gzip` (`1f 8b`), `bzip2` (`BZh`), `xz` (`fd 37 7a`), and `zstd` (`28 b5 2f fd` plus skippable magic `0x50..=0x5F 2a 4d 18`) are sniffed by magic bytes (with extension fallback only for unrecognized magic). Multi-member gzip/bzip2/xz and multi-frame zstd are supported; zstd skippable frames are skipped. Sequence record type (FASTA `>` vs FASTQ `@`) is sniffed from decompressed content bytes, never trusted solely from extension. `.zst` **output** compression is not provided in 1.0.
- `-t, --threads`: shared thread flag on `count`/`merge` (`0` = auto). `profile -t` is `--topology` (`profile` threads is `--threads`). `merge --batch-size` default `100000`.

## 6. Database container interop flags (`--db-format` vs `--output-format`)

| Flag | Where accepted | Values & semantics |
|---|---|---|
| `--db-format` (input database container) | `convert`, `query`, `histogram`, `stats`, `dump`, `info`, `pan-matrix` | `auto` (default: sniff `.rkdb` v2/v3, `.jf` `binary/sorted`, KMC `.kmc_pre/.kmc_suf` by header/magic, `.kff` by `KFF` signature), `rkdb`, `jf` (alias `jellyfish`), `kmc`, `kff` (require specific format). `count` and `smudgeplot` do **not** have `--db-format` (`smudgeplot --database` accepts `.rkdb` v2/v3 only). |
| `--output-format` (`convert` output container) | `convert` only | `auto` (default: `.jf` extension → `.jf`, `.kff` extension → `.kff`, otherwise `.rkdb`), `rkdb`, `jf` (Jellyfish `binary/sorted` file compatible with `jellyfish dump/histo/query`), `kff` (KFF v1 container readable by `kmc_tools`). **`kmc` is not a valid value** (`rc=2`); KMC writing is not in 1.0 (convert to `.rkdb`/`.kff`/text and use `kmc_tools`). |

Positional vs option conventions:
- `dump`, `query`, `info`, `stats` take the database as **positional `<DATABASE>`**.
- `histogram` takes a database via **`--database <db>`** (positional `<db>` is rejected with `rc=2`); sequence input uses `-i` or `--file-list`.
  - `histogram --approximate` (long-only) estimates the coverage histogram via the fixed-memory **ntCard** statistical model (Mohamadi et al. 2017) from sequence inputs (`-i`/`--file-list`) without building a full k-mer table:
    - Output is the standard two-column `coverage<TAB>frequency` format directly accepted by `profile -i` (`coverage` strictly increasing, trailing all-zero bins omitted; default cap `--max-coverage 2000`).
    - Fixed table memory is `8 * 2^r` bytes (`--resolution-bits`, default `24` → 128 MiB); sampling rate is `2^-s` (`--sample-bits`, default `10` → 1/1024).
    - `--approximate` rejects `--database` (`rc=2`); `--sample-bits`/`--resolution-bits`/`--max-coverage` without `--approximate` are usage errors (`rc=2`). Output overwrite behavior is unchanged (`rc=3` if `-o` exists, no `--overwrite` flag).
    - stderr explicitly labels values as approximate estimates and reports sampling rate, table size, occupancy and estimated totals.
- `pan-matrix` (alias `shared-matrix`) takes multiple databases via `-i/--input <DB>...` or `--file-list <FILE>` (at least 2 databases; `<DATABASE>` positional is not used).
- `smudgeplot-cutoff` takes the histogram file as **positional `<HISTOGRAM>`** and optional boundary `[BOUNDARY]` (`L` default or `U`); it writes its result only to stdout.
- `convert` uses **`-i/--input` and `-o/--output`** (no positional database argument).
- **Output `.rkdb` format defaults (`count` and `merge`)**: both default to **RKDB v3** (`--format-version 3` explicit equals default byte-for-byte; `count --engine compact` defaults to v2 when `--format-version` is omitted). Legacy v2 remains selectable via `--format-version 2`.
- **`count --preset <kmc|jf>`（非破坏性兼容预设，P26-3）**：仅 `count` 子命令支持的长参数；不传 `--preset` 时不写任何参数、不打印任何额外 stderr，行为与输出字节与旧版 100% 一致。预设只在 CLI 解析后、参数校验与后端分派（含 `--engine compact` / `--compress-blocks` / `k > 64` 大 k 分支）前填补**未显式指定**的默认值，显式标志永远优先：

  | `--preset` | `canonical` | `min-count`（未显式传 `-L/--min-count` 时） | 说明 |
  |---|---|---|---|
  | `kmc` | `true`（强制设为 true） | `Some(2)` | 保留精确 `u64` 计数，**不**执行 KMC 默认 `-cs 255` 计数饱和截断（因为 rustkmer `--max-count` 语义是过滤而非饱和；如需过滤 >255 的键可显式传 `--max-count 255`）。例：`--preset kmc --min-count 5` 保持 `min-count=5` |
  | `jf` | 保持当前值（默认 `false` 对齐 JF 原生默认；显式传 `-C` 则为 `true`） | `Some(1)` | 对齐 Jellyfish 原生 `count` 默认（保留 singleton、非 canonical，除非传 `-C`）；哈希容量仍自动选择（JF 强制的 `-s` 在 rustkmer 中为可选） |

  生效时仅向 stderr 打印一行 `Preset '...'` 说明横幅（stdout 不受污染）。预设**不改变**默认输出容器（默认 RKDB v3、`--compress-blocks` 与 `--engine compact` 各自原有规则不变）与防覆盖/覆盖策略（`count` 默认允许覆盖已存在输出文件）。非法预设值（如 `--preset foo`）或把 `--preset` 传给非 `count` 子命令（如 `query`）由 clap 拒绝并返回退出码 **`rc=2`**。大 k（`k > 64`）路径原本不消费 `min_count`，其 `min-count` 行为遵循大 k 原有逻辑，`canonical` 照常生效。
- **`--compress-blocks`** (`count`, `merge` default sum merge, `convert`; long-only): writes a directly queryable **per-block compressed `.rkdb` v3** (`header.codec = 2`, `info` shows `codec: "zlib-blocks"`). Unlike `convert --compress` (whole-file `codec=gzip` archive that must be decompressed before querying), compressed-block files can be queried **directly in compressed form** by `query`/`histogram`/`stats`/`dump`/`merge`/`algebra` and `PyDatabase` (no prior decompression needed). Constraints (`rc=2` on violation): cannot combine with `--format-version 2`; `count --compress-blocks` cannot combine with `--engine compact` or `-o -` (stdout); `convert --compress-blocks` cannot combine with `--compress`, `--decompress` or `.jf` output.
- **防覆盖与覆盖策略矩阵（实测契约，`row05` 钉死）**：`count` 与 `query -o` 与 `convert` 默认**允许覆盖**已存在输出文件（返回 `rc=0`）；`convert --no-clobber` 在目标已存在时拒绝并返回 `rc=3`（`count` **不**支持 `--no-clobber`，传之报 `rc=2`）。`histogram -o` 默认**拒绝覆盖**（已存在返回 `rc=3`、`OUTPUT_EXISTS` 且原文件保持不变；`histogram` 不识别 `--overwrite`，传之报 `rc=2`）。`fastq-stats -o` 默认拒绝覆盖（`rc=3`），传 `--overwrite` 后覆盖（`rc=0`）。`profile -o <DIR>` 在非空目录且未加 `--overwrite` 时预检拒绝（`rc=3` 保留原目录内容）。`algebra` CLI 默认**允许覆盖**，传 `--no-clobber` 时拒绝覆盖（`rc=3`）——注意 Python API `algebra(...)` 的 `overwrite` 参数默认是 `False`（默认不覆盖），与 CLI 默认不同。
- **`histogram --approximate -t/--threads`**（整数 `1..=1024`）：并行近似直方图抽样的 worker 线程数（默认遵循 `count` 线程解析链 `-t > RUSTKMER_THREADS > RAYON_NUM_THREADS > CPU 数`）。多线程通过有界字节批通道只回传抽中样本的桶下标并在单一 `2^r` 桶表上精确累加，因此 **不同线程数与 `.gz` 输入的输出直方图文件逐字节完全相同**（默认 `-t` 变化不改变估计数值）。
- **BAM/SAM 输入支持（`count`、`histogram -i`（含 `--approximate`）、`query -s`、`filter-reads`）**：自动按 `.bam`/`.sam` 扩展名或内容魔数识别；BAM 采用纯 Rust BGZF 多成员流式解压与记录解析（zero-C），纳入语义与 KMC `-fbam` 对齐（跳过 secondary `0x100`/supplementary `0x800` 与空序列，`reverse` 标志序列反向互补后输出到原测序方向）；SAM 提取第 10 列 SEQ（跳过 `*` 与 `@` 头行）。损坏或截断的 BAM/SAM 返回 `rc=4`（`INPUT_INVALID`）且不产部分输出。
- **`filter-reads` 子命令（对标 `kmc_tools filter`）**：`filter-reads -d <REF_DB> -i <READS> -o <OUT>` 按参考 k-mer 库过滤、修剪或掩码 reads（支持 `.rkdb`/`.jf`/`.kmc`/`.kff` 参考库）。关键参数：`--db-min-count`/`--db-max-count` 设定参考库中有效 k-mer 的计数范围（默认 1..=u64::MAX）；`--min-kmers`/`--max-kmers` 设定 read 级阈值（`< 1.0` 的浮点数按窗口比例 `floor(n_windows * frac)` 解释，`>= 1.0` 按绝对有效 k-mer 个数解释，`--min-kmers` 默认 `2`）；三种模式互斥：默认整条丢弃不合格 read，`--trim` 在首个无效 k-mer 处按 `first_invalid + k - 1` 修剪，`--hard-mask` 把无效 k-mer 窗口覆盖的碱基置为 `N`（保留原始质量值）。`--trim` 与 `--hard-mask` 互斥（传同报 `rc=2`）；缺 `--database` 报 `rc=2`；`--no-clobber` 下已存在输出报 `rc=3`；`--no-canonical` 强制非 canonical 匹配（参考库为非 canonical 时默认不 canonical 化）。
- **KFF v1 跨工具容器支持**：`convert --output-format kff`（或输出路径以 `.kff` 结尾自动选择）将输入库写为标准 KFF v1（含 `'v'` scope、`ordered=1` 索引与 footer，`kmc_tools info/dump/transform` 可直接读取；计数超 `u32::MAX` 时使用 `data_size=8` 保精度，其余默认 `data_size=4` 与 KMC 兼容）。`.kff` 文件（按文件头 `KFF` 签名嗅探而非仅看扩展名）可直接被 `query`、`histogram --database`、`info`、`dump`、`stats`、`merge` 和 `filter-reads` 读取，并支持 `--db-format kff`；`DbFormatArg` 新增 `kff` 取值。KFF 输出与 `--compress`/`--decompress`/`--compress-blocks`/`--format-version` 互斥（`rc=2`），`--no-clobber` 下已存在报 `rc=3`。KMC 3.2.4 前端 `kmc` 本身不支持 `-fkff` 输入（属 KMC 限制），跨工具交换通过 `kmc_tools` 官方验证。
- **`k` 范围扩展为 `1..=256`（`count -k` 与 `histogram -i -k`）**：`k <= 64` 行为与 `.rkdb` v2/v3 字节完全不变；`k > 64`（65..=256，对齐 KMC 上限）自动走大 k 引擎并输出自描述定长记录容器 `RKDBK1`（8 字节魔数 `RKDBK1\0\0`，按键升序紧凑存储，支持 mmap O(log N) 二分点查）。`RKDBK1` 容器支持：`count`（自动分派）、`query`（位置/`-b`/`-s`/`--per-read`）、`dump`、`info`、`histogram --database`、`histogram -i -k 65..256`（含 `--approximate`）、同格式默认求和 `merge`（`--op sum`/`union-sum`）。`k > 64` 下 `count` 与 stdout `-o -`、`--engine compact/bucket`、`--format-version 2`、`--compress-blocks`、`--no-sort`、`--format text` 互斥报 `rc=2`；大 k 库与 `u128` 库混合 `merge` 报 `rc=2`；大 k 库用于 `algebra`/`fuzzy-query`/`convert`/`filter-reads` 参考库等 `u128` 子系统时干净返回非零错误码而不 panic。`-k 0` 或 `-k > 256` 报 `rc=2`（错误文案范围 `1..=256`）。
- **默认 `count` 精确 v3 前缀分桶快速路径**：对满足条件（默认 `--engine countengine`、二进制 v3 落盘、`k <= 32`、plain 4 行 FASTQ 输入）的 `count` 默认走有界内存前缀分桶精确计数与流式 v3 直接写出路径，结果与标准 `CountEngine` **逐字节完全相同**，并自动重叠计算输入文件 SHA-256 血缘摘要；`.bam`/`.sam`/压缩文件/FASTA 或不满足快速路径条件时自动回退标准路径。设置环境变量 `RUSTKMER_DISABLE_BINNED_V3=1` 可强制关闭该快速路径（用于差分测试与对照）。

- `query` uses positional `<DATABASE>` and takes k-mers positionally, sequence input via `-s/--sequence`, batch k-mer list via `-b/--batch`, or interactive mode via `-i/--interactive`.
- **Default non-preloaded `query` contract**: all query modes run with `preload=false` unless `-l/--load` is explicitly given, keeping memory usage decoupled from database size. `--no-load` explicitly selects the same non-preloaded path with no warning; `-L` is retained as a deprecated short spelling that prints a stderr deprecation warning but returns identical results to `--no-load`.

## 7. Short-option quick-reference table (per subcommand)

Generated against `rustkmer <subcommand> --help` for `1.0.0`:

| Subcommand | Short options (`-s` → `--long`) |
|---|---|
| `count` | `-k/--k`, `-i/--input`, `-d/--directory`, `-s/--select` (boolean interactive select — **not** size), `-o/--output`, `-C/--canonical`, `-q/--quiet`, `-v/--verbose`, `-t/--threads`, `-L/--min-count`, `-U/--max-count`, `-h/--help` (`--size`, `--memory`, `--memory-report`, `--file-list`, `--engine`, `--strict-engine`, `--preset`, `--recursive`/`--no-recursive`, `--show-warnings`, `--sort` (retained no-op), `--format binary|text` are long-only; `--db-format` is not on `count`) |
| `query` | `-s/--sequence`, `-b/--batch`, `-o/--output`, `-i/--interactive`, `-l/--load` (explicit pre-load; default off), `-L/--no-load` (deprecated short, stderr warning), `-f/--format`, `-h/--help` (`--per-read`, `--per-read-min-count`, `--file-list`, `--db-format`, `--only-present` are long-only) |
| `histogram` | `-i/--input`, `-k/--kmer-length`, `-t/--threads` (parallel for `--approximate`), `-C/--canonical`, `-o/--output`, `-h/--help` (`--database`, `--db-format`, `--file-list`, `--approximate`, `--sample-bits`, `--resolution-bits`, `--max-coverage` are long-only; `--database` and `-i` and `--file-list` are mutually exclusive) |
| `fastq-stats` | `-i/--input`, `-k/--kmer-length`, `-o/--output`, `-h/--help` (`--file-list` and `--overwrite` are long-only) |
| `lineage-audit` | `-o/--output`, `-h/--help` (`--fastq-stats`, `--database`, `--histogram`, `--expected-reads`, `--expected-bases`, `--allow-min-count-filter`, `--overwrite` are long-only; reads `.rkdb`) |
| `profile` | `-i/--input`, `-o/--output-dir`, `-k/--kmer-length` (required), `-p/--ploidy` (required), `-t/--topology`, `-h/--help` (`--threads`, `--lambda`, `--bias`, `--repetitiveness`, `--transform-exp`, `--max-kmercov`, `--rounds` (default 4), `--start-shift` (default 5), `--write-low-confidence`, `--strict-bio`, `--hist-format`, `--overwrite` are long-only) |
| `smudgeplot` | `-o/--output-dir`, `-L/--lower-count` (min canonical count, requires `--database`), `-h/--help` (`--auto-lower-count`, `--smu`, `--input-format`, `--max-pair-coverage`, `--lambda`, `--refine-lambda`, `--canonical-pairs`, `--overwrite` etc. are long-only) |
| `smudgeplot-cutoff` | `-f/--format` (`text` default, or `json`), `-h/--help` (`<HISTOGRAM>` positional required, `[BOUNDARY]` positional optional `L` default or `U`) |
| `pan-matrix` | `-i/--input`, `-o/--output`, `-C/--canonical`, `-f/--format` (`tsv` default or `json`), `-h/--help` (`--file-list`, `--overwrite`, `--metric`, `--min-count`, `--labels`, `--no-header`, `--cluster`, `--linkage`, `--tree-output`, `--db-format` are long-only; alias `shared-matrix`) |
| `dump` | `-o/--output`, `-f/--format` (`text` default, or `fasta`), `-h/--help` (`--db-format` is long-only) |
| `convert` | `-i/--input`, `-o/--output`, `-h/--help` (`--format-version`, `--compress`, `--compress-blocks`, `--decompress`, `--no-clobber`, `--db-format`, `--output-format` are long-only) |
| `stats` | `-f/--format`, `-o/--output`, `-p/--progress`, `-h/--help` (`--db-format`, `--detailed`, `--max-bins`, `--approximate`, `--split-output`, `--freq-output` are long-only; `--freq-output` required with `--split-output`) |
| `info` | `-h/--help` (`--format text\|json`, `--json`, `--db-format` are all long-only) |
| `fuzzy-query` | `-m/--mutations`, `-M/--max-variants`, `-b/--batch-size`, `-f/--format`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-h/--help` (`--position-mutations`, `--profile` are long-only) |
| `fuzzy-query-batch` | `-s/--sequence`, `-b/--batch-size`, `-f/--format`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-h/--help` (`--default-mutations`, `--default-max-variants`, `--progress`, `--fail-fast`, `--include-headers` are long-only) |
| `filter-reads` | `-d/--database`（别名 `-r`）, `-i/--input`, `-o/--output`, `-k/--kmer-length`, `-C/--canonical`, `-q/--quiet`, `-h/--help`（`--no-canonical`, `--trim`, `--hard-mask`, `--db-min-count`, `--db-max-count`, `--min-kmers`, `--max-kmers`, `--output-format`, `--no-clobber`, `--db-format` 为 long-only） |
| `merge` | `-i/--input`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-t/--threads` (alias `--num-threads`), `-h/--help` (`--temp-dir`, `--keep-intermediate`, `--check-compatibility`, `--max-memory`, `--use-prefix-cache`, `--merge-mode`, `--batch-size`, `--format-version`, `--compress-blocks`, `--op`, `--param`, `--clamp-min`, `--no-clobber`, `--labels`, `--labels-out` are long-only; `--param`/`--clamp-min`/`--no-clobber` require `--op`) |
| `algebra` | `-o/--output`, `-k/--k`, `-C/--canonical`, `-t/--threads`, `-q/--quiet`, `-h/--help` (`<EXPR>` positional required; `--format-version`, `--no-canonical`, `--json`, `--no-clobber`, `--labels`, `--labels-out` are long-only; `-o` optional for a `similarity(...)` root) |
| `filter` | `-i/--input`, `-o/--output`, `-q/--quiet`, `-h/--help` (`<EXPR>` positional required; `--format-version`, `--no-clobber` are long-only) |
| `prefix-query` | `-p/--pattern`, `-x/--prefix`, `-f/--format`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-L/--min-count`, `-U/--max-count`, `-h/--help` (`--hybrid`, `--profile` are long-only) |

### High-collision short options

| Short flag | Meaning varies by command |
|---|---|
| `-L` | `count`/`prefix-query`: `--min-count`; `query`: `--no-load` (deprecated short, stderr warning); `smudgeplot`: `--lower-count` |
| `-t` | `count`/`merge`/`histogram` (approximate): `--threads`; `profile`: `--topology` |
| `-p` | `profile`: `--ploidy`; `stats`: `--progress`; `prefix-query`: `--pattern` |
| `-i` | `count`/`merge`/`histogram`/`fastq-stats`/`profile`/`convert`/`pan-matrix`: `--input`; `query`: `--interactive` |
| `-s` | `count`: `--select` (boolean); `query`/`fuzzy-query-batch`: `--sequence` |
| `-b` | `query`: `--batch` (file); `fuzzy-query`/`fuzzy-query-batch`: `--batch-size` |
| `-f` | `query`/`prefix-query`/`stats`/`dump`/`fuzzy-*`/`pan-matrix`/`smudgeplot-cutoff`: `--format` (allowed values differ per command — `query --per-read` allows only `tsv/json/csv`, `dump` allows only `text/fasta`, `pan-matrix` allows `tsv/json`, `smudgeplot-cutoff` allows `text/json`) |

## 8. `query --per-read` and `profile` script notes

- `query --per-read`:
  - Inputs: `-s` (including `-` stdin, compressed or plain FASTA/FASTQ), or a single positional sequence file (when no k-mer argument), or `--file-list` (requires `--per-read`, else `rc=4`). Comma lists are not k-mer lists in `--per-read` sequence paths unless intended as filenames — use `--file-list` for multiple read files.
  - Output: `read_id, total_valid_windows, matched_windows, matched_fraction, mean_count` in `tsv` (with header), `json` (array), or `csv`. `-f plain` returns `rc=2`.
  - Only ACGT-only length-`k` windows are valid (`N` windows skipped); `matched` threshold is `--per-read-min-count` (default `1`); when `total_valid_windows == 0` both `matched_fraction` and `mean_count` are `0.0`.
- Standard `query` supports `-f/--format {tsv,plain,json,csv}` and `--invalid-key-policy {zero,error,skip}` plus `--unique-keys` and `--only-present` (emit only k-mers with `count > 0`). JSON output is serialized with `serde_json`. `-s` sequence mode writes `valid_windows=` and `skipped_windows=` diagnostics to stderr and skips `N`-containing windows.
- `profile` exit codes: `0` for `grade` in `{high, medium}`; `6` for `low`/`degenerate`/fit failure (complete report written); `8` when `--write-low-confidence` is given; `3` when `-o` non-empty without `--overwrite` (checked before fitting). Read `report.json["grade"]` and `report.json["schema_version"]` rather than parsing human prose.

## 9. `smudgeplot-cutoff`, `smudgeplot --auto-lower-count` and `pan-matrix` contract

### `smudgeplot-cutoff <HISTOGRAM> [BOUNDARY]`

- Purpose: pure-Rust port of official `smudgeplot cutoff` (KamilSJaron/smudgeplot `cutoff()`/`local_min()`/`round_up_nice()` heuristics) so `L` can be derived from a frequency histogram without FastK. Histogram parsing reads two-column `coverage<TAB>frequency` (tolerating `#` comments, blank lines, header rows) and densifies onto coverage coordinates (`0..=max_coverage`, missing bins = 0) so local-minimum index `i` is the true coverage value. Empty/missing histograms or `max_coverage > 50_000_000` fail with `rc=4` (`INPUT_INVALID`).
- `L` (default when `BOUNDARY` omitted, case-insensitive): `m` = first local minimum index (official predicate `(i==0 || ys[i-1] >= ys[i]) && (i==len-1 || ys[i] < ys[i+1])`), `L = max(10, round_half_even(1.25 * m))` computed with exact integer round-half-to-even matching Python `round` (no float rounding drift). The densified coverage-0 slot is pinned to the coverage-1 frequency (`ys[0] = ys[1]`) so the `i==0` boundary rule cannot create a spurious local minimum at coverage 0. Stdout in `text` format is exactly `<L>\n`.
- `U` (case-insensitive, legacy): 99.8% quantile of coverage>=1 observations rounded up via official `round_up_nice`, with stderr warning that the updated recommended algorithm does not use `U`.
- `--format text` (default) prints the integer only; `--format json` prints one JSON object (`boundary`, `threshold`, method metadata, `input_sha256`) to stdout. Never writes files; invalid `BOUNDARY` is rejected by clap with `rc=2`.

### `smudgeplot --auto-lower-count` and `ploidy_model_summary`

- `smudgeplot --database <RKDB>` keeps the explicit `-L/--lower-count` requirement **unless** `--auto-lower-count` is passed (omitting both fails before reading the database or creating `-o`, preserving `database_requires_explicit_lower_count_before_reading`). `--auto-lower-count` requires `--database` and conflicts with `-L` (clap `rc=2`).
- With `--auto-lower-count`, the database's exact coverage spectrum is computed and the same `L` heuristic is applied; stderr prints `info: auto-estimated lower_count L=<L> ...` and the estimated value is recorded at `report.json["options"]["pair_search"]["lower_count"]`.
- `report.json` additionally includes a top-level `ploidy_model_summary` object (additive key; existing keys and file bundle unchanged) summarizing descriptive model-weight support for `2n` (`AA`, `AB`), `3n` (`AAA`, `AAB`, `ABB`, `BBB`) and `4n` (`AAAA`, `AAAB`, `AABB`, `ABBB`, `BBBB`) structure sets, plus `models` (sorted by `covered_fraction` descending), `top_model_label`, and an `interpretation` string explicitly stating these weights are descriptive, not an evolutionary ploidy proof. A matching summary block is appended to `summary.txt`.

### `pan-matrix` (alias `shared-matrix`)

- Inputs: `-i <DB>...` or `--file-list <FILE>` (mutually exclusive; at least 2 databases required, otherwise `rc=2`). Containers follow `--db-format` (`auto` default). All inputs must share the same k-mer size (mismatch returns `rc=4` `INPUT_INVALID`); `--output` and `--tree-output` must be different paths (identical paths return `rc=2`). All pairwise merges use sorted `(key, count)` streams; parallel work uses the global rayon pool.
- `--metric <shared|jaccard|weighted-jaccard|containment>` (default `shared`):
  - `shared`: integer `|A_i ∩ A_j|` (off-diagonal and diagonal `n_i` where `n_i` is retained distinct key count after `--min-count` and optional `-C` normalization/merging);
  - `jaccard`: `|A_i ∩ A_j| / |A_i ∪ A_j|` (diagonal `1.0`);
  - `weighted-jaccard`: `Σ min(c_A, c_B) / Σ max(c_A, c_B)`;
  - `containment`: `|A_row ∩ A_col| / n_row` (`containment-a-in-b` convention).
- `--min-count N` (default `1`) filters to k-mers with `count >= N` in each database (`--min-count 0` is rejected with `rc=2`); `-C` canonicalizes keys (`min(k, revcomp(k))`) and merges duplicates (summing counts for weighted metrics).
- Labels: `--labels L1,L2,...` must have exact input count and unique non-empty labels (else `rc=2`); default labels are file stems (`.kmc_pre`/`.kmc_suf` stripped) disambiguated deterministically with numeric suffixes on collision.
- Output (`-o FILE` or stdout): `tsv` default has header row `sample\t<label_1>...` and `<label_i>\t<val>...` rows (`shared` printed as integers, float metrics fixed 6 decimals); `--no-header` prints a bare `N×N` numeric TSV (valid only with `tsv`, combining with `json` returns `rc=2`). `--format json` outputs `{metric, min_count, canonical, labels, matrix, ...}`. Existing `-o` or `--tree-output` files fail with `rc=3` (`OUTPUT_EXISTS`) before computation unless `--overwrite` is given.
- Clustering: enabled by `--cluster` or `--tree-output FILE`; `--linkage <average|complete|single>` (default `average`, size-weighted Lance-Williams for average). Distance is `1 - Jaccard` when `--metric` is `shared` or `jaccard`, `1 - weighted-jaccard` for `weighted-jaccard`, and symmetric `1 - mean(containment_ij, containment_ji)` for `containment` (exact formula string recorded in output `distance` field); deterministic tie-breaking by ascending active node-id pair. `--tree-output` writes Newick + `\n` (respects `overwrite`); `merges` uses scipy-compatible node numbering (leaves `0..n-1`, k-th merge creates node `n+k`, entries `{step, left, right, height, size}`). With `--format tsv`, matrix file stays pure matrix and clustering metadata is not appended to it.
- Heatmap: `--heatmap [FILE]` (optional path) renders an SVG heatmap of the computed matrix `values`. With `FILE` omitted the path defaults to `<matrix-stem>.heatmap.svg` only when `-o` is a file; a stdout matrix with bare `--heatmap` returns `rc=2`. `--output` and `--heatmap` must differ (`rc=2`). Similarity metrics (`jaccard`/`weighted-jaccard`/`containment`) use a fixed `[0,1]` colour domain; `shared` uses a log10 scale; the metric name, scale mode, and containment orientation appear in the SVG title/legend. Labels are XML-escaped; the SVG is published atomically and respects `--overwrite` (`rc=3` on an existing target). N>100 emits a stderr density warning. The heatmap path inherits the k≤64 limit (`rc=4` for k>64).
- Collection curve: `--collect` emits the k-mer collection (openness) curve instead of the matrix and **skips matrix/clustering**; it cannot combine with `--heatmap`/`--cluster`/`--tree-output` (`rc=2`). Output goes to `-o FILE` (default stdout) as TSV `samples_added,union_kmers` (or `--format json`). `--seed S` enables a permutation envelope and `--permutations P` (default `100`, range `1..=1000`, else `rc=2`) adds `env_low,env_high` columns (per-step min/max across seeded Fisher–Yates permutations, canonical fixed-seed splitmix64). `--seed` without `--collect` returns `rc=2`. For identical normalized contracts the curve is byte-identical to standalone `collect`.

## 10. `collect` contract

### `collect`

- Inputs: `-i <DB>...` or `--file-list <FILE>` (at least 1 database, otherwise `rc=2` with `collect requires at least 1 input databases`). Inherits `--db-format` (`auto`), `--min-count N` (default `1`, `0` rejected `rc=2`), `-C/--canonical`, `--labels`. All inputs must share k; k≤64 only (k>64 `rc=4` `INPUT_INVALID`, inherited from the shared loader; mixed-k `rc=4`).
- Curve: incremental union cardinality of distinct retained keys as samples are added in input order (a greedy ordering; the input-order curve may differ from a permutation-averaged curve). Core is `src/pan_collect.rs`, shared with `pan-matrix --collect`.
- `--seed S` + `--permutations P` (default `100`, `1..=1000`, else `rc=2`): per-step min/max permutation envelope via canonical fixed-seed splitmix64 Fisher–Yates; reproducible for a fixed seed. Without `--seed` the envelope columns are absent.
- Output: `-o FILE` (default stdout). TSV header `samples_added,union_kmers` (no seed) or `samples_added,union_kmers,env_low,env_high` (seed); `--no-header` omits the header (TSV only, combining with `--json` returns `rc=2`); `--json` emits `{seed, permutations, envelope, curve:[...]}`. Existing `-o` fails `rc=3` before computation unless `--overwrite`.
- Telemetry/preflight: `--progress` emits a stderr line (samples processed, union size, `estimated_peak_bytes` via `getrusage`, 0 on non-unix). A preflight estimate from header distinct counts (~32 bytes/key) exceeding the documented 4 GiB budget returns `rc=2` naming the estimate and budget.

## 11. `overlap` contract

### `overlap`

- Inputs: `-i <DB>...` or `--file-list <FILE>` (2..=256 databases; <2 `rc=2`, >256 `rc=2` naming the 256-sample limit inherited from `LabelBits`). Inherits `--db-format`, `--min-count` (default `1`), `-C/--canonical`, `--labels` (names combinations). k≤64 only (k>64 `rc=4`, mixed-k `rc=4`).
- Primitive: a k-way merge builds a presence-pattern frequency table counting distinct k-mers by exact presence bitmask (exclusive patterns). The TSV `count` is the exclusive pattern count (k-mers present in **exactly** the selected samples); inclusive-intersection counts are derivable by summing pattern supersets.
- Selection: auto mode (default) enumerates combinations up to `--max-degree D` (default `3`, hard cap `6`; `<1` or `>6` `rc=2`) and ranks `--top-k K` (default `100`, `<1` `rc=2`) by count descending, tie-break member indices lexicographic ascending. Auto enforces a combination budget B=100000: if `sum_{d<=D} C(N,d) > B`, returns `rc=2` advising a lower `--max-degree` or explicit `--combinations`. Explicit `--combinations` (`;` separates combinations, `,` separates members; members are label names, indices, or index ranges like `0-2`) computes exactly the requested combinations (including zero counts), capped at 10000 requests (`rc=2` over).
- Output: `-o FILE` (default stdout). TSV header `combination,degree,count,fraction` (`combination` = member labels joined by `,`, `fraction = count/union`, 6 decimals); `--no-header` (TSV only, with `--json` `rc=2`); `--json` emits `{combinations:[{combination,degree,count,fraction}]}`. Existing `-o` fails `rc=3` unless `--overwrite`.
- Views: `--view <venn|upset>` (default none) + `--view-out FILE`. `venn` requires N≤3 (`rc=2` over); `upset` requires N≥2. `--view-out` without `--view` `rc=2`; `-o` and `--view-out` identical paths `rc=2`. Upset renders the full space only when `sum C(N,d) <= B`, otherwise a ranked top-k chart labeled partial (no zero-count bars for uncomputed combinations). View SVG respects `--overwrite` (`rc=3`).
- Telemetry: `--progress` emits a stderr line (keys processed, pattern-table size, `estimated_peak_bytes`, 0 on non-unix).
