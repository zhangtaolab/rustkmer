<!-- generated-by: gsd-doc-writer -->
# RustKmer

[![CI](https://github.com/zhangtaolab/rustkmer/actions/workflows/ci.yml/badge.svg)](https://github.com/zhangtaolab/rustkmer/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Version](https://img.shields.io/badge/version-1.0.0-blue.svg)](Cargo.toml)
[![Rust](https://img.shields.io/badge/rust-1.87%2B-orange.svg)](https://www.rust-lang.org)
[![Python](https://img.shields.io/badge/python-3.10%2B-blue.svg)](pyo3/pyproject.toml)

RustKmer 是用 Rust 编写的高性能 k-mer 计数、查询与分析工具包（纯 Rust 实现，不链接 C/C++ 库）。它提供两个共享同一核心库的入口：命令行工具 `rustkmer`（基于 clap）和 Python 扩展模块 `pyrustkmer`（基于 PyO3）。面向需要在基因组规模上计数、查询、合并、过滤和分析 k-mer 的生物信息学用户。

- 支持 k = 1–256（k ≤ 64 为 `u128` 编码 `.rkdb`；k = 65–256 为 512 位 `BigKmer` 大 k 容器 `RKDBK1`），可选用 canonical 形式计数
- `count`/`merge` 默认输出排序的 **RKDB v3**（u64 计数、固定桶索引），支持 mmap/在线二分点查，无需整体预加载；可选 `--compress-blocks` 输出压缩态可直接随机点查的 `codec=zlib-blocks` 库
- 输入自动识别 FASTA/FASTQ（按内容 magic 识别，不依赖扩展名）、`.bam`/`.sam`（纯 Rust BGZF 解码），支持未压缩与 `.gz` / `.bz2` / `.xz` / `.zst` 压缩；一次可传多个文件、目录、列表文件或 stdin
- 支持通配符 `N`、汉明距离突变容忍和位置特异突变的模糊查询；前缀与混合模式查询；按参考库过滤/修剪/掩码 reads 的 `filter-reads`
- 支持 `jellyfish`（`.jf`）、KMC（`.kmc_pre`/`.kmc_suf`）与 KFF（`.kff`）格式读取互操作及 `.rkdb`/`.jf`/`.kff` 无损转换（`convert`）
- 内置精确频谱直方图（`histogram`）与低内存 ntCard 近似直方图（`histogram --approximate`），以及 GenomeScope 2.0 模型拟合（`profile`）、Smudgeplot 分析（`smudgeplot` / `smudgeplot-cutoff`）和多样本共享 k-mer 矩阵与层次聚类（`pan-matrix`）
- 集合代数（交并差、阈值、相似度，`algebra`）、PyO3 原生 Python API（支持释放 GIL 并发调用）

> **只想快速查“某个功能有没有、该敲哪条命令”？** 直接翻到下方 **[功能速查总表（已实现与未内置功能对照）](#功能速查总表已实现与未内置功能对照)**：每条已支持功能都附了可直接复制的命令示例，未内置或有限制的功能也单独列明了边界与替代做法。

## 系统要求

- Rust 1.87 或更高版本（`Cargo.toml` 的 `rust-version = "1.87"`；仓库 CI 使用 `dtolnay/rust-toolchain@stable` 做门禁检查）
- Python 3.10 或更高版本（仅构建/使用 `pyrustkmer` 时需要；`pyo3/pyproject.toml` 声明 `requires-python = ">=3.10"`）
- Linux、macOS 或 Windows；CI 在三个平台上运行根 crate 测试与 PyO3 wheel 构建
- 构建 Python 扩展还需要 `maturin >= 1.0, < 2.0` 和系统链接器（linker，如 `cc`/gcc/clang 或 Xcode Command Line Tools；Rust 核心本身为纯 Rust，不依赖外部 C/C++ 算法库）

### 第一步：安装 Rust 与 Cargo（如果尚未安装）

RustKmer 通过 Cargo 构建，因此需要先安装 Rust 工具链（自带 `rustc` 与 `cargo`）。推荐使用官方 `rustup`：

```bash
# 下载并运行 rustup 安装脚本（Linux / macOS；Windows 请下载 rustup-init.exe，见 https://rustup.rs）
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# 激活当前 shell 的 Cargo 环境变量（新开终端会自动加载）
source "$HOME/.cargo/env"

# 验证 rustc 与 cargo 安装成功
rustc --version
cargo --version
```

如果系统已安装 Rust，确认 `rustc --version >= 1.87.0` 即可。更多环境、镜像源与离线构建配置见 [INSTALL.md](INSTALL.md)。

## 安装

### 从源码构建 CLI

```bash
git clone https://github.com/zhangtaolab/rustkmer.git
cd rustkmer
cargo build --release --locked
./target/release/rustkmer --version
```

如果希望把 `rustkmer` 命令直接安装到 Cargo 的 bin 目录（默认 `~/.cargo/bin/rustkmer`，已在 `PATH` 中）：

```bash
cargo install --path . --locked
```

### 从源码构建 Python 扩展

```bash
cd pyo3
python3 -m venv .venv
source .venv/bin/activate          # Windows: .venv\Scripts\activate
pip install 'maturin>=1.0,<2.0'
maturin develop --release
python -c "from pyrustkmer import PyCounter; print('pyrustkmer ready')"
```

`pyrustkmer` 的运行时依赖是 `numpy >= 1.21`，由 `pyo3/pyproject.toml` 声明。

### 从 PyPI 安装（暂未开放）

`pyrustkmer` **目前尚未发布到 PyPI**（项目外部发布暂缓中，请勿直接执行 `pip install pyrustkmer` 以免安装到同名第三方包）。现阶段请使用上方源码构建方式安装 Python 扩展。

### 验证安装

```bash
rustkmer --version
rustkmer count --help
rustkmer --help   # 查看全部子命令列表
```

## 功能速查总表（已实现与未内置功能对照）

> 不知道“这个功能 RustKmer 有没有、怎么敲命令”时直接查本节。
> **定位原则**：RustKmer 只对标并内置 **k-mer 功能本身**，输入就是常规测序序列（FASTA/FASTQ、`.gz`/`.bz2`/`.xz`/`.zst` 压缩，以及 `.bam`/`.sam`）和自有数据库 `.rkdb`；**不以兼容其他软件的文件格式为目标**（不需要先拿 Jellyfish/KMC/FastK 生成中间库或格式）。
> 详细参数与退出码见 [`docs/cli-contract.md`](docs/cli-contract.md)。

### 三条典型任务工作流（只要原始测序文件就能直接跑完）

1. **估计基因组大小、杂合率、重复率（GenomeScope 式）**：
   ```bash
   rustkmer histogram -i sample_R1.fq.gz sample_R2.fq.gz -k 31 -C -o k31.histo
   rustkmer profile -i k31.histo -k 31 -p 2 -o genome_scope_out    # 二倍体 -p 2，三倍体 -p 3
   ```
2. **倍性 Smudgeplot 信号分析（AB / AAB 等结构占比，无需 FastK 或官方 smudgeplot 文件）**：
   ```bash
   rustkmer count -k 31 -C -i sample_R1.fq.gz sample_R2.fq.gz -o sample_k31.rkdb
   rustkmer smudgeplot --database sample_k31.rkdb --auto-lower-count -o smudge_out
   ```
3. **多个样本/克隆之间的共享 k-mer 矩阵与聚类分组（PanKmer 核心统计功能）**：
   ```bash
   rustkmer count -k 31 -C -i s1.fq.gz -o s1.rkdb
   rustkmer count -k 31 -C -i s2.fq.gz -o s2.rkdb
   rustkmer count -k 31 -C -i s3.fq.gz -o s3.rkdb
   rustkmer pan-matrix -i s1.rkdb s2.rkdb s3.rkdb --metric jaccard --cluster --tree-output groups.nwk -o matrix.tsv
   ```

### ✅ 已实现的 k-mer 与基因组特征功能（命令可直接复制使用）

通用输入：读取序列的命令支持 FASTA/FASTQ、`.gz` / `.bz2` / `.xz` / `.zst` 压缩（按内容魔数识别，不看后缀）、多文件 `-i a.fq.gz b.fq.gz`（双端 R1/R2 一起传，各文件独立计数、不跨文件拼接）、`--file-list` 列表文件、目录 `-d`，以及直接读取 `.bam`（纯 Rust 解码，无需 samtools 转换）和 `.sam`。

| 功能 | 命令示例 | 关键说明与默认值 |
|---|---|---|
| **K-mer 计数** | `rustkmer count -k 31 -i pair1.fq.gz pair2.fq.gz -o db.rkdb -t 16` | **默认非 canonical**（要合并正反链加 `-C`）；默认写自有 **RKDB v3**（精确 u64 计数）；`-o` **必填**；默认允许覆盖（`count` 没有 `--overwrite`/`--no-clobber` 标志，传入报 rc=2） |
| **按预设语义计数** | `rustkmer count --preset jf -i reads.fq.gz -o out.rkdb` 或 `rustkmer count --preset kmc ...` | `--preset jf` = 非 canonical + min-count=1；`--preset kmc` = canonical + min-count=2（精确计数不截断）；显式传的参数优先 |
| **小体积压缩库 + 直接在线点查** | `rustkmer count -k 31 -i reads.fq.gz -o small.rkdb --compress-blocks` | 压缩块库实测约 3–7 B/键；不解压就能直接被 `query`、`histogram`、`smudgeplot`、`merge`、`dump` 等读取 |
| **单条 / 多键精确点查** | `rustkmer query db.rkdb GGCCATGGACTTAAAAGTAGATGCCTTGGTT` | 返回出现次数；**默认免整库预加载**（大库只占数 MiB 内存、mmap 直查）；要强制加载进内存加 `-l` |
| **批量点查** | `rustkmer query db.rkdb -b keys.txt` | 每行一个 k-mer；同样默认免预加载；`-f tsv`/`plain`/`json` 选输出格式；`--unique-keys` 去重统计 |
| **K-mer 汇总统计** | `rustkmer stats db.rkdb` | 输出 distinct、total、min/max/mean/median 等汇总统计 |
| **精确频谱直方图**（每个出现次数对应多少种 k-mer） | `rustkmer histogram --database db.rkdb -o k31.histo` 或 `rustkmer histogram -i r1.fq.gz r2.fq.gz -k 31 -C -o k31.histo` | 输出标准两列 `coverage<TAB>frequency`；默认拒绝覆盖已有文件（rc=3） |
| **低内存近似频谱直方图** | `rustkmer histogram -i reads.fq.gz -k 31 --approximate -t 20 -o approx.histo` | 内置纯 Rust ntCard 流式估计算法，峰值内存约 130 MiB，支持 `-t` 多线程且结果完全确定 |
| **基因组大小 / 杂合率 / 重复率估计** | `rustkmer profile -i k31.histo -k 31 -p 2 -o gs_out` | **内置 GenomeScope 2.0 核心数学的纯 Rust 实现**，不需要装 R 或外部模型；`-p` 支持 `1..=6`；输出 `haploid_length`、`total_heterozygosity`、`repetitiveness` 等；`gs_out` 不存在则创建、已存在空目录可复用，非空目录需 `--overwrite`（否则 rc=3） |
| **Smudgeplot 杂合 k-mer 对提取与结构占比** | `rustkmer smudgeplot --database db.rkdb -L 10 -o sm_out` | 从 `.rkdb`（v2/v3/压缩块）直接提取 Hamming-1 k-mer 对，输出 `AB`、`AAB` 等结构占比与 SVG 图；`--database` 模式需指定 `-L` 或使用 `--auto-lower-count` |
| **自动估计低频阈值 L / U** | `rustkmer smudgeplot-cutoff k31.histo L` 或全流程自动 `smudgeplot --database db.rkdb --auto-lower-count -o sm_out` | 内置官方 smudgeplot `cutoff` 同款启发式算法（第一局部极小 × 1.25、下限 10）；`smudgeplot-cutoff` 默认 stdout 打印整数，`--format json` 输出详情 |
| **多样本共享 k-mer / 相似度矩阵与层次聚类** | `rustkmer pan-matrix -i s1.rkdb s2.rkdb s3.rkdb --metric jaccard --cluster --tree-output tree.nwk -o mat.tsv` | 支持 `shared`（默认）/`jaccard`/`weighted-jaccard`/`containment`；`--min-count` 过滤 singleton；输出带标签 TSV、`--no-header` 纯方阵或 `--format json`；内置 `average/complete/single` 层次聚类与 Newick 树 |
| **泛基因组热图 / openness 曲线 / 多集合重叠** | `rustkmer pan-matrix -i s1.rkdb s2.rkdb --heatmap -o mat.tsv`；`rustkmer collect -i s1.rkdb s2.rkdb s3.rkdb --seed 42`；`rustkmer overlap -i s1.rkdb s2.rkdb s3.rkdb --view upset --view-out ov.svg` | 热图（similarity 固定 `[0,1]`、shared log10）；collect 增量并集曲线 + 可选置换信封（`--permutations` 默认 100 上限 1000）；overlap presence-pattern 组合计数（N≤256、`--max-degree` 默认 3 上限 6、预算 100000）+ venn/upset 薄视图 |
| **两两 Jaccard 相似度** | `rustkmer algebra "similarity(jaccard, a.rkdb, b.rkdb)"` | 不带 `-o` 直接打印统计（共享数 `num`、分母 `den`、相似度 `value`）；另有加权 Jaccard |
| **集合运算（交、并、差、计数合并）** | `rustkmer merge a.rkdb b.rkdb -o sum.rkdb` 或 `rustkmer algebra "subtract(a.rkdb, b.rkdb)" -o diff.rkdb` | `merge` 默认 sum；`algebra` 支持 23+ 种算子自由嵌套（如 `"subtract(sum(a.rkdb, b.rkdb), bg.rkdb)"`）；`filter` 子命令按计数阈值筛 k-mer |
| **按参考库过滤测序 reads** | `rustkmer filter-reads -r ref.rkdb -i reads.fq.gz -o kept.fq --min-kmers 2` | 支持整数或比例阈值；`--trim` 在首个无效 k-mer 处截断、`--hard-mask` 将无效位置打成 N；参考库用 `.rkdb` |
| **模糊 / 容错检索（N 通配 + 碱基错配）** | `rustkmer fuzzy-query db.rkdb "GGCCATGGACTTAAAAGTANATGCCTTGGTT"` | 查询里的 `N` 自动当通配符（匹配 A/C/G/T、不计错配数）；加 `-m 2` 额外允许 2 个碱基替换（`-m` 默认 `0`）；支持批量查询 |
| **大 k 计数与查询（`k = 65..=256`）** | `rustkmer count -k 100 -i reads.fq.gz -o k100.rkdb` | 自动使用自有 RKDBK1 大 k 格式（约 27 B/键），支持 `query`、`histogram`、`dump`、`merge`、`info`；`count --compress-blocks` 暂限 `k ≤ 64` |
| **直接对测序仪 BAM 计数** | `rustkmer count -i hifi.bam -k 31 -o bam.rkdb` | 纯 Rust BGZF/BAM 解码、不依赖 htslib 或 samtools；自动跳过 secondary/supplementary 比对记录 |
| **Python 原生接口（PyO3 直接调 Rust）** | `from pyrustkmer import PyCounter, PyDatabase, algebra, algebra_similarity, filter_expr` | `PyDatabase` 支持查询/前缀/模糊/导出并释放 GIL；`PyCounter.save_database(f, format_version=3)` 写 v3；`algebra` 直接算集合 |

*注：仓库中既有的 `.jf`、`.kmc`、`.kff` 格式读取与转换接口作为历史附带工具保留可用（例如在部分命令中用 `--db-format` 指定），但**不属于本工具的功能定位与推荐工作流**，新功能均围绕自有 `.rkdb` 与原始序列展开。*

### ❌ 未内置 / 🟡 有边界的功能（按功能维度划分，与文件格式无关）

| 功能需求 | 状态 | 说明与替代做法 |
|---|---|---|
| **直接给出“该样本唯一确定的进化倍性”结论** | 🟡 给结构占比，不给绝对定论 | `smudgeplot` 给出结构占比与 2n/3n/4n 描述性模型支持权重（`ploidy_model_summary`），`profile` 给出指定倍性下的基因组/杂合模型拟合；最终倍性判定需结合二者与实验证据 |
| **`k > 256` 的极长 k-mer** | ❌ 不支持 | `count`/`histogram -k` 支持 `1..=256`；`compact` 引擎限 `k ≤ 32`；`profile` 和 `fastq-stats` 的 `-k` 限 `1..=64`；超限报 `rc=2` |
| **序列比对与基于比对的覆盖深度统计**（minimap2、bwa、PAF 过滤、覆盖深度均值/中位数） | ❌ 非 k-mer 功能，未内置 | 若用于倍性/亚基因组分析，推荐直接用上面的 k-mer 路线（`count` + `profile` / `smudgeplot`）无需比对；若一定要按坐标统计比对深度，仍需 minimap2/samtools 等比对工具 |
| **从头组装、Hi-C 挂载与 scaffolding 与去冗余**（组装、图构建、 scaffolding、Hi-C 分箱挂载、重复 contig 去除） | ❌ 非 k-mer 库功能，未内置 | 属于组装器/挂载流程（如 Flye、hifiasm、3D-DNA、ntLink、purge_dups 等）的工作，不是 k-mer 计数工具的职责 |
| **组装序列纠错、基因预测与 BUSCO 完整性评估** | ❌ 非 k-mer 功能，未内置 | 依赖蛋白/基因预测模型与参考基因库，属于组装后评估工具 |
| **重复序列注释、基因结构注释与基于序列比对的污染筛查** | ❌ 非 k-mer 功能，未内置 | 需专用注释流程与序列数据库比对 |
| **完整测序质控 HTML 报告（碱基质量分布、接头污染图等）** | 🟡 有基础序列统计，无 HTML 质控报告 | `rustkmer fastq-stats -i reads.fq.gz` 已支持快速统计 reads 数、总碱基数、N50/平均长度/GC 等基础指标；完整图表质控需 FastQC 等工具 |
| **按序列 ID 提取/去重序列、环状序列旋转起点** | ❌ 序列编辑功能，未内置 | 属于通用 FASTA/FASTQ 序列编辑操作；按参考 k-mer 筛选/截断/掩码序列请用 `filter-reads` |

## 快速开始
## 快速开始

### CLI

```bash
# 1. 计数并生成默认排序的 RKDB v3 数据库（-k 与 -o 均为必填）
rustkmer count -k 21 --threads 8 -i genome.fa -o genome_k21.rkdb

# 双端 Illumina .fq.gz 直接一次传入（R1/R2 多文件用空格并列，也可重复写 -i）
rustkmer count -k 31 -C -t 32 -i LM_wgs_pair1.fq.gz LM_wgs_pair2.fq.gz -o LM_wgs_k31.rkdb

# 2. 查询单个 k-mer（默认即在线点查，不把整库读入内存；返回 <kmer>\t<count>）
rustkmer query LM_wgs_k31.rkdb GGCCATGGACTTAAAAGTAGATGCCTTGGTT

# 3. 生成 GenomeScope 兼容的两列频谱直方图（对标 jellyfish histo）
rustkmer histogram --database LM_wgs_k31.rkdb -o LM_k31.histo

# 4. 查看数据库统计与元信息
rustkmer stats LM_wgs_k31.rkdb
rustkmer info LM_wgs_k31.rkdb
```

**输入文件规则（`count` / `histogram -i` / `fastq-stats`）**：
- 支持 FASTA（`.fa`/`.fasta`）和 FASTQ（`.fq`/`.fastq`），**按文件内容魔数识别格式与压缩**，不依赖扩展名后缀。
- 压缩格式：未压缩、`.gz`（gzip）、`.bz2`（bzip2）、`.xz`（xz）和 `.zst`（zstd）均可直接读取，无需先解压；多文件混合压缩格式也可一次传入。
- 测序记录格式：还支持直接读取 `.bam`（纯 Rust BGZF 解码）和 `.sam` 文本比对文件，跳过 secondary/supplementary 比对记录。
- 多文件与双端数据：`-i a.fq.gz b.fq.gz` 或 `-i a.fq.gz -i b.fq.gz` 等价，**每个文件中的 reads 独立按窗口计数，不跨文件配对拼接**（对双端 R1/R2 就是把两端 reads 放在一起各自统计 k-mer，与 Jellyfish/KMC 的多文件输入语义一致）；也可用 `-d <目录>` 扫描目录、`--file-list <列表文件>` 按行传文件路径、`@列表文件`、逗号分隔列表，或 `-` 读 stdin（stdin 最多一次）。
- 输出要求：`-o/--output` **必填**（`-o -` 表示写到 stdout）。默认 `--sort`（`--sort` 是保留的空操作参数），`--no-sort` 写未排序库（仅 v2）。

`count` 默认输出排序的 RKDB v3（精确 `u64` 计数）；如需 legacy v2（`u32` 计数）显式传 `--format-version 2`（`--engine compact` 未指定时默认 v2）。`count` 默认**允许覆盖**已存在的输出文件（注意备份）。

### Python

```python
from pyrustkmer import PyCounter, PyDatabase, LoadMode

# 计数并保存为排序数据库
counter = PyCounter(21, canonical=True)
counter.add_from_fasta("genome.fa")
counter.add_sequence("ACGTACGTACGTACGTACGTACGT")
stats = counter.get_stats()
print(stats.unique_kmers, stats.total_kmers)
counter.save_database("genome_k21.rkdb")

# 加载数据库并查询
db = PyDatabase("genome_k21.rkdb", LoadMode.Preload)
result = db.query_exact("ATGCGATGCTAGCGCTAGCTA")
print(result.found, result.count)
```

## 使用示例

### 批量查询与模糊查询

```bash
# 从 FASTA 中提取 k-mer 并批量查询
rustkmer query genome_k21.rkdb --sequence queries.fa -o results.txt

# 从文本文件读取 k-mer（每行一个）
rustkmer query genome_k21.rkdb --batch kmers.txt

# 通配符查询：N 匹配 A/T/C/G（模式长度需与 k 一致，最多相差 3）
rustkmer fuzzy-query genome_k21.rkdb "ATNNGTACGTACGTACGTACG"

# 突变容忍查询（汉明距离上限 2）
rustkmer fuzzy-query genome_k21.rkdb "ATCGATCGATCGATCGATCGA" -m 2

# 批量模糊查询并输出 CSV
rustkmer fuzzy-query-batch genome_k21.rkdb -s patterns.txt -o results.csv -f csv --include-headers
```

模糊查询的模式长度需与数据库 k 值匹配：CLI 允许相差不超过 3（不足时用 `N` 补齐、超出时截断），Python 绑定要求严格相等。

### 前缀与混合查询

```bash
# 前缀查询（前缀长度必须小于 k）
rustkmer prefix-query genome_k21.rkdb -x ATG

# 使用 pattern 参数
rustkmer prefix-query genome_k21.rkdb -p ATG

# 混合模式：前缀中夹带 N 通配符
rustkmer prefix-query genome_k21.rkdb -p "ATAC{N5}ACAC" --hybrid
```

### 合并数据库

```bash
# 基本合并（至少两个输入）
rustkmer merge -i part1.rkdb part2.rkdb -o merged.rkdb

# 限制合并内存预算并显式选择流式合并
rustkmer merge -i part1.rkdb part2.rkdb -o merged.rkdb \
  --max-memory 32GB --merge-mode streaming
```

### Python：前缀查询与模糊查询

```python
from pyrustkmer import PyDatabase, PyFuzzyQuery, PyPrefixQuery, LoadMode

db = PyDatabase("genome_k21.rkdb", LoadMode.Preload)

# PyDatabase.query_prefix 返回 PyPrefixQueryResult
prefix = db.query_prefix("ATG")
print(prefix.total_matches, prefix.matches)

# 独立的查询引擎返回 dict[str, int]
engine = PyPrefixQuery("genome_k21.rkdb")
matches = engine.query_prefix("ATG")
print(len(matches))

# 模糊查询
fuzzy = PyFuzzyQuery(db)
result = fuzzy.query_fuzzy("ATNNGTACGTACGTACGTACG", max_mutations=0)
print(result.total_matches)
for match in result.get_top_matches(5):
    print(match.kmer, match.count)
```

`LoadMode` 提供三种加载方式：

| 模式 | 行为 | 适用场景 |
|------|------|----------|
| `LoadMode.Preload` | 预先加载记录到内存（统一核心 `DatabaseReader`） | 小/中数据库、高频随机点查 |
| `LoadMode.MemoryMapped` | 通过 OS 内存映射直接读数据库文件 | 大库精确/批量/前缀/模糊查询，内存开销低 |
| `LoadMode.Lazy` | 通过映射页按需加载（前期内存占用最低） | 超大数据库、低频按需访问 |

三种 `LoadMode` 均委托同一个核心 `DatabaseReader`，`query_exact`、`query_exact_batch`、前缀、模糊、导出和统计等接口在三种模式下都可用且结果一致（支持 `.rkdb` v2/v3；外部 `.jf` 等容器经 `convert` 转换后使用）。

## 命令参考

运行 `rustkmer --help` 可查看完整子命令；运行 `rustkmer <子命令> --help` 查看该命令全部参数。

| 命令 | 作用 |
|------|------|
| `count` | 统计序列文件中的 k-mer（支持 FASTA/FASTQ、`.gz`/`.bz2`/`.xz`/`.zst`、BAM/SAM、多文件），写出 `.rkdb`（默认 v3）、大 k `RKDBK1` 或文本 |
| `query` | 从数据库（`.rkdb`、`.jf`、`.kmc`、`.kff`、`RKDBK1`）查询单个/批量 k-mer、按序列查命中，或进入交互模式（默认免全量预加载） |
| `histogram` | 输出精确两列频谱直方图（对标 `jellyfish histo`）或 `--approximate` ntCard 低内存近似直方图 |
| `profile` | 基于两列频谱直方图的 GenomeScope 2.0 模型拟合（估计基因组大小、杂合率、重复率等，支持倍性 1–6） |
| `smudgeplot` | Smudgeplot 杂合 k-mer 对（hetmers）提取、倍性结构信号分析与图表报告 |
| `smudgeplot-cutoff` | 从频谱直方图自动估计 Smudgeplot 的 L（下限）或 legacy U 阈值（对标官方 `smudgeplot cutoff`） |
| `pan-matrix`（别名 `shared-matrix`） | 计算多个 k-mer 库之间的两两共享 k-mer 数/相似度矩阵，并可做层次聚类输出 Newick 树；`--heatmap` 渲染 SVG 热图、`--collect` 输出 openness 曲线 |
| `collect` | 多样本 k-mer 收集（openness）曲线：增量并集基数随样本加入的增长，可选 seeded 置换信封（对标 PanKmer collect） |
| `overlap` | 有界多集合 k-mer 重叠基数：presence-pattern 频表派生组合计数，可选 venn/upset 视图（对标 PanKmer/FastK 多集合可视化） |
| `filter-reads` | 按参考 k-mer 库过滤、修剪（`--trim`）或掩码（`--hard-mask`）FASTA/FASTQ/BAM reads（对标 `kmc_tools filter`） |
| `filter` | 对单个 k-mer 库按阈值/一元表达式筛选子集 |
| `algebra` | 多库集合代数表达式（交、并、差、和、阈值、相似度 `similarity(...)` 等） |
| `merge` | 合并多个兼容的 k-mer 数据库（默认求和、默认输出 v3） |
| `convert` | 无损转换 `.rkdb`（v2/v3/压缩块）、`.jf`、`.kff` 与文本格式，含整库 gzip 归档压缩/解压 |
| `stats` | 输出数据库统计信息（文本/JSON/CSV/TSV） |
| `info` | 输出数据库头部元信息（含版本、codec、k、canonical 等） |
| `dump` | 将数据库导出为文本或 FASTA（非无损计数导出） |
| `fuzzy-query` | 通配符 `N`/突变容忍的单条模糊查询 |
| `fuzzy-query-batch` | 从文件批量执行模糊查询 |
| `prefix-query` | 对排序数据库执行前缀或混合模式查询 |
| `fastq-stats` | 统计 FASTQ 的 reads 数、碱基数与有效 k-mer 窗口数（带血缘 SHA-256） |
| `lineage-audit` | 核验 FASTQ、`fastq-stats` 报告、k-mer 库与频谱直方图之间的血缘一致性 |

### `count`

```bash
rustkmer count -k <K> (-i <INPUT>... | -d <DIR>) -o <OUTPUT> [OPTIONS]
```

- `-k, --k <SIZE>`：**必填**，k-mer 大小 `1–256`（`k ≤ 64` 输出 `.rkdb`；`k = 65–256` 自动走大 k 引擎输出 `RKDBK1` 容器）。`-k 0` 或 `-k > 256` 报 `rc=2`
- `-i, --input <FILES>...`：输入文件，**一次可传多个**（空格并列或重复 `-i` 均可），也可传 `@列表文件` 或逗号分隔列表；支持未压缩及 `.gz`/`.bz2`/`.xz`/`.zst` 的 FASTA/FASTQ，以及 `.bam`/`.sam`；与 `-d`/`--file-list` 互斥
- `--file-list <FILE>`：从列表文件读取输入文件路径（每行一个，`#` 注释和空行忽略，相对路径相对于列表文件所在目录解析）
- `-d, --directory <DIR>`：处理目录中的文件（与 `-i` 互斥）；`-s, --select` 为交互选择文件（**不是**哈希表大小！JF 的 `-s` 在 RK 是 `--size`）；`--no-recursive` 关闭默认递归搜索
- `-o, --output <FILE>`：**必填**，输出文件路径；`-o -` 表示写到 stdout（二进制输出到管道请自行重定向）
- `-C, --canonical`：按 canonical 形式（正反链最小者）折叠计数（默认关闭，即非 canonical；KMC/JF 对齐需求见 `--preset`）
- `--format-version <2|3>`：`.rkdb` 二进制版本，默认 `3`（精确 `u64` 计数）；`--engine compact` 未指定时默认 `2`；`k > 64` 不支持指定该参数
- `--compress-blocks`：输出压缩块库（`.rkdb` v3 `codec=zlib-blocks`），**压缩状态下可直接随机点查**（比平面 v3 体积更小；不能与 `--format-version 2`、`--engine compact`、`-o -` 同用，报 `rc=2`）
- `--engine <countengine|compact|bucket>`：计数后端（默认 `countengine`；`compact` 适合 `k ≤ 32` 且无内存预算参数；`bucket` 为前缀分桶外存预算执行器）
- `--memory <SIZE>`：外存精确计数内存预算（如 `2GiB`、`16GB`、`50%`），自动路由到预算执行器，最低 `4 MiB`，不能与 `--engine compact` 或 `--no-sort` 同用（`rc=2`）
- `--preset <kmc|jf>`：非破坏性兼容预设（`kmc` 补默认 `canonical=true, min-count=2`，**不做** `-cs255` 饱和截断；`jf` 补 `min-count=1`、默认非 canonical）；显式传 `-C`/`-L` 等参数优先；不传该参数行为完全不变
- `-L, --min-count <N>` / `-U, --max-count <N>`：按 k-mer 计数下限/上限过滤（注意 `--max-count` 是**过滤删除**大于 N 的键，不是 KMC `-cs` 的饱和截断）
- `--format <binary|text>`：输出格式（默认 `binary`；`--format text` 仅支持 `k ≤ 64` 且不能与 v3 同用，输出文本时需配 `--format-version 2`）
- `--size <SIZE>`：哈希表初始容量提示，默认 `1000000`
- `-t, --threads <N>`：并行线程数；优先级 `--threads` > `RUSTKMER_THREADS` > `RAYON_NUM_THREADS` > 全部核心
- `--no-sort`：输出未排序数据库（仅 v2；不能与 `--memory` 同用）；`--sort` 是默认开启排序的兼容空操作参数
- 覆盖行为：默认**允许覆盖**已存在的 `-o` 文件；`count` **没有** `--overwrite` 或 `--no-clobber` 标志（传之报 `rc=2`）

### `query`

```bash
rustkmer query <DATABASE> [KMERS]... [OPTIONS]
```

- `<DATABASE>`：位置参数数据库路径（支持 `.rkdb` v2/v3/压缩块、`.jf`、`.kmc`、`.kff`、`RKDBK1`；`--db-format <auto|rkdb|jf|kmc|kff>` 可强制指定）
- 位置参数 `KMERS...`：直接查询的一个或多个 k-mer（如 `query db.rkdb ACGT... TTGG...`）
- `-b, --batch <FILE>`：从文本文件读取要查询的 k-mer 列表（每行一个 k-mer）
- `-s, --sequence <FILE>`：从 FASTA/FASTQ/BAM 序列文件中提取 k-mer 并查询（`--unique-keys` 每个不同 k-mer 只输出一次；`--per-read` 改为按 read 输出命中统计）
- `--file-list <FILE>`：在 **`--per-read`** 模式下从列表文件读取多个序列文件路径（非 `--per-read` 时传 `--file-list` 报 `rc=4`；批量 k-mer 列表请用 `-b`）
- `-o, --output <FILE>`：输出文件，默认 stdout；`-f, --format <tsv|plain|json|csv>` 输出格式（默认 `tsv` 为 `kmer<TAB>count`；`plain` 仅计数列；`--per-read` 仅支持 `tsv|json|csv`）
- `-i, --interactive`：从 stdin 交互式输入 k-mer 查询
- **内存加载方式（重要默认值变更）**：
  - **默认所有模式（位置参数、`-b`、`-s`、交互、`--per-read`）均不整库预加载**（`preload=false`），直接使用 mmap/在线二分索引/磁盘读取，内存占用与数据库大小解耦，适合大库单键和批量点查（v3 平面和压缩块库尤其适合在线点查）。
  - `-l, --load`：显式强制把数据库预加载到内存（适合小库超频繁重复点查，内存充足时使用）。
  - `-L, --no-load`：显式禁用预加载（与新的默认行为一致）；短参数 `-L` 为向后兼容保留并会在 stderr 打印 deprecated 警告，推荐写 `--no-load` 或不写。`-l` 与 `-L` 互斥（同传 `rc=2`）。注意 `query` 里 `-L` **绝不是** min-count 过滤（`count -L` 才是 `--min-count`）。
- `--only-present`：仅输出 `count > 0` 的命中项；`--invalid-key-policy <zero|error|skip>`：非法 k-mer（长度不等于 k 或含非法字符）处理策略，默认 `zero`（按 0 输出，`N` 按原位置规则处理）
- 覆盖行为：`query -o` 默认**允许覆盖**已存在文件

### `stats`

```bash
rustkmer stats <DATABASE> [OPTIONS]
```

- `-f, --format <text|json|csv|tsv>`：输出格式，默认 `text`
- `-o, --output <FILE>`：输出文件
- `--detailed`：包含频率分布；`--max-bins <N>`：频率分布分箱上限
- `--approximate`：使用近似中位数以降低内存
- `--progress`：显示进度
- `--split-output`：拆分基础统计与频率分布；需配合 `--freq-output <FILE>`

### `dump`

```bash
rustkmer dump <DATABASE> [-o <FILE>]
```

### `merge`

```bash
rustkmer merge -i <DB1> <DB2> [...] -o <OUTPUT> [OPTIONS]
```

- `-i, --input <FILES>...`：至少两个输入数据库
- `-o, --output <FILE>`：输出数据库，必填
- `--max-memory <SIZE>`：内存预算，如 `32GB`、`1TB`
- `--merge-mode <auto|memory|streaming>`：合并策略，默认 `auto`
- `--use-prefix-cache`：启用前缀缓存合并路径
- `--batch-size <N>`：前缀缓存合并的缓冲刷写批量，默认 `100000`
- `--num-threads <N>`：线程数，`0` 表示全部核心
- `--temp-dir <DIR>`：流式合并临时目录
- `--check-compatibility`：只检查兼容性，不执行合并
- `--keep-intermediate`：保留中间文件用于调试
- `-v, --verbose` / `-q, --quiet`

合并要求所有输入具有相同的 k-mer 大小与 canonical 设置（混合 canonical 会通不过兼容性检查而被拒绝）。唯一例外：显式 `--use-prefix-cache` 且**所有输入均为 v2、输出为 v2**（`--format-version 2`）时走兼容分支，跳过 canonical 检查并把混合 canonical 输入统一转为 canonical 合并；含 v3 输入或 v3 输出时 `--use-prefix-cache` 仍走统一流式求和路径，canonical 必须一致。

### `fuzzy-query`

```bash
rustkmer fuzzy-query <DATABASE> <QUERY> [OPTIONS]
```

- `<QUERY>`：可包含 `N` 通配符；长度与数据库 k 值最多相差 3（不足补 `N`、超出截断）
- `-m, --mutations <N>`：最大汉明距离，默认 `0`
- `-M, --max-variants <N>`：最大变体生成数，默认 `10000`
- `-b, --batch-size <N>`：批处理大小，默认 `1000`
- `--position-mutations <SPEC>`：位置特异突变，如 `"3,4,5:2"` 或 `"3,4,5:2;6,7:1"`
- `-f, --format <table|json|tsv|csv>`：输出格式，默认 `table`
- `-o, --output <FILE>`：输出文件
- `-v, --verbose` / `-q, --quiet` / `--profile`

### `fuzzy-query-batch`

```bash
rustkmer fuzzy-query-batch <DATABASE> -s <QUERIES> [OPTIONS]
```

- `-s, --sequence <FILE>`：查询文件，每行一个模式（必填）
- `--default-mutations <N>`：默认最大汉明距离，默认 `0`
- `--default-max-variants <N>`：默认最大变体数，默认 `10000`
- `-b, --batch-size <N>`：批处理大小，默认 `100`
- `-f, --format <table|json|tsv|csv>`
- `-o, --output <FILE>`
- `--include-headers`：CSV/TSV 输出包含表头
- `--fail-fast`：遇到首个错误即停止

### `prefix-query`

```bash
rustkmer prefix-query <DATABASE> (-p <PATTERN> | -x <PREFIX>) [OPTIONS]
```

- `-p, --pattern <PATTERN>`：要匹配的序列模式，可含 `{N5}` 形式
- `-x, --prefix <PREFIX>`：显式前缀（与 `-p` 互斥）
- `--hybrid`：混合搜索模式，需配合 `-p`；模式中含 `{` 时自动启用
- `-f, --format <table|json|csv|tsv>`：输出格式，默认 `table`
- `-o, --output <FILE>`
- `-L, --min-count <N>` / `-U, --max-count <N>`
- `--profile` / `-v, --verbose` / `-q, --quiet`

### `histogram`（两列频谱直方图，对标 `jellyfish histo`）

输出标准两列 `coverage<TAB>frequency`（无表头、末行到最后一个非零 bin），可直接喂给 `profile -i`、外部 `genomescope2 -i` 或 `smudgeplot-cutoff`。

```bash
# 从已有数据库生成频谱（支持 .rkdb v2/v3/压缩块、.jf、.kmc、.kff，自动识别）
rustkmer histogram --database LM_wgs.rkdb -o LM_k31.histo

# 从原始序列直接流式生成频谱（-i 直接输入时必须同时指定 -k）
rustkmer histogram -i pair1.fq.gz pair2.fq.gz -k 31 -C -o LM_k31.histo

# 低内存流式近似频谱（ntCard 算法，固定桶表内存，适合超大文库快速看主峰）
rustkmer histogram -i pair1.fq.gz pair2.fq.gz -k 31 -C --approximate -t 20 -o LM_k31_approx.histo
```

- `--database <DB>`：数据库模式（注意：**必须写 `--database`**，把数据库路径当位置参数传给 `histogram` 会报 `rc=2`）
- `-i, --input <FILES>...` / `--file-list <FILE>`：序列输入模式；必须同时给 `-k, --kmer-length <K>`（支持 `1–256`）；`-C` 使用 canonical
- `--approximate`：ntCard 近似估计（仅支持序列输入，不能与 `--database` 同用，同用报 `rc=2`）；`--sample-bits`（默认 `10`）、`--resolution-bits`（默认 `24` 即固定 128 MiB 桶表）、`--max-coverage`（默认 `2000`）；`-t/--threads` 并行线程数（1 线程与多线程输出逐字节一致）
- `-o, --output <FILE>`：**必填**。防覆盖规则：`histogram -o` 在目标文件已存在时**拒绝覆盖并报 `rc=3`**（`OUTPUT_EXISTS`），且不识别 `--overwrite`（传之报 `rc=2`）——重跑前请先删除或换一个新文件名！

### `profile`（GenomeScope 2.0 基因组特征拟合）

`profile` 是 GenomeScope 2.0 核心数学（Ranallo-Benavidez et al., 2020）的纯 Rust 独立实现，从两列频谱拟合负二项混合模型：

```bash
# 二倍体模型
rustkmer profile -i LM_k31.histo -k 31 -p 2 -o LM_profile_2n

# 三倍体模型（非空新目录或加 --overwrite）
rustkmer profile -i LM_k31.histo -k 31 -p 3 -o LM_profile_3n
```

- `-i, --input <FILE>`：两列 `coverage<TAB>frequency` 频谱文件（默认 `--hist-format rk-jf`，兼容 `#` 注释和表头）
- `-k, --kmer-length <K>`：**必填**，`1–64`
- `-p, --ploidy <P>`：**必填**，倍性模型 `1–6`（如 `2` 二倍体、`3` 三倍体）
- `-t, --topology <T>`：模型拓扑（默认 `0` 全模型；`-1` 遍历所有显式拓扑；正整数指定拓扑）。注意 `-t` 在 `profile` 中是 topology，不是线程数（线程数是 `--threads`）
- 输出目录 `-o, --output-dir <DIR>`：不存在则创建，或已存在空目录可复用；非空目录未加 `--overwrite` 报 `rc=3`
- 主要结果（`report.json` 等报告文件）：`haploid_length`（单倍体基因组长度及置信区间）、`total_heterozygosity`（杂合率）、`repetitiveness`（重复率）、`read_error_rate` 等
- 退出码：`0` 表示拟合可靠性 `high`/`medium`；`6` 表示低可信/退化（仍写出完整诊断报告）；加 `--write-low-confidence` 时低可信也返回 `8` 且报告内容不变。建议用 `python3 -c` 或 `jq` 读 `report.json` 的 `grade` 字段而不是解析散文。

### `smudgeplot`（Smudgeplot 杂合 k-mer 对与倍性结构信号）

从 k-mer 数据库提取 Hamming 距离为 1 的杂合 k-mer 对（hetmers），拟合覆盖度结构并给出 `AA`/`AB`/`AAB`/`AABB` 等结构占比与可视化图表：

```bash
# 方式 A：直接从 .rkdb 库提取杂合 k-mer 对并分析（-L 指定最小 k-mer 计数阈值 L）
rustkmer smudgeplot --database LM_wgs.rkdb -L 10 -o LM_smudgeplot

# 自动从库频谱估计 L（无需手填 -L；与 -L 互斥）
rustkmer smudgeplot --database LM_wgs.rkdb --auto-lower-count -o LM_smudgeplot_auto

# 方式 B：分析已有的官方 smudgeplot .smu 表（支持三列 covB covA freq 或两列原始对）
rustkmer smudgeplot --smu kmerpairs.smu --input-format official -o LM_smudgeplot_smu
```

- 输入二选一：`--database <RKDB>`（**仅支持 `.rkdb` v2/v3**，不支持直接读 FastK `.ktab` 或 `.jf`/`.kmc`——非 `.rkdb` 库请先 `count` 或 `convert` 转成 `.rkdb`）或 `--smu <FILE>`（配 `--input-format <auto|smu3|official>`）
- `-L, --lower-count <N>`：最小 canonical k-mer 计数阈值 L（正整数）。使用 `--database` 时，**必须显式给 `-L` 或加 `--auto-lower-count`**（两者都没给会立即报错退出，不创建输出目录）
- `--auto-lower-count`：用 `smudgeplot-cutoff` 同款官方 L 启发式（频谱第一个局部极小位置 × 1.25、最小为 10）自动估计 L，并把估计值写入报告 `report.json` 的 `options.pair_search.lower_count`
- 输出目录 `-o`：新目录或空目录可写，非空目录未加 `--overwrite` 报 `rc=3`。固定 λ（`--lambda`）时可跳过自动 λ 搜索（`--refine-lambda` 微调）；未加 `--lambda` 时自动在 `--min-coverage`..`--max-coverage` 网格上搜索
- 报告内容：`report.json`（含 `fishnet_summary` 各结构占比、`dominant_copy_number` 主导拷贝数，以及新增的 `ploidy_model_summary` 二倍体/三倍体/四倍体候选模型结构权重汇总）、`smudge_report.tsv`、`local_peaks.tsv`、`peaks.sma`、`smudgeplot.svg` 等
- **解读提示**：报告中的拷贝数与模型汇总属于**描述性统计**（`descriptive, not evolutionary ploidy`），是对倍性推断的辅助证据，不等同于细胞学证明；建议结合 `profile` 多倍性拟合和实验证据综合判断。

### `smudgeplot-cutoff`（自动估计 L / U 阈值，对标官方 `smudgeplot cutoff`）

```bash
# 估算 L 阈值（默认即为 L，位置参数边界可省略；stdout 只输出一个整数和换行）
L=$(rustkmer smudgeplot-cutoff LM_k31.histo L)
echo "Estimated L = $L"

# 输出 JSON（含阈值、方法说明与输入文件 SHA-256）
rustkmer smudgeplot-cutoff LM_k31.histo L --format json
```

- `<HISTOGRAM>`：两列 `coverage<TAB>frequency` 频谱文件（支持 `#` 注释、空行、表头；缺失的 coverage 按 0 补齐后计算，兼容稀疏直方图）
- `[BOUNDARY]`：`L`（默认、推荐）或 `U`（legacy 99.8% 高分位阈值；计算 `U` 时与官方一致在 stderr 提示不推荐旧 hetmer 流程）
- 算法与官方 `smudgeplot cutoff` 一致：取频谱中**第一个局部极小值所在 coverage 位置 `m`**，计算 `L = max(10, round_half_even(1.25 × m))`（使用与 Python `round` 相同的银行家舍入）
- `-f, --format <text|json>`：`text` 只输出整数到 stdout（方便 `L=$(...)`），`json` 输出结构化详情；不写输出文件
- 错误码：频谱文件不存在、不可读或无有效数据行报 `rc=4`；非法边界值或参数报 `rc=2`

### `pan-matrix`（共享 k-mer / 相似度矩阵与层次聚类，对标 PanKmer 矩阵部分）

一次读取多个 k-mer 库，计算两两共享 k-mer 数（或相似度）的 N×N 矩阵，并可做纯 Rust 层次聚类生成树文件：

```bash
# 计算两两共享 k-mer 数矩阵（stdout 输出带标签 TSV）
rustkmer pan-matrix -i clone1.rkdb clone2.rkdb clone3.rkdb -o shared_counts.tsv

# 计算 Jaccard 矩阵并做 average-linkage 层次聚类，同时导出 Newick 树
rustkmer pan-matrix -i clone1.rkdb clone2.rkdb clone3.rkdb \
  --metric jaccard --cluster --linkage average \
  -o jaccard.tsv --tree-output samples.nwk

# 纯 N×N 数值矩阵（无表头无行标签，直接喂 R 或 pandas）
rustkmer pan-matrix -i clone1.rkdb clone2.rkdb clone3.rkdb --no-header -o bare_matrix.tsv
```

- 输入：`-i <DB>...` 或 `--file-list <FILE>`（至少 **2 个**库；支持 `.rkdb` v2/v3/压缩块、`.jf`、`.kmc` 自动识别，也可 `--db-format` 指定）。少于 2 个库报 `rc=2`
- `--metric <shared|jaccard|weighted-jaccard|containment>`：矩阵元素含义（默认 `shared` 共享 k-mer 数；`jaccard` 为 |A∩B|/|A∪B|；`weighted-jaccard` 为加权计数 Jaccard；`containment` 为行库被列库包含比例 `|A∩B|/|A_row|`）
- `--min-count <N>`：只统计各库中计数 ≥ N 的 k-mer（默认 `1`，例如设 `2` 可滤除测序错误 singleton）；`-C` 先统一转 canonical 后合并去重
- `--labels <L1,L2,...>`：自定义样本标签（默认取数据库文件名主体 stem，重复时自动加后缀区分）；显式标签数量必须等于库数量且互不重复，否则报 `rc=2`
- 输出：`-o <FILE>` 不传则写 stdout；写文件时**默认拒绝覆盖已存在文件（`rc=3`）**，需覆盖请显式加 `--overwrite`。`--format <tsv|json>` 选 TSV（带 `sample` 表头与行列标签）或 JSON（含 `labels` 与方阵 `matrix`）；`--no-header` 输出纯数值方阵（不能与 `--format json` 同用，同用 `rc=2`）
- 聚类（`--cluster` 或指定 `--tree-output` 时启用）：距离定义为 `1 - Jaccard`（`--metric shared` 或 `jaccard` 时）、`1 - weighted-jaccard`（`--metric weighted-jaccard` 时），或对称距离 `1 - mean(containment_ij, containment_ji)`（`--metric containment` 时），`--linkage <average|complete|single>` 选连接法（平均连接按簇大小加权，合并顺序确定可复现）；`--tree-output <FILE>` 输出 Newick 树文件；`--format json` 时聚类详情（含兼容 scipy linkage 编号习惯的 `merges` 合并表）嵌入 `clustering` 字段

## RKDB 数据库格式

`.rkdb` 是固定布局的二进制文件，没有服务端进程，也不使用关系型数据库。当前共有三代/三类容器，读取端全部按内容魔数和头部自动识别：

- **RKDB v3（当前 `count`/`merge` 默认格式，`version = 3`）**：按桶分块存储的定长记录与块偏移目录（`RKIX`），键记录为紧凑二进制布局、计数为精确 `u64`（或压缩块 `codec=2` 块内 varint + zlib），支持 mmap 和在线二分点查而无需整库加载。完整二进制规范见 [docs/rkdb-v3-spec.md](docs/rkdb-v3-spec.md)。
- **压缩块 RKDB v3（`--compress-blocks` 或 `convert --compress-blocks`，`version = 3, codec = 2`）**：块内 prefix-delta + varint + zlib 压缩，块首键明文保留用于免解压二分定位，压缩文件可被 `query`/`histogram`/`merge`/`algebra`/Python 直接读取。
- **RKDB v2（`--format-version 2`，`version = 2`）**：早期扁平记录格式，42 字节头部 + 每键 20 字节记录，详细布局如下（v3 布局与本节不同，不要套用）。
- **大 k 容器 `RKDBK1`（`k = 65–256` 专用）**：魔数 `RKDBK1\0\0` 的自描述定长紧凑记录容器，不称为 `.rkdb` v2/v3；支持 `count`/`query`/`dump`/`info`/`histogram`/`merge` 直接读取，但不能直接喂给基于 `u128` 的 `algebra`/`fuzzy-query`。

### RKDB v2 布局参考（仅 `--format-version 2` 产物）

```
+------------------------------+
| Header (42 bytes)            |
+------------------------------+
| KmerEntry 1 (20 bytes)       |
| KmerEntry 2 (20 bytes)       |
| ...                          |
+------------------------------+
```

**头部（42 字节，小端）**

| 字段 | 大小 | 说明 |
|------|------|------|
| Magic | 4 字节 | `"RKDB"` |
| Version | 2 字节 | 当前为 `2` |
| K-mer size | 1 字节 | k 值 |
| Padding | 3 字节 | 4 字节对齐填充 |
| Total k-mers | 8 字节 | 记录条数（distinct entries），不是各 count 之和 |
| Flags | 1 字节 | bit 0 = 已排序，bit 1 = canonical |
| Padding | 7 字节 | 8 字节对齐填充 |
| Data offset | 8 字节 | 数据区起始偏移，规范值为 42 |
| Index offset | 8 字节 | 索引区偏移（当前保留） |

**记录（20 字节）**

| 字段 | 大小 | 说明 |
|------|------|------|
| k-mer | 16 字节 | 小端 `u128`；k ≤ 64 |
| Count | 4 字节 | 小端 `u32` 计数 |

排序数据库可按 k-mer 顺序做二分搜索；内存映射模式适合大于可用内存的数据库。读取端会校验头部：`data_offset` 不是规范值时视为不兼容或损坏文件。并发写同一个 `.rkdb` 路径没有文件锁保护，会导致数据损坏。

## 性能与基准测试

仓库内的基准测试工具位于 `scripts/bench/`，只依赖 Python 3 标准库。它通过操作系统 rusage（macOS 的 `/usr/bin/time -l` 或 Linux 的 `/usr/bin/time -v`）采集 release 二进制的 wall-clock 时间与峰值 RSS，并要求每次运行的 `distinct_kmers > 0`。

已提交的完整对比报告见 [docs/benchmark-report.md](docs/benchmark-report.md)，由 `scripts/bench/render_report.py` 从已提交的结果 JSON 机械渲染（CI 强制文档与 JSON 同步）。报告覆盖 pinned 容器多工具公平基准（count_pass 准入）、Phase 19 Benchmark B 门禁、集合代数 G10 性能与标签门禁、跨架构并列报告与 Phase-12 合并验证 verdict。代表性数据（pinned 容器臂：k=31 canonical、20 线程、2M 条 100 bp 合成 reads，wall/峰值 RSS 中位数）：

| 工具 | wall 中位 | 峰值 RSS 中位 |
|------|----------|------------|
| RustKmer | 1.459 s | 1.101 GiB |
| Jellyfish2（最优 `-s` 臂 80M） | 2.2126 s | 0.8237 GiB |
| KMC | 1.687 s | 1.7634 GiB |
| meryl | 3.0868 s | 1.4786 GiB |

RustKmer 相对最优 JF 臂的 wall 中位比值 **0.6594**（更快）、峰值 RSS 中位比值 **1.3367**（更高）。Phase-12 合并 verdict 在 k=21/k=31 均为 YES（rustkmer merge wall 中位 63.34 s / 82.86 s，jellyfish-merge 88.44 s / 114.7 s）。v2.0 在 CRR1936095 真实数据集上的复测（k=21 CLI 144.69 s、k=31 CLI 147.08 s，两个 k 均快于 jellyfish）见 `.planning/milestones/v2.0-phases/10-benchmark-verdict/`。

本地运行：

```bash
# 合成输入上的正确性自检（约 1 分钟）
python3 scripts/bench/bench.py --mode synthetic --self-check

# 生成结果并与已提交基线比较
python3 scripts/bench/bench.py --mode synthetic --out results.json
python3 scripts/bench/compare.py \
  --baseline scripts/bench/baselines/bench_baseline.darwin.json \
  --current results.json --wall-threshold 0.25 --rss-threshold 0.15 --wall-advisory
```

CI 回归门禁（`.github/workflows/benchmark.yml`）在 `ubuntu-latest` 和 `macos-latest` 上运行：构建 release 二进制、测量合成输入、上传结果 artifact，再与该平台的已提交基线比较。当前阈值：wall +25% 为 advisory（打印并标记但不使门禁失败），峰值 RSS +15% 为硬门禁。`compare.py` 的退出码为 `0` 通过、`1` 回归、`2` 输入无效；基线按平台分开提交，跨平台比较会以退出码 `2` 拒绝。维护者流程见 [scripts/bench/README.md](scripts/bench/README.md)。

## 内存受限合并

自 Phase 21c 起，`rustkmer merge` 的默认路径（不带 `--op`）是**统一流式求和执行器**（algebra `Op::Sum` k-way 外部 merge-join）：无论输入规模始终流式执行，内存占用与库大小解耦。该路径下 `--merge-mode` 不参与路由；`--max-memory`（接受 `32GB`、`1TB` 等格式）只做格式合法性校验，不用于路由决策。

旧的估算路由语义仅保留在**显式兼容分支**：`--use-prefix-cache` 且所有输入均为 v2、输出为 v2（`--format-version 2`）：

- **默认预算**：未指定 `--max-memory` 时取系统总内存的 50%；Linux 读取 `/proc/meminfo` 的 `MemTotal`，不可用平台（包括 macOS）回退为 32GB。
- **`auto`（默认）**：估算超出预算时路由到流式合并（外部排序），预算内的输入走内存快速路径。
- **`memory`**：强制内存合并；估算超出预算时直接报错拒绝，而不是冒险 OOM。
- **`streaming`**：始终流式合并，忽略估算。
- **临时文件**：流式合并按每块 5000 万 k-mer 分块外部排序，临时文件由 RAII 管理器清理，即使中途出错也会在析构时删除。
- 该分支下 `--merge-mode` 选择的是桶内策略而非顶层路由，配合 `--batch-size`、`--num-threads`、`--temp-dir`、`--keep-intermediate` 使用；混合 canonical 输入会被统一转为 canonical（此时各桶强制 memory 桶内策略）。

## 计数器内存布局

`KmerCounter`（`src/hash/table.rs`）按 k 值自动选择哈希表存储宽度：

| k 范围 | 内部存储 | 每个 (K, V) slot 大小 |
|--------|----------|----------------------|
| k ≤ 32 | `DashMap<u64, u32>`（dense） | 16 字节 |
| 33 ≤ k ≤ 64 | `DashMap<u128, u32>`（wide） | 32 字节 |

宽度在构造时根据 k 决定，对上层 API 透明：`get_all_counts` 等接口仍返回 `Vec<(u128, u32)>`，k ≤ 32 时在边界处窄化。相比统一使用 `u128` key，常见场景（k ≤ 32）的每 slot 内存占用约减半。

## Python API

`pyrustkmer` 由 `pyo3/src/lib.rs` 注册并导出以下主要类型（另有 `PyQueryResult`、`PyPrefixQueryResult`、`PyFuzzyResult`、`PyFuzzyMatch`、`PyDatabaseStats`、`PyCounterStats`、`PyPrefixQueryMetrics` 等查询结果/统计载荷类型）：

| 类型 | 作用 |
|------|------|
| `PyCounter` | 计数 k-mer，支持从序列、FASTA、FASTQ 读入并保存 `.rkdb`（默认 v2，`format_version=3` 可写 v3） |
| `PyDatabase` | 加载数据库并执行精确、批量、前缀、模糊（`fuzzy_query`/`query_fuzzy` 均已实现）查询、合并、导出与统计；长操作释放 GIL |
| `PyFuzzyQuery` | 通配符/突变容忍查询引擎 |
| `PyPrefixQuery` | 前缀查询引擎；`query_prefix` 返回 `dict[str, int]` |
| `PyExtendedPrefixQuery` | 带性能指标的前缀/混合查询引擎 |
| `PyFormatter` | 查询结果格式化工具 |
| `LoadMode` | `Preload` / `MemoryMapped` / `Lazy` |
| `RustKmerError` | 自定义 Python 异常类型 |

模块级函数（全部 PyO3 原生直调 Rust 核心库、释放 GIL，非子进程调用 CLI）：

- `algebra(expr, output, *, format_version=None, overwrite=False, k=None, canonical=None, threads=None) -> dict`：执行集合代数表达式写出数据库文件（`format_version` 默认沿用输入或 v2；`overwrite=False` 时已存在抛 `FileExistsError`）
- `filter_expr(expr, input, output, *, format_version=None, overwrite=False)`：单库表达式过滤
- `algebra_similarity(left, right, metric="jaccard", ...) -> {"num", "den", "value"}`：计算两库相似度与分子分母

常用方法：

- `PyCounter(kmer_length, canonical=False, initial_capacity=1000, threads=None)`；非法 k 值或线程数抛出 `ValueError`
- `counter.add_sequence(seq)`、`add_from_fasta(path)`、`add_from_fastq(path)`、`save_database(path, format_version=None)`（默认 `None`/`2` 写 v2，`3` 写 v3）、`get_stats()`
- `db.query_exact(kmer)` → `PyQueryResult`（`kmer`、`count`、`found`）
- `db.query_exact_batch(kmers)` → `dict[str, PyQueryResult]`
- `db.query_prefix(prefix)` → `PyPrefixQueryResult`（`total_matches`、`matches`、`query_time_ms`）
- `PyDatabase.merge(databases, output, *, max_memory=None, merge_mode="auto", format_version=None)`（**静态方法**，只合并列出的库，不含调用它的实例）/ `fuzzy.query_fuzzy(pattern, max_mutations)` → `PyFuzzyResult`（`total_matches`、`get_top_matches(limit)`）；`pattern` 长度必须严格等于数据库 k 值

Python 绑定测试位于 `pyo3/tests/`，运行方式：

```bash
cd pyo3
pytest
```

## 持续集成

`.github/workflows/ci.yml` 在针对 `dev`/`main` 的 pull request 和 push 上运行，覆盖 Ubuntu、macOS、Windows：

| Job | 内容 |
|-----|------|
| `fmt` | `cargo fmt --all --check` |
| `clippy-root` | stable 工具链（`dtolnay/rust-toolchain@stable`）下 `cargo clippy --locked --all-targets -- -D warnings` |
| `test-root` | `cargo test --locked` |
| `audit-gate` | 审计契约棘轮（audit contract ratchet） |
| `pyo3-build` | pyo3 crate 的 clippy 检查 + `maturin build`（wheel，Python 3.11） |
| `pyo3-pytest` | 干净 venv 安装 wheel 后 `python -m pytest tests/ --junitxml=...`，断言零 skip / 零 failure / 零 error |
| `pyo3-rust-coverage` | pyo3 Rust LLVM 覆盖率 ≥80% |
| `pyo3-mutation-red` | pyo3 变异测试 RED（至少杀死 3 个 mutant） |
| `pyo3-alias-wheel` | `pyrustkmer` 别名 wheel（4 场景，RECORD 不相交） |
| `profile-truth-gate` | profile 02-F2 真值门禁 |

所有门禁 job 均未设置 `continue-on-error`，任一 job 失败都会导致 PR 失败。另有 `benchmark.yml`（性能回归门禁）和 `docs.yml`（MkDocs 文档站构建与 GitHub Pages 部署）。

本地运行同等的核心检查：

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
cd pyo3 && cargo clippy --all-targets -- -D warnings && maturin build
```

## 文档

- [用户指南](USER_GUIDE.md)：完整使用指南与最佳实践
- [安装说明](INSTALL.md)：更多安装与环境配置方式
- [CLI 契约](docs/cli-contract.md)：参数、默认值、退出码与防覆盖规则的权威速查
- [从 Jellyfish 迁移指南](docs/migration-from-jellyfish.md)：JF 参数差异逐项对照与脚本迁移陷阱
- [RKDB v3 格式规范](docs/rkdb-v3-spec.md)：当前默认输出 v3 与压缩块 `codec=2` 二进制布局
- [基准测试报告](docs/benchmark-report.md)：与 Jellyfish2 的对比结果
- [前缀查询指南](docs/guides/prefix-query-guide.md) / [混合搜索指南](docs/guides/hybrid-search-guide.md)
- [基准工具说明](scripts/bench/README.md)
- 文档站：<https://zhangtaolab.org/rustkmer/>
- 示例脚本：`examples/bash/`、`examples/python/`、`examples/application/`

## 故障排除

**`maturin develop` 报 VIRTUAL_ENV 与 CONDA_PREFIX 冲突**

同时激活 virtualenv 和 conda 环境时 maturin 会拒绝构建。只保留一种环境，或清理变量后重试：

```bash
unset VIRTUAL_ENV
unset CONDA_PREFIX
cd pyo3
maturin develop --release
```

**Python 版本低于 3.10**

`pyo3/pyproject.toml` 要求 `requires-python = ">=3.10"`。用 `python3.10 -m venv .venv`（或更高版本）创建环境，或使用 conda 创建 `python=3.10`（或更高版本）环境。

**找不到 `rustkmer` 命令**

源码构建的二进制位于 `target/release/rustkmer`。将其加入 `PATH`，或运行 `cargo install --path .` 安装到 Cargo bin 目录。

## 贡献

参见 [CONTRIBUTING.md](CONTRIBUTING.md) 了解开发环境、代码规范、分支与 PR 流程。

## 许可证

本项目采用 MIT 许可证，详见 [LICENSE](LICENSE)。

## 项目结构

```
rustkmer/
├── src/              # Rust 核心库与 CLI（src/main.rs、src/cli/）
├── pyo3/             # PyO3 扩展 crate（模块名 pyrustkmer）
├── tests/            # Rust 集成/属性测试
├── examples/         # Bash、Python 与具体应用示例
├── scripts/bench/    # 基准测试与回归门禁工具
├── docs/             # MkDocs 文档源
└── README.md
```
