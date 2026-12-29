# rustkmer CLI Contract v1

This document specifies the stable command-line interface contract for rustkmer
(`1.0.0`, updated through Phase 22). It is verified by automated tests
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
| `2` | `USAGE_ERROR` | CLI usage/argument error (unknown flag, missing required argument, `-k` outside `1..=64`, conflicting flags, `count -s 10G`, `count --memory < 4MiB` or with `--engine compact`/`--no-sort`, multiple stdin `-`, `query --per-read -f plain`, `--output-format kmc`) |
| `3` | `OUTPUT_EXISTS` | Anti-overwrite protection: `histogram -o` target file already exists; `fastq-stats`/`lineage-audit` output exists without `--overwrite`; `profile`/`smudgeplot` `-o` directory non-empty without `--overwrite`; `convert --no-clobber` output already exists |
| `4` | `INPUT_INVALID` | Invalid input file (missing/unreadable sequence file or `@list`, corrupt/truncated `.rkdb`/`.jf`/KMC/compressed input), `--strict-engine` unmet compact capacity floor, `query --file-list` without `--per-read`, incompatible settings, `profile` suspected histogram column-order reversal (`--hist-format meryl` hint), and `lineage-audit` metadata/content mismatch interception |
| `5` | `OVERFLOW` | Numeric overflow (fail-closed; e.g. `u32` count overflow in `merge`/counting paths) |
| `6` | `LOW_CONFIDENCE` | `profile`/`smudgeplot` model failed reliability/convergence criteria (`grade` in `{low, degenerate}` or no usable lambda); full diagnostic output is **still written** |
| `7` | `PARTIAL_FAILURE` | Partial failure with complete diagnostic output written (e.g. `fuzzy-query` batch partial failures without `--allow-partial`) |
| `8` | `DIAGNOSTIC_REPORT` | Low-confidence diagnostic report written (`--write-low-confidence` on `profile` `low`/`degenerate` outcome; produces the **byte-identical** report bundle as `rc=6`) |
| `141` | — | Broken pipe on stdout (Unix `128 + SIGPIPE`) |

### Flag aliases and no-legacy-alias rules

- `profile` has `--write-low-confidence` only (no low-confidence allow alias), and requires explicit `-k` (`--kmer-length`) and `-p` (`--ploidy`).
- `merge` keeps `--num-threads` as a deprecated alias of `-t/--threads` (`batch_size` default `100000` across all merge paths).
- `query -L` is a deprecated short alias of `--no-load` (disable pre-loading into memory) and prints a deprecation warning on stderr; its meaning is **never** changed to minimum count (`count -L` IS `--min-count`). `-l/--load` and `-L/--no-load` conflict (clap `rc=2`). `--no-load` produces no warning.

## 3. File and directory overwrite policy (exact per command)

`--overwrite` is **not** a global flag; only the commands listed with `Yes` below accept it.
Passing `--overwrite` or `--no-clobber` to a command that does not define it fails with clap `rc=2`.

| Target / command | Default on existing target | `--overwrite` supported? | `--no-clobber` supported? |
|---|---|---|---|
| `count -o <db>` | **Overwrites** (`rc=0`) | No (`rc=2` if passed) | No (`rc=2` if passed) |
| `query -o <file>` | **Overwrites** (`rc=0`) | No (`rc=2` if passed) | No |
| `convert -o <file>` | **Overwrites** (`rc=0`) | No (`rc=2` if passed) | **Yes** — existing target returns **`rc=3`** |
| `histogram -o <file>` (`--database` or `-i`/`--file-list`) | **Rejects with `rc=3`** (`OUTPUT_EXISTS`), original file untouched | **No** (`rc=2` if passed) — delete or choose a fresh path | No |
| `fastq-stats -o`, `lineage-audit -o` (single report files) | **Reject with `rc=3`** | **Yes** (atomic replace, `rc=0`) | No |
| Report directory (`profile`, `smudgeplot` `-o`) | Missing created; **existing empty dir reusable**; **non-empty dir `rc=3`** with pre-existing files preserved | **Yes** (atomically replaced via sibling temp dir + rename on both success and `rc=6`/`rc=8` report paths) | No |

All report writers render complete output into a temporary sibling location and publish atomically.

## 4. K-mer size and engine constants

- `MIN_K = 1`, `MAX_K = 64`, `COMPACT_MAX_K = 32` are defined once in `src/cli/common_args.rs` and shared by value parsers, help strings and runtime error text (`1..=64`).
- `count -k 65` or `-k 0` exits `rc=2` (`USAGE_ERROR`) with `1..=64` in stderr.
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
| `--db-format` (input database container) | `convert`, `query`, `histogram`, `stats`, `dump`, `info` | `auto` (default: sniff `.rkdb` v2/v3, `.jf` `binary/sorted`, or KMC `.kmc_pre/.kmc_suf` by header/magic), `rkdb`, `jf`, `kmc` (require specific format). `count` does **not** have `--db-format`. |
| `--output-format` (`convert` output container) | `convert` only | `auto` (default: `.jf` extension → `.jf`, otherwise `.rkdb`), `rkdb`, `jf` (Jellyfish `binary/sorted` file compatible with `jellyfish dump/histo/query`). **`kmc` is not a valid value** (`rc=2`); KMC writing is not in 1.0 (convert to `.rkdb`/text and use `kmc_tools`). |

Positional vs option conventions:
- `dump`, `query`, `info`, `stats` take the database as **positional `<DATABASE>`**.
- `histogram` takes a database via **`--database <db>`** (positional `<db>` is rejected with `rc=2`); sequence input uses `-i` or `--file-list`.
  - `histogram --approximate` (long-only) estimates the coverage histogram via the fixed-memory **ntCard** statistical model (Mohamadi et al. 2017) from sequence inputs (`-i`/`--file-list`) without building a full k-mer table:
    - Output is the standard two-column `coverage<TAB>frequency` format directly accepted by `profile -i` (`coverage` strictly increasing, trailing all-zero bins omitted; default cap `--max-coverage 2000`).
    - Fixed table memory is `8 * 2^r` bytes (`--resolution-bits`, default `24` → 128 MiB); sampling rate is `2^-s` (`--sample-bits`, default `10` → 1/1024).
    - `--approximate` rejects `--database` (`rc=2`); `--sample-bits`/`--resolution-bits`/`--max-coverage` without `--approximate` are usage errors (`rc=2`). Output overwrite behavior is unchanged (`rc=3` if `-o` exists, no `--overwrite` flag).
    - stderr explicitly labels values as approximate estimates and reports sampling rate, table size, occupancy and estimated totals.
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

- `query` uses positional `<DATABASE>` and takes k-mers positionally, sequence input via `-s/--sequence`, or interactive mode via `-i/--interactive`.

## 7. Short-option quick-reference table (per subcommand)

Generated against `rustkmer <subcommand> --help` for `1.0.0`:

| Subcommand | Short options (`-s` → `--long`) |
|---|---|
| `count` | `-k/--k`, `-i/--input`, `-d/--directory`, `-s/--select` (boolean interactive select — **not** size), `-o/--output`, `-C/--canonical`, `-q/--quiet`, `-v/--verbose`, `-t/--threads`, `-L/--min-count`, `-U/--max-count`, `-h/--help` (`--size`, `--memory`, `--file-list`, `--engine`, `--strict-engine`, `--preset`, `--db-format` is not on `count`) |
| `query` | `-s/--sequence`, `-b/--batch`, `-o/--output`, `-i/--interactive`, `-l/--load`, `-L/--no-load` (deprecated short, stderr warning), `-f/--format`, `-h/--help` (`--per-read`, `--per-read-min-count`, `--file-list`, `--db-format` are long-only) |
| `histogram` | `-i/--input`, `-k/--kmer-length`, `-t/--threads` (parallel for `--approximate`), `-C/--canonical`, `-o/--output`, `-h/--help` (`--database`, `--db-format`, `--file-list`, `--approximate`, `--sample-bits`, `--resolution-bits`, `--max-coverage` are long-only; `--database` and `-i` and `--file-list` are mutually exclusive) |
| `fastq-stats` | `-i/--input`, `-k/--kmer-length`, `-o/--output`, `-h/--help` (`--file-list` and `--overwrite` are long-only) |
| `lineage-audit` | `-o/--output`, `-h/--help` (`--fastq-stats`, `--database`, `--histogram`, `--expected-reads`, `--expected-bases`, `--overwrite` are long-only; reads `.rkdb`) |
| `profile` | `-i/--input`, `-o/--output-dir`, `-k/--kmer-length` (required), `-p/--ploidy` (required), `-t/--topology`, `-h/--help` (`--threads`, `--lambda`, `--write-low-confidence`, `--strict-bio`, `--hist-format`, `--overwrite` are long-only) |
| `smudgeplot` | `-o/--output-dir`, `-L/--lower-count` (min canonical count, requires `--database`), `-h/--help` |
| `dump` | `-o/--output`, `-f/--format` (`text` default, or `fasta`), `-h/--help` (`--db-format` is long-only) |
| `convert` | `-i/--input`, `-o/--output`, `-h/--help` (`--format-version`, `--compress`, `--compress-blocks`, `--decompress`, `--no-clobber`, `--db-format`, `--output-format` are long-only) |
| `stats` | `-f/--format`, `-o/--output`, `-p/--progress`, `-h/--help` (`--db-format` is long-only) |
| `info` | `-h/--help` (`--format text\|json`, `--json`, `--db-format` are all long-only) |
| `fuzzy-query` | `-m/--mutations`, `-M/--max-variants`, `-b/--batch-size`, `-f/--format`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-h/--help` |
| `fuzzy-query-batch` | `-s/--sequence`, `-b/--batch-size`, `-f/--format`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-h/--help` |
| `filter-reads` | `-d/--database`（别名 `-r`）, `-i/--input`, `-o/--output`, `-k/--kmer-length`, `-C/--canonical`, `-q/--quiet`, `-h/--help`（`--no-canonical`, `--trim`, `--hard-mask`, `--db-min-count`, `--db-max-count`, `--min-kmers`, `--max-kmers`, `--output-format`, `--no-clobber`, `--db-format` 为 long-only） |
| `merge` | `-i/--input`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-t/--threads` (alias `--num-threads`), `-h/--help` |
| `prefix-query` | `-p/--pattern`, `-x/--prefix`, `-f/--format`, `-o/--output`, `-v/--verbose`, `-q/--quiet`, `-L/--min-count`, `-U/--max-count`, `-h/--help` |

### High-collision short options

| Short flag | Meaning varies by command |
|---|---|
| `-L` | `count`/`prefix-query`: `--min-count`; `query`: `--no-load` (deprecated short, stderr warning); `smudgeplot`: `--lower-count` |
| `-t` | `count`/`merge`: `--threads`; `profile`: `--topology` |
| `-p` | `profile`: `--ploidy`; `stats`: `--progress`; `prefix-query`: `--pattern` |
| `-i` | `count`/`merge`/`histogram`/`fastq-stats`/`profile`/`convert`: `--input`; `query`: `--interactive` |
| `-s` | `count`: `--select` (boolean); `query`: `--sequence` |
| `-b` | `query`: `--batch` (file); `fuzzy-query`/`fuzzy-query-batch`: `--batch-size` |
| `-f` | `query`/`prefix-query`/`stats`/`dump`/`fuzzy-*`: `--format` (allowed values differ per command — `query --per-read` allows only `tsv/json/csv`, `dump` allows only `text/fasta`) |

## 8. `query --per-read` and `profile` script notes

- `query --per-read`:
  - Inputs: `-s` (including `-` stdin, compressed or plain FASTA/FASTQ), or a single positional sequence file (when no k-mer argument), or `--file-list` (requires `--per-read`, else `rc=4`). Comma lists are not k-mer lists in `--per-read` sequence paths unless intended as filenames — use `--file-list` for multiple read files.
  - Output: `read_id, total_valid_windows, matched_windows, matched_fraction, mean_count` in `tsv` (with header), `json` (array), or `csv`. `-f plain` returns `rc=2`.
  - Only ACGT-only length-`k` windows are valid (`N` windows skipped); `matched` threshold is `--per-read-min-count` (default `1`); when `total_valid_windows == 0` both `matched_fraction` and `mean_count` are `0.0`.
- Standard `query` supports `-f/--format {tsv,plain,json,csv}` and `--invalid-key-policy {zero,error,skip}` plus `--unique-keys`. JSON output is serialized with `serde_json`. `-s` sequence mode writes `valid_windows=` and `skipped_windows=` diagnostics to stderr and skips `N`-containing windows.
- `profile` exit codes: `0` for `grade` in `{high, medium}`; `6` for `low`/`degenerate`/fit failure (complete report written); `8` when `--write-low-confidence` is given; `3` when `-o` non-empty without `--overwrite` (checked before fitting). Read `report.json["grade"]` and `report.json["schema_version"]` rather than parsing human prose.
