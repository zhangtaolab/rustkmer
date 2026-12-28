# Phase 21 集合代数与 M2 收尾衔接方案（规划稿）

> 状态：**路线 A 已启动，21a（meryl golden 与算子语义 SPEC）已冻结交付**。算子键域、计数、零值省略、
> 溢出/除零、兼容性、退出码、AST JSON Schema 与文本语法的权威规范见
> [`docs/algebra-semantics-spec.md`](../algebra-semantics-spec.md)（`rustkmer-algebra-semantics-v1`，FROZEN for 21b–21d），
> 实测 golden 位于 `tests/fixtures/algebra/p21a_meryl_golden.json`。
> 本文其余部分仍是 21b–21d 的实施路线参考；凡与上述 SPEC 冲突的初步措辞一律以 SPEC 为准。

## 1. Phase 20 收尾状态与 Phase 21 起点

Phase 20（20a–20d 及退出硬门禁补齐）已全部合入 `dev`：

- 归档基线 `scripts/bench/baselines/benchmark_p20_exit.json` 已在单一干净的 `dev` 提交
  （`6792c8a`）与单一 release 二进制（`ee8b01a4…`）上全量重测：10 个 section 正式硬门全部通过
  （`all_pass=True` 或 `hard_gate_pass=True`），`hard_gate_summary` 13/14 为 `true`（唯一非 `true`
  项为非硬门 `stretch` 观察项 `memory_plenty_v3_maxrss_le_1_0x_jf_stretch`，`g3-g4` 的 `maxrss ≤1.05×`
  正式硬门为通过）。
- `docs/benchmark-report.md` 的 `## 6. Phase 20 退出硬门禁` 由 `render_report.py` 从该 JSON 机械渲染，
  CI `benchmark report JSON sync gate` 强制零 diff。
- `merge` 当前仍以求和为主，CLI 参数定义在 `src/cli/commands/merge.rs:60`（`MergeArgs`），内部存在三套
  合并路径（`src/database/format.rs`、`src/database/streaming_merge.rs`、`src/database/prefix_cache_merge.rs`），
  尚未提供 meryl 风格的 `union` / `intersect` / `subtract` / 算术算子 / 标签 bitset / 相似度与 AST 表达式树。

Phase 21 的目标是把这些集合与算术语义收敛到**单一 k 路流式归并执行器**，同时消除三套合并数学并存。

## 2. 范围与目标门禁（来自 master plan）

### 2.1 交付能力

1. **集合算子**：`sum`（并集求和，别名 `union-sum`）、`union`（存在库数计数）、`union-min`、`union-max`、`intersect`（首库 count）、
   `intersect-min`、`intersect-max`、`intersect-sum`、`difference`（首库 count，集合成员排除）、`subtract`（首库减其余库和，`<=0` 默认丢键，支持 `--clamp-min` 截到 1）、
   `symmetric-difference`（**恰好出现在 1 个输入**，非奇偶 XOR；3 库时与 meryl 一致保留唯一在场键的原 count，21a 已实测冻结）。
2. **标签模式**：`--labels` 与 `label-and/or/xor/not`、`popcount >= K`（≤64 库用 `u64` 位图，>64 库用字节数组，
   计数输出 label popcount 或按 label 过滤后的 count，SPEC 冻结前先锁定语义）。
3. **比较与阈值过滤**：`less-than`、`greater-than`、`equal-to`、`not-equal-to`、`at-least`、`at-most`。
4. **算术运算**：`increase`、`decrease`、`multiply`、`divide`、`divide-round`、`modulo`（`X=0` 明确报错，
   禁止除零 panic；全部 `u64` checked 运算，溢出拒绝或显式截断策略在 SPEC 中写死）。
5. **相似度**：`similarity`（`Jaccard`、`wJaccard`、`containment(A⊂B)`、`containment(B⊂A)`），输出文本或 JSON
   统计，**不写 `.rkdb`**。
6. **三种 CLI 入口**（master plan 指定）：
   - `rustkmer merge --op <name>`：平铺多库常见算子，`-i`/`-o` 与现有 `MergeArgs` 兼容；
   - `rustkmer algebra '<expr>' -o out.rkdb`：函数式 AST（如
     `subtract(sum(a.rkdb,b.rkdb), bg.rkdb) | greater-than(5)`），AST 嵌套深度上限 `≤128`（迭代解析或显式深度计数防栈溢出）；
     叶节点允许 `count(path/to/reads.fq)` 内联调用 P20 `CountEngine` 规整为有序流，免中间 `.rkdb` 落盘；
   - `rustkmer filter '<expr>' -i in.rkdb -o out.rkdb`：单输入阈值/算术便捷入口。

### 2.2 硬门禁（Phase 21 退出标准与 G10）

- **Python 暴力 oracle**：随机 2–25 个小库（count 覆盖 `0, 1, 2, 255, 256, 65535, 65536, 2^32-1, 5e9` 边界）
  + `≥1,000` 个随机嵌套 AST 表达式，键集合与 count 与 Python dict/set oracle **100% 一致**；覆盖 `u64`
  溢出护栏、`k` 不一致拒绝、canonical 与非 canonical 混并默认拒绝（`rc != 0`）及 v2/v3 输入兼容。
- **meryl 1.4.2 二进制 golden 与 JF 对拍**：在固定容器中用 meryl 1.4.2 跑共享算子边界集，重点锁定 master plan
  标注 `*` 的语义歧义项（3 库 `symmetric-difference`、缺失输入是否以 `0` 参与 `union-min`、`subtract` 负值截断/丢键、
  `decrease` 下限、`divide-round` 当 `count < X` 的结果与取整方向）。真实输出落盘 golden，RK 逐键 100% 匹配。
  `sum`/`intersect-min`/`union-max`/`similarity` 与 JF `merge` / `merge -m` / `merge -M` / `merge -j` 数值一致。
- **G10 性能门禁**（固定容器同机测量）：对 10 个和 50 个 Benchmark A 规模库执行 `sum`/`intersect`/`difference`，
  RK 流式执行 wall 中位数 **`≤ 0.7× meryl`**，峰值 RSS **`≤ 0.5× meryl`**（n≥5 ABBA，先测量并归档 meryl 默认
  wall/RSS 基线入 `scripts/bench/baselines/`）；免中间文件复合 AST 与分步执行结果 100% 相同且 wall 更短。
- **兼容门禁**：`merge` 默认（`--op sum` 等价）输出键值与 Phase 20 前参考一致；混合 canonical 拒绝；
  `POS_MERGE_*` 在审计脚本 v2 轨（`gate_bin_v2`）全过；`run_gate.py --phase ratchet` 与 `--phase P17` 全绿；
  `check_zero_c.py` PASS（不引入 C/C++ 依赖，meryl/JF 只作门禁 oracle）。

## 3. 推荐架构设计

### 3.1 模块划分

新增模块（全部纯 Rust）：

- `src/algebra/mod.rs`：公开算子枚举 `SetOp`、`FilterOp`、`ArithOp`、`LabelOp` 与 `Expr` AST 类型。
- `src/algebra/expr.rs`：词法 + 递归下降解析器（带显式 `depth` 参数，`depth > 128` 立即返回 usage error `rc=2`；
  严格拒绝未知标识符、缺参、多余 token、除数非正整数；AST 支持序列化/反序列化为 canonical JSON 便于测试复现）。
- `src/algebra/exec.rs`：统一执行器 `run_stream_query(plan, sink)`。核心数据结构是**带 `(key, source_idx)` 堆序的
  `BinaryHeap` k 路归并**（`std::cmp::Reverse` 最小堆）：
  - 输入游标复用 `DatabaseReader`（v2/v3 通吃，`Preload`/`MemoryMapped`/`Lazy`/`Pread`）或有序键值流迭代器，
    每次 `advance()` 读下一 `(key, count)`，只维护每游标 1 个当前元素 + 固定大小输出分块缓冲（MB 级内存）。
  - 当 N 个输入库很大时，按 `S_max` 或固定 key 区间把输入桶区间（利用 v3 桶目录的区间互不重叠性质）切分为
    `0..g_coarse` 个独立区间任务，用全局 rayon 池并行执行区间归并，结果按区间顺序拼接写出（复用 `format_v3` 的
    并行段编码 / `write_sorted_dense_v3` 和 `AtomicFileWriter` 原子提交，避免主线程单流瓶颈，同时保证全局 `lex` 有序与
    逐字节确定性）。
  - 内联 `count(file)` 叶节点：若该 FASTQ 在同一次 AST 中被多次引用，使用内容 SHA/路径+mtime 缓存键去重执行；
    非全局有序来源先走 P20 排序规整成临时 `.rkdb`（RAII 临时目录自动清理），绝不把未排序流直接喂给 k 路归并。

### 3.2 单算子语义内核与 `merge` 收敛

- 把每个算子对同一 key 的一组计数 `counts: &[u64]`（含 `present: &[bool]` 区分“库中不存在”与“计数为 0”）收敛为
  单一纯函数 `apply_node(node, group: &GroupAccum) -> Option<u64>`，Python oracle 与 meryl golden 直接对拍该函数输出。
- `merge` 默认路径（无 `--op`，非显式 v2 `--use-prefix-cache`）改路由到 `Op::Sum` 的统一流式执行器；`--merge-mode`（`auto|memory|streaming`）
  保留参数接受并映射到统一流式路径，删除 CLI 侧 `execute_merge_u64_path` 中的 `BTreeMap` 全量物化重复合并数学。
  实施中核实到两处由**不可修改的上游审计/绑定契约显式锁定**的边界必须保留而非强删：
  1. `POS_MERGE_MC_PREFIX_CACHE_EXACT`（位于禁止修改的 `scripts/audit_gate/upstream/reproduce_addendum_bugs.py`）要求
     `merge --use-prefix-cache` 在混合 canonical 输入上 canonicalize 求和；因此 `--use-prefix-cache` 在全 v2 输入 + v2 输出时保留该兼容路由。
  2. 库级 `RKDatabase::merge_databases*` 路由（`MergeConfig` 准入控制、`ExternalMerger` chunk 文件落盘证明、`temp_dir` 不触碰证明）
     被 PyO3 `test_database_merge.py`（`MERGE-04`）及 40 个库级集成测试显式锁定，属活跃公共 API 契约而非死代码，故保留不删；
     被清理的是 CLI 层的重复合并数学。`u64` 计数宽度契约不变：v2 写出超 `u32::MAX` 报 `rc=5`，v3 精确 `u64`。

## 4. 分子 PR 实施顺序（每步本地测试全绿后再开 PR）

1. **21a（已交付冻结）：meryl 1.4.2 golden 采集与算子语义 SPEC 冻结**
   - 已生成 meryl 1.4.2（`h59c66c8_0`，linux-aarch64 本机实测二进制指纹入档）真实输出 golden：
     `tests/fixtures/algebra/p21a_meryl_golden.json`（271 meryl 案例 + 32 spec-only u64 案例 + 24 JF 对拍 similarity 案例），
     由 `scripts/bench/p21a_meryl_golden.py` 生成并支持 `--check` 字节级复现。
   - 已冻结 `docs/algebra-semantics-spec.md`（每个 `*` 项附 meryl 实测证据、受控分歧白名单、AST 语法与求值顺序）。
2. **21b（已交付实现与测试）：AST 解析器 + 单算子纯函数内核 + 流式 k 路执行器（不切换默认 `merge`）**
   - 已按 `docs/algebra-semantics-spec.md` §7 实现 `src/algebra/{expr,kernel,exec}.rs`（AST JSON 与 golden 同构；静态校验 → 叶兼容 → 流式求值三阶段顺序），流式游标使用 `BinaryHeap` k 路归并 + 只读 `mmap` 叶（零驻留文件句柄，N=256 在 `ulimit -n 64` 下通过），内联 `count(path)` 在内存规整并按路径缓存。
   - 已接入 `merge --op`（一元参数选项 `--param <u64>`，`--clamp-min`）、新子命令 `algebra`（含内联 `count(...)` 与根节点 `similarity`）和 `filter`；Rust 测试覆盖全部 golden 327+24 案例与 1,500 随机 AST，`scripts/bench/p21b_random_ast_oracle.py` 用 Python SPEC 求值器对真实 CLI 对拍默认 1,200 随机 AST。
3. **21c（已交付实现与测试）：`merge` 默认路由收敛与 CLI 重复数学清理 + meryl/JF 全量对拍**
   - 默认 `merge`（含 `--merge-mode memory|streaming`）切到统一流式 `Op::Sum` 执行器并删除 CLI `execute_merge_u64_path` 重复数学；
     显式 `--use-prefix-cache` v2 兼容 canonicalize 分支与库级 `MergeConfig` 路由按上游审计和 PyO3 契约保留（见 §3.2）。
   - 已跑通全部 `tests/merge_*.rs`、`rkdb_v3_*`、`exit_codes_and_atomic_output_tests`、黄金测试、PyO3 277 项 pytest 与审计棘轮；
     新增 `tests/merge_unified_default_tests.rs` 和 `scripts/bench/p21c_meryl_jf_merge_gate.py`（真实 meryl 1.4.2 与 Jellyfish 对拍，含三方一致、`-L/-U`、`-j` 与 FASTQ 端到端）。
4. **21d（已交付实现与测试）：标签 bitset、大输入多核区间归并、G10 性能门禁与文档收尾**
   - 按 SPEC §11 前置门，先将标签语义专章（§11.1–§11.6）、Python 位运算参考求值器、独立集合暴力 oracle 对拍与标签
     golden（130 案例）作为独立提交冻结并跑绿 Python 测试，随后才编写 Rust 实现：`LabelOp`、`LabelBits`（256 位四字
     `u64`，LSB-first 小端编码与未用高位清零）、`label-*`/`popcount` 算子及 `algebra`/`merge`/`filter` 的 `--labels`、
     `--labels-out` CLI。全部 130 golden 在内存/落盘/TSV 三路对拍全过，800 随机标签 AST 对独立 `BTreeSet` oracle 全过。
   - `similarity` 文本/`--json` 输出与 JF `merge -j` 在 21b/21c 已对拍一致（误差 `≤1e-5`）；大文件非标签合并启用多核
     key 区间并行流式归并（保持单线程键值、字节与错误顺序一致）。
   - 新增 `scripts/bench/p21_algebra_gates.py`（n=6/臂 ABBA，10/50 库 `sum`/`intersect`/`difference`），归档
     `scripts/bench/baselines/p21_algebra_g10.json`（`all_pass=True`：wall 比 `0.0209–0.5916 ≤ 0.7`，RSS 比 `0.3169–0.3706 ≤ 0.5`，
     全量 meryl 对拍 100% 一致，复合 AST wall `1.705s` 小于分步 `5.245s` 且键值 100% 相同，50 库标签位抽验 0 误差），
     `render_report.py` 增加 `## 7. Phase 21` 渲染段并同步 `docs/benchmark-report.md`、CHANGELOG 与 `docs/user-guide/set-algebra.md`。
   - 注：G10 在本机原生 meryl 1.4.2 环境执行（非容器内重跑，但使用与固定容器同包名的 `meryl-1.4.2-h59c66c8_0` 官方二进制
     与默认参数；容器内 G10 可作为 Phase 22 发布前补充复核项）。

## 5. 本地测试优先与工程纪律（延续 Phase 20 规则）

- 每一轮改动在推 PR 前必须本地跑：`cargo +1.101.0 fmt --all -- --check`、本机与 `x86_64-unknown-linux-gnu` 双 target
  clippy `-D warnings`、`cargo +1.101.0 test --offline --locked`（全量）、PyO3 clippy/lib/pytest（venv 内）、
  `python3 scripts/ci/check_zero_c.py`、`python3 scripts/audit_gate/run_gate.py --phase ratchet` 与 `--phase P17`。
- 严禁修改 `scripts/audit_gate/upstream/*`、`c11_dna_decode.patch`、`.planning/*`（除非用户显式运行 GSD 工作流）。
- 库代码遵守 `#![deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]`；JSON 一律用 `serde_json`。
- macOS/Windows 兼容：子进程/文件游标打开数量有界（远低于 macOS `RLIMIT_NOFILE=256`），平台相关 `libc` 调用必须
  有 `#[cfg(...)]` 守卫并在三平台 CI 上实测全绿。

## 6. M2 版本与发布路径衔接建议（供拍板，未执行）

当前仓库版本状态：

- `Cargo.toml` 与 `pyo3/Cargo.toml` 均为 `0.6.0`；`CHANGELOG.md` 中 `[0.6.0]` 小节对应 M1（Phases 15–18），而
  Phase 19 与 Phase 20 全部改动都在 `[Unreleased]` 中；git 无 `v0.6.0` tag，GitHub 无 Release（只有早期内部里程碑
  tag `v1.0`、`v2.0`、`v2.1`，按 runbook 不复用）。
- 按 master plan §2.3 版本映射：**`0.6.0` = Phases 15–18（M1）**，**`1.0.0` = Phases 19–22（M2）**。

两条可选路线：

| 路线 | 做法 | 优点 | 代价/风险 |
|---|---|---|---|
| **A（贴合 master plan 原表，推荐）** | 跳过 `v0.6.0` 单独发布，继续推进 Phase 21 与 Phase 22；在 Phase 22 把版本统一升到 `1.0.0`（`./scripts/sync_versions.sh 1.0.0`），默认写出格式按计划切到 v3（`--format-version 2` 保留只读兼容与迁移选项），整理 CHANGELOG 把 `[Unreleased]` 归入 `[1.0.0]` 并注明此前 `0.6.0` 版本号未对外发 tag；在 Phase 22 过 L1（G1–G9）+ L2（A1–A2 等 adoption）全门禁后打 `v1.0.0` 正式发 GitHub Release / PyPI / crates.io / Bioconda PR | 版本号语义严格对应功能边界（v3 默认格式、集合代数、`.jf` 互导一次性到位），无需为一个已越过 M1 的 dev 分支补打历史 tag | 中间时间较长没有新 PyPI 正式 tag 包（可在 Phase 21 末先发 `1.0.0-rc.1` 预发布 tag 到 TestPyPI/预发布渠道验证 release.yml） |
| **B（先补发 M1/中间版）** | 若要尽快给用户一个可 `pip install` 的正式包，可将当前 `0.6.0` 先整理发布：把 `CHANGELOG` 中 Phase 15–18 内容与 Phase 19–20 内容分小节如实写清（或升到 `0.7.0` 区分于原 M1 `0.6.0`），打 tag 前跑通 `release.yml` preflight（五源版本、`cargo package`、ratchet+P17、干净容器安装核验），同时先闭环 issue #29 的 ≥1 公开真实数据集底线核验 | 尽快有可用正式 wheel/二进制；用户不必从源码编译 | `0.6.0` 默认仍写 v2 且缺 Phase 21/22 功能，若叫 `0.6.0` 会与 CHANGELOG 原 M1 范围有出入（更宜叫 `0.7.0`）；随后 `1.0.0` 仍需再发一次 |

**issue #29 关联**：`0.6.1 follow-up: complete >=3 public real-dataset verification (0.6.0 timebox)` 属 M1 timebox
跟踪项；无论选路线 A 还是 B，建议在 `1.0.0` 发布前（Phase 22 L2 验收时）一并补齐 ≥3 个公开真实数据集核验后关闭该 issue。
