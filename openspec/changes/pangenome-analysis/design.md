## Context

rustkmer 已有 `pan-matrix`（N 样本两两 k-mer 共享/containment/Jaccard/距离矩阵，TSV+JSON+聚类树，`src/pan_matrix.rs` + `src/cli/commands/pan_matrix.rs`）。本设计补齐 PanKmer 式泛基因组分析层中契合 k-mer 定位的高价值缺口：heatmap、collect、overlap。核心 k-mer 功能（count/代数/set 分析/索引）已 parity，本变更不触碰。

术语（首用 gloss）：
- **RKDBK1**：rustkmer 原生 k-mer 数据库容器格式（`src/database/container.rs`），含头部 k/canonical 元数据与排序 key 段。
- **KeyCollection**：`src/pan_matrix.rs` 中一个样本的内存 key 集合（k≤32 用 u64、k≤64 用 u128 存储），带 count 过滤。
- **LabelBits**：`src/algebra/kernel.rs:14` 的 `[u64;4]` 256 位标签掩码；**LabelMergeStream**（`src/algebra/exec.rs:1616`）是按 key 多路归并、产出每 key 命中标签掩码的流。
- **L-effort**：本仓库本地验证工作量分级（低=单测/契约测试，中=集成+真值脚本）。

复用机件（避免重复造轮子）：collect/overlap 的多路归并复用 `LabelMergeStream`/`LabelBits`（须从 `Expr`/`PreparedPlan` 耦合中抽出独立入口）；输入加载复用 `open_leaf_pair_stream`（`src/algebra/exec.rs:891`，含 k>64 rc=4 与格式 sniff）；RSS 测量复用 `peak_rss_bytes_estimate`（`src/cli/commands/count.rs:1029`，getrusage，非 unix 返回 0）须抽到共享 helper。

## Goals / Non-Goals

**Goals:**
- `pan-matrix --heatmap` 把已算矩阵渲染为 SVG 热图。
- `collect` 命令 + `pan-matrix --collect` 共享同一 core，输出 openness 曲线（含可选置换信封）。
- `overlap` 统一命令：presence-pattern 频表 → 组合计数（upset/venn 为其视图）。
- 单测 + CLI 契约测试（p18/p27 风格）+ SVG 字节金样（仅对推迟的重构）+ 本地真值/性能验证。

**Non-Goals:**
- PanKmer anchor-* 比对/索引（序列锚定，违背定位）——硬非目标。
- 持久化 presence/absence 索引——gated workstream（开启触发器见下）。
- 大 k（k>64）——**成本延期**而非定位限制：当前 u128 键表示的实现天花板（k≤32 u64、k≤64 u128）；重访触发器=出现 k>64 泛基因组实证需求且愿付变长键成本。
- subset 独立命令（algebra `intersect`/`difference` 已覆盖）。
- presence/absence 长表 TSV、Heaps' law 拟合、collect 专属 SVG——延期（TSV 曲线已覆盖核心需求）。
- smudgeplot helper 抽取重构——**推迟**到 venn/upset 确需共享代码时（见 Decision 5）。
- 竞品数据格式兼容（不在本变更范围）。

## Decisions

### 1. collect 双入口共享 core（规范化契约）
保留作者选定的双入口：独立 `collect` + `pan-matrix --collect`，共享 `src/pan_collect.rs` core。core 接受**规范化契约**：有序输入路径列表、k、min_count、canonical、ordering/seed。两入口各自把 CLI flag 映射到该契约。
- `--collect` **跳过**矩阵与聚类计算（不做 O(N²) 两两），只跑 collect core；parity 断言限定于**相同规范化契约**（同输入序/k/min_count/canonical/seed），并加非默认过滤场景。
- `--seed` 在两入口语义一致（驱动同一置换）。
- 备选：仅单入口（消成本不对称）——作者选保留双入口，以 `--collect` 跳过矩阵消除 O(N²) 浪费。

### 2. collect openness 曲线 + 置换信封（B1=b 完整定义）
- 默认按**输入序**增量并集，输出 TSV：`samples_added,union_kmers`（无信封时两列）。
- `--seed S`：启用 seeded 置换；`--permutations P`（默认 **100**，硬上限 **1000**，超限 rc=2）做 P 次置换，输出**置换信封**（per-step min/max，非统计置信区间）：列 `samples_added,union_kmers,env_low,env_high`。
- RNG：**手写 canonical 固定种子 splitmix64**（`src/pan_collect.rs`，标准 SplitMix64 常量；仓库先例 `src/hash/compact.rs:217`），置换算法 Fisher–Yates，种子驱动可复现。稳定性契约：SplitMix64 常量不可变更，给定种子跨版本可复现。
- 成本：P 次置换 × 一次归并并集 pass；preflight 估算并提示（见 Decision 6）。
- 首点（samples_added=1）信封宽度=该样本 union 自身（min=max）；N=1 时曲线单点。
- 备选：输入序贪心（默认）vs 全置换信封（`--seed` 启用）。brief 曾延期信封，作者决定纳入——反转记录见 Alternatives。

### 3. overlap：presence-pattern 频表 → 组合派生（B2）
**算法**：自包含 k-way 归并（用 public `LabelBits` 掩码，镜像 `LabelMergeStream` union 语义，不暴露 algebra `Expr` 内部）产出每 key 的 presence bitmask → 聚合为 **presence-pattern 频表**（hashmap，O(U) 时空，U=distinct keys）→ 由频表派生组合计数。
- **N 上限 ≤256**（继承 `MAX_LABEL_SAMPLES`，`src/algebra/expr.rs:17`）；超限 rc=2。
- **语义（M1）**：原语=按 presence bitmask 分组的**精确成员计数**（exclusive pattern），即 TSV `count`。inclusive-intersection（含某组合的 key 数）由超集求和换算（`sum_{p⊇C} freq[p]`）；degree-cap 下只输出已计算组合，未计算组合不输出零计数条。
- **两模式**：
  - 显式 `--combinations`（逗号分隔标签名/索引或范围，如 `A,B,C` / `0-2`）：只求 requested 组合精确计数；请求数硬上限 **10000**，超限 rc=2。
  - auto（默认）：枚举至 `--max-degree`（默认 **3**，硬上限 **6**）的组合，派生计数并排 `--top-k`（默认 **100**）。**组合预算 B=100000**：若 sum_{d≤max-degree} C(N,d) > B，rc=2（提示降 `--max-degree` 或用 `--combinations`）。
- **tie-break**：count 降序，再组合标签字典序升序。
- **视图（M2）**：`--view {venn,upset}`（默认无，仅 TSV）。upset 仅在小 N（全枚举可负担，sum C(N,d)≤B）时画完整 upset；否则画 ranked top-k 条形图并标注 partial。venn 要求 N≤3、upset 要求 N≥2，`--view` 与 N 不匹配 rc=2。venn/upset 是频表/组合计数之上的薄视图，直接用 `src/report/svg.rs` 原语（`svg::circle` 等）。
- **成本定位**：overlap 非「low-cost」——N=256,d=3 全枚举 ≈2.8M 组合，故 auto 受预算 B 约束、超限 rc=2；proposal 已移出 low-cost 档。
- TSV 列：`combination,degree,count,fraction`（fraction=count/union）。

### 4. k≤64 成本延期（N1）
heatmap/collect/overlap 继承 pan-matrix 的 k≤64（u128 键实现天花板）。k>64 由 `open_leaf_pair_stream` 继承 rc=4 拒绝；新命令**验证继承行为**并断言含 k≤64 限制的消息（参数化 pan-matrix 专用措辞）。大 k 延期为成本决策，重访触发器见 Non-Goals。

### 5. heatmap 基于 svg 原语；smudgeplot 重构推迟（M9）
- heatmap 渲染**直接基于** `src/report/svg.rs` 原语 + 共享 `palette`/`colour_index`/legend-tick 工具（`VIRIDIS_32`/`colour_index`/`legend_value`/`format_legend_tick` 原为 private，已提升为 `pub(crate)` 复用，`src/report/smudgeplot/heatmap.rs`），**不**先重构 smudgeplot。
- smudgeplot helper 抽取重构**推迟**到 venn/upset 确需共享代码时，作为 gated 任务，届时先建**committed SVG 字节金样**（B4）再重构、断言字节一致。
- 备选：抽取-first（最险 Wave-1 前置）——作者选推迟，去掉风险前置。

### 6. 一次加载按访问模式拆分 + preflight 门（M5/M7）
- **pan-matrix** 保留 resident KeyCollection（O(N²) 两两需驻留）。
- **collect/overlap** core 以**流式**访问样本 + 有界计数状态（collect O(U) 并集直方图；overlap O(U) pattern 频表）：collect 按需逐样本加载（同时仅一份样本键驻留，置换 P 次重读）；overlap 非 canonical 输入直接流式 k-way 归并，canonical 输入因需重排而逐样本物化排序键。不要求 N 份完整 KeyCollection 驻留。
- 「一次加载」宣称限定于 pan-matrix flag；overlap 为独立命令，不在 pan-matrix 加载数据流内。
- **preflight 估算门**：加载前用 `peak_rss_bytes_estimate`/`get_current_memory_usage`（`src/database/memory.rs:78`，10MiB fallback）估算；超预算时按定义 rc 拒绝/降级（rc=2 + 提示）。
- **telemetry（M7）**：collect/overlap 支持 `--progress`（stderr 进度行：已处理样本/key 数、预估 RSS）；preflight 公式与触发阈值入 spec；Windows RSS 报 0（跨平台 fallback）。pan-matrix telemetry 保持现状（本变更不改）。

### 7. 输出目的地契约（B3）
- **heatmap**：`--heatmap [FILE]`（可选路径）。仅当 `-o` 为文件时默认派生 `<matrix-stem>.heatmap.svg`；矩阵走 stdout 且未给路径 → rc=2。加载前 precheck（镜像 `precheck_output_path`）；标签经 `svg::escape`；经 `AtomicFileWriter` 原子发布。
- **collect/overlap**：`-o FILE`（默认 stdout）；视图 SVG 经 `--view-out FILE`。冲突矩阵：`--view-out` 无 `--view` → rc=2；`-o` 与 `--view-out` 同路径 → rc=2。`--collect` 短路 matrix/clustering；`--json`/`--no-header` 行为入 spec。

### 8. 输入面（M4）
collect/overlap 继承 pan-matrix 输入 flag：`--min-count`（默认 1）、`-C/--canonical`、`--db-format`、`--file-list`、`--labels`；`.rkdb/.jf/.kmc` 自动检测继承；最小 N（collect N=1 有意义、overlap N≥2）；基数基于过滤/canonical 合并后的保留 key；mixed-k 拒绝继承；overlap `--labels` 命名组合。

## Data Flow

```
pan-matrix:  inputs → open_leaf_pair_stream → resident KeyCollection[N]
             ├─ (default) pairwise matrix → TSV/JSON + cluster tree
             ├─ --heatmap → svg render (values; scale per metric) → AtomicFileWriter
             └─ --collect → pan_collect core (skip matrix) → curve TSV
collect:     inputs → on-demand sample stream → pan_collect core → curve TSV (+envelope)
overlap:     inputs → LabelBits k-way merge (stream / canonical materialize) → presence-pattern freq table
             → combination derivation (explicit/auto+budget) → TSV [+--view svg]
```

## Risks / Trade-offs

- **overlap 成本**：auto 全枚举受预算 B=100000 约束，大 N/degree rc=2；非 low-cost。缓解：显式 `--combinations` 精确求少量组合。
- **collect 信封成本**：P 次置换 × 归并；P 上限 1000 + preflight 提示。
- **双入口成本不对称**：`--collect` 跳过矩阵消除 O(N²) 浪费；parity 限定规范化契约。
- **heatmap 标度**：shared 计数跨对角主导，用 log；similarity 固定 [0,1]。渲染 `values`，metric+scale+containment 方向入标题/legend。
- **重构推迟**：heatmap 直接基于 svg 原语，短期可能有少量重复 palette 代码；venn/upset 需要时再抽取（带字节金样门）。
- **N>256**：硬上限继承 256；动态 bitset 需实证需求，延期。

## Alternatives Considered

- **collect 信封**：brief（concepts_brief.md）曾把多置换信封列为延期；作者在 draft 决定 C 纳入双入口+曲线，review 后决定 **B1=b 完整定义信封契约**（`--permutations`/min-max/splitmix64）。**反转记录**：从「延期信封」到「纳入并完整定义」，理由是 openness 曲线无信封难以判断采样充分性，且 splitmix64 先例使成本可控。
- **overlap 算法**：曾考虑直接枚举组合计数（N=256,d=3 ≈2.8M/key 增量，不可行）；选 presence-pattern 频表→派生（O(U)），auto 受预算约束。
- **heatmap 抽取时序**：抽取-first vs 推迟；选推迟（去掉最险 Wave-1 前置）。
- **N 上限**：继承 256 vs 动态 bitset；选继承 256（无 N>256 实证）。

## Migration Plan

纯新增命令/flag，无既有行为变更。pan-matrix 默认输出不变；`--heatmap`/`--collect` 为可选。overlap/collect 为新命令。文档（cli-contract、migration、guides）同步。

## Open Questions

- 持久化 presence/absence 索引的开启触发器：TBD（owner=作者）；候选=出现需反复查询大 N 泛基因组 presence 的实证工作流。
