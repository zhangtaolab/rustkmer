# rustkmer 方法学与基准说明（Methodology and Benchmarks，v1.0.0）

本文档说明 `rustkmer` `1.0.0`（里程碑 M2）核心方法的定义、数据与计数契约、外部工具 pin 版本与互操作/一致性测试方法学，供结果复核与引用（Zenodo 归档附件之一）。

---

## 1. 总体科学原则

1. **同一份输入对拍**：对比建模/估参算法时，给待测工具与参考工具喂**逐字节相同**的输入文件（同一 `.hist` 直方图、同一覆盖对表），避免上游计数器差异混入建模层比较；计数器本身的键值正确性另行用全量 `dump` 和独立 Python 暴力 `Counter` 对拍验证。
2. **一致与不一致同等公布**：多物种一致性报告（`docs/species-consistency-report.md`）由脚本自动生成，公开一致、部分一致、分歧以及参考工具/RK 拟合失败的所有样本，预注册分级阈值在运行前冻结。
3. **原生测量与参考模拟分离**：所有性能计时（wall、峰值 RSS）只在原生未模拟 CPU 架构上测量（`x86_64` 在 GitHub `ubuntu-latest` 原生 runner，`aarch64` 在本机原生 ARM64）；外部官方 R 工具在 `aarch64` 主机上通过 QEMU 执行仅用于得到其参考计算输出，绝不用于性能对比。
4. **纯 Rust 零 C 依赖**：`rustkmer` 运行与非 dev 依赖图不链接也不编译任何 C/C++ 库（`scripts/ci/check_zero_c.py` 对根与 `pyo3` 的 `Cargo.lock` 强制执行）。外部对照工具（Jellyfish、KMC、meryl、FastK、官方 GenomeScope/Smudgeplot 容器）作为独立外部进程仅用于基准与真值对拍。

---

## 2. 计数、容器格式与输入扩展方法

### 2.1 内部 k-mer 编码与 canonical 表示

- k-mer 长度范围 `k ∈ 1..=64`（`MIN_K = 1`、`MAX_K = 64`、`COMPACT_MAX_K = 32`）；内部用 `u128` 存储，**右对齐低 `2k` 位**（最高位对应序列最左碱基，编码顺序 `A=0, C=1, G=2, T=3`），解码显示时左移到 `128` 位对齐。
- 标准 canonical 表示为 `min_ascii(s, reverse_complement(s))`（ASCII 序 `A<C<G<T`）。**注意**：meryl 的 canonical 代表元采用内部字母序 `ACTG`（互补 XOR 2 设计），因此跨工具比对 meryl 输出时必须先把每个代表元 `k` 规范化回标准 `min_ascii(k, rc(k))`（P19 `scripts/bench/multi_tool/count_pass.py: normalize_canon_dict` 与 A4 基准脚本均执行此规范化），否则会误判约 16% 键"缺失"，而其实计数完全相同。

### 2.2 Jellyfish `.jf` 与 KMC 互操作 clean-room 规范

- **`.jf`（`binary/sorted`）**：文件头为 9 字节十进制 `hsize` + `hsize` 字节头块（JSON 后 NUL 填充，解析首个 JSON 值），数据起点 `data_offset = 9 + hsize`。`key_len` 为比特数 `2k`，`key_bytes = ceil(key_len / 8)`，`counter_len` 为计数字节宽度 `cw ∈ 1..=8`。记录为 `key_bytes` 字节小端 key 加 `cw` 字节小端 count。
  - 排序规则：按 Jellyfish 内部线性映射位置 `pos = (matrix_times(kv, columns) & (size - 1), kv)` 排序（非数值排序）；`matrix_times` 按 `columns` 位掩码在 `(kv >> b) & 1` 时异或对应列实现。RK writer 用固定种子 `splitmix64` 生成非零列掩码，保证输出可被真机 `jellyfish dump -c -t`、`jellyfish histo`、`jellyfish query` 100% 精确读取。
- **KMC `.kmc_pre` / `.kmc_suf`**：首尾 4 字节签名 `KMCP` / `KMCS`；`kmc_version` 支持 `0x200`（KMC2/3）与 `0`（KMC1）。参数读取 37 字节核心流（`k`、模式、`counter_size`、`lut_prefix_len`、（`0x200` 时 `sig_len`）、`min_count`、`max_count_lo`、`total_kmers`、`both_raw`），KMC1 附加 `max_count_hi`；`canonical = (both_raw == 0)`。`header_offset` 为文件尾前倒数第 8 字节的无符号 `u8`。LUT 按 KMC 游标 `GetPrefix` 语义展开前缀，suffix 大端拼接后过滤 `count < min_count` 或 `count > max_count`，与 `kmc_tools dump` 完全一致。
- **接口约定**：`--db-format auto|rkdb|jf|kmc` 指定**输入**容器（`auto` 按 magic/header 嗅探 `.rkdb`、`.jf`、KMC），`convert --output-format auto|rkdb|jf` 指定**输出**容器；KMC 写出不在 1.0 提供（可导出文本后用 `kmc_tools` 转换）。`--db-format` 在 `convert`、`query`、`histogram`、`stats`、`dump`、`info` 上可用；`histogram` 读取数据库用 `--database` 而非位置参数。

### 2.3 压缩嗅探、zstd 与 stdin/列表输入

- **压缩 magic 优先**：gzip（`1f 8b`）、bzip2（`BZh`）、xz（`fd 37 7a`）、zstd（`28 b5 2f fd` 以及 skippable frame magic `0x184D2A50`–`0x184D2A5F`）按 magic 字节嗅探解压；序列类型（FASTA `>` / FASTQ `@`）按**解压后首行首字节**判定，不按文件扩展名强校验。
- **纯 Rust zstd 解码**：使用维护活跃、MIT 许可的 `ruzstd 0.9.1`（`KillingSpark/zstd-rs`，非 dev 仅依赖纯 Rust `twox-hash`）。自研 `ZstdMultiFrameReader` 包装 `FrameDecoder` 支持多帧拼接与跳过 skippable frame，窗口上限 64 MiB 防解压炸弹，截断或尾部垃圾非零退出且不写半成品数据库。1.0 只读 zstd，不提供 `.zst` 写出压缩。
- **输入列表与 stdin**：支持 `@list.txt`、显式 `--file-list`（list 内相对路径相对于 list 父目录解析，`#` 注释/空行跳过，条目按字面解析）、逗号分隔 `-i`（字面已存在文件优先避免误拆含逗号文件名）和 stdin `-`（全局至多一次）。stdin 原始字节流式写入 RAII 临时普通文件，因此 `count` 走与读文件完全相同的引擎与 provenance 路径。
- **RKDB v3 字节一致边界**：`input_digests` 仅存储每个输入文件的 `(size, sha256)`（按 `(sha256, size)` 排序，不存路径）。因此同一内容文件集合的不同列表/顺序表示产出的 v3 `.rkdb` 逐字节相同；stdin 携带与文件 `F` 完全相同的原始字节时产出的 v3 文件也与 `-i F` 逐字节相同；但单文件（1 条 digest）与拆成 3 个分片文件（3 条 digest）的 provenance 条目数不同，文件字节合法地不同（键值计数完全相同）。

---

## 3. `profile` 基因组谱模型与 `query --per-read` 定义

- **模型参数**：拟合二倍体/多倍体混合模型，估计单倍体有效覆盖 `lambda`（`--lambda` 参数物理意义是初始单倍体有效覆盖初值 `lambda0`，**不是二倍体纯合峰均值深度**——纯合峰位于约 `2λ`）、负二项过散参数（`--bias`）、杂合度与重复度以及单倍体长度 `genome_haploid_length`（`estimates.genome_haploid_length.estimate`，同时含 `min`/`max` 区间）。
- **列序与截断护栏**：默认 `--hist-format rk-jf` 期望 `coverage<TAB>frequency`（第一列单调递增覆盖度）；若误传 meryl 列序（`frequency` 在前）导致首列非单调，`profile` 返回 `rc=4`（`INPUT_INVALID`）并提示 `--hist-format meryl`。检测 FastK 32,767 堆积截断与尾部截断并在报告中设 `histogram_truncation_suspected`。
- **可靠性与退出码**：G1–G8 统计可识别性护栏（Jacobian 秩、置信区间宽度、多起点折叠盆地不一致、跨轮 CV、错误 k-mer 质量占比 `>10%` 等）将不可靠拟合降级为 `grade=low` 或 `degenerate`。默认此时返回 `rc=6` 但**完整原子写入报告**；传 `--write-low-confidence` 时返回 `rc=8` 写出相同报告。自动化对拍使用 `--write-low-confidence` 确保低置信样本的完整 `report.json` 同样被纳入一致性统计而不是被当作运行失败丢弃。
- **`query --per-read`**：对输入 FASTA/FASTQ 逐 read 流式计算 `read_id`、`total_valid_windows`（仅含 ACGT、不含 `N` 的 `k` 长度窗口数）、`matched_windows`（计数 `>= --per-read-min-count` 的窗口数）、`matched_fraction`（`matched / total_valid`）、`mean_count`（窗口 count 总和 `/ total_valid`）；`total_valid_windows == 0` 时两个比值均为 `0.0`。
- **导出无损性**：`dump -f text` 输出带 `#` 元信息头的 `kmer<TAB>count`；`dump -f fasta` 输出 `>count\nsequence\n` 供比对/序列查看，对计数回读**非无损**（`convert` 才是 `.rkdb ↔ .jf` 无损互导方式）。

---

## 4. Smudgeplot 覆盖对与倍性推断方法

- **覆盖对来源**：Smudgeplot 依赖 k-mer 覆盖对（k-mer 与其单碱基突变邻居的计数对 `(covB, covA, freq)`，`covB <= covA`）。官方工具链用 FastK 建表后经官方 `hetmers` 提取协变对（`-e L` 表示将计数 `< L` 的 k-mer 视为错误 k-mer 裁剪掉；本次公开对拍固定 `L = 5`）。输出原始文本后整理为无 header 三列 `covB<TAB>covA<TAB>freq`（对 `(covB, covA)` 格子求和排序，不改动各覆盖对的计数内容）。
- **官方 Smudgeplot 0.4.0 算法**：`smudgeplot.py all <infile>` 读取无 header 三列 `covB covA freq`（内部 `read_csv(..., names=['covB','covA','freq'])`），用 `distance=1`、`noise_filter=1000`、`mask_errors=True` 做局部聚合掩蔽误差线，在 `cov_min..cov_max`（默认 `6..50`；本次对拍统一显式指定 `6..150`）网格上求中心度极小估计 1n 覆盖 `cov`，按 `0.3%` 细胞阈值提取主 smudge 结构占比。
- **RK `smudgeplot`**：`--smu <file> --input-format smu3` 读同一三列文件，使用 RK 的局部峰聚合与浮点三段窗口中心度细化网格搜索（避免旧版整数 `.trunc()` 窗口的局部非单调陷阱），输出 `lambda`、`dominant_copy_number`（拷贝数归类）与 `dominant_fraction`。官方 smudge 命名（如 `AB`、`AAB`）与 RK `dominant_copy_number` 粒度不同，报告中并列展示而不强行混同字段。

---

## 5. 外部参考工具 pin 版本清单

| 工具 | 版本 / 包标识 | 固定方式 | 用途 |
|---|---|---|---|
| Jellyfish | `2.3.1`（本机 `/home/forrest/.local/bin/jellyfish`） | 记录实际二进制版本与路径 | 计数 oracle、`.jf` 互导真值、多物种 JF 直方图生成 |
| KMC / kmc_tools | `3.2.4` | 固定二进制版本 | KMC 真值 `dump` 对拍与基准对标 |
| meryl | `1.4.2` | 固定二进制版本 | 集合代数真值与性能基准对标 |
| FastK | Bioconda `fastk`（本机 `/tmp/p19-competitors/bin/FastK`） | 固定环境二进制 | `hetmers` 上游 k-mer 表生成与基准对标 |
| GenomeScope 官方容器 | `quay.io/biocontainers/genomescope2:2.0--py310r41hdfd78af_5` | digest `sha256:454960962859687312ec23f6382cff0ae5eb4ae4dc0603cc3463b3d2e90524b5` | 官方 GenomeScope 2.0 模型对拍 |
| Smudgeplot 官方容器 | `quay.io/biocontainers/smudgeplot:0.4.0--py311r43hdad781d_0` | digest `sha256:f149f44c0cd29591ddc46a1c025fb42dfbff5b009f308c3321e904e562182e0f` | 官方 Smudgeplot 0.4.0 模型与 `hetmers` 对拍 |

---

## 6. 基准方法学（L1 终验与 A4 跨架构双模式）

- **正确性准入（`count_pass`）先于计时有效性**：任何性能比值只有在所有参与臂计数正确（distinct 数与总 k-mer 观测数一致，且 ≥2,000–4,000 抽样键精确比对通过）时才有意义；计数不一致的臂绝不参与比值排名。
- **平衡交错 ABBA 与重复统计**：采用对称交错执行顺序（正序后逆序为一个对称块）抵消缓存/频率漂移，报告 `wall` 中位数与 min–max 范围、`maxrss` 中位数（`/usr/bin/time -v` 加进程树 `VmRSS` 20ms 采样器取最大值，覆盖派生子进程峰值内存）。
- **A4 跨架构与双模式并列**：`scripts/bench/p22_a4_modes_bench.py` 使用固定 `seed` 在两端各自确定性生成同一参数 FASTQ（记录 SHA-256），统一 `k=31`、canonical 和线程数，在同一架构内并列测量 RK 内存充足（`countengine`）与 RK `--memory` 严格预算模式（`2GiB`、`512MiB`）以及 JF/KMC/meryl/FastK 对标臂，由 `render_report.py` 在 `docs/benchmark-report.md` 第 8 节生成独立的 `x86_64` 与 `aarch64` 两张表，绝不跨硬件直接相除 wall 时间。
- **L1 工程门禁**：沿用 `scripts/bench/p20_exit_gates.py` 的 section 门禁集（字节一致、1B/cgroup、G3–G4、G5 gz、G7 外存预算、G8 文件体积、G9 点查、skew cgroup、`u64` 计数等）在干净提交上同口径重跑验证。

---

## 7. 已知方法学边界声明

- `.jf` 写出使用 RK 生成的线性矩阵映射 `columns` 排序，Jellyfish 原生 reader 按同样公式重排验证可无损读回，但不同 writer 生成的 `.jf` 物理键序可以不同（格式不要求统一哈希种子），因此跨文件字节哈希只在同一 writer 配置下比较。
- RK `profile` 支持 `ploidy ∈ 1..=6`，官方 GenomeScope 2.0 显式参数同样支持 `p ∈ 1..=6`；高于 6 倍的真实多倍体（如八倍体栽培草莓）按上限内模型近似对照并在一致性报告中明确注明。
- `dump --format fasta` 与序列级文本导出不是计数无损格式；无损互导请用 `convert`。

---

## 8. 归档数据文件与复现锚点

所有门禁与基准数值均由 `scripts/bench/render_report.py` 或专用报告脚本从以下归档 JSON 机械渲染（不在文档中手工誊抄数值）：

| 归档 JSON | 内容 | 对应报告章节 / 文档 |
|---|---|---|
| `scripts/bench/baselines/p22_l1_final_gates.json` | `1.0.0` release 二进制同机同口径重跑全部 10 个 P20 退出 section 的原始汇总、`hard_gate_summary` 13 项硬门禁与 stretch 项、二进制 SHA-256 与 commit 号 | `docs/benchmark-report.md` 第 9 节 |
| `scripts/bench/baselines/p22_a4_modes_x86_64.json` / `p22_a4_modes_aarch64.json` | 两端各自原生 CPU（`x86_64` GitHub 原生 runner / `aarch64` 本机安静环境）上的 A4 双内存模式计时臂与 `count_pass` 核验明细 | `docs/benchmark-report.md` 第 8 节（8.1 / 8.2 分表） |
| `scripts/bench/baselines/p22_species_consistency.json` | 11 个公开 SRA 真实物种同输入 GenomeScope 2.0 / Smudgeplot 0.4.0 与 RK 对拍的逐工具 rc、超时/拒判状态、解析参数、输入 SHA-256 与预注册一致性标签 | `docs/species-consistency-report.md`（支持 `--render-only` 离线字节级重渲染） |
| `scripts/bench/baselines/p22_conda_channel_4platform_verify.json` | 自有 conda channel 四平台（`linux-64`、`linux-aarch64`、`osx-arm64`、`osx-64`）`micromamba install` 断网/隔离实测与 oracle 对拍报告、包 SHA-256 以及 5 个 target Release 归档校验结果 | A1 兜底安装证据（公开上传远端 channel 前须经授权） |
