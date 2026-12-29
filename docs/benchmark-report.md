# rustkmer 基准与门禁报告（机械生成）

*本文件由 `python3 scripts/bench/render_report.py` 从已提交的基准 JSON 确定性机械渲染，渲染时不读取时钟、不含任何写死的测量数值。CI 通过 `python3 scripts/bench/render_report.py && git diff --exit-code docs/benchmark-report.md` 强制文档与 JSON 同步（清偿历史手改文档技术债）。*

## 1. 多工具公平基准（pinned 容器，count_pass 准入）

### benchmark_a_k31_t20_container.json — benchmark_A_2m_reads_k31_canon_t20_pinned_container

- 测量日期（记录于基准执行时）：`2026-12-26T03:34:28+0000`；模式：`container`；架构：`aarch64`；k=`31`，canonical=`True`，threads=`20`。
- 参数对齐：KMC `-ci1 -cs1000000`（保留 singleton 且不截断 30,732）、canonical 默认（非 canonical 用 `-b`）；meryl `count`/`count-forward`；JF `-s` 固定网格 `['80M', '160M', '320M']`（取 wall 中位数最优档作为 JF 基线）。
- `count_pass`（distinct、直接 dump 求和 total_observations、≥2000 抽样键精确比对，禁止 JF 默认截断 histo 求和）：**True**；本表最佳 JF 臂：`jellyfish@80M:generator`。

| 臂 | n | wall 中位 (s) | wall min–max (s) | maxrss 中位 (GiB) | CPU/wall | count_pass | distinct | total_obs | 抽样键数 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| jellyfish@160M:generator | 6 | 2.4128 | 2.3208–2.7035 | 1.5911 | 15.104 | True | 36832270 | 140000000 | 4000 |
| jellyfish@320M:generator | 6 | 3.4196 | 3.2648–3.4766 | 3.0948 | 12.303 | True | 36832270 | 140000000 | 4000 |
| jellyfish@80M:generator | 6 | 2.2126 | 2.1857–2.2324 | 0.8237 | 17.421 | True | 36832270 | 140000000 | 4000 |
| kmc | 6 | 1.687 | 1.6626–1.7612 | 1.7634 | 5.05 | True | 36832270 | 140000000 | 4000 |
| meryl | 6 | 3.0868 | 3.0717–3.1065 | 1.4786 | 13.756 | True | 36832270 | 140000000 | 4000 |
| rustkmer | 6 | 1.459 | 1.4352–1.4801 | 1.101 | 10.645 | True | 36832270 | 140000000 | 4000 |

- rustkmer 相对最佳 JF（`jellyfish@80M:generator`）wall 中位比值：**0.6594**；maxrss 中位比值：**1.3367**。

- 输入：`/home/forrest/.hermes/profiles/coder/cache/scratch/head2head_self_20261225/synth_reads_2m.fq`（426888890 bytes，compressed=False）。

## 2. Phase 19 Benchmark B 门禁（k=31 -C t20，n≥5 ABBA，spill_bytes==0）

- 基准 JSON：`benchmark_p19_n5.json`；测量日期：`2026-12-26T11:28:37+0800`；输入：`/home/forrest/.hermes/profiles/coder/cache/scratch/fresh_bench_03db7ec/crr_4m_r1.plain.fq`（sha256 `71c6264bc4c2b24a…`）；JF 最优 `-s` 臂：`jf_320M`。
- **P19 硬门禁总判定**：`True`；`count_pass`：`n/a`（全量 dump 直接求和 + 4000 抽样键，不用 histo 求和）。

| 门禁项 | 结果 |
| --- | --- |
| count_cpu_over_wall_ge_14 | PASS |
| count_pass_true | PASS |
| count_wall_le_0_8x_jf_count_wall | PASS |
| end_to_end_wall_le_1_05x_transition | PASS |
| end_to_end_wall_le_1_0x_jf_best | PASS |
| maxrss_le_1_05x_jf | PASS |
| maxrss_le_1_0x_jf_stretch | PASS |
| serial_write_le_0_25_conservative | PASS |
| serial_write_le_0_25_strict | PASS |
| spill_bytes_zero_all_runs | PASS |

- 端到端 wall 中位比值（RK/JF 最优网格）：**0.8146×**（硬目标 ≤1.0×，过渡线 ≤1.05×）；maxrss 中位比值：**0.9688×**（硬门 ≤1.05×，stretch ≤1.0×：True）；计数段 wall 比值：**0.4923×**（门 ≤0.8×）。

| 臂 | n | 端到端 wall 中位 (s) | maxrss 中位 (GiB) | 计数段 wall 中位 (s) | 计数 CPU/wall | 串行写占比 (中位) | 保守串行占比 (中位) | spill_bytes max |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| jf_160M | 6 | 14.2184 | 4.6537 | 11.0427 | 16.387 | n/a | n/a | 0 |
| jf_320M | 6 | 9.31 | 3.1021 | 5.9947 | 17.099 | n/a | n/a | 0 |
| jf_80M | 6 | 16.7282 | 4.6537 | 13.5701 | 16.32 | n/a | n/a | 0 |
| rk | 6 | 7.5841 | 3.0053 | 2.9512 | 18.2334 | 0.0397 | 0.0501 | 0 |

### `.fq.gz` 压缩输入单列采集（本阶段记录比值，不设硬门）

- RK `wall/median` vs JF 最优管道/generator 比值：**1.7659×**；RSS 比值：**1.9827×**（JF `-s 320M`，解压开销计入计时）。

| 压缩输入臂 | n | wall 中位 (s) | maxrss 中位 (GiB) |
| --- | --- | --- | --- |
| jf_gz_generator | 4 | 9.8614 | 3.1021 |
| jf_gz_pipe | 4 | 9.8238 | 3.1054 |
| rk_gz | 4 | 17.3475 | 6.1505 |

## 3. S1 vs S2 预注册 spike（plan §3.2-A-3）

- 预注册假设：On B (obs/distinct=1.83) S1 beats S2; on high-repeat synthetic (obs/distinct>=10) S2 beats S1. Internal strategy chosen adaptively by local repeat factor (not exposed as user engine knob).
- 自适应路由说明：S2_ADAPTIVE_REPEAT_THRESHOLD in src/count/pipeline.rs (local repeat >= 2.5 selects S2; below selects S1).
- **spike 总判定**：`True`。

| 数据集 | obs/distinct | S1 计数 wall (s) | S2 计数 wall (s) | auto 无覆盖计数 wall (s) | 预注册胜方 | 方向成立 | 跨策略字节一致 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| benchmark_B_obs_per_distinct_1.83 | 1.8302 | 2.8769 | 5.2265 | 2.8845 | S1 | True | True |
| high_repeat_amplicon_panel | 13.0452 | 0.2667 | 0.2234 | 0.2221 | S2 | True | True |

## 2b. L2 组件微基准门禁（16,000 固定键，α≈0.9099，单线程，冻结 SPEC）

- 归档：`p19_l2_micro.json`；**硬门禁结果 `gate_pass=True`**（插入 + 2-bit 编解码吞吐中位 **33.153 M windows/s/core**，门线 ≥20 M/s/core）；槽宽 **10.5 B/slot**（≤10.5），α=`0.9099`（∈[0.90,0.93)），probe avg≤4 / P99≤16 由单测 `soa_table` 断言。

## 2c. 端到端每核吞吐 P19 标定基线与 >5% 回退红灯规则

- 归档：`p19_per_core_baseline.json`；标定值：**6.2132 M windows/CPU-s**（口径 `end_to_end_user_plus_sys_cpu_s_median_over_runs`，n=`6` 中位）；冻结回退容忍 **0.05**（`current < 0.95 * baseline` 即 `p19_per_core_gate.py check` 退出 1）。

## 3b. Phase 19 正确性矩阵（暴力 Python oracle / P15 行为一致 + 跨线程逐字节一致）

- 来源：`p19_correctness_matrix.json`；结果：**pass**（`all_pass=True`）；覆盖组断言数：**83**；执行耗时：`320.47s`；二进制 sha256 `266ecb80df3f8bcd…`。
- 覆盖范围：k∈{5,21,31,32,33,63,64}、canonical/非 canonical、threads∈{1,2,3,4,8,20,64}、多文件、4 成员拼接 gz/bz2/xz 与无扩展 magic 多成员、多行 FASTA、含 N/小写/短读/空窗口/0 字节输入、`count=100,000` u16 溢出侧表、S1/S2 跨策略字节一致、`-L/-U` 过滤。完整逐组列表见 JSON。

## 4. Phase 15 干净基线（benchmark_p15_n5.json）

- 来源：`benchmark_p15_n5.json`；日期：`2026-12-25T22:57:38+0800`；commit：`dbc35dc789c169623775e8b874ad3e1224b7a786`。

| 组 | n | wall 中位 (s) | maxrss 中位 (GiB) | count_pass_all |
| --- | --- | --- | --- | --- |
| jf_t20_s320m_reference | 5 | 9.0715 | 3.0989 | True |
| rk_baseline_pre_p15_t20_sorted | 6 | 13.8915 | 8.7766 | True |
| rk_p15_t20_sorted | 6 | 12.4143 | 8.8297 | True |

- 记录的对比指标：`{"outputs_byte_identical_sample0": true, "p15_over_baseline_maxrss_median_ratio": 1.0061, "p15_over_baseline_wall_median_ratio": 0.8937, "prior_audit_n3_summary_ref": {"JF_t20_s320M_rss_median_gib": 3.0991, "JF_t20_s320M_wall_median_s": 9.32, "RK_t20_default_sorted_rss_median_gib": 8.8469, "RK_t20_default_sorted_wall_median_s": 14.9}}`

## 5. SoA 紧凑表基线（benchmark_soa_table_n6.json）

- 来源：`benchmark_soa_table_n6.json`；日期：`2026-12-26T00:22:58+0800`；commit：`ca4aac9b0552b25091de60b60f0d7a475060c0e0`。

| 组 | n | wall 中位 (s) | maxrss 中位 (GiB) | count_pass_all |
| --- | --- | --- | --- | --- |
| jf_t20_s320m_reference | 5 | 9.4553 | 3.0992 | True |
| rk_baseline_pre_p15_t20_sorted | 6 | 12.7948 | 8.7676 | True |
| rk_p15_t20_sorted | 6 | 12.0153 | 4.018 | True |

- 记录的对比指标：`{"outputs_byte_identical_sample0": true, "p15_over_baseline_maxrss_median_ratio": 0.4583, "p15_over_baseline_wall_median_ratio": 0.9391, "prior_audit_n3_summary_ref": {"JF_t20_s320M_rss_median_gib": 3.0991, "JF_t20_s320M_wall_median_s": 9.32, "RK_t20_default_sorted_rss_median_gib": 8.8469, "RK_t20_default_sorted_wall_median_s": 14.9}}`

## 6. Phase 20 退出硬门禁（`benchmark_p20_exit.json`）

- 归档：`benchmark_p20_exit.json`；测量平台：aarch64 Linux (20 cores, 121 GiB RAM); benchmark run on local machine；记录时间：`2026-12-28T02:02:25+0800`；`rk_binary_sha256`：`ee8b01a439f818c3…`。
- `hard_gate_summary` 通过项：**13/14**；全部标志：`False`。

### 6.1 全部 section 门禁汇总

| section | all_pass / hard_gate_pass | gates 通过数 | elapsed_s (s) |
| --- | --- | --- | --- |
| byte-identity | True | 5/5 | 600.66 |
| cgroup-1b | True | 6/6 | 1285.15 |
| cgroup-b | True | 4/4 | 195.19 |
| g3-g4 | True | 6/7 | 869.99 |
| g5-gz | True | 4/4 | 806.38 |
| g7 | True | — | 1967.86 |
| g8-size | True | 5/5 | 1651.86 |
| g9 | True | 5/5 | 50.04 |
| skew-cgroup | True | 5/5 | 43.55 |
| u64 | True | 5/5 | 93.91 |


### 6.2 G7 外存 `--memory` 墙钟比（对标 KMC `-m -sm`）

- G7 `all_pass=True`，`overall_summary`：`any_budget_hard_floor_le_1_05x_kmc=True`，`best_rk_over_best_kmc_ratio=0.9627`。G7 正式判定取两预算档任一档硬底达标（`any_budget_hard_floor_le_1_05x_kmc`）；上表逐档如实列出各档比值与单档 `hard_gate_pass`/`challenge_pass`。

| budget | rk wall 中位 (s) | KMC wall 中位 (s) | rk/KMC 中位比 | hard_gate_pass (≤1.05x) | challenge_pass (≤1.0x) | count_pass_by_arm |
| --- | --- | --- | --- | --- | --- | --- |
| 2GiB | 7.5762 | 3.5128 | 2.1567 | False | False | rk=True, kmc=True |
| 4GiB | 2.9629 | 3.0778 | 0.9627 | True | True | rk=True, kmc=True |


### 6.3 G8 文件体积 B/key 与压缩归档

| k | v3_bytes | v3_b_per_key | jf_min_valid_b_per_key | jf_le_v3_b_per_key | k31_le_9_5_and_2_5gb |
| --- | --- | --- | --- | --- | --- |
| 8 | 165960 | 5.045 | 6.0146 | True | n/a |
| 16 | 942055199 | 5.3097 | 8 | True | n/a |
| 21 | 1651736885 | 7.191 | 10 | True | n/a |
| 31 | 2385909761 | 9.1113 | 12 | True | True |
| 51 | 3794287465 | 14.0652 | 17 | True | n/a |
| 64 | 4327186482 | 17.0536 | 20 | True | n/a |


- 压缩归档：`archive_bytes=1578196829`，`uncompressed_bytes=2385909761`，`archive_bytes_per_key=6.0268`，`size_ratio_vs_uncompressed=0.6615`；解压 SHA-256 与原库相等：`True`；`query`/`dump`/`stats` 对归档返回码：`query rc=4, dump rc=4, stats rc=4`。

### 6.4 其他核心性能与点查门禁比值

- G3/G4 内存充足（`spill_bytes==0`，`best_jf_arm=jf_320M`）：`wall_median=0.7305`，`maxrss_median=1.0492`，`hard_gate_pass=True`，`stretch_1_0x_rss_pass=False`。
- G5 `.fq.gz` 压缩输入：`wall=0.7009`，`maxrss=1.011`，`all_pass=True`。
- G9 点查（`n_keys=100000`）：RK 中位 `0.0919s` vs JF `0.1931s`（比值 `0.4759`），`all_pass=True`；冷盘单列：RK `0.0914s` vs JF `0.5722s`。

## 7. Phase 21 集合代数 G10 性能与标签门禁（`p21_algebra_g10.json`）

- 归档：`p21_algebra_g10.json`；`worktree_head`：`6461760231db`；`rk_binary_sha256`：`030d60f33ebb4006…`；meryl 版本：`meryl 1.4.2`。
- 测量计时器：`/usr/bin/time -v (GNU time; wall elapsed and Maximum resident set size)`；ABBA 每块模式 `R M M R`，`blocks=3`（每臂 `n=6`，另各含 1 次不计入统计的 warm-up）。
- 库规模口径：每库 `2000000` 条 `100 bp` reads（`k=31`，canonical），实测 50 库 distinct 最小/中位/最大 = `38783688` / `38793360.5` / `38804039`（Benchmark A 参考 distinct `36832270`）。
- meryl 调用口径：`meryl 1.4.2 native default operator print (meryl defaults to 20 threads here; no artificial threads=/memory= throttling; non-count `output` asserts width<65 on this aarch64 build so native `print` to stdout file is used); correctness verified once per unit by external-sort merge-join on canonical-normalized full meryl output vs RK dump, and SHA-256 of all timed RK outputs checked equal to warm output`；门限：wall 中位比 `≤ 0.7`，峰值 RSS 中位比 `≤ 0.5`。
- **总门禁 `all_pass`：True**（`g10_pass=True`、`composite_pass=True`、`label_spotcheck_pass=True`、跨单元二进制一致 `True`、finalize 时源码树干净 `True`）。

### 7.1 G10 10 / 50 库 `sum` / `intersect` / `difference` 对 meryl 中位数比

| 单元 (库数:算子) | n/臂 | wall 中位 RK / meryl (s) | wall 比 | wall ≤0.7× | RSS 中位 RK / meryl (GiB) | RSS 比 | RSS ≤0.5× | 全量逐键精确一致 | pass |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 10:difference | 6 | 1.55 / 3.115 | 0.4976 | True | 3.35 / 10.533 | 0.3181 | True | True (distinct=759, mismatch=0) | True |
| 10:intersect | 6 | 1.695 / 75.365 | 0.0225 | True | 3.851 / 10.528 | 0.3658 | True | True (distinct=37118122, mismatch=0) | True |
| 10:sum | 6 | 1.715 / 81.865 | 0.0209 | True | 3.9 / 10.524 | 0.3706 | True | True (distinct=39999419, mismatch=0) | True |
| 50:difference | 6 | 9.01 / 15.23 | 0.5916 | True | 16.666 / 52.591 | 0.3169 | True | True (distinct=0, mismatch=0) | True |
| 50:intersect | 6 | 9.27 / 80.17 | 0.1156 | True | 17.104 / 52.58 | 0.3253 | True | True (distinct=37104911, mismatch=0) | True |
| 50:sum | 6 | 9.275 / 86.245 | 0.1075 | True | 17.026 / 52.579 | 0.3238 | True | True (distinct=39999963, mismatch=0) | True |

### 7.2 免中间文件复合 AST vs 分步物化与标签位集抽验

| 检查项 | 指标 1 | 指标 2 | 结果 |
| --- | --- | --- | --- |
| 复合 AST (`algebra`) vs 4 步分步 `merge`/`filter` | wall 中位：复合 1.705s / 分步 5.245s（加速 3.0762×） | 键值 100% 相同：True（distinct=38856715） | True |
| 50 库 `popcount(40, sum(...))` 标签位集抽验 | 匹配核心键数：37107526；抽样逐位核验 `200` 键 | 与逐库 `rustkmer query` 标签不一致数：0 | True |

## 8. Phase 22 A4 跨架构与双内存模式并列报告（x86_64 / aarch64 分表）

本节由 `scripts/bench/render_report.py` 从 `scripts/bench/baselines/p22_a4_modes_<arch>.json` 机械生成；基准脚本为 `scripts/bench/p22_a4_modes_bench.py`（两端各自在原生 CPU 上执行，同一随机种子确定性生成输入 FASTQ、统一 ABBA 顺序和计数正确性准入门 `count_pass`）。

工具与模式适用场景并列说明（`estimate` 估算模式按规划推迟至 1.2 补入）：

| 工具 / 模式 | 适用场景与参数口径 |
| --- | --- |
| RK 内存充足（默认 `countengine`） | 内存预算充足（≥ 物理可用 RAM 一半以上）时的最快精确计数；输出 RKDB v3，支持后续 query/代数/互导 |
| RK `--memory <B>`（严格预算外存桶模式） | 内存受限主机或严格 cgroup 限制环境；给定硬预算（最小 4 MiB），递归叶分治保持峰值 RSS 受控；自动路由外存预算执行器并强制排序 |
| Jellyfish 2.3.x | 经典 k-mer 计数基线；需显式 `-s` 槽数网格寻优，`-s` 为哈希槽数预分配而非内存上限；`-m` 指定 k |
| KMC 3.2.4 | 大基因组快速磁盘/内存计数；参数 `-ci1 -cs1000000` 保留 singleton 且避免 30,732 截断，磁盘外存参数 `-sm` |
| meryl 1.4.2 | Merqury 生态与计数/集合代数；`memory=<GB>` 控制预算，`count` 为 canonical（内部代表元字母序为 ACTG，脚本已归一到标准 ASCII canonical 比对） |
| FastK 1.2 | FastK 生态与 Smudgeplot 上游 k-mer 表/覆盖对提取；`-k` 指定 k 长 |

- 跨架构输入 SHA-256：x86_64 `b211c8a5177137eb…`，aarch64 `b211c8a5177137eb…`；两端输入字节完全一致：`True`。

### 8.1 `x86_64` 分表（原生 `x86_64`，threads=`4`）

- 输入：`2000000` 条 `100` bp reads（基因组长度 `12000000` bp，seed=`20261228`），`k=31`，canonical=`True`，ABBA `blocks=3`（每臂 `n=6`）。
- 工具版本：RK `rustkmer 1.0.0`；JF `jellyfish 2.3.1`；KMC `K-Mer Counter (KMC) ver. 3.2.4 (2024-02-09)`；meryl `meryl 1.4.2`；FastK（CLI 无 `--version` 参数，探测输出 Usage 首行；版本以采集环境 pin 记录为准）。
- **`count_pass_all`（全臂 distinct 与总观测数相等 + ≥4,000 抽样键精确核对）：`True`**；最优 JF 臂：`jf_s_80M`。

| 臂 | 模式类别 | n | wall 中位 (s) | wall min–max (s) | maxrss 中位 (GiB) | wall 比 vs RK 内存充足 | RSS 比 vs RK 内存充足 | count_pass |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| rk_in_memory | RK 内存充足 | 6 | 5.2679 | 5.0951–5.5098 | 1.0264 | 1 | 1 | True |
| rk_memory_2GiB | RK `--memory 2GiB` 严格预算 | 6 | 2.573 | 2.5549–2.5974 | 1.3477 | 0.488 | 1.313 | True |
| rk_memory_512MiB | RK `--memory 512MiB` 严格预算 | 6 | 4.0598 | 2.8634–4.1961 | 0.4282 | 0.771 | 0.417 | True |
| fastk_default | 对标工具 | 6 | 3.306 | 3.1857–3.4454 | 0.6568 | 0.628 | 0.64 | True |
| jf_s_160M | 对标工具 | 6 | 10.8366 | 10.7304–10.9857 | 1.5828 | 2.057 | 1.542 | True |
| jf_s_320M | 对标工具 | 6 | 11.8691 | 11.7853–12.0542 | 3.0881 | 2.253 | 3.009 | True |
| jf_s_80M | 对标工具 | 6 | 10.0777 | 9.836–10.2021 | 0.8095 | 1.913 | 0.789 | True |
| kmc_default | 对标工具 | 6 | 2.8447 | 2.7837–2.8638 | 1.9194 | 0.54 | 1.87 | True |
| meryl_default | 对标工具 | 6 | 10.7462 | 10.5046–10.7814 | 1.5339 | 2.04 | 1.494 | True |
| meryl_memory_1g | 对标工具 | 6 | 11.7923 | 11.7263–12.0076 | 1.3134 | 2.239 | 1.28 | True |

### 8.2 `aarch64` 分表（原生 `aarch64`，threads=`4`）

- 输入：`2000000` 条 `100` bp reads（基因组长度 `12000000` bp，seed=`20261228`），`k=31`，canonical=`True`，ABBA `blocks=3`（每臂 `n=6`）。
- 工具版本：RK `rustkmer 1.0.0`；JF `jellyfish 2.3.1`；KMC `K-Mer Counter (KMC) ver. 3.2.4 (2024-02-09)`；meryl `meryl 1.4.2`；FastK（CLI 无 `--version` 参数，探测输出 Usage 首行；版本以采集环境 pin 记录为准）。
- **`count_pass_all`（全臂 distinct 与总观测数相等 + ≥4,000 抽样键精确核对）：`True`**；最优 JF 臂：`jf_s_80M`。

| 臂 | 模式类别 | n | wall 中位 (s) | wall min–max (s) | maxrss 中位 (GiB) | wall 比 vs RK 内存充足 | RSS 比 vs RK 内存充足 | count_pass |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| rk_in_memory | RK 内存充足 | 6 | 2.1944 | 2.1527–2.2768 | 1.0436 | 1 | 1 | True |
| rk_memory_2GiB | RK `--memory 2GiB` 严格预算 | 6 | 1.5064 | 1.4766–1.5792 | 1.3411 | 0.686 | 1.285 | True |
| rk_memory_512MiB | RK `--memory 512MiB` 严格预算 | 6 | 1.6768 | 1.6244–1.6926 | 0.4259 | 0.764 | 0.408 | True |
| fastk_default | 对标工具 | 6 | 1.7464 | 1.7399–1.766 | 0.6537 | 0.796 | 0.626 | True |
| jf_s_160M | 对标工具 | 6 | 7.2063 | 7.0792–7.2928 | 1.579 | 3.284 | 1.513 | True |
| jf_s_320M | 对标工具 | 6 | 7.7552 | 7.707–7.8486 | 3.0844 | 3.534 | 2.956 | True |
| jf_s_80M | 对标工具 | 6 | 6.8037 | 6.6068–6.9048 | 0.8078 | 3.1 | 0.774 | True |
| kmc_default | 对标工具 | 6 | 2.651 | 2.6116–2.7568 | 1.9134 | 1.208 | 1.833 | True |
| meryl_default | 对标工具 | 6 | 11.0024 | 6.1154–11.3705 | 1.7705 | 5.014 | 1.697 | True |
| meryl_memory_1g | 对标工具 | 6 | 11.0575 | 10.5386–11.9862 | 1.3189 | 5.039 | 1.264 | True |

## 9. Phase 22 `1.0.0` L1 全量终验（同机同口径重跑 P20 退出门禁）

*本节由 `scripts/bench/render_report.py` 从 `p22_l1_final_gates.json` 机械生成。22d 收官阶段在干净 `1.0.0` release 二进制与安静独占机器上，使用未修改的 `scripts/bench/p20_exit_gates.py` 完整重跑全部 10 个 section（G2–G9 与 cgroup/u64 全部硬门禁），测量平台：`aarch64 Linux (20 cores, 121 GiB RAM); 1.0.0 release binary on local machine`。*

- 归档：`p22_l1_final_gates.json`；测量时 git commit：`e127f490f859626a01c4f77fdb15f865951b0790`；记录时间：`2026-12-29T07:41:39+0800`。
- `rk_binary_sha256`：`1abe6cbe091d32b39625764cf4dfbcaf134726fba576b715665931ece01cb1d2`；`jellyfish`：`jellyfish 2.3.1`。
- **10/10 section 全部通过**：`True`；**13 项硬门禁通过**：**13/13**（`stretch` 加分项单列、不计入硬门禁）。

### 9.1 L1 硬门禁标志汇总（与 §5.2 G2–G9 及补充项一一对应）

| hard_gate_summary 键 | 实测值 | 性质 |
| --- | --- | --- |
| all_6k_b_per_key_le_jf | True | 硬门禁 |
| byte_identity_29_configs | True | 硬门禁 |
| cgroup_budget_on_1B_4GiB_2GiB | True | 硬门禁 |
| cgroup_budget_on_B_4GiB_2GiB | True | 硬门禁 |
| cgroup_skew_90pct_12bp_96MiB | True | 硬门禁 |
| compressed_archive_and_error_hints | True | 硬门禁 |
| g7_external_wall_le_1_05x_kmc | True | 硬门禁 |
| k31_b_per_key_le_9_5_and_le_2_5gb | True | 硬门禁 |
| memory_plenty_v3_maxrss_le_1_05x_jf | True | 硬门禁 |
| memory_plenty_v3_maxrss_le_1_0x_jf_stretch | False | stretch 加分项（非硬线） |
| memory_plenty_v3_wall_le_1_0x_jf | True | 硬门禁 |
| point_query_g9 | True | 硬门禁 |
| supplementary_g5_fq_gz_wall_and_rss_le_1_05x | True | 硬门禁 |
| u64_exact_and_compat | True | 硬门禁 |


### 9.2 全部 10 个 section 终验结果

| section | all_pass / hard_gate_pass | gates 通过数 | elapsed_s (s) |
| --- | --- | --- | --- |
| byte-identity | True | 5/5 | 577.19 |
| cgroup-1b | True | 6/6 | 1276.03 |
| cgroup-b | True | 4/4 | 196.73 |
| g3-g4 | True | 6/7 | 882.55 |
| g5-gz | True | 4/4 | 811.54 |
| g7 | True | 见 overall_summary | 1982.49 |
| g8-size | True | 5/5 | 1658.38 |
| g9 | True | 5/5 | 50.52 |
| skew-cgroup | True | 5/5 | 41.85 |
| u64 | True | 5/5 | 13.78 |


---

## 附录：Phase-12 合并验证机械报告（原文保留）

*以下为 `scripts/bench/baselines/phase12_merge_mechanical_report.md` 的逐字节内嵌（该文件为 Phase-12 机械渲染器输出的归档副本，用于 CI 无需 `.planning/` 目录即可完整保留历史 merge 裁决证据）。*

# rustkmer vs Jellyfish2 — Phase 12 full-scale merge verdict report

*Mechanically rendered from the committed evidence documents by `python3 scripts/bench/phase11.py --stage render`. Every number below is read from those documents — the renderer holds no measurement literals and consults no clock — so re-rendering reproduces this file byte-for-byte and a hand-edited number is detectable (T-12-01/T-04-07 contract). The report carries no per-artifact clock fields by construction.*

## Verdict

| k | verdict | rustkmer merge median wall (s) | jellyfish merge median wall (s) |
|---|---|---|---|
| 21 | YES | 63.34 | 88.44 |
| 31 | YES | 82.86 | 114.7 |

Overall: **YES** — decision **NO-INVEST** (exit code 0). Both outcomes are valid recorded results.

Rule: acceptance compares merge-arm wall medians only; rustkmer merge is YES at a k when its median wall <= the jellyfish-merge median wall at that k (equality is match-or-beat; no tolerance band); overall YES requires YES at both k=21 and k=31; merge-t1 is scaling evidence and never enters the verdict

## Comparator-shape asymmetry

each tool merges its own representation of identical, parity-validated input data. Threads/flags/merge-route/sha256 are recorded per arm below; defaults-only flags during measurement (no flag sweep — MBF-01 is post-verdict v2.2+ work, only on INVEST).

### Per-arm methodology (k=21)

| arm | tool | threads | argv | route | output sha256 | binary sha256 |
|---|---|---|---|---|---|---|
| merge | rustkmer | defaults | `target/release/rustkmer merge -i /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_001.k21.rkdb /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_006.k21.rkdb -o /Users/forrest/Data/data/illumina/CRR1936095-phase12-scratch/merged.k21.rkdb` | not-reported | `75ddd231b674a6ec8e48b6eaa1346209de2e5a81b261963f93979d4bbdb0b73c` | `4539b893e8ece53bf2faa417f94a4a64d3e3d6c89f1ff94db38c21fafd6d023b` |
| merge-t1 | rustkmer | 1 | `target/release/rustkmer merge -i /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_001.k21.rkdb /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_006.k21.rkdb -o /Users/forrest/Data/data/illumina/CRR1936095-phase12-scratch/merged.k21.rkdb --num-threads 1` | not-reported | `75ddd231b674a6ec8e48b6eaa1346209de2e5a81b261963f93979d4bbdb0b73c` | `4539b893e8ece53bf2faa417f94a4a64d3e3d6c89f1ff94db38c21fafd6d023b` |
| jellyfish-merge | jellyfish | defaults | `jellyfish merge -o /Users/forrest/Data/data/illumina/CRR1936095-phase12-scratch/merged.k21.jf /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_001.k21.jf /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_006.k21.jf` | not-reported | `8de0aeee50ca4595b532ad70a838d7db58c3e87ccb9c1b41fac633f6488146fe` | `e99c676bbead8f5f520b84359088740aa853b0a0b3b122a21373fe93ae8091ee` |

#### Rates (k=21) — computed only from recorded values

| arm | entry rate (distinct/s) | byte rate (output B/s) | output B/entry |
|---|---|---|---|
| merge | 14165875.92358699 | 283317519.1348279 | 20.000000046808832 |
| merge-t1 | 14437113.129525343 | 288742263.26629126 | 20.000000046808832 |
| jellyfish-merge | 10145483.729081864 | 101454855.1108096 | 10.000001756445668 |


### Per-arm methodology (k=31)

| arm | tool | threads | argv | route | output sha256 | binary sha256 |
|---|---|---|---|---|---|---|
| merge | rustkmer | defaults | `target/release/rustkmer merge -i /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_001.k31.rkdb /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_006.k31.rkdb -o /Users/forrest/Data/data/illumina/CRR1936095-phase12-scratch/merged.k31.rkdb` | not-reported | `c2b974d905b9877589c99ea19964b5cd0b8d85f5e62ef1a8add26318949b1362` | `4539b893e8ece53bf2faa417f94a4a64d3e3d6c89f1ff94db38c21fafd6d023b` |
| merge-t1 | rustkmer | 1 | `target/release/rustkmer merge -i /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_001.k31.rkdb /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_006.k31.rkdb -o /Users/forrest/Data/data/illumina/CRR1936095-phase12-scratch/merged.k31.rkdb --num-threads 1` | not-reported | `c2b974d905b9877589c99ea19964b5cd0b8d85f5e62ef1a8add26318949b1362` | `4539b893e8ece53bf2faa417f94a4a64d3e3d6c89f1ff94db38c21fafd6d023b` |
| jellyfish-merge | jellyfish | defaults | `jellyfish merge -o /Users/forrest/Data/data/illumina/CRR1936095-phase12-scratch/merged.k31.jf /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_001.k31.jf /Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_006.k31.jf` | not-reported | `3843f69f014cd4fa7e4495291dc3296c7ed2d1e698a799ad3aac29a7f5af5ad6` | `e99c676bbead8f5f520b84359088740aa853b0a0b3b122a21373fe93ae8091ee` |

#### Rates (k=31) — computed only from recorded values

| arm | entry rate (distinct/s) | byte rate (output B/s) | output B/entry |
|---|---|---|---|
| merge | 13834825.006034276 | 276696500.62756455 | 20.00000003663791 |
| merge-t1 | 13746895.311188392 | 274937906.72742534 | 20.00000003663791 |
| jellyfish-merge | 9994364.428945074 | 119932388.91020052 | 12.00000157717479 |


## Predicted vs measured (ladder extrapolation)

| k | arm | predicted wall (s) | measured median wall (s) | delta (s) |
|---|---|---|---|---|
| 21 | merge | 53.84865958547661 | 63.34 | 9.491340414523393 |
| 21 | jellyfish-merge | 77.26391787523114 | 88.44 | 11.176082124768854 |
| 31 | merge | 73.36277547930045 | 82.86 | 9.497224520699547 |
| 31 | jellyfish-merge | 105.52449658729188 | 114.7 | 9.175503412708125 |

Caveat: slice-scale extrapolation under a two-point linear model — MBENCH-04's predicted-vs-measured check at full scale is the backstop (D-07); no slice-scale number is presented as a full-scale prediction without this caveat and the backstop named (milestone Pitfall 14)

## Parity evidence

- k=21: legs [leg1-aggregate-conservation, leg2-recount-vs-merged, leg3-dump-vs-dump]; anchors exact=True expected=8967099203 actual=8967099203; merges recorded=2
- k=31: legs [leg1-aggregate-conservation, leg2-recount-vs-merged, leg3-dump-vs-dump]; anchors exact=True expected=8275694030 actual=8275694030; merges recorded=2

## Memory is context, not a decision axis

Peak RSS and physical footprint are recorded per rep as context only — the merge verdict compares recorded wall medians only. No memory-superiority claim over the streaming jellyfish merge comparator is made or implied (milestone Pitfall 6).

merge-t1 (--num-threads 1) reads as a like-for-like single-worker scheduling point: the CLI child pool contract is exactly 2 OS threads at N=1 (2N+1 at N>1, tests/thread_pool_size_tests.rs), not a one-OS-thread measurement; merge-t1 is scaling evidence and never enters the YES/NO verdict

## Input fingerprints

- `/Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_001.k21.rkdb` — sha256=`409b76362e37f3794de9e8c2d1c12edb9b6157a59d7bcd51a5d51faa25383c63` size_bytes=13292834822
- `/Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_006.k21.rkdb` — sha256=`9748ef7798b54bbac3db0928df3830f383e5f0e62f8c767149a03b03ffcc409d` size_bytes=13294483202
- `/Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_001.k21.jf` — sha256=`5f14f78eaee40591d4fec4c2e8089c4300d8832674438a153359584f00bc309e` size_bytes=6646418886
- `/Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_006.k21.jf` — sha256=`136803aca29972cc6a6d11a2ca60c191cf542d5f2450f4b7cb6dee24943e6729` size_bytes=6647243076
- `/Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_001.k31.rkdb` — sha256=`c2c7ebdf6bb15f967c794c423cd69e303aa22ff66b7a48a889c5842fd5c07f23` size_bytes=16641359442
- `/Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_006.k31.rkdb` — sha256=`9ab882e29c5a35acfb418784c6b14183aa5c3070c0b63808e6281f77a3eb4f7d` size_bytes=16642703542
- `/Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_001.k31.jf` — sha256=`a6a40944ba783fcb4107014ffb6cd4d14f0325b393622f9365c5e65823c8c369` size_bytes=9984817368
- `/Users/forrest/Data/data/illumina/CRR1936095-merge-inputs/part_006.k31.jf` — sha256=`41647a68e729eeba24d7c6daa78f6a2333218d8142de24246d4524504c812c61` size_bytes=9985623828

## Provenance

- rustkmer binary: `/Users/forrest/GitHub/rustkmer/target/release/rustkmer` — size_bytes=2966832 sha256=`4539b893e8ece53bf2faa417f94a4a64d3e3d6c89f1ff94db38c21fafd6d023b`
- jellyfish binary: `/opt/homebrew/Cellar/jellyfish/2.3.1/bin/jellyfish` — size_bytes=374544 sha256=`e99c676bbead8f5f520b84359088740aa853b0a0b3b122a21373fe93ae8091ee` (build profile pinned-comparator-2.3.1)
- results build: git commit `e9df71af0ba086ed4d50e0bcc7901ab7766c2e5b`, dirty=True, profile release, rustc 1.101.0-nightly (07e526db9 2026-10-19)
- Renderer source commit (last commit touching this renderer): `68e2f3e5e753ac65c113aba9561bfbc1eaead2b5`

---

*Generated file — do not edit by hand. Regenerate with `python3 scripts/bench/phase11.py --stage render --results <k21 results> <k31 results> --parity-doc <k21 parity> <k31 parity> --verdict-doc 12-VERDICT.json --ladder-doc 11-LADDER-RESULTS.json --out 12-MERGE-REPORT.md --proof-out 12-RENDER-PROOF.json`; phase directory `.planning/phases/12-full-scale-merge-verdict/`.*
