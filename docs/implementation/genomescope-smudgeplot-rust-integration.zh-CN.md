# GenomeScope / Smudgeplot 纯 Rust 集成实施与验收报告

日期：2026-12-19  
项目：`rustkmer` v0.5.0  
交付形态：现有 `rustkmer` 库模块与 `rustkmer profile` / `rustkmer smudgeplot` 子命令，不是独立软件栈。

## 1. 交付范围

本次实现直接落在 `rustkmer` 仓库内：

| 模块 | 已实现能力 |
| --- | --- |
| `src/profile/` | 严格两列直方图解析；1–6 倍性整数划分、refinement/Möbius 系数与 topology；负二项混合及重复序列组合；确定性非线性拟合；标准误、误差率、total/unique/repeat length 估算；多 round/peak/topology 候选比较与诊断 |
| `src/smudgeplot/` | RKDB Hamming-1 配对；canonical class 合并与 oriented-pair 语义；三列 SMU 解析/规范化；局部聚合、fishnet、三阶段 λ 搜索、局部结构重注释、描述性拷贝数摘要 |
| `src/cli/commands/fastq_stats.rs` | 完整 plain/gzip FASTQ 流式审计；reads、bases、read-length bounds、非 ACGT 碱基及总/有效 k-mer 窗口；确定性 JSON |
| `src/cli/commands/histogram.rs` | RKDB 流式读取与 coverage-frequency 聚合；显式零频率行；完整写入后原子发布 |
| `src/cli/commands/lineage_audit.rs` | 独立重扫 FASTQ audit JSON、RKDB 与 histogram；reads/bases/有效窗口、distinct、总观测数及完整频率向量守恒；失败诊断 JSON 与非零退出 |
| `src/cli/commands/profile.rs` | `rustkmer profile` 参数验证、分析及报告调度 |
| `src/cli/commands/smudgeplot.rs` | RKDB/SMU 互斥输入、显式 `-L`、固定/自动 λ 及报告调度 |
| `src/report/` | 纯 Rust SVG、文本、TSV、JSON；输入 SHA-256；临时目录完整写入后重命名；非有限 JSON 数值转为 `null` |
| `docs/guides/`、`docs/examples/` | Genome Profile、Smudgeplot 功能指南及 count → RKDB → profile/smudgeplot 用例 |
| `tests/` | 单元、性质、独立 oracle、真实 fixture、CLI、错误输入、确定性和输出结构测试 |

运行时不调用 GenomeScope、Smudgeplot、R、FastK、matplotlib、外部优化器或参考科学程序。核心和报告均使用 Rust；Python 仅用于开发期独立 oracle 的可复现生成/检查，不由 Cargo 或 rustkmer 执行。

## 2. 关键算法契约

### 2.1 Genome Profile

- 输入为无表头、严格递增的两列无符号整数 `(coverage, frequency)`；空行、注释、额外列、重复或倒退 coverage 均拒绝。
- 拟合目标是变换空间 RSS；候选选择使用 error truncation 后的 `all RSS`，二者在报告中分开保存，不混用。
- 线性 genome-length 参数解析消元；其协方差列保留，用于长度区间传播。
- genome total/unique/repeat 和 error 估算使用完整原始直方图，不只使用拟合截断区间。
- 区间是简单 `estimate ± 2SE` 并施加物理边界；奇异或不可用协方差输出 `NA`/`null`，不伪造零不确定性。
- 高杂合率候选比较采用一致、确定性的规则；没有 bug-for-bug 复刻参考 R 中已定位的返回顺序问题。

### 2.2 Smudgeplot

- RKDB 路径要求显式 `--lower-count/-L`；`--database` 与 `--smu` 互斥。
- 配对前防御性 canonicalize 并合并 reverse-complement class；默认保留当前参考工作流的 oriented-pair 计数，`--canonical-pairs` 可去重。
- 使用排序区间、碱基分组及 Hamming-1 递归枚举；degree filtering、count sum 和 minor coverage 规则有显式配置及 checked arithmetic。
- SMU 是无表头三列无符号整数 `(covB, covA, freq)`，要求 `covA >= covB > 0`、`freq > 0`；重复 cell 合并并确定性排序。
- local peak、local rounded structure 和 fishnet structure 是不同注释；local noise/unassigned 不替代 fishnet label。
- λ 自动搜索为 coarse/medium/fine 三阶段。中、细网格以 `trunc(best)` 为中心，而非浮点 `best`；另检查 half λ。
- 固定 `--lambda` 时不伪造自动搜索，`centrality.tsv/svg` 不生成，JSON 标记 `not_run_fixed_lambda`。
- dominant copy number 是 fishnet pair-frequency 的描述性摘要，不是进化倍性预测。

## 3. CLI 与输出

### 3.1 原生 FASTQ 审计、RKDB histogram 与跨阶段守恒

```bash
rustkmer fastq-stats \
  --kmer-length 31 \
  --input sample_1.fastq.gz sample_2.fastq.gz \
  --output sample.fastq-stats.json

rustkmer count \
  --k 31 --canonical --threads 8 \
  --input sample_1.fastq.gz sample_2.fastq.gz \
  --output sample.k31.rkdb --format binary

rustkmer histogram \
  --database sample.k31.rkdb \
  --output sample.k31.hist

rustkmer lineage-audit \
  --fastq-stats sample.fastq-stats.json \
  --database sample.k31.rkdb \
  --histogram sample.k31.hist \
  --output sample.k31.lineage-audit.json
```

`fastq-stats` 独立于计数器扫描完整 FASTQ；相同样本和 k 下，`totals.valid_kmer_windows` 必须等于 RKDB 的 count 总观测数及 histogram 的 coverage-weighted total。`histogram` 输出从 1 到最大 count 的每个整数 coverage，包括显式零频率行。`lineage-audit` 独立重扫 RKDB 与 histogram，核对 k、reads/bases、有效窗口、distinct k-mers、总观测数以及完整 coverage-frequency 向量；可用 `--expected-reads` / `--expected-bases` 核对发布者元数据。守恒失败时仍写出诊断 JSON，但进程非零退出。三个命令均原子发布且拒绝覆盖既有结果。

### 3.2 Profile

```bash
rustkmer profile \
  --input tests/fixtures/profile/ara_F1_21.hist \
  --output-dir ara-F1.profile \
  --ploidy 2 \
  --kmer-length 21 \
  --lambda 22 \
  --topology 0
```

输出：`summary.txt`、`report.json`、`model.tsv`、`plot.svg`、`plot.log.svg`、`progress.txt`、`candidates.json`。

`model.tsv` 覆盖完整原始直方图，包含有符号 `error_residual`；repeat curve 使用 `max(full-unique,0)`。两张 SVG 的坐标、单位和 y 变换直接写入图内。

### 3.3 Smudgeplot

```bash
rustkmer smudgeplot \
  --smu tests/fixtures/smudgeplot/fmlo.smu \
  --output-dir fmlo.smudgeplot \
  --min-coverage 6 \
  --max-coverage 400 \
  --noise-filter 1000
```

自动 λ 输出：`pairs.smu`、`peaks.sma`、`local_peaks.tsv`、`smudge_report.tsv`、`centrality.tsv`、`centrality.svg`、`smudgeplot.svg`、`smudgeplot.log10.svg`、`smudgeplot.points.svg`、`summary.txt`、`report.json`。前两种 Smudgeplot 图分别是线性和 log10 密度的 40×40 Viridis 热图，第三种保留原散点/fishnet 诊断视图。

输出目录必须不存在；分析、表格和图形全部成功后才发布结果目录。参数或输入错误返回非零状态，不留下伪成功输出目录。

## 4. 独立数值与真实数据验收

### 4.1 Oracle 与 fixture 可追溯性

| 文件 | 内容 | SHA-256 |
| --- | --- | --- |
| `tests/fixtures/profile/ara_F1_21.hist` | Arabidopsis F1，k=21，24,742 个直方图 bin | `bf85c85c762db7a2c580e292735a9ccd9bcd232095ef17fac1c3b4d37ed56778` |
| `tests/fixtures/profile/genomescope_oracle.json` | 独立 p1–p6 系数 oracle | `a2cda43f42807e89fc5fdf7aafe6e95e95a58ae9b5dd47acbf25172f55ec1627` |
| `tests/fixtures/smudgeplot/fmlo_pairs.tsv` | 1,000 行真实 pair coverage | `4528c1312eb6bbe1d9e31f1a1bc42463261f21b8b3d2b31b061c8f4d312b2665` |
| `tests/fixtures/smudgeplot/fmlo.smu` | 独立聚合的 989 个非零 cell，总频率 1,000 | `1ff7d1d099a2c68fe9e114548a8f698119843febaea7ec6df9f880bdbb3b36d9` |

`generate_oracle.py` 只使用 Python 标准库实现整数划分、refinement poset、Möbius inversion 和有序 repeat-block 合并。重新生成 GenomeScope oracle 后与已保存 JSON `cmp` 逐字节一致，两个文件 SHA-256 相同。

`current_workflow_oracle.py` 独立实现局部聚合、严格 fishnet 开区间、mode centrality 和三阶段 λ 搜索。它得到与 Rust 相同的当前排序/all 工作流结果；它不是参考 Smudgeplot/R 的包装器。

Hermes 另写了真实 gzip 双 FASTQ 端到端验收：两条有效读段加一条含 N 读段，在 k=3 时手算得到 3 reads、19 bases、13 个总窗口、10 个有效窗口和 1 个非 ACGT 碱基。`fastq-stats` 必须精确给出这些值，RKDB 总观测数与 histogram 加权总数也必须为 10；canonical 直方图应为 `4→1`、`6→1` 且其余 coverage 1–6 为零频率。该测试不调用任何外部科学软件。

`lineage-audit` 另有 Hermes 独立手工 RKDB 验收：计数 `{1,1,3,5,5,5}` 对应 6 个 distinct、20 个总观测，coverage 2 和 4 必须显式为零；两条 50-base reads 在 k=31 时有 40 个总窗口，其中 20 个有效窗口与手算计数守恒。把 FASTQ audit 的有效窗口独立改为 19 后，命令必须非零退出，且保留 RKDB↔histogram 仍为真的分项诊断，防止“两个派生阶段彼此一致”掩盖上游错误。CodeBuddy job `20261219-133620-codebuddy-f2dc` 只负责实现，以上独立样例与门禁均由 Hermes 审核和执行。

### 4.2 真实 Profile CLI 结果

使用上述 Arabidopsis 命令实际运行，选中 round 4（JSON 零基索引 `round=3`）、topology 0、peak 1，拟合收敛：

| 指标 | 实际结果 |
| --- | ---: |
| lambda | 22.158961220435888 |
| heterozygosity | 0.010396171951758092 |
| repetitiveness `d` | 0.028628444074299805 |
| read duplication / bias | 0.45807803296390737 |
| haploid genome length | 154,970,224.20896918 bp |
| unique length | 103,458,235.2924109 bp |
| repeat length | 51,511,988.91655829 bp |
| read error rate | 0.0034322014948580805 |

公开 GenomeScope 结果只作为合理邻域，不作为逐位 parity 断言。p1–p6 系数则对独立 oracle 逐项使用 `1e-10 * (1 + abs(expected))` 容差验收。

### 4.3 真实 Smudgeplot CLI 结果

| 指标 | 实际结果 |
| --- | ---: |
| normalized SMU cells | 989 |
| pair frequency total | 1,000 |
| lambda | 186.01 |
| dominant structure | AAB |
| AAB fraction | 0.512 |
| dominant descriptive copy number | 3 |
| fishnet unassigned fraction | 0.0 |

三阶段网格边界实际断言为 `(6.05,400.05)`、`(184.1,187.9)`、`(185.81,186.19)`。此前 raw-row-order 诊断的 `198.0 / AAB 0.565` 不属于当前排序/all 工作流；历史 Smudgeplot v0.2.5 的 `207±10` 属于旧 R 估计器，均未冒充当前 Rust 结果。

### 4.4 GitHub heatmap 复刻

以 Smudgeplot 官方 README 示例、当前 Python 绘图代码和 v0.2.5 R 源码为视觉/算法契约，纯 Rust 实现了 40×40 加权二维直方图、32 色 Viridis、firebrick 边际直方图、结构比例、颜色图例及 fishnet 标注。线性图和 log10 图共用同一分析结果；对角线显示频率加倍仅作用于热图颜色，边际直方图保留原始 SMU 频率。没有执行或引入 Python/R/Matplotlib 绘图依赖，也没有添加 KDE 平滑。

最终真实输出中两张热图各有 1,600 个矩阵格，XML 解析通过；浏览器实际渲染确认热区、色带、直方图和文字布局无重叠。λ、AAB 比例、copy number 和 SMU cell 数与热图改造前完全一致。

### 4.5 指定 SRR3265401 双端 FASTQ 端到端验收

本次最终科学验收不再使用 Arabidopsis histogram 或 `fmlo.smu` 作为样本输入。直接输入为项目内 `data/SRR3265401/input/SRR3265401_1.fastq.gz` 与 `SRR3265401_2.fastq.gz`，整个目录由 `.gitignore:237` 的 `/data/SRR3265401/` 排除。

双端整文件发布门禁实际通过：

| 输入 | bytes | ENA MD5 / 实际 MD5 |
| --- | ---: | --- |
| R1 | 421,392,234 | `184b0c1a30be5270561a1e35ddb3088b` |
| R2 | 419,670,791 | `1b505170772b66c6bca6b774734ca069` |

真实命令链为 `fastq-stats → count --k 31 --canonical → stats → histogram → lineage-audit → profile → smudgeplot`，全部科学命令均由 `target/release/rustkmer` 执行。跨阶段审计实际结果：

| 审计项 | 实际值 |
| --- | ---: |
| 双端 FASTQ records | 13,075,986 |
| bases | 1,278,223,010 |
| total k-mer windows | 886,083,486 |
| valid k-mer windows | 885,923,194 |
| RKDB distinct k-mers | 36,843,075 |
| RKDB count observations | 885,923,194 |
| histogram 行数 / max coverage | 25,826 / 25,826 |
| histogram distinct / weighted observations | 36,843,075 / 885,923,194 |

最终 `SRR3265401.k31.lineage-audit.json` 为 `status=pass`，9 项检查全部为 true，包括完整 coverage-frequency 向量相等。首次将 ENA `read_count=6,537,993` 直接作为双端 record 期望时，只有 `expected_reads` 失败；官方 run XML 明确同一数值为 `ENA-SPOT-COUNT`，experiment XML 为 `<PAIRED/>`，两个 mate 又各有 6,537,993 条记录，因此修正的是 orchestrator 的 spot/read 元数据映射：双端期望为 `2×6,537,993=13,075,986`。首次失败报告保留为 `SRR3265401.k31.lineage-audit.spot-as-read-fail.json`，没有修改科学计数来迎合期望。

真实 Profile（显式 `ploidy=2`）选中 round 4、topology 0、peak 2，收敛且无 warnings：lambda=29.9408342868，haploid length=14,047,253.687 bp，unique length=11,108,920.811 bp，repeat length=2,938,332.876 bp，heterozygosity=0.0032404964，read error rate=0.0016706328；full/unique model fit 分别为 0.9784876845/0.9818465709。这里的 `ploidy=2` 是运行参数，不冒充独立倍性判定。

真实 Smudgeplot 从同一 RKDB 以 `--lower-count 12` 运行：自动三阶段 lambda=14.0，15,243 个 normalized SMU cells，pair frequency total=2,779,100，local error/noise/genomic 分别为 346,496/337,699/2,432,604，fishnet unassigned=322,647（0.1326344115）。Dominant descriptive copy number=4、fraction=0.3794534581；AAAB/AABB/3A2B/4A1B/AAB 是不同 fishnet 结构，不能把 copy number=4 写成已证明的进化四倍性。

线性和 log10 40×40 Viridis 热图均由真实 RKDB 生成，并在浏览器中逐图检查主矩阵、边际直方图、Viridis 刻度、结构标注与 λ/error 文本。真实 SVG/TSV/JSON 位于 `data/SRR3265401/results/`；完整命令日志、差异处置与视觉验收记录位于 `data/SRR3265401/logs/`。未运行外部 GenomeScope、Smudgeplot 或 R，因此这些是原生实现及内部独立守恒验收，不是参考软件逐位等价声明。

## 5. 实际执行的质量门禁

在 `/home/forrest/Github/rustkmer` 执行：

```bash
cargo test --all-targets --no-fail-fast
cargo clippy --all-targets -- -D warnings
rustfmt --edition 2021 --config skip_children=true --check \
  src/cli/args.rs src/cli/mod.rs src/cli/commands/mod.rs \
  src/cli/commands/fastq_stats.rs src/cli/commands/histogram.rs \
  src/cli/commands/lineage_audit.rs \
  src/cli/commands/profile.rs src/cli/commands/smudgeplot.rs src/lib.rs \
  src/profile/*.rs src/report/*.rs src/report/smudgeplot/*.rs src/smudgeplot/*.rs \
  tests/fastq_stats_cli.rs tests/histogram*.rs tests/lineage_audit*.rs tests/profile*.rs tests/smudgeplot*.rs
git diff --check
```

结果：

- 全目标测试：35 个测试二进制，**516 passed / 0 failed / 2 ignored**。两个 ignored 是既有的一次性 golden/baseline 生成器；其中 FASTQ/histogram/lineage 定向验收共 23 passed / 0 failed。
- 全目标 clippy：通过，零 warning（在 `-D warnings` 下）。
- `lineage-audit` release 构建成功，CLI help 与实际参数接线已复核。
- 本任务 Rust 文件定向 rustfmt：通过。
- `git diff --check`：通过。
- 两个真实 CLI 在独立临时输出目录再次运行成功；Profile 两张图和 Smudgeplot 四张图均通过 Python 标准库 `xml.etree.ElementTree` 解析。
- 六张图均经浏览器实际渲染和目视检查；修正了大刻度、λ/error-cutoff 标注、右侧 fishnet 标签、热图色带刻度及结构表遮挡问题，数值结果保持不变。
- 两份 JSON 均拒绝 NaN/Infinity constant 后成功解析；报告中的输入 SHA-256 与输入文件实时计算结果一致。
- Profile 两次运行和 Smudgeplot 两次运行的输出文件集合与内容在规范化输出路径后完全一致，确定性断言通过。
- 直接 RKDB CLI 的 `pairs.smu` 与库层 `hetmer_histogram_from_rkdb` 写出结果逐字节一致。

全局 `cargo fmt --all -- --check` 仍会报告任务外既有的 `src/cli/commands/count.rs` 和 `tests/parallel_count_tests.rs` 格式差异。本次没有为追求全绿而改写这些用户/既有文件；本任务文件已单独验证。

文档配置使用兼容 MkDocs `!!python/name` 标签的加载器解析成功，新增的三个导航目标均存在。当前环境没有 `mkdocs` 可执行文件，因此未声称完成全站构建；原配置已有 6 个无关导航目标缺文件（developer guide 2 个、tutorials 4 个），本次未越界修改。

## 6. 边界与未声称事项

- 未执行 GenomeScope、Smudgeplot、R 或参考科学实现，因此不声称与参考软件逐位一致。
- 已验证的是独立公式 oracle、合成/性质测试、公开真实数据合理邻域、当前明确记录的 Smudgeplot 工作流，以及 CLI/报告契约。
- Smudgeplot 的 descriptive copy number 不能解释为进化倍性；duplication/paralog、重复序列、coverage bias、error 和 homolog divergence 均可能影响结果。
- 收敛不等于生物学结论正确；应结合候选诊断、标准误、残差、fishnet/local 差异及 warnings 解释。
- 本次没有创建 git commit，也没有覆盖 `.gitignore`、`.planning`、`src/database/format.rs` 等无关已有修改。
