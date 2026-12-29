# Changelog

All notable changes to `rustkmer` are documented in this file.

## Versioning and tag policy

- From `0.6.0` onward, git tags strictly follow `vX.Y.Z` and must equal the Cargo package
  version (`Cargo.toml`) without the leading `v`.
- Legacy tags `v1.0`, `v2.0` and `v2.1` in repository history are **early internal milestone
  labels, not semver releases**; they are never reused or moved.
- Historical note on `0.5.x`: crates.io received manual `0.5.1`/`0.5.2` releases (and crates.io
  shows `0.5.2` as latest `0.5.x`) while in-repo `Cargo.toml` and PyO3 manifests lagged at
  `0.5.0`. `0.6.0` is a fresh semver minor release above `0.5.2` and **unifies all five
  version sources** (root Cargo / crates.io, PyO3 Cargo / `CARGO_PKG_VERSION`, PyPI via
  `dynamic = ["version"]`, Bioconda recipe, and git tag `v0.6.0`) to strict equality.

## [Unreleased]

## [1.0.0] — Milestone M2 正式版（Phase 22 收官）

### Added / Changed — Phase 22d `1.0.0` 版本同步、Zenodo 后置归档、Bioconda 与跨架构方法学报告

- **五源版本正式升级至 `1.0.0`**：根 `Cargo.toml`/`Cargo.lock`、`pyo3/Cargo.toml`（含根 crate 路径依赖版本约束）/`pyo3/Cargo.lock`（PyPI `pyo3/pyproject.toml` 动态版本自动取自 `pyo3/Cargo.toml`）、`packaging/bioconda/meta.yaml`（`version: "1.0.0"`, `rev: v1.0.0`）严格一致，并同步 `CITATION.cff` `version: 1.0.0`；git tag `v1.0.0` 仅在实际打 tag 发布时创建。
- **Zenodo DOI 非阻塞后置校验与补 deposit（A3）**：新增纯标准库 `scripts/ci/zenodo_post_release.py`（`verify` 轮询 Zenodo API 验证 release DOI 与 concept DOI HTTP 200 解析，构建含 SHA-256 清单的方法学/一致性文档快照并在有 `ZENODO_TOKEN` 时自动补传归档；`supplement` 子命令支持独立重试上传）；`release.yml` 新增独立后置 job `zenodo-post-archive`（`needs: [github-release]`、`continue-on-error: true`，失败时自动触发 `supplement` 重试并输出 `::warning::` 告警、上传报告 artifact），**绝不作为发版前阻塞门禁**。
- **发布 workflow 版本解耦修复**：修正 `release.yml` `preflight` 中 `build_pyrustkmer_alias.py --version 0.6.0` 硬编码为动态读取 `Cargo.toml` 版本；修正 `scripts/ci/test_alias_upgrade.py` 基准版本与升级目标版本硬编码（改为从 wheel 文件名解析 `v0` 并构造严格递增的 `v1`/`v2` 升级目标）；更新 GitHub Release notes 模板为 M2 互导与生态特性并去除过时 `0.6.1` 字样。
- **Bioconda `1.0.0` 与自有 conda channel 四平台可装兜底工具（A1）**：Bioconda recipe 同步至 `1.0.0`（上游 PR review 与 GitHub Release tarball 因果后置）；新增纯标准库预编译二进制 conda `.tar.bz2` 打包与本地 `repodata.json`/`noarch` 索引生成器 `scripts/ci/build_conda_binary_package.py` 与干净环境离线 `micromamba install` 功能对拍实测脚本 `scripts/ci/test_conda_channel_install.py`（Linux 断网 `--network none` 干净 `ubuntu:24.04` 容器实测）。
- **A4 跨架构与双内存模式基准报告、多物种一致性方法与报告（A3/A4）**：新增 `scripts/bench/p22_a4_modes_bench.py`（确定性种子输入、原生架构、ABBA、JF/KMC/meryl/FastK 与 RK 内存充足/`--memory` 多预算臂、`count_pass` 准入门）与 `scripts/bench/p22_species_consistency.py`（同一份 JF 直方图与官方 hetmers 覆盖对喂 pin 死 digest 的官方 GenomeScope 2.0 / Smudgeplot 容器与 RK `profile`/`smudgeplot`，预注册一致性分级并公布一致与分歧案例）；`render_report.py` 与 `docs/benchmark-report.md` 新增 x86_64 与 aarch64 分开列表、内存充足与 `--memory` 双模式并列及适用场景说明；新增 `docs/methodology-and-benchmarks.md` 与 `docs/species-consistency-report.md`。
- **CI 跨平台栈溢出修复**：在 `.cargo/config.toml` 对 MSVC 目标配置 `/STACK:33554432` 主线程栈保留，修复 Windows 1 MiB 默认栈下深层 `algebra` CLI 表达式栈溢出（不增加常驻线程，保持线程数门禁不变）。

### Added / Fixed — Phase 22c 迁移文档契约（A2 逐参数测试断言）与仓库内 Nextflow / Snakemake 生态工作流（A4）

- **迁移文档与 CLI 契约修正并逐行绑定 CLI 测试（A2）**：修正 `docs/migration-from-jellyfish.md` 与 `docs/cli-contract.md` 中与实际 CLI 不符的过时表述（例如：`count --memory` 已支持严格预算外存计数且自动选择外存执行器、最小预算 4 MiB；`count -s` 是布尔 `--select` 而非 JF 槽数 `-s`，`-s 10G` 在 RK 报 `rc=2`；各子命令覆盖/`--no-clobber`/`--overwrite` 支持矩阵的精确差异——`histogram` 无 `--overwrite` 默认 `rc=3` 而 `count`/`query`/`convert` 默认覆盖且 `convert` 独有 `--no-clobber`；`profile` 的 `-k` 与 `-p` 均为必填；`info`/`convert`/`histogram` 的参数形式），并补齐 `.jf` 双向互导与 KMC 读取转换（`--db-format` 输入格式 vs `--output-format` 输出格式、6 个支持 `--db-format` 的子命令清单与 KMC 写出替代路径）、magic 优先嗅探与 zstd 多帧支持、`@list`/`--file-list`/逗号/stdin `-` 精确解析规则与 v3 字节一致条件、`query --per-read` 列契约、`dump --format fasta` 非无损说明。
- **A2 逐参数 CLI 测试**：新增 `tests/migration_table_contract_tests.rs`（14 个测试，离线跨平台），迁移文档每个参数差异表行均映射到对应测试函数（§12 提供完整映射表），断言真实二进制退出码、stderr/stdout、键值与字节级一致性。
- **仓库内 Nextflow 模块与测试流水线（A4）**：新增 `modules/local/` 下 3 个 nf-core 风格本地 DSL2 模块（`rustkmer_count`、`rustkmer_histogram`、`rustkmer_query_per_read`，含 `meta.yml`、`versions.yml` 输出、`ext.rustkmer_bin` 覆盖、兼容 Nextflow 26 严格语法）及可直接运行的 `examples/nextflow/main.nf` 测试流水线与 `nextflow.config`、README。
- **Snakemake / Nextflow 端到端实测**：现有 `examples/snakemake/Snakefile` 在 Snakemake 9.27.2 实跑通过，新 Nextflow 流水线在 Nextflow 26.10.9（JDK 17）实跑通过；新增 `scripts/bench/tests/test_p22_workflow_wrappers.py`（纯标准库静态契约在任何 CI 环境运行，端到端与 Python 独立 canonical `Counter` 直方图对拍在本地工具可用时实跑，负控验证非法 `k` 配置拦截与 `lineage-audit` 异源样本错配 `rc=4`）。

### Added — Phase 22b 输入 magic/zstd 扩展、列表与 stdin 输入、`query --per-read` 与 FASTA 导出

- **纯 Rust zstd 多帧解码与 magic 优先嗅探**：新增维护活跃的纯 Rust `ruzstd = "0.9.1"`（`KillingSpark/zstd-rs`，MIT；非 dev 依赖仅纯 Rust `twox-hash`，零 C 依赖）与自研多帧包装器 `ZstdMultiFrameReader`（`src/io/zstd.rs`），支持拼接多帧、Skippable frame 跳过，限制最大窗口 64 MiB 防解压内存炸弹，对尾部垃圾、截断和坏 magic 明确报错。`DefaultCompressedFileReader`/`SequenceStream` 对 gzip/bz2/xz/zstd 全部按 magic 字节优先嗅探（覆盖伪装成 `.fq`/`.fa`/`.gz`/`.zst` 扩展名的文件），`count` 的序列格式判定改为解压后按内容首行首字节（`>`/`@`）嗅探，不再按扩展名强制拒绝；明文并行快速路径排除全部压缩 magic（含 zstd 与 skippable frame）。`.zst` 压缩写出不在 1.0 提供。
- **统一输入列表与 stdin `-`**：新增 `src/io/input_specs.rs`，统一支持 `@list.txt` 与显式 `--file-list`（支持 `#` 注释与空行，list 内相对路径相对于 list 文件所在目录解析，list 内条目为字面值）、逗号分隔 `-i`（若整体指向已存在字面文件则优先不拆，兼容含逗号文件名）和 stdin `-`（全局至多一次，重复报 `rc=2`）。stdin 原始字节流式写入 RAII 临时普通文件后复用全部计数路径，其 `.rkdb` v3 `input_digests`（仅 `size`+`sha256`）与直接读该原始文件逐字节一致。接入 `count`（含 `countengine`、`bucket`/`--memory` 外存与 `compact`）、`histogram -i`、`fastq-stats -i`。
- **`query --per-read` 与 `dump --format fasta`**：
  - `query --per-read` 支持 `-s`（含 `-` stdin）、单个位置序列文件或 `--file-list`，输出 `read_id, total_valid_windows, matched_windows, matched_fraction, mean_count`（支持 `tsv`（带表头）/`json`/`csv`，`-f plain` 明确报 `rc=2`）；`--per-read-min-count` 指定命中阈值（默认 1）。有效窗口严格为全 A/C/G/T（大小写不敏感），含 `N` 或长度 `<k` 的窗口跳过，`total_valid_windows == 0` 时 `matched_fraction` 与 `mean_count` 均为 `0.0`。
  - `dump --format fasta` 导出 Jellyfish `dump` 默认兼容格式（`>count` 换行 `sequence`），help 明确写明其为序列级导出、对 `count` 计数回读**非无损**（无损往返请用 `convert`）。
- **测试与门禁**：离线 fixtures `tests/fixtures/input_formats/`（Python 3.14 标准库 `compression.zstd` 等生成多成员/多帧/skippable/伪装扩展名样本）与 `tests/input_extensions_tests.rs` 全部离线可跑；正式门禁脚本 `scripts/bench/p22_input_gates.py` 用独立 Python 暴力 `Counter`/逐 read 计算对拍全过。

### Added — Phase 22a `.jf`/KMC 互导与 `--db-format auto` 直接读取

- **纯 Rust clean-room `.jf` 读写与 KMC 读取**：`src/database/jf_format.rs` 支持 Jellyfish `binary/sorted` 读取（任意合法 `1..=8` 字节计数宽、`k ∈ 1..=64`）与写出（按 `(matrix1.times(key) & (size-1), key)` 排序写记录，保证 `jellyfish dump`/`histo`/`query` 三者全部精确）；`src/database/kmc_format.rs` 支持 KMC `.kmc_pre/.kmc_suf`（`kmc_version` `0x200` 与 KMC1 `0` 排序格式，支持传前缀、`.kmc_pre` 或 `.kmc_suf` 路径，遵循 header `min_count`/`max_count` 语义），格式规范冻结于 `docs/implementation/phase-22-interop-release-plan.md`。
- **`--db-format` 与命令接入**：`query`、`histogram`、`stats`、`dump`、`info`、`convert` 新增 `--db-format auto|rkdb|jf|kmc`（默认 `auto` 按 magic/header 内容嗅探 `.jf` 与 KMC）；`convert` 新增 `--output-format auto|rkdb|jf`（支持输出路径 `.jf` 后缀自动识别），支持 `rkdb ↔ jf`、`.kmc → .rkdb/.jf`；`DatabaseReader`、`UnifiedQueryReader`、`algebra` 同步支持 `.jf`/KMC 叶输入。损坏/截断/畸形输入零 panic、非零退出且不留半成品文件。
- **验证**：离线 fixtures 由真实 Jellyfish 2.3.1 与 KMC 3.2.4 生成并交叉核对真值（CI 无外部二进制依赖可跑）；`tests/interop_jf_kmc_tests.rs` 6 项全绿（含跨工具同 reads 计数 100% 一致与畸形保护）；正式 G13 门禁脚本 `scripts/bench/p22_interop_gates.py` 在干净提交上实测全过（k=21/31 canonical/`-b` 及 `-ci5`，`jellyfish dump/histo/query` 与 `kmc_tools dump` 全 100% 一致），归档 `scripts/bench/baselines/p22_interop_g13.json`。

### Added — Phase 21d 标签位集模式、大输入多核区间并行归并与 G10 性能门禁

- **标签位集模式（SPEC §11.1–§11.6 编码前先冻结，再实现）**：
  - 前置冻结提交在任何 Rust 标签实现之前落盘 `docs/algebra-semantics-spec.md` §11 标签专章、`scripts/bench/p21d_label_golden.py`（Python 位运算参考求值器 `eval_label_ast` 与独立 `set` 集合暴力 oracle，覆盖 500 个 2–25 输入随机 AST 对拍与 303 个 21a 案例零漂移交叉验证）和 `tests/fixtures/algebra/p21d_label_golden.json`（130 个确定性案例，含 `N=63/64/65/.../256` 位宽与未用高位清零边界、深度与元数/错误优先级边界）；`--check` 为纯标准库字节级复现，CI 无需 meryl 即可自动校验。
  - 新增 `LabelOp`（`label-and`/`label-or`/`label-xor`/`label-not`/`popcount`）与 `LabelBits`（四个 `u64` 字共 256 位，LSB-first 小端字节编码）；`label-*` 默认 `.rkdb` count 列写标签 popcount，`popcount(K, ...)` 为保留原数值 count 的过滤（`K=0` 全保留，`K=N` 全样本核心，`K>N` 输出空库）；`--labels` 显式将 `.rkdb` count 改写为标签 popcount；`--labels-out <tsv>` 原子导出完整标签 bitset（含根样本表头注释）。
  - CLI 接入：`algebra` 支持全部标签算子与 `--labels`/`--labels-out`（函数式及 `|` 管道语法），`merge` 支持 `--labels`/`--labels-out`，`filter` 支持 `popcount(K)`；`merge --op popcount|label-*` 明确返回 `rc=2`。根样本表按前序首见规范化路径去重（标签模式下 `1 ≤ N_root ≤ 256`，阶段 1 静态校验 `rc=2`）。
  - 测试：`tests/algebra_label_golden_tests.rs` 对全部 130 个标签 golden 在内存 loader、真实 `.rkdb` v2/v3 落盘回读和 `--labels-out` TSV 三路 100% 精确对拍，另含 800 个随机嵌套标签 AST 对独立 Rust `BTreeSet` 集合 oracle 差分、`ulimit -n 64` 下 200 样本标签合并、内联 `count(...)` 标签叶等价性测试。
- **大规模非标签文件合并多核区间并行执行器**（`src/algebra/exec.rs`）：
  - 对总记录数 `≥4,000,000`、全部为有序 mmap v2/v3 数据库叶且无内联叶的非标签表达式（默认 `merge`、`merge --op`、`algebra`），按不相交 key 区间切分到全局 rayon 池并行运行 k 路归并，配合有界单批次预取流水线严格按区间升序输出给原有原子 v2/v3 写出器；保持键值、落盘结果确定性与首个按 key 升序错误位置与单线程完全一致，Drop 时安全回收后台协调线程。
  - 小叶数或内存输入、小文件与标签通道仍走原单线程流式路径（全部既有 golden/随机测试 100% 不变通过）；新增 `tests/algebra_parallel_merge_tests.rs` 在 >4M mmap 记录上验证并行结果与顺序参考逐对一致、重复运行文件字节相同及溢出原子保护。10 库合并 RK 墙钟从约 `12s` 降至约 `1.67s`。
- **G10 正式性能与功能门禁全部通过**（`scripts/bench/p21_algebra_gates.py`，归档 `scripts/bench/baselines/p21_algebra_g10.json`，`docs/benchmark-report.md` 新增 `## 7. Phase 21` 机械渲染段）：
  - 数据：50 个 Benchmark A 规模库（每库 `2,000,000` 条 `100 bp` reads、`k=31` canonical，由同一 40 Mb 参考序列派生 150 万共享核心 + 50 万私有 reads；实测每库 distinct 约 `3878–3880 万`，与 Benchmark A 参考 `36,832,270` 同规模，50 库 meryl 与 RKDB distinct 逐库精确相等）；全部库用各工具原生默认计数 CLI 预建。
  - 计时：n=6/臂 ABBA（`blocks=3` × `R M M R`）+ 1 次 warm-up；两臂统一用 `/usr/bin/time -v` 测 wall 与峰值 RSS；meryl 使用原生默认 `meryl print <op>`（默认 20 线程，不加任何不利参数；该 aarch64 构建非 `count` 算子 `output` 落盘触发 `stuffedBits width<65` 断言，故采用其原生文本 `print` 输出，精确 `argv` 入档）。
  - 结果（wall 中位比门限 `≤0.7`、峰值 RSS 中位比门限 `≤0.5`）：
    - 10 库：`sum` wall 比 `0.0209`（RSS 比 `0.3706`）、`intersect` `0.0225`（`0.3658`）、`difference` `0.4976`（`0.3181`）；
    - 50 库：`sum` wall 比 `0.1075`（RSS 比 `0.3238`）、`intersect` `0.1156`（`0.3253`）、`difference` `0.5916`（`0.3169`）；
    - 全部 6 个单元 `pass=True`：每个单元 warm 输出经外部排序流式 merge-join 与 meryl 输出归一化后**全量逐键 100% 精确一致**（其中 `50:difference` 差集本身为 0 键，与 meryl 0 键完全一致，已在基线如实记录），且全部计时运行输出 SHA-256 完全一致；
    - 免中间文件复合 AST vs 4 步分步落盘：键值 100% 相同，wall 中位 `1.705s` vs `5.245s`（快 `3.08×`）；
    - 50 库 `popcount(40, sum(...))` 标签抽验：`37,107,526` 个匹配核心键中抽样 200 键在全部 50 个输入库逐位 `query` 核验，标签 bit 与计数 0 误差。
  - 新增 `docs/user-guide/set-algebra.md` 用户指南并纳入站点导航。

### Changed — Phase 21c default `merge` convergence and meryl/JF full differential gate

- **默认 `merge` 收敛到统一流式执行器**：不带 `--op` 的默认 `merge`（包括 `--merge-mode auto|memory|streaming`）统一路由到 `src/algebra` 流式 k 路 `Op::Sum` 执行器，与 `merge --op sum` 合并数学（键集合与精确 `u64` count）完全一致；删除 CLI 层 `execute_merge_u64_path` 中的 `BTreeMap` 全量物化重复合并数学（约 120 行）。
- **兼容契约保持**：
  - 默认 `merge` 不带 `--format-version` 时仍写 v2（与 Phase 20 CLI 默认和审计 `gate_bin_v2` 钉版契约一致），`--format-version 3` 写精确 `u64`（`5e9` 等 `>u32` 计数无损）；v2 输出超 `u32::MAX` 仍原子报 `rc=5 OVERFLOW`。
  - 默认 `merge` 的 v2 输出与 Phase 20 前参考合并结果**逐字节相等**（`tests/merge_unified_default_tests.rs` 实测断言）；混 canonical/k 拒绝、恢复建议文本、`--check-compatibility`、`--max-memory` 合法性校验全部保留。
  - 显式 `--use-prefix-cache` 在全 v2 输入 + v2 输出时保留历史“混合 canonical 自动 canonicalize 求和”分支（不可修改的上游审计契约 `POS_MERGE_MC_PREFIX_CACHE_EXACT` 强制要求）；在 v3 输入或 v3 输出时也走统一执行器（要求 canonical 一致）。
  - 库级 `RKDatabase::merge_databases*`（`MergeConfig` 准入控制与路由选择）保留给 PyO3 `PyDatabase.merge` 及库级调用方（被 `MERGE-04` 绑定契约测试和 40 个库级集成测试显式锁定，属活跃 API 而非死代码）。
- **真实 meryl 1.4.2 + Jellyfish 全量对拍门禁**（新增 `scripts/bench/p21c_meryl_jf_merge_gate.py` 与 stdlib unittest）：
  - 默认 `merge` 在三种 `--merge-mode` × v2/v3 格式下与 meryl `union-sum` 逐键一致（30 项）；
  - 全部 21 个 meryl 共享算子的 `merge --op`（72 项）、`filter` CLI（36 项）与嵌套 `algebra` 组合（24 项）与 meryl `print` 100% 一致；
  - **三方一致（rustkmer == meryl == Jellyfish）**：实测锁定 JF `merge` 默认 = sum、`merge --min`（`-m`）= `intersect-min`（交集内取 min）、`merge --max`（`-M`）= `union-max`（并集内忽略缺失取 max），三方逐项匹配（9 项）；
  - JF `merge -L/-U` 阈值后过滤与 `algebra` 管道过滤一致；JF `merge -j` 与 `similarity(jaccard/weighted-jaccard)` 误差 `≤1e-5`；FASTQ → 各自 `count` → 各自 `merge` 端到端结果 100% 一致。本地实测 **184 项比较全部一致**。

### Added — Phase 21b set-algebra AST, streaming k-way engine and CLI (`merge --op` / `algebra` / `filter`)

- **`src/algebra/`（纯 Rust，无新 crate，不改任何 `Cargo.lock`）**：实现 `rustkmer-algebra-semantics-v1` 冻结规范。
  - `expr.rs`：`Expr` / `NaryOp`（11 个 + `union-sum` 别名）/ `UnaryOp`（12 个）/ `SimilarityMetric`，严格 JSON AST 双向编码（与 golden Schema 同构，拒绝多余键、布尔/浮点/负数 `param` 等，`rc=2`）、预序静态校验器（深度 ≤128、N 元 `1..=256`、除数非零、`clamp_min` 仅限 `subtract`/`decrease`），以及支持函数式调用、单引号纯字面量/双引号转义路径（跨平台含 Windows 反斜杠路径）与 `|` 管道糖（左插首参数）的文本解析器与 `filter` 单输入解析器。
  - `kernel.rs`：23 个集合/比较/算术纯函数内核（精确 `u64` checked 算术，溢出 `rc=5`；结果 `0` 丢键；`subtract`/`decrease` 可选 `--clamp-min` 截 1；`divide-round` 非溢出半进位）与精确约分 `u128` 有理数 `similarity`。
  - `exec.rs`：基于 `BinaryHeap` 的流式 k 路归并游标树；v2/v3 叶使用只读 `mmap` 映射后立即关闭文件句柄（**每叶驻留 0 个打开的文件描述符**，实测在 `ulimit -n 64` 下合并 256 个输入 `.rkdb` 正常完成），无序 v2/文本叶回退到内存有序去重缓冲；内联 `count(path)` 叶走 `CountEngine` 在内存规整并按规范化路径缓存（不落中间 `.rkdb`）；严格 Stage 1 静态 → Stage 2 叶兼容 → Stage 3 流式求值三阶段错误优先级，通过 `AtomicFileWriter` 原子提交（v2 超 `u32::MAX` 或 `total_observations` 溢出 `rc=5` 且无半截文件、既有目标字节不变）。
- **CLI 入口**（21b 不改默认 `merge` 路由，默认 `merge` 留待 21c 收敛）：
  - `rustkmer merge --op <op> -i ... -o out.rkdb [--param X] [--clamp-min] [--format-version 2|3] [--no-clobber]`。
  - `rustkmer algebra '<expr>' -o out.rkdb [-k K] [-C|--no-canonical]`（支持内联 `count(path)` 与根节点 `similarity(...)` 统计文本 / `--json` 报告）。
  - `rustkmer filter '<expr>' -i in.rkdb -o out.rkdb`。
- **测试门禁**：
  - 全部 327 个 21a golden 算子案例（271 meryl + 32 SPEC-only）与 24 个 `similarity` golden 对生产引擎逐键对拍（`tests/algebra_spec_contract_tests.rs`）。
  - `tests/algebra_random_ast_tests.rs`：1,500 个随机嵌套 AST 在真实 v2/v3 `.rkdb` 输入上对拍独立 `BTreeMap` oracle（含错误注入、文本 roundtrip、v2/v3 宽度与原子文件保护）。
  - `scripts/bench/p21b_random_ast_oracle.py`：Python 参考求值器对真实 CLI 二进制的随机 AST 差分门禁（默认 1,200 个 AST，本地实测 1,200/1,200 全过，覆盖三个 CLI 入口、v2/v3 混读与退出码），附 `scripts/bench/tests/test_p21b_random_ast_oracle.py` stdlib unittest。

### Phase 21a: meryl 1.4.2 operator golden and algebra semantics SPEC freeze (2026-12-28)

- Added normative `docs/algebra-semantics-spec.md` (`rustkmer-algebra-semantics-v1`, frozen for Phase 21b–21d) covering all 23 count-producing operators (`sum` with `union-sum` alias plus 10 other set semantics, 6 comparison filters, 6 arithmetic operators), `--clamp-min` (`subtract`/`decrease`), 4 `similarity` metrics with exact rational values, input `k`/canonical compatibility, exit-code taxonomy (`2 USAGE_ERROR`, `3 OUTPUT_EXISTS`, `4 INPUT_INVALID`, `5 OVERFLOW`), atomic no-partial-output guarantees, AST JSON schema, CLI grammar (max depth 128, N-ary arity `1..=256`), and deterministic 3-stage error precedence.
- Added reproducible generator/verifier `scripts/bench/p21a_meryl_golden.py` and committed `tests/fixtures/algebra/p21a_meryl_golden.json` generated from real meryl 1.4.2 (`meryl-1.4.2-h59c66c8_0`, `--version` = `meryl 1.4.2`) and cross-checked with Jellyfish `merge -j`: **271 meryl-executed cases** (262 agreeing with SPEC, 9 explicitly registered controlled divergences), **32 SPEC-only exact-`u64` / overflow / arity / depth cases**, and **24 similarity cases**.
- Locked every master plan `*` ambiguity against meryl 1.4.2 binary evidence (documented in SPEC §4.4): `symmetric-difference` keeps keys present in **exactly one** input with their original count (non-parity even for 3-of-3 inputs); `union-min` ignores missing inputs rather than treating them as `0`; `subtract` and `decrease` drop keys when result `<= 0` (`decrease(0)` is identity); `divide` floors and drops `count < X`; `divide-round` rounds half-up and maps `count < X` to `1`; comparison operators preserve original counts.
- Documented meryl 1.4.2 operational/semantic boundaries in SPEC §6 and §6.3: `u32` modular wrap (including wrap-to-zero dropping keys), `X=0` returning `rc=0` empty output, canonical/`count-forward` mixing allowed, non-count `output` DB writer `stuffedBits` width assertion failure on this build (golden uses `count` DBs + text `print` exclusively), `print` binding and per-bucket `prefix.00..63` files, and multi-input meryl memory/time scaling (~1 GB RSS per input for N=10 merges).
- Added CI-portable tests requiring no meryl installation (`tests/algebra_meryl_golden_tests.rs` with an independent Rust SPEC evaluator, and `scripts/bench/tests/test_p21a_meryl_golden.py` stdlib unittest); live meryl `--check` byte-for-byte regeneration verified locally.

### Unified Phase 20 exit-baseline re-verification on a single clean commit (2026-12-28)

- All 10 sections of `scripts/bench/p20_exit_gates.py` were re-run end-to-end on one clean checkout of `dev` (`worktree_head = 6792c8ab73201041e4bbad9eb2ab269f5271a609`) using one fixed release binary (`rk_binary_sha256 = ee8b01a439f818c304e3fbab3fba21541f50fb1dc2948b2dc9316a7233a6eb65`, isolated from later Cargo relinking during `u64`'s inner `run_gate.py` invocation). Every section's official hard-gate verdict passes (`all_pass=True` on 9 sections; `hard_gate_pass=True` on `g3-g4`), and `scripts/bench/baselines/benchmark_p20_exit.json` plus mechanically rendered `docs/benchmark-report.md` now reflect that single self-consistent run set.
- On this unified run, G7 4 GiB (`n=6`, full `count_pass` oracles) achieved RK wall median **`2.9629 s`** vs KMC `-m4 -sm` **`3.0778 s`** (`rk_over_kmc_wall_median = 0.9627`, passing both `hard_gate_pass` `<=1.05x` and `challenge_pass` `<=1.0x`), with `count_pass_by_arm` all True and `oom_kill=0`; G7 2 GiB ratio was `2.1567` (RK `7.5762 s` vs KMC `3.5128 s`, `count_pass=True` on both arms; G7's `all_pass` rule `any_budget_hard_floor_le_1_05x_kmc` passes via 4 GiB).
- `hard_gate_summary` has **13 of 14** flags `true`: the single non-true flag is the non-hard `stretch` observation `memory_plenty_v3_maxrss_le_1_0x_jf_stretch` (G3/G4 `maxrss_median` ratio `1.0492` vs Jellyfish `jf_320M`, inside the `<=1.05x` hard gate so `g3-g4 hard_gate_pass = True`, while stretch `<=1.0x` is `False`). All other 13 flags (`byte_identity_29_configs`, all cgroup budget/skew/1B gates, G3 wall `<=1.0x` (`0.7305`), G4 RSS `<=1.05x`, G7, all G8 size/compression gates, G9 point query, `u64`, and G5 `.fq.gz` `<=1.05x`) are `true`.

### External slab sub-run packing and Pass 1 block-pool sizing fix (2026-12-27)

- **Fix pathological slab external execution on 2 GiB budgets with high `-t`** (caught during full Phase 20 baseline re-verification on Benchmark B): on `dev@6a03892`, `--engine bucket --memory 2GiB -t 64` on Benchmark B stalled for >15 minutes per run with ~58 GB physical disk writes and >27 million read/write syscalls. Two compounding causes were fixed at the root in `src/count/external_memory.rs`:
  - Pass 1 capped each worker's fixed block pool to `max_total_blocks / num_slots` while opening `g_coarse = 256` half-open bin cursors per worker. At `-t 64`, `max_worker_blocks` (~211) was smaller than the number of half-open cursors (256), causing repeated whole-slab spill oscillation of mostly-empty blocks and tens of thousands of tiny `DiskExtent`s. Pass 1 worker count and `pool1` size are now capped at `min(threads, 16)` (keeping total block memory budget unchanged while keeping per-worker block pools ~4× the open-bin cursor count), and Pass 2 worker count is capped at 16.
  - Oversized coarse-bin fallback (`process_slab_coarse_bin` on slab and the corresponding branch in `run_binned_fused_v2`) previously wrote one sub-run file per small `mem_block` (up to ~64 fragments per bin), combined with a `subrun_fan_in` formula that collapsed to `2` and triggered 6-round binary merge trees of intermediate files. Sub-runs are now packed via shared `write_packed_sub_runs` (filling `chunk_target_keys` in a reused scratch buffer before sorting and writing, so at most `ceil(total_raw_keys / chunk_target_keys)` packed runs are produced), and `safe_subrun_fan_in` statically bounds simultaneously open merge cursors across all Pass 2 tasks to `< 140` (well below macOS `RLIMIT_NOFILE = 256`).
- Verified locally: on Benchmark B in cgroup `memory.max = 2 GiB`, `--engine bucket --memory 2GiB` wall drops from `>15 min` (incomplete) to **`8.68 s` at `-t 64`** (`t=1/4/20` = `23.3 / 12.5 / 8.86 s`), with byte-identical golden SHA-256 `ecc39f6964ae...` across thread counts, `max_anon ≈ 1.69 GiB`, `max_leaf_keys = 32,768`, and zero sub-run fragment churn. 4 GiB fused G7 quick check ratio vs KMC is `0.8506`. `ulimit -n 256` contract suites (`rkdb_v3_memory_contract_tests` 8/8, `external_bucket_v3_tests` 3/3), full `cargo test --locked` (all 70 suites ok), dual-target clippy `-D warnings`, fmt, and `check_zero_c.py` all pass.
- **Slab `estimated_peak_bytes` full-run sampling**: slab previously computed `estimated_peak_bytes` from Pass 1 `RssAnon` samples only (before Pass 2 sorting/dedup/encoding), so on the 12M-key 90%-prefix-skew `96MiB` cgroup gate the estimate fell back to the `0.805×budget` floor (`77.28 MiB`) while Pass 2 peak `anon` was `92.97 MiB` (`16.9%` relative error, failing `est_within_10pct_of_anon` despite all correctness/oracle gates passing). Slab now accumulates process `RssAnon` maxima across Pass 1, Pass 2 (per coarse-bin task and wave write), and Pass 3, and applies the `spill > 0 ⟺ estimated_peak_bytes > 0.8 × budget` mapping once at the end; Pass 2 wave buffer pool sizing is tightened to `num_p2_workers.clamp(4, 16)` × 1 MiB initial capacity without changing output bytes. On `96MiB` skew runs, `est` vs `max_anon` relative error drops to **0.12%–1.2%** with all cgroup checks passing.
- **Process-wide 5 ms `RssAnon` sampler for `estimated_peak_bytes`** (`PeakAnonSampler` wrapping `run_external_budget_count`): baseline rerun of `cgroup-1b` (1.05B distinct keys) also showed the fused executor's sparse writer-side samples missing the Pass 2 peak (`est = 3.40 GiB` vs `max_anon ≈ 3.95 GiB`, >10% error, while all oracle and budget checks passed). A lightweight background sampler now records the process-wide maximum `RssAnon` every 5 ms across the entire call (including retries/fallbacks) and `estimated_peak_bytes` is derived from that single peak under the same `spill > 0 ⟺ estimated_peak_bytes > 0.8 × budget` rule. On the 1.05B-key `4GiB` arm, `est` is `3.9438 GiB` vs `max_anon` `3.9574 GiB` (relative error **0.34%**, all 7 cgroup checks `True`).

### Phase 20 wrap-up documentation and report sync (2026-12-27)

- `scripts/bench/render_report.py` now renders Phase 20 exit gate results from `scripts/bench/baselines/benchmark_p20_exit.json` into `docs/benchmark-report.md` (`## 6. Phase 20 退出硬门禁`: all-section gate summary, G7 per-budget wall ratios vs KMC `-sm`, G8 per-k B/key and compressed archive summary, G3/G4/G5/G9 ratios), keeping the `benchmark report JSON sync gate` enforced by CI.
- Updated `docs/rkdb-v3-spec.md` status header (frozen on-disk format across Phase 20a–20d and exit hard-gate hardening) and §8 20c summary to reference the delivered two-path external executor in §10.3–§10.4, and added Phase 21 set-algebra planning notes (`docs/implementation/phase-21-set-algebra-plan.md`, excluded from published site).

### Thread-pool sizing: run S1/S2 parsing and post-count pools on the global rayon pool (2026-12-27)

- **Fix macOS `pool_size_matches_requested_threads` (`observed=13` vs expected `9`)**: Phase 19's S1/S2 plain-FASTQ pipelines (`run_s1_on_ranges` / `run_s2_on_ranges`) spawned their own `std::thread::scope` OS parser threads while the CLI's `N`-thread global rayon pool sat idle, so during counting `main (1) + N rayon + N engine workers + N S1/S2 parsers` (`3N + 1 = 13` at N=4) OS threads coexisted. Linux `/proc` sampling only passed by catching a transient pre-spawn window; macOS `sample` (1-second window) reliably observed the extra parser threads.
- S1/S2 parser tasks now run on the **existing global rayon pool** via `rayon::scope` with per-slot `OnceLock` result collection (same atomic chunk-pull work distribution, local buffers, backpressure, ordering, and byte-identical outputs), and post-count `normalize_dense_tables` and `sorted_write` (`write_runs_sorted_v2` / `write_sorted_dense_v2` / `write_sorted_dense_v3`, removing `sort_pool_run`) likewise execute bounded group tasks on the global rayon pool instead of constructing private `ThreadPoolBuilder` pools. The live OS thread count stays `2` at `N=1` and `2N + 1` at `N>1` (and never creates additional OS threads even after engine workers join). Locally verified on Linux with full-process (non-terminated) observation: unique OS thread IDs ever spawned across an entire process run equal `2 / 9 / 33` for `N = 1 / 4 / 16` for both S1 and S2 (default v2 output). Benchmark B (`k=31`, `--threads 20`) wall median is unchanged (`6.403 s` vs baseline `6.430 s`, ratio `0.996`) with byte-identical `.rkdb` SHA-256, and `scripts/bench/thread_scaling.py` passes GREEN (`speedup_t4 = 3.15`, `speedup_t16 = 7.08` vs `min_speedup = 1.3`).
- **Bounded-fan-in sub-run merge passthrough lifecycle fix**: in `dedup_sub_runs_into_sink`, single-run groups (`group.len() == 1`) passed into the next round were previously deleted alongside merged inputs at the end of each merge round, causing `open sub-run cursor failed (os error 2)` on multi-round merges with a partial trailing group (caught by `high_count_u64_external_sum_across_spill_flushes` in local full-suite testing). Only inputs of merged groups (`group.len() > 1`) are now removed, immediately after their merged output file is flushed and closed.

### G7/G8 hard-gate completion: fused large-budget external v3 path and small-k `prefix_bits` (2026-12-27)

- **Small-k v3 `prefix_bits` formula**: `prefix_bits_for_k(k)` is now `min(2*k, 14, max(k, 2))` (`k=8` uses `p = 8` instead of `14`), avoiding a 16,384-entry directory table for the 32,896 possible canonical 8-mers; `k=1` (`p=2`), `k=2` (`p=2`), and `k>=14` (`p=14`) values are unchanged. Formal `p20_exit_gates.py` G8 on Benchmark B (`k` in `{8,16,21,31,51,64}`) passes all gates: v3 `codec=none` `B/key` is `5.045 / 5.3097 / 7.191 / 9.1113 / 14.0652 / 17.0536` vs best valid Jellyfish `6.0146 / 8.0 / 10.0 / 12.0 / 17.0 / 20.0` (`k=8` down from `30.25`), `k=31` is `9.1113 B/key` and `2,385,909,761` bytes (`<= 9.5` and `<= 2.50 GB`), gzip archive is smaller (`6.0268 B/key`, `0.6615x`), `query`/`dump`/`stats` on archive exit `rc=4` with decompress hint, and decompress SHA-256 is byte-identical (`ecc39f6964ae...`).
- **Fused large-budget external v3 executor (`--engine bucket --memory >= 3GiB`)**: for `format_version = 3` file outputs with budget `>= 3 GiB`, `run_binned_fused_v2` extracts canonical k-mers directly into per-worker coarse-bin `Vec` buffers (`p_coarse = min(p, 8)`), with zero-copy strict 4-line plain FASTQ parsing (non-plain or non-strict inputs automatically retry with `SequenceStream`; sampled `RssAnon` above `94.5%` of budget falls back to the slab executor). When sampled `RssAnon` exceeds `0.8 * budget`, the heaviest worker bins spill to temporary overflow files (~`378 MB` at 4 GiB on Benchmark B) so `spill_bytes > 0` and peak cgroup `anon` stays below `memory.max`. Pass 2 runs a fixed pool of persistent per-worker scratch states over strided coarse-bin assignments (no repeated buffer free/alloc churn), encodes 512-key `bid`-bounded blocks with `BinDedupSink` (byte-identical to `V3Writer`), and streams coarse-bin results over a bounded channel to a reordering coordinator plus a single sequential `write_all` stream writer, then writes the `RKIX` directory, header, and Meta TLV via `write_v3_index_header_meta` (input SHA-256 hashing overlaps execution and joins before final header write). In the unified `p20_exit_gates.py` baseline run (`--blocks 3`, `n=6` measured per arm per budget, full `dump`/`query`/`kmc_tools` count_pass oracles) on Benchmark B (`k=31`, 1.4 GB FASTQ, ~261.86M distinct canonical k-mers), the **4 GiB** budget arm achieves RK wall median **`2.9629 s` vs KMC `-m4 -sm` `3.0778 s`** (median ratio **`0.9627`**, passing `G7 all_pass = True`, both the `<= 1.05x` hard floor (`hard_gate_pass = true`) and the `<= 1.0x` challenge target (`challenge_pass = true`)). Both budgets have `count_pass` `True` on both arms, `oom_kill = 0`, `max_anon <= budget`, `spill_bytes > 0`, and a single identical output SHA-256 (`ecc39f6964ae1f952c4d284366f84a238076598f301a7b394b7f93cabb59a769`) matching the in-memory golden.
- **Input SHA-256 helper**: `sha256_and_size_of_files` reads directly from `File` into a 4 MiB buffer (removing double `BufReader` + buffer copying on large FASTQ inputs); external v3 headers also use deferred input digest placeholders so Pass 1/2 never stall waiting for input hashing.
- **Bounded-fd sub-run merge and v3 test writer alignment**: external oversized-bin sub-run merging now uses bounded-fan-in multi-pass k-way merge (`fan_in` capped so simultaneously open sub-run cursors stay far below macOS's default `RLIMIT_NOFILE = 256`), eliminating `EMFILE` (`Too many open files`) on macOS extreme-skew small-budget runs (verified locally under `ulimit -n 256`); clean-room Python v3 test writer `prefix_bits` in `pyo3/tests/test_v3_database_reader.py` updated to the spec formula `min(2*k, 14, max(k, 2))`.

### Phase 20 exit hard-gate hardening & supplementary benchmarks (2026-12-27)

- **Streaming memory-plenty v3 writer**: `countengine --format-version 3` (`k <= 32`) now streams compacted partition tables (`u64` keys + `u16` counts) through parallel range merge and bucket-aligned parallel `pwrite` into `V3Writer` blocks instead of materializing global `(u128, ...)` pair `Vec`s; input SHA-256 hashing overlaps counting on a background thread. Peak RSS and wall on Benchmark B v3 drop to match the P19 v2 footprint while remaining **byte-identical** to sequential `V3Writer` and external `--memory` output. In-memory `RUSTKMER_TIMING_JSON` also reports `estimated_peak_bytes`.
- **Parallel external Pass 1 and v3 assembly**: `--memory` / `--engine bucket` Pass 1 replaces 16,384 interleaved hash maps with contiguous coarse-group `Vec` key buffers and parallel batch encoding, drained in bounded waves into per-`bid` exact-offset manifest runs. External v3 final assembly uses parallel range encoding. Subsequent spills trigger at `0.65 * budget` so cgroup `MemoryMax` peak `anon` stays comfortably below budget with exact `spill_bytes` equivalence preserved.
- **Large compressed-input parallel parser (`CountEngine`)**: large compressed (`>= 16 MiB` estimated uncompressed, gzip `ISIZE` sanity-checked to `[file_size, 64*file_size]`) non-chunkable inputs now pre-size worker tables (`Reserve`, capped at 64M keys/partition) and extract k-mers on parallel scoped threads (main-thread `SequenceStream` record framing over a bounded queue, non-blocking buffer recycling to prevent EOF deadlock, and `drop(tx)` before joining parser threads on producer errors), routing via `send_tracked` to existing worker tables. Benchmark B `.fq.gz` v3 count drops from ~16.9s / ~6.15 GiB to ~7s / ~3.1 GiB with exact counts and multi-member gz support unchanged; small files keep the original sequential loop (`tests/gz_parallel_parser_tests.rs`).
- **Formal Phase 20 exit gate harness**: adds `scripts/bench/p20_exit_gates.py` and unit tests `scripts/bench/tests/test_p20_exit_gates.py` covering cross-budget/thread byte identity, cgroup v2 `MemoryMax` budget gates (Benchmark B 2/4 GiB, >=1B-distinct synthetic set, 90% 12bp-prefix skew set), memory-plenty v3 vs JF fixed `-s` grid ABBA, `.fq.gz` G5 ratios, B/key vs JF across six k values, 100k point-query warm/cold and three-`LoadMode` checks, `u64` 5e9 merge across modes, and `gate_bin_v2` wrapper ratchet.

### Phase 20d — v3 provenance-first `lineage-audit` and dual-track audit gate (2026-12-26)

- **v3 build-parameter TLV & `producer` provenance**: v3 writers now emit `TAG_BUILD_PARAMS` (`0x0019`) — canonical sorted-key compact JSON recording all content-determining parameters (`kmer_size`, `canonical`, `strand`, `compress`, `min_count`, `max_count`, `format_version`, `producer`), validated against header/metadata fields on open and surfaced by `info`. `producer` is `"count"` for direct sequence counting (where `TAG_INPUT_DIGESTS` are raw input FASTQ SHA-256 digests), `"merge"` for `merge --format-version 3`, and `"convert"` for fresh `convert` v2/text→v3 outputs; uncompressed `convert` v3→v3 preserves source metadata byte-for-byte. Cross-thread and cross-`--memory` byte identity is unchanged.
- **`lineage-audit` embedded SHA-256 first check + sampling fallback**: for `count`-produced v3 databases, `lineage-audit` checks the `input_file_sha256` recorded by `fastq-stats` against embedded `TAG_INPUT_DIGESTS` first (recognizes renamed/copied identical files, rejects different file content with `rc=4` even if k-mer sample keys are forged to match, and overlays sampling cross-check when present). Reports gain a deterministic `provenance` object (`decision_source`: `"embedded_sha256"` or `"sampling_fallback"`); v2 databases, `merge`/`convert`/untagged v3 databases and stats lacking `input_file_sha256` keep the Phase 18 sampling fallback.
- **Audit gate dual track (`scripts/audit_gate/run_gate.py`)**: switches the pinned upstream reproduction scripts to the §6.5-4 transparent `gate_bin_v2` / `gate_bin_v2_dbg` wrappers by default (`--inject-format-version` default `"2"`, append `--format-version 2` only to `count`/`merge` lacking an explicit version flag, everything else `exec` passthrough with untouched exit code/stdout/stderr; `--inject-format-version none` disables). Live self-check verifies wrapper behavior on the real binary. `run_gate.py` also runs the new stdlib native v3 invariant suite `tests/test_v3_contract.py` on the real unwrapped release binary and current PyO3 venv (truncation/garbage rejection without partial stdout, `2.5e9+2.5e9=5e9` merge across modes with `u64` readback, compressed FASTQ exactness, fuzzy/prefix/query/batch metadata invariants, and PyO3 multi-mode consistency) and requires `ok: true` with `0` skips.

### Fixed

- **`count --engine compact` sorted output on stock macOS (`EMFILE` / `Too many open files`, os error 24)**:
  `CompactTable::for_each_sorted_bucketed` previously opened and held all 256 prefix-bucket spill
  files simultaneously, exceeding macOS's default `RLIMIT_NOFILE = 256` soft limit on the 252nd
  chunk. Spill now partitions the contiguous bucket space into at most 64 contiguous group files
  (at most 64 writers open during pass 1 and only one reader during pass 2). Because keys are unique
  and group ranges are contiguous and ascending, each group's key-sorted records emitted in ascending
  group order are byte-for-byte identical to the previous per-bucket sorted output on every OS.

### Phase 20c — Strict `--memory` external budget engine and recursive median split

- **`count --memory <SIZE>` and `--engine bucket`** (`src/count/external_memory.rs`, SPEC §10): new
  `EngineArg::Bucket` and `--memory` / `--memory-report` CLI options (default engine and output format
  unchanged: `countengine` in-memory, v2 in `0.6.x`). `--memory` with `--engine compact` returns usage
  exit code `2`; `--format-version 3 --no-sort` keeps its verbatim rc `2` message.
- **`--memory` unit grammar**: `KiB/MiB/GiB/TiB` and `K/M/G/T` in powers of 1024, `KB/MB/GB/TB` in
  powers of 1000, bare bytes, integer `1%..=100%` of available/cgroup budget base; invalid or zero
  values exit with usage rc `2`. Default budget for `--engine bucket` without `--memory` is
  `min(available*0.5, cgroup memory.max * 0.8)`, printed on stderr with spill status.
- **Topology and determinism**: Pass-1 `lex` prefix-interval tables (`prefix_bits = min(14, 2*k)` in
  v3 header, never a hash-temp-bucket reshuffle) spill sorted pre-aggregated runs into contiguous-range
  group files indexed by exact byte-offset manifests (bounded FDs, `posix_fadvise(DONTNEED)` and
  `malloc_trim` on Linux glibc, `statvfs` early disk-space check). Pass-2 uses LPT initial-interval
  scheduling, k-way merge with `u64::checked_add` (in-memory leftover tables merge directly via
  memory run cursors without intermediate files), and exact median recursion at fixed `S_max = 32,768`
  (`pivot = ukeys[n/2]`, `< pivot` vs `>= pivot`, depth cap `24` with unique-key slice fallback).
  Leaves assemble in ascending interval order through the same `V3Metadata` + `V3Writer` (or sorted
  v2) path, yielding byte-identical output across `countengine` vs `bucket`, budgets (`64MiB` spilled
  vs `4GiB`/`8GiB` unspilled), thread counts, `-L/-U` filters, and input file order permutations.
- **Budget metrics and reporting**: `ExternalMemoryReport` (`--memory-report` JSON and stderr
  `RUSTKMER_MEMORY_JSON=...`, plus `spill_bytes`/`estimated_peak_bytes` in `RUSTKMER_TIMING_JSON` when
  enabled) reports real `budget_bytes`, `estimated_peak_bytes` (peak `RssAnon` on Linux), `spill_bytes`,
  `s_max`, `d_cap`, leaf counts, `leaf_distinct` per leaf (`<= S_max` always), `max_leaf_keys`,
  `mean_leaf_keys`, `p50`/`p95`/`leaf_skew_max_mean`, `deep_cut_leaves`, and `split_tree_hash`. The
  invariant `spill_bytes > 0 iff estimated_peak_bytes > 0.8 * budget` is enforced by construction.
  Per-worker coalesced staging segments with positional `pread` assembly and RAII unique temporary
  directories ensure concurrent runs never collide and leave zero temp files behind.
- **v2 and `u64` parity**: `--memory` also supports sorted `--format-version 2` output with exact
  byte-identity to default sorted v2 (counts above `u32::MAX` fail with overflow rc `5`).

### Phase 20b — True mmap point lookup, unified `DatabaseReader` (v2/v3), and `u64` PyO3/CLI reads

- **Single point-lookup primitive `probe_sorted_slice`** (`src/database/probe.rs`): one pure safe Rust
  fixed-stride binary search over byte slices (`KeyByteOrder::{LittleEndian, BigEndian}`). Both v2 20-byte LE
  records and v3 block record slices call it; `mmap`, `pread` (`read_at`/`seek_read`), and preloaded `Vec<u8>`
  slices only supply `bytes`.
- **v3 O(1) block-offset direct lookup with zero linear block-header scans**: bucket `first_key` binary search +
  block binary search comparing block `first_key` (read via O(1) `u32` block-offset subtable lookups, not block
  header scans), then one `probe_sorted_slice` on the target block slice. `IndexStats` access counters on
  `V3FileReader` and `DatabaseReader` verify `block_header_reads <= probe_calls` and `block_offset_lookups`
  bounded by `O(log blocks_per_bucket)` even on a 40-block single-bucket fixture.
- **Unified `DatabaseReader` for v2 and v3**: `ReaderLoadMode::{Preload, MemoryMapped, Lazy, Pread}` and
  `DatabaseReader::open(path, preload)`; `u64`-exact `ReaderEntry`, `query_kmer`, `query_encoded`,
  `dump_pairs`; streaming `for_each_entry`, `for_each_entry_range`, and `query_prefix_stream` (binary-search
  prefix interval + block streaming, no full materialization, short-circuit visitor support); `query_pattern`
  and `fuzzy_query` sharing the unified reader (fuzzy lookup batches by `query.batch_size`). Compressed v3
  archives fail cleanly with `rc=4` and `convert --decompress` hint; legacy `RKDatabase` stays v2-only with an
  explicit guard in `from_file_path_mapped`.
- **PyO3 v3 support across bindings**: `PyDatabase` (all `LoadMode`s: exact/batch/prefix/hybrid/pattern/fuzzy
  queries, `exists`, `dump`/`get_all_kmers` with `limit`/`offset`, stats/exports), `PyPrefixQuery`, and
  `PyFuzzyQuery` (from path or `PyDatabase`) load uncompressed v3 transparently with Python `int` `u64` counts
  (verified for `5_000_000_000` and `k=33` keys exceeding `u64::MAX`). `PyCounter.get_count` and
  `get_all_counts` now return Python `int` in the full `u64` range (internal v2 counter overflow guards unchanged).
- **More read commands transparently read v3**: `prefix-query` (prefix + hybrid/wildcard patterns), `fuzzy-query`
  and `fuzzy-query-batch` (matching v2 result sets and preserving exit codes 4 / 7 / `--allow-partial` 0),
  `smudgeplot` (streaming `u64` pair search matching v2 output tables), and `lineage-audit` (v3 metadata and
  content identity layers, including cross-sample swap rejection at `rc=4`). `lineage-audit` provenance-first
  SHA-256 matching and `run_gate.py` `gate_bin_v2` wrapper remain Phase 20d scope.

### Phase 20a — `.rkdb` v3 codec, convert/info, `--format-version`, and `u64` merge/query

- **Frozen v3 format specification** (`docs/rkdb-v3-spec.md`): 64-byte fixed header, `RKMT` deterministic
  provenance/structural TLV section, 512-key leaf blocks with per-block `count_width` in `{1,2,4,8}`,
  exact `u64` counts with separate `total_distinct` and `total_observations`, 48-byte bucket directory
  entries (`first_key` full `u128` LE for `k <= 64`) plus packed `u32` relative block-offset subtable
  for O(1) block lookup.
- **Pure safe byte-slice codec and validated mmap reader** (`src/database/format_v3.rs`): streaming
  `V3Writer`, `V3FileReader` with full header/TLV/directory/block-header validation on open (no half
  output on corrupt structures), O(log) point lookup, `u64` counts (`>= 1` enforced), and no `bincode`
  or C/C++ (`check_zero_c.py` PASS).
- **New subcommands**: `convert` (v2/v3/text conversions, byte-identical uncompressed v3→v3 fixed point
  preserving metadata, pure-Rust `flate2` gzip `--compress`/`--decompress` with exact uncompressed size
  and SHA-256 verification and byte-identical restore, `--no-clobber` exit code 3) and `info` (text and
  `--format json` metadata, deterministic provenance SHA-256 digests, and non-file runtime context).
- **`--format-version <2|3>`** on `count` and `merge` (default remains `2` in `0.6.x` and is byte-identical
  to previous default v2; `--format-version 3` implies sorted binary v3 and rejects `--no-sort`,
  `--format text`, or `--engine compact` with usage exit code `2`). Exact `u64` merge sums on v3 output
  (`5_000_000_000` verified); v2 target with merged counts above `u32::MAX` fails with overflow exit code `5`.
- **Transparent v3 reads and `u64` query/stats**: `query`, `dump`, `stats`, `histogram`, and `info` read
  uncompressed v3 directly (compressed archives fail cleanly with rc `4` and a `convert --decompress`
  hint in point/dump/stats readers); `PyQueryResult.count` widened to `u64`.

### Phase 19 — Parallel pipeline, SIMD encoding, SoA table, and multi-tool benchmark gates

- **Dense table layout (`k <= 32`)**: two-choice cuckoo 16-slot bucket SoA table with SWAR 4-bit tags
  (`10.5 B/slot` exact, steady `alpha` in `[0.90, 0.93)`, average probe <= 4 and P99 <= 16, exact
  `u64` overflow side table for counts `> 65534` verified at `count = 100,000`).
- **SIMD k-mer encoding**: runtime-dispatched NEON / AVX2 / SSE2 2-bit mapping, N masking and reverse
  complement encoding with exhaustive 256-byte scalar equivalence tests (`src/kmer/simd_encode.rs`).
- **Parallel S1 / S2 pipeline**: record-aligned `pread` chunking for uncompressed files, pooled batch
  `Vec` recycling, and an internal adaptive S1 (partition shuffle) vs S2 (local pre-aggregation)
  selector by estimated local repeat factor — no new user-facing engine knob. Pre-registered spike
  confirmed S1 on Benchmark B (`obs/distinct = 1.83`) and S2 on high-repeat panels (`obs/distinct >= 10`).
- **Low-memory sorted v2 writer**: parallel per-table compaction, bounded-memory parallel sorting
  and k-way merge with positional `pwrite` plus progressive Linux async writeback hints, atomic commit
  and zero global `32 B` pair Vec on the default dense binary path. `.rkdb` bytes remain identical to
  the P15 golden (`sha256` verified on every rep).
- **Benchmark B (k=31 `-C`, t20, n=6 ABBA vs Jellyfish 2.3.1 fixed `-s` grid)**: all P19 hard gates PASS
  (`spill_bytes == 0`, `count_pass == true`):
  - End-to-end wall median `7.5841 s` vs JF best `9.3100 s` (**0.8146x** JF; `<=1.0x` gate PASS);
  - Process max RSS median `3.0053 GiB` vs JF `3.1021 GiB` (**0.9688x** JF; both `<=1.05x` and `<=1.0x` stretch PASS);
  - Count segment wall median `2.9512 s` vs JF `Counting` `5.9947 s` (**0.4923x** JF; `<=0.8x` gate PASS);
  - Count CPU/wall `18.23` cores (`>=14` PASS); serial write tail fraction `~4%` (`<=25%` PASS).
  - L2 micro gate `33.153 M windows/s/core` (`>=20` PASS); per-core end-to-end baseline `6.213171 M windows/CPU-s`
    with a 5% regression guardrail (`scripts/bench/p19_per_core_gate.py`).
- **Multi-tool fair benchmark framework (`scripts/bench/multi_tool/`)**: pinned Dockerfile (JF 2.3.1 from
  verified source tarball; KMC `3.2.4`, meryl `1.4.2`, DSK `2.3.3`, FastK `1.2`, ntCard `1.2.2` from Bioconda
  via pinned micromamba; explicit lockfile committed), parameter aligner, `count_pass` validator using
  full-dump direct counts/sums (never JF `histo` sums) plus >=2,000 sampled keys, and deterministic
  `scripts/bench/render_report.py` with a CI `git diff --exit-code docs/benchmark-report.md` sync gate.
  On Benchmark A inside the pinned container, all arms (JF, KMC, meryl, rustkmer) pass `count_pass=True`.

### Fixed

- **Multi-member bzip2 input**: replaced single-member `BzDecoder` with `MultiBzDecoder` in the shared
  compressed reader (`src/io/fastq.rs`) so concatenated multi-member `.bz2` files no longer silently stop
  after the first member; regression tests now build true multi-member bz2 and multi-stream xz fixtures.

## [0.6.0] — 2026-12-26

### Highlights

Milestone M1 ("止血、契约与数值王牌 + 首轮可安装发布", Phases 15–18):

- **Audit defect zero**: all 16 audit defects and 20 ADDENDUM defect probes fixed and locked in
  the CI ratchet (`run_gate.py` ratchet + Phase 17 all-green invariant), with 3/3 controls and
  8 `POS_*` positive controls intact; `pyo3/src` LLVM line coverage >=80% and 3/3 mutation-RED
  mutants killed in CI.
- **Pure-Rust IO and zero C/C++**: removed `rust-bio` reader dependency in favor of pure-Rust
  `SequenceStream` (FASTA/FASTQ, multi-member gzip/bzip2/xz, strict ASCII/length contracts);
  decompression uses pure-Rust backends; `check_zero_c.py` gate enforced.
- **Memory footprint**: SoA compact count table layout cut peak RSS by ~54% on the 6-mer-counting
  benchmark baseline (12.8 GiB -> ~4 GiB peak RSS median vs Jellyfish ~3.1 GiB) while keeping
  `.rkdb` bytes unchanged.
- **Query contract**: unified `query` formats (`tsv`, `plain`, `json`, `csv`), invalid-key policies
  (`zero`, `error`, `skip`), `-s` sequence streaming skipping `N` windows, deterministic exit
  codes (`0`, `2`, `3`, `4`, `5`, `6`, `7`, `8`, `141`) and `error_code` strings on stderr.
- **Fuzzy and pattern search**: exact wildcard/substitution math with pre-computed variant budget
  guards, true batching and per-phase timings, real prefix/pattern interval predicates, and
  consistent PyO3 fuzzy result fields (`total_matches` distinct keys vs `total_count` sum).
- **PyO3 unified core**: `PyDatabase` backed by a single `DatabaseReader` over real mmap with
  optional `Preload` cache — consistent across `Preload`, `MemoryMapped` and `Lazy` modes; DNA
  `dump()`, integer prefix counts, true fuzzy queries, deprecated `force_lazy_mode` no-op.

### Phase 18 additions

- **`profile` numerical guardrails (`02-F2`)**: deterministic multi-peak `lambda0` pool with
  parallel single-threaded LM fits (rayon) — `--threads 1` and `--threads 20` bit-identical;
  basin clustering with fragment merging and cross-round CV selection; G1–G8 reliability fields
  in `report.json.reliability` (SE/Jacobian & CI bounds 15%/25%, ~2x cross-basin folding
  disagreement, `error_kmer_fraction > 0.10` error-mass guardrail, biological priors as advisory
  `high -> medium` unless `--strict-bio`); `--write-low-confidence` exits `8` (default `6`) with
  byte-identical complete atomic report bundles; `round_index`/`round_number` consistency,
  `schema_version`, `--lambda` physical meaning (`lambda0`, not homozygous peak depth), and
  `recommended_smudgeplot_lambda`.
- **`profile` interoperability**: `--hist-format rk-jf|meryl`, meryl column-order `rc=4` guard
  with hint, tolerant `#`/blank/header parsing, input summary echo and
  `histogram_truncation_suspected` detection.
- **`smudgeplot` (`02-F1`)**: global-minimum lambda guarantee around un-truncated float best
  lambda, `.9` regression tests and 100 perturbation grids, `--input-format auto|smu3|official`
  (official `.smu` support), `rc=6` with diagnostics when no usable lambda exists.
- **`lineage-audit` three-layer content check (M1)**: `fastq-stats` `input_file_sha256` and fixed-seed
  KMV sampled keys/counts, canonical-aligned hit and Wilson 95% lower bound plus
  `count_exact_fraction` rules catching A/B sample swaps with identical read/length budgets
  (`rc=4`), with explicit non-identifiability boundary fields in the report JSON.
- **`histogram -i` streaming**: direct FASTQ/FASTA (`-k`, optional `-C`) to two-column JF-compatible
  `coverage\tfrequency` without requiring an intermediate `.rkdb`, 100% identical to DB histogram.
- **CLI contract v1 (`P2-1`, `P2-2`)**: `MIN_K=1`, `MAX_K=64`, `COMPACT_MAX_K=32` shared constants
  (`count -k` range `1..=64` consistent between `--help` and error); compact engine fallback
  stderr warning and `--strict-engine`; single `MergeArgs` (`-i a -i b` via `ArgAction::Append`,
  `--batch-size` default `100000`, `-t/--threads` with deprecated `num-threads` alias);
  `query -L` deprecation stderr warning while preserving `--no-load` meaning.
  See `docs/cli-contract.md` and `docs/migration-from-jellyfish.md`.
- **Distribution & five-source governance (`P2-5`, `P2-6`)**: `0.6.0` across all sources, clean
  `cargo package` include list (no `.planning`/`.opencode`), clean crates.io metadata
  (`repository`, `homepage`, `documentation`, authors), `pyproject.toml` distribution `rustkmer`
  (`dynamic = ["version"]`, module `pyrustkmer`), `pyrustkmer` zero-top-level alias wheel with
  `Requires-Dist: rustkmer>=0.6` verified by offline 4-scenario `pip check` tests, static musl
  release binaries via `.github/workflows/release.yml`, PyPI Trusted Publishing and crates.io
  Trusted Publishing workflow jobs, `packaging/bioconda/meta.yaml`, `CITATION.cff`, GitHub Pages
  workflow deployment with HTTP 200 post-deploy check, and `examples/snakemake/` wrapper.

### Known scope boundaries and follow-ups for `0.6.1`

- Real-data verification bottom line met: public Arabidopsis F1 `tests/fixtures/profile/ara_F1_21.hist`
  (`k=21`) default `profile` (`--lambda` omitted) recovers `L` within documented neighborhood
  (~155.0 Mbp) with `grade=high` and finite CI, alongside 50/50 held-out synthetic truth cases and
  8/8 polyploid extension cases. Additional public real datasets toward target >=3
  within the 10-workday timebox are tracked for `0.6.1` follow-up in
  <https://github.com/zhangtaolab/rustkmer/issues/29> per plan §18b item 10 timebox rule.
- PyPI project pre-registration (`0.6.0.dev0`) and PyPI/crates.io Trusted Publisher OIDC setup are
  external account actions documented in `docs/release-runbook.md`; Bioconda upstream recipe PR
  merge is explicitly not a `0.6.0` release blocker.
