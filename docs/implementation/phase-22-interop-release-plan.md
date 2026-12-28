# Phase 22 互导、输入扩展与 `1.0.0` 双层门禁发布方案

> 状态：**路线 A 推进中，22a 启动**。
> 上游权威依据：`03_rustkmer_next_development_plan.md` 的 Phase 22（任务 1–3、退出硬门）、
> §5.2 L1 工程门禁总表（G1–G13 中归属 `1.0.0` 的项）与 §5.3 L2 Adoption 门禁表（A1–A4）。
> 本文记录子 PR 串行链、clean-room 二进制格式规范冻结参数与本地优先验证口径。
> 全程遵守“本地测试优先”：本地契约测试、真值对拍、clippy（双 Linux target 及四平台交叉）、fmt、
> zero-C、审计棘轮全绿后才推 PR；CI 仅在本地里程碑全绿后使用，全绿后再合入 `dev`。

## 1. 子 PR 串行拆分

| 子阶段 | 范围 | 核心退出硬门 |
|---|---|---|
| **22a** | 纯 Rust clean-room `.jf` reader/writer 与 KMC `.kmc_pre/.kmc_suf` reader；`convert` 支持 `rkdb ↔ jf`、`.kmc → rkdb/jf`；`query/histogram/stats/dump/info` 支持 `--db-format auto` 自动嗅探并直接读取 `.jf`/`.kmc`；统一适配层同时支持有序输入与互导 | `.rkdb → .jf` 经真实 `jellyfish histo` 逐 bin 0 差异、`jellyfish dump -c -t` 键值 100% 一致、`jellyfish query` 抽检 100% 一致；`.jf → .rkdb` 往返一致；KMC 读取与 `kmc_tools transform ... dump` 键值 100% 一致（k=21,31、canonical 与 `-b`）；截断/畸形输入零 panic；离线 fixture 测试在 CI 三平台无外部二进制依赖下全绿 |
| **22b** | 纯 Rust `ruzstd`（`0.9.1`，MIT，`KillingSpark/zstd-rs`，464 stars，2026-10 发布）zstd `.zst` 流式解码与多帧拼接；magic 嗅探优先（gzip/bz2/xz/zstd）；`@list.txt` / `--file-list` / 逗号列表 / stdin `-`；`query --per-read`；`dump --format fasta`（JF 兼容 `>count\nseq`） | 同一 reads 经明文 FASTA/FASTQ、多成员 gz、bz2、xz、zst（含改错扩展名）及逗号/`@list`/stdin 输入 `count` 结果 100% 一致（v3 逐字节一致）；`query --per-read` 与 Python 暴力逐 read 精确一致；`zero-C` PASS；损坏压缩流非零退出且不留半成品 |
| **22c** | `docs/migration-from-jellyfish.md` 与 `docs/cli-contract.md` 更新及逐项 CLI 契约断言；仓库内 `modules/local/` 最小 Nextflow 模块与测试流水线、`examples/snakemake/` wrapper 实测；§6.5 v2 轨复核 | A2 迁移表每个参数差异均有 CLI 测试断言；v2 轨 `expected 28/28`、`buggy 8/28`；仓库内 Nextflow/Snakemake 流水线本地实跑通过 |
| **22d** | L1 全量终验（含 G5 `.fq.gz` wall/RSS `≤1.05× JF` 硬线）；`docs/benchmark-report.md` x86_64 与 aarch64 分表及内存充足/`--memory` 双模式并列；≥10 公开真实物种一致性报告与 `docs/methodology-and-benchmarks.md`；`release.yml` Zenodo 非阻塞后置 job 与补 deposit 脚本；Bioconda `1.0.0` recipe 与四平台自有 conda channel 兜底脚本；五源版本升 `1.0.0` | L1 适用硬门同机实测归档全过；外部发布类动作（`v1.0.0` tag、PyPI/crates.io 上传、上游 Bioconda PR、自有 conda channel 上传、Zenodo OAuth）执行前必须取得用户明确授权与凭据确认，绝不擅自对外发布 |

## 2. Clean-room `.jf`（Jellyfish 2.3.1）格式规范冻结

依据 JF 2.3.1 二进制实测（`jellyfish info -j` / `dump -c -t` / `histo` / `query`）与公开布局规范核对，
本机交叉验证覆盖 `k ∈ {7, 21, 25, 31, 51, 64}`、canonical/非 canonical、`counter_len ∈ {1, 2, 4, 8}`：

1. **Header 块**：
   - 前 9 字节为 ASCII 十进制零填充整数 `hsize`（如 `000001327`），表示**紧随其后的 header 块总字节数（不含前 9 字节）**。
   - 其后 `hsize` 字节为 UTF-8 JSON 文本，JSON 对象结束后以 `\x00` 填充至对齐边界；解析时用流式 JSON 解析器只取第一个 JSON 值（忽略尾部 NUL 填充）。
   - 数据区精确起始偏移 `data_offset = 9 + hsize`。
2. **Header JSON 必需字段**：
   - `format`：必须为 `"binary/sorted"`（JF `count` 默认输出格式；其他 `format` 返回 `rc=4` 受控错误）。
   - `key_len`：`2*k`（比特数，**不是碱基数**），要求 `2 <= key_len <= 128` 且偶数（本工具 `u128` 编码支持 `k ∈ 1..=64`）。
   - `counter_len`：计数占用字节数 `cw`（`1..=8`）。
   - `canonical`：布尔值，`true` 表示 canonical（双向最小）库。
   - writer 额外输出 `alignment: 8`、`val_len: 7`、`size`（2 的幂，掩码 `size - 1`）、`matrix1`（GF(2) 矩阵 `{c: 2k, r, identity: false, columns: [u64; c]}`）、`max_reprobe` 与 `cmdline`。
3. **数据区记录**：
   - 记录数 `N = (file_size - data_offset) / (kb + cw)`，其中 `kb = ceil(key_len/8)`；要求整除（余数非零判截断/损坏）。
   - 每条记录：`kb` 字节**小端** key 整数 `kv`（右对齐在 `kb` 字节低位，2-bit 碱基编码 `A=0,C=1,G=2,T=3`，第 `j` 个碱基（0 起始从左向右）位于 `2*(k-1-j)` 位；读取时 mask 低 `key_len` 位与 JF `clean_msw` 一致），紧跟 `cw` 字节**小端**计数 `count`。
   - **关键顺序事实**：`.jf` body **不是按 `kv` 数值排序**，而是按 `(pos, kv)` 升序排列，其中 `pos = matrix1.times(kv) & (size - 1)`！`jellyfish dump`/`histo` 顺序输出全部记录；`jellyfish query` 在该顺序上做插值二分。因此：
     - reader 逐条读取全部记录后按内部 key 升序重排供查询/转换，不假设文件内数值有序；
     - writer 必须把记录按 `(pos, kv)` 排序后写出，使 `jellyfish dump`、`histo` 与 `query` 三者全部 100% 精确。
4. **GF(2) `matrix1.times` 定义**（与 `RectangularBinaryMatrix::times_loop` 对齐）：
   - `columns` 长度 `c = key_len`，每个元素是 `r` 位掩码。
   - `times(kv)`：`res = 0`，对 `b` 从 `0` 到 `c-1`，若 `(kv >> b) & 1 != 0` 则 `res ^= columns[c - 1 - b]`（即整数最低位 `bit 0` 对应 `columns[c-1]`，最高位 `bit (c-1)` 对应 `columns[0]`）。
   - 本工具 writer 用固定种子的确定性 `splitmix64` 生成 `r = min(20, 2k)` 行的非零列掩码，保证同一输入重复转换字节可复现。
5. **内部编码映射**：
   - rustkmer 内部 `u128` key（`encode_kmer_bytes_u128` / `encode_kmer_bytes` 输出及 RKDB v2/v3 存储值）为**右对齐**低 `2k` 位有效整数（首碱基在 `2*(k-1)` 位，末碱基在 `bit 0..1`）。
   - JF `.jf` 的 `kv` 与 KMC 拼装出的 `full` 同样是右对齐低 `2k` 位整数，因此互转**数值直接相等，无需移位**；`decode_kmer_u128` 内部会自行左移对齐后解码。

## 3. Clean-room KMC（3.2.4）格式规范冻结

支持 `kmc_version = 0x200`（KMC2/KMC3 原始输出）与 `kmc_version = 0`（KMC1 排序格式，如 `kmc_tools transform ... sort` 产物）。
已用 Python 原型对 k=21 canonical、k=21 `-b` 非 canonical、k=31 canonical、k=25（非 4 倍数）、KMC1 排序库与 `kmc_tools transform <db> dump -s` 做 **100% 键值对拍一致**验证。

1. **容器标记**：`<prefix>.kmc_pre` 首尾各 4 字节 `"KMCP"`；`<prefix>.kmc_suf` 首尾各 4 字节 `"KMCS"`。用户可传前缀路径、`.kmc_pre` 或 `.kmc_suf` 路径，自动配对同前缀两文件。
2. **尾部定位与 Header**：
   - `kmc_version`：`u32 LE` 位于 `pre[pre_len - 12 .. pre_len - 8]`，仅允许 `0` 或 `0x200`。
   - `header_offset`：`pre[pre_len - 8]` 的 **1 字节 `u8`**；header 起始偏移 `hpos = pre_len - (header_offset + 8)`。
   - 从 `hpos` 按字节流顺序读取（不做 C struct 对齐假设）：
     - `kmer_length`（u32 LE，`1..=64`）、`mode`（u32 LE，必须为 `0`）、`counter_size`（u32 LE，`0..=8`；`0` 表示无计数器，按官方规则 `count=1`）；
     - `lut_prefix_length`（u32 LE，须 `< lut_len_limit` 且 `(k - lut_prefix_length) % 4 == 0`，`k >= lut_prefix_length`）；
     - 若 `kmc_version == 0x200`：读 `signature_len`（u32 LE）后读 `min_count`（u32 LE）；若 `kmc_version == 0`：无 `signature_len`，直接读 `min_count`（u32 LE）；
     - `max_count_lo`（u32 LE）、`total_kmers`（u64 LE）、`both_strands_raw`（u8）；`canonical = (both_strands_raw ^ 1) != 0`（官方 `!both_strands` 取反语义）；
     - 若 `kmc_version == 0`：再读 `max_count_hi`（u32 LE），`max_count = max_count_lo | (max_count_hi << 32)`；否则 `max_count = max_count_lo`。
3. **LUT（`u64` 元素流）与 `GetPrefix`**：
   - LUT 的 `u64` 数组起始于 `pre` 字节偏移 `12`（跳过 4B `"KMCP"` 与首个 8B 恒零元素）。
   - `kmc_version == 0x200`：
     - `size_inner = (pre_len - 8) - 4`，`sig_map_size = (1 << (2*signature_len)) + 1`；
     - `lut_area_bytes = size_inner - (sig_map_size*4 + header_offset + 8)`；
     - `whole_lut_size = lut_area_bytes / 8`（元素个数）。
   - `kmc_version == 0`：`whole_lut_size = 1 << (2*lut_prefix_length)`，且将 `lut[whole_lut_size - 1]` 替换为 `total_kmers` 作为末尾哨兵。
   - 所有声明长度在分配前必须先做 `checked_*` 运算并校验不超过 `pre` 实际文件字节范围。
   - 对第 `i` 个 suffix（`i` 从 `0` 到 `total_kmers - 1`）维护游标 `lut_pos`（初始 `0`）：当 `lut_pos < lut.len()` 且 `lut[lut_pos] == i` 时 `lut_pos += 1`；若游标耗尽越界则判损坏报错。`prefix_val = lut_pos & prefix_mask`（`prefix_mask = (1 << (2*lut_prefix_length)) - 1`，`lut_prefix_length = 0` 时为 `0`）。
4. **Suffix、Counter 与 Key 拼装**：
   - `.kmc_suf` 数据体为 `suf[4 .. suf.len()-4]`；每条记录为 `suf_size` 字节 suffix（`suf_size = (k - lut_prefix_length) / 4`）紧跟 `counter_size` 字节**小端** counter。必须满足 `total_kmers * (suf_size + counter_size) <= suf_body.len()`。
   - suffix 按字节序大端拼成 `u128` 整数 `sval`，`suf_bits = 2*(k - lut_prefix_length)`：`full = sval | (prefix_val << suf_bits)`（若 `suf_bits == 128` 则 `prefix_val` 恒为 0、直接取 `sval`，避免 `<<128` 溢出）。
   - 内部 key `key_internal = full << (128 - 2*k)`。
   - 计数过滤：与 `kmc_tools dump` 默认行为一致，`counter_size != 0` 且 `(count < min_count || count > max_count)` 的记录跳过（不进入输出，但游标照常前进）。
5. **KMC 写出范围**：`1.0.0` 不提供 KMC 原生写出；需要 KMC 库的用户先 `convert` 导出 `.rkdb`（或 `dump` 文本）再经官方 `kmc_tools` 转换，文档与 help 明确说明该路径。

## 4. 本地优先验证与 CI 节奏

- 22a–22d 每个子阶段均在独立分支开发，本地跑通对应 Rust 契约测试、真机 JF 2.3.1 / KMC 3.2.4 / meryl 1.4.2 交叉验证、`cargo +1.101.0 test --offline --locked`、四平台 clippy `-D warnings`、fmt、`check_zero_c.py`、审计棘轮、`mkdocs --strict`（涉及文档时）后再推分支开 PR。
- CI 全绿（仅允许自动重跑 0 步骤平台排队取消的 job，真实失败一律本地修复）后合入 `dev` 并清理特性分支。
