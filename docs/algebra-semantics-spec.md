# RustKmer 集合代数与算子语义规范（SPEC v1，Phase 21a 冻结）

- **文档状态**：`FROZEN for Phase 21b–21d`（规范 ID：`rustkmer-algebra-semantics-v1`）。
- **适用子命令**：`rustkmer merge --op <op>`（新增算子模式）、`rustkmer algebra '<expr>'`、`rustkmer filter '<expr>'`；
  对 legacy `merge`（无 `--op`）的兼容性边界见 §7。
- **配套机器可读 golden**：
  - 21a 算子 golden：`tests/fixtures/algebra/p21a_meryl_golden.json`（schema v1，规范 JSON：`sort_keys=True, indent=2` 加末尾换行）；
  - 21d 标签位集 golden：`tests/fixtures/algebra/p21d_label_golden.json`（由 `scripts/bench/p21d_label_golden.py` 生成并内置
    Python 位运算参考求值器 `eval_label_ast` 与独立集合暴力 oracle 自洽对拍，纯标准库、跨平台逐字节可复现，规范见 §11）。
- **采集与复现脚本**：`scripts/bench/p21a_meryl_golden.py`（同时内置与本规范逐条对应的纯 Python 参考求值器
  `eval_spec_ast` / `eval_similarity_spec`）。
- **实测 oracle 版本**：
  - `meryl`：`meryl --version` 输出精确等于 `meryl 1.4.2`（conda-forge/bioconda 包
    `meryl-1.4.2-h59c66c8_0`，`linux-aarch64`；本机二进制 SHA-256
    `9c080f1b6f8c556010b4133099fc9299aabd81a1861b50082b5bbaa17f5a668d`，同值记录于 golden `meta.meryl_binary_sha256`）。
  - `jellyfish`：`merge -j`（Jaccard / wJaccard）与 `dump -c -t`（用于 similarity golden 交叉验证，
    精确版本字符串记录于 golden `meta.jf_version_output`）。
- **冻结效力**：Phase 21b–21d 的实现必须满足本规范。修改任何已冻结算子的键域、计数公式、零结果规则、
  溢出/除零/兼容性行为、AST 深度/元数上限或退出码，都必须重新评审并同步更新 golden、Python 参考求值器与
  Rust 契约测试。`label-*` 标签位集算子按 master plan 归属 21d，其前置冻结门见 §11（21a 不伪造 meryl label golden）。

---

## 1. 设计原则与计数不变量

1. **`u64` 精确计数，绝不回绕**：rustkmer 内部及 v3 输出中的计数均为 `u64`（`0 ≤ c ≤ 2^64 - 1`）。
   所有 `increase` / `multiply` / `sum`（`union-sum`）/ `intersect-sum` 运算使用 `u64` checked 算术；
   结果超出 `u64::MAX` 时返回 `rc=5 OVERFLOW`（`error_code = "OVERFLOW"`），**禁止** `u32`/`u64` 回绕或静默饱和。
2. **输出数据库键与计数不变量**：
   - 输出 `.rkdb` 中每个键最多出现一次、按规范 k-mer 编码序全局有序（与 `V3Writer`/v2 写出契约一致），
     且**每个落盘键的 `count` 必须满足 `1 ≤ count`**。
   - 任何算子计算得到的数值结果若为 **`0`**，该键**从输出中省略**（绝不写 `count = 0` 的记录）。这条规则同时与
     meryl 的数据库语义（文档原文：*a k-mer cannot have a value of zero — this is interpreted as meaning
     the k-mer does not exist*）一致。
   - 合法输入数据库中每个已存储键的 count 也满足 `count ≥ 1`；参考求值器在读取 profile 时忽略任何 `count = 0`
     的条目（视同“不存在”），保证逻辑自洽。
3. **在场（presence）与缺失的严格区分**：记键 `x` 在输入 `i` 中的在场布尔量为 `present_i(x) = (x ∈ keys(a_i))`。
   只有 `union` 族（并集域）会在某个输入缺失时继续考虑该键，且：
   - `union-min` 等算子**忽略缺失输入**，绝不用 `0` 冒充缺失输入的 count（见 §4.1 实测证据）。
   - 一元过滤与一元算术算子**只遍历输入中存在的键**，绝不凭空生成输入中不存在的键（例如 `equal-to(0, A)`、
     `at-most(0, A)` 输出为空库，即使参数为 0）。

## 2. 输入域、canonical 一致性与 `k` 一致性

1. **叶节点类型**（AST JSON 表达）：
   - `{"db": "<path>"}`：引用一个已有 `.rkdb` 数据库文件（v2 或 v3 均可读，计数统一提升为 `u64` 参与运算）。
     在 golden 文件中，`"db"` 字符串是 `profiles` 字典里的 profile 名称键，与 CLI 中路径字符串同构。
   - `{"count": "<fasta_or_fastq_path>"}`（仅 CLI `algebra` AST 可用，golden 21a 未使用）：内联调用 Phase 20
     `CountEngine` 按全局 `-k` 与 canonical 开关计数并规整为全局有序流，再作为有序叶参与 k 路归并；
     **不强制落中间 `.rkdb` 文件**。同一表达式多次出现的相同 `count(...)` 文本（规范化后路径一致）只计数一次并缓存复用。
2. **全表达式叶兼容性**：静态 AST 语法校验通过后、流式求值开始前，检查所有叶节点（包括内联 `count(...)`）：
   - `k`（k-mer 长度）必须全部相等；
   - `canonical` 模式（canonical vs 非 canonical）必须全部一致；
   - 任一不满足（或引用的数据库不存在/无法解析头部）→ **`rc=4 INPUT_INVALID`**（`ProcessingError::invalid_input`），
     与现有 `execute_merge_u64_path`（`src/cli/commands/merge.rs:519–540`）完全一致。
   - 不同格式版本（v2 与 v3）混读允许，只要 `k` 与 `canonical` 相同。

## 3. 退出码、机器错误码与原子输出契约

与 `src/main.rs` 的 `classify_error` 和 `src/error.rs` 的 `ProcessingError` 构造器严格对齐：

| 退出码 | `error_code` | 触发条件（本规范） | 构造器 |
|---:|---|---|---|
| `0` | — | 成功完成且输出文件原子落盘（或 `similarity` 统计写出成功） | — |
| `2` | `USAGE_ERROR` | 未知算子/非法 AST 结构、AST 深度 `> 128`、元数（输入个数 `N`）超限或不匹配、参数 `X`/`param` 非 `u64` 整数（含负数、浮点、布尔、`> u64::MAX`）、`divide`/`divide-round`/`modulo` 的 `X = 0`、`similarity` 元数或 metric 非法、标签位集参数非法 | `ProcessingError::usage` |
| `3` | `OUTPUT_EXISTS` | 输出路径已存在且未允许覆盖（沿用 `AtomicFileWriter` 覆盖策略） | `ProcessingError::output_exists` |
| `4` | `INPUT_INVALID` | 输入数据库不存在、损坏或头部不可读；叶之间 `k` 不一致；叶之间 `canonical` 不一致 | `ProcessingError::invalid_input` |
| `5` | `OVERFLOW` | `u64` checked 加法/乘法溢出（`> u64::MAX`），或以 v2 格式写出时任一结果计数 `> u32::MAX`（`4,294,967,295`） | `ProcessingError::overflow` |
| `141` | — | 输出管道 BrokenPipe（`src/main.rs` 既有约定） | — |

**原子性硬约束**：任何非 `0` 退出都必须保证**不产生半截输出文件**；若目标路径事先存在，失败时原文件字节保持不变
（只在全部输入成功处理并关闭后通过 `AtomicFileWriter` 原子提交）。与 `tests/exit_codes_and_atomic_output_tests.rs`
中 `merge_u32_overflow_returns_5_across_all_routes_without_partial_output` 的契约一致。

**参数解析域**：AST/CLI 中一元算子参数 `param`（阈值 `N` 或算术常数 `X`）只接受十进制无符号整数字面量且满足
`0 ≤ param ≤ 18,446,744,073,709,551,615`（`u64::MAX`）。负数（如 `-1`）、浮点（如 `1.5`）、科学计数法、布尔值、
空字符串一律判为 `rc=2 USAGE_ERROR`（不用 `strtoull` 式的宽松截断）。

## 4. 算子正式语义（冻结）

记号：对于一个算子节点，其第 `i` 个子表达式的结果键→count 映射为 `a_i`（`i ∈ {0, …, N-1}`）。
对键 `x`，记 `P(x) = { i ∈ {0,…,N-1} : x ∈ keys(a_i) }`（含 `x` 的输入下标集合），`c_i = a_i[x]`（`i ∈ P(x)`，`c_i ≥ 1`）。

### 4.1 集合算子（N 元，主名称 11 个 + 别名 `union-sum`）

统一元数规则：**`1 ≤ N ≤ 256`**（`MAX_NARY_INPUTS = 256`）。`N = 0` 或 `N > 256` → `rc=2 USAGE_ERROR`。

| 规范名（别名） | 输出键域 | 每个输出键 `x` 的 count 公式 | 结果 `≤0` 处理 | 对应 meryl 1.4.2 |
|---|---|---|---|---|
| `sum`（`union-sum`） | 并集：`P(x) ≠ ∅` | `Σ_{i∈P(x)} c_i`（`u64` checked 加法，溢出 `rc=5`） | 不会为 0 | `union-sum` |
| `union` | 并集：`P(x) ≠ ∅` | **`|P(x)|`**（含该键的输入个数，非求和） | 恒 `≥ 1` | `union` |
| `union-min` | 并集：`P(x) ≠ ∅` | **`min_{i∈P(x)} c_i`**（只在在场输入中取最小值） | 恒 `≥ 1` | `union-min` |
| `union-max` | 并集：`P(x) ≠ ∅` | `max_{i∈P(x)} c_i`（只在在场输入中取最大值） | 恒 `≥ 1` | `union-max` |
| `intersect` | 交集：`|P(x)| = N` | **`c_0`**（第一个输入的 count，**不是 min**） | 恒 `≥ 1` | `intersect` |
| `intersect-min` | 交集：`|P(x)| = N` | `min_{0≤i<N} c_i` | 恒 `≥ 1` | `intersect-min` |
| `intersect-max` | 交集：`|P(x)| = N` | `max_{0≤i<N} c_i` | 恒 `≥ 1` | `intersect-max` |
| `intersect-sum` | 交集：`|P(x)| = N` | `Σ_{0≤i<N} c_i`（`u64` checked，溢出 `rc=5`） | 恒 `≥ 1` | `intersect-sum` |
| `difference` | `0 ∈ P(x)` 且 `P(x) ⊆ {0}`（在首库且不在其余任何库） | `c_0`（保留首库原 count） | 恒 `≥ 1` | `difference` |
| `subtract` | `0 ∈ P(x)`（首库中的键） | 令 `S = Σ_{i∈P(x), i≥1} c_i`（数学精确整数，不做 u32 回绕）；若 `c_0 > S` 输出 `c_0 - S` | 若 `c_0 ≤ S` 默认**丢键**；`--clamp-min` 时输出 `1` | `subtract`（meryl 无 `--clamp-min`） |
| `symmetric-difference` | **`P(x)` 中恰好只有 1 个元素**（`|P(x)| = 1`，非奇偶！） | 那个唯一在场输入的 `c_i`（保留原 count） | 恒 `≥ 1` | `symmetric-difference` |

说明：
- `difference` 与 `subtract` 都**不会输出只出现在非首库中的键**；`difference` 纯按成员在场排除（不管首库 count
  比对方大多少，只要对方也存在该键就排除），`subtract` 才按数值相减。
- `N = 1` 时（一元调用 N 元算子）：`sum`、`union-min`、`union-max`、`intersect`、`intersect-*`、`difference`、
  `subtract`、`symmetric-difference` 都返回 `a_0` 的原键与原 count；唯独 `union` 会把所有 count 改为 `1`
  （与 meryl 实测 `1in union A` 输出全 `1` 完全一致）。
- 交换律：对任意参数排列，`sum`、`union`、`union-min`、`union-max`、`union-sum`、`symmetric-difference`
  结果完全相同；`intersect` / `intersect-sum` / `difference` / `subtract` 对首库参数敏感（黄金集中同时测了交换顺序）。

### 4.2 比较过滤算子（一元，6 个）

元数要求：**恰好 1 个输入参数流**（`len(args) == 1`，`N ≠ 1` → `rc=2 USAGE_ERROR`）。
参数 `N`（即 `param`）满足 `0 ≤ N ≤ u64::MAX`。

| 规范名 | 保留条件（仅对 `x ∈ keys(a_0)` 检查） | 输出 count | 特殊参数行为（已实测） |
|---|---|---|---|
| `less-than` | `c < N` | 原 count `c`（不改写为 1） | `N = 0` → 空输出 |
| `greater-than` | `c > N` | 原 count `c` | `N = 0` → 所有在场键（恒 `c ≥ 1`） |
| `at-least` | `c ≥ N` | 原 count `c` | `N = 0` → 所有在场键 |
| `at-most` | `c ≤ N` | 原 count `c` | `N = 0` → 空输出 |
| `equal-to` | `c == N` | 原 count `c` | `N = 0` → 空输出（不从缺失键造 0） |
| `not-equal-to` | `c ≠ N` | 原 count `c` | `N = 0` → 所有在场键 |

注：`at-least` 与 `at-most` 在 meryl 1.4.2 中真实存在（`merylCommandBuilder.C:352–353` 映射到 `opAtLeast`/`opAtMost`，
只是 help 文本未列出），已在本机 meryl 1.4.2 二进制实测并写入 meryl golden（`meryl print at-least …` / `at-most …`）。

### 4.3 算术算子（一元，6 个）

元数要求：**恰好 1 个输入流**。参数 `X = param` 必须满足 `0 ≤ X ≤ u64::MAX`。
`divide`、`divide-round`、`modulo` 额外要求 **`X ≥ 1`**（`X = 0` 在静态校验阶段直接返回 `rc=2 USAGE_ERROR`，
**不读取输入文件、不抛除零 panic、不输出空文件冒充成功**）。

| 规范名 | 原始计算（`c` 为在场键原 count，`c ≥ 1`） | 结果 `= 0` 或越界处理 | `--clamp-min`（`clamp_min`） | meryl 1.4.2 对照 |
|---|---|---|---|---|
| `increase` | `v = c + X`（`u64` checked） | `v > u64::MAX` → `rc=5`；否则恒 `v ≥ 1` 保留 | 不支持（传了报 `rc=2`） | meryl 按 `u32` 回绕（分歧 `u32_wrap_vs_u64_exact`） |
| `decrease` | 若 `c > X` 则 `v = c - X` | `c ≤ X` 时默认**丢键**；`--clamp-min` 时输出 `1` | 支持 | meryl `decrease X` 在 `c ≤ X` 丢键（一致） |
| `multiply` | `v = c * X`（`u64` checked） | `X = 0`（`v = 0`）→ **丢键**（输出空库）；`v > u64::MAX` → `rc=5` | 不支持 | meryl 小值域一致；超 `u32` 回绕（分歧） |
| `divide` | `q = ⌊c / X⌋` | `q = 0`（即 `c < X`）→ **丢键** | 不支持 | meryl 一致（`X ≥ 1`） |
| `divide-round` | `q0 = ⌊c/X⌋`，`r = c mod X`；若 `r ≥ X - r` 则 `q = q0 + 1` 否则 `q = q0`；`v = max(1, q)` | 恒 `v ≥ 1`（不丢键），`count < X` → `1`；`v` 永不超 `u64` | 不支持 | meryl 一致（`X ≥ 1`，960 组网格 0 偏差） |
| `modulo` | `r = c mod X` | `r = 0` → **丢键** | 不支持 | meryl 一致（`X ≥ 1`） |

`divide-round` 的非溢出半进位推导：因为 `0 ≤ r < X`，有 `X - r ≥ 1` 且 `2r ≥ X ⟺ r ≥ X - r`，比较两边都是非负整数减法/比较，
不会乘法溢出；`v ≤ max(1, c) ≤ u64::MAX`，所以在大 `u64` 计数上也不会溢出（`spec_only_cases` 中
`u64.overflow.divide_round_no_false_overflow` 专门锁定此性质）。

### 4.4 每个 master plan `*` 歧义项的 meryl 1.4.2 实测裁定

下表中的实测输出均来自本机真实 `meryl 1.4.2` 二进制运行（详细键值对在 `p21a_meryl_golden.json` 对应 `id` 条目中），
规范裁定均为**采纳 meryl 实测行为**（除 §6 明确列出的 3 类安全/精确性分歧外）：

| `*` 歧义项 | meryl 1.4.2 实测证据 | 本 SPEC 冻结裁定 | Golden 证据 case id |
|---|---|---|---|
| 3 库（及 N≥3）`symmetric-difference` 是否奇偶 XOR？ | **不是奇偶 XOR**。`m1,m2,m3` 中同在 3 库的键（奇数次）被丢弃；在 2 库的键也被丢弃；4 库测试中在 4 库出现的键同样被丢弃；只有**恰好出现在 1 个输入**的键保留，且保留其原 count | 保留 `|P(x)| = 1` 的键，count 为该唯一在场输入的原 count | `ambiguity.symmetric_difference_3_of_3_excluded`、`ambiguity.symmetric_difference_4_inputs_only_exactly_one` |
| `union-min` 缺失输入是否以 `0` 参与 min？ | **不参与**。`c_high_sparse` 中 count=`70000` 的键（ASCII 规范键 `ATGAAAC`）在 `c_other_sparse` 中缺失，meryl 实测输出仍含该键且 count=`70000`（不是 `0`，未丢键）；同 profile 中两库共有的 `65536` 键取 `min`（见 golden 逐键值） | 只在 `P(x)` 中取 `min c_i`，缺失忽略 | `ambiguity.union_min_ignores_missing_not_zero` |
| `subtract` 结果为 0 或负时截 0 还是丢键？ | **丢键**。首库 count=3、次库 count=3 的键结果 `0` 未出现；首库 5 减 2 减 1 余 `2` 保留；差值大于首库时同样丢键；不在首库的键不输出 | `c_0 ≤ S` 默认丢键；提供可选 `--clamp-min` 截到下限 count=`1` | `ambiguity.subtract_negative_and_zero_dropped`、`clamp.subtract_default_drops_vs_clamp_keeps_one` |
| `decrease` 下限是截 1 还是丢键？ | **丢键**。`decrease 3` 在 count≤3 键上全部不输出；`decrease 0` 保持全部原键不变 | `c > X` 输出 `c-X`，否则默认丢键；`--clamp-min` 时输出 `1` | `arith.decrease.x3`、`arith.decrease.x0`、`clamp.decrease_clamp_keeps_one` |
| `divide` 当 `count < X` 及取整方向？ | `divide` **向下取整**，商为 `0`（`c < X`）时**丢键**（`divide 4` 输出中没有 count=1/3 的键） | `q = ⌊c/X⌋`，`q = 0` 丢键 | `arith.divide.x4` |
| `divide-round` 当 `count < X` 及取整方向？ | 帮助原文 *divide X and round results. count < X will become 1* 实测成立：`5/2 → 3`、`7/4 → 2`、`6/4 → 2`（半进位 round half up），`5/4 → 1`、`100/3 → 33`（非向上取整）、`4/10 → 1`；在 `c∈1..40, X∈1..24` 共 **960 对**网格上与 `max(1, floor((2c+X)/(2X)))` **0 偏差** | `max(1, half_up(c/X))`（即 §4.3 非溢出公式） | `arith.divide_round.x2`、`arith.divide_round.x3`、`arith.divide_round.x4`、`arith.divide_round.x10` |

### 4.5 阈值算子保留原 count 的直接证据

对 meryl `print less-than 4` 作用在 `count=3` 的键上，meryl 输出该键且第二列仍是 `3`（不是 `1`）。
所有 6 个比较算子均保留原 count，并在阈值 `N = 0, 1, 2, 3, 5, 17, 255, 256, 65535, 65536, 70000, 100000`
上与 SPEC 参考求值器 100% 匹配（`cmp.<op>.t<N>` 共 72 个网格阈值案例，另有 `cmp.greater_than.max_u32_threshold` 共 73 个 meryl 实测案例）。

## 5. `similarity` 相似度统计（不写出 `.rkdb`）

`similarity` 接收**恰好 2 个**子表达式输入 `A, B` 和一个指标名 `metric`，计算并输出统计文本（默认 stdout 或
`-o <stats_file>`）与可选 `--json <report.json>` JSON 报告，**不创建 `.rkdb` 键值数据库**（`algebra` 的 `-o` 以 `.rkdb`
为后缀时报 `rc=2`）。21b 锁定的 CLI 语法为文本调用 `similarity(metric, A, B)`（`metric` 写裸标识符或引号字符串，
如 `similarity(jaccard, a.rkdb, b.rkdb)`），对应 JSON AST 节点为
`{"op": "similarity", "metric": "<metric 标识>", "args": [A, B]}`。统计文本行格式为
`<metric>: <num>/<den> (<float .12f>)\n`，JSON 报告含字段 `spec_id`、`metric`、`num`（十进制字符串）、`den`（十进制字符串）、`value`（浮点）。

记 `K_A`、`K_B` 为两输入在场键集合，`c_A(x)`、`c_B(x)` 为对应 count（缺失记 0 仅用于 min/max 求和）：

| `metric` 标识 | 精确定义（有理数） | 分母为 `0` 时的约定 |
|---|---|---|
| `jaccard` | `J = |K_A ∩ K_B| / |K_A ∪ K_B|` | 两集合均空（分母 0）→ `0.0` |
| `weighted-jaccard`（别名 `wjaccard`） | `wJ = Σ_{x∈K_A∪K_B} min(c_A(x), c_B(x)) / Σ_{x∈K_A∪K_B} max(c_A(x), c_B(x))`（分子/分母用 `u128` 累加防溢出） | 分母为 0 → `0.0` |
| `containment-a-in-b` | `C(A⊆B) = |K_A ∩ K_B| / |K_A|`（`A` 的键有多大比例含于 `B`） | `|K_A| = 0` → `0.0` |
| `containment-b-in-a` | `C(B⊆A) = |K_A ∩ K_B| / |K_B|` | `|K_B| = 0` → `0.0` |

**精度与 JF `merge -j` 对拍契约**：
- 内部与 golden 断言一律用**精确约分有理数**（整数对 `{num, den}`，`gcd` 约分；`0.0` 统一记为 `{"num": 0, "den": 1}`），
  杜绝浮点精度漂移。
- JF `merge -j -o out.txt A.jf B.jf` 实测生成两行列对齐文本：`Jaccard  <val>` 与 `wJaccard <val>`，数值按
  `%.6g`（6 位有效数字）格式化（本机实测 `1/3` → `0.333333`，`1/11` → `0.0909091`）。
  - 对非空输入的 `jaccard` 与 `weighted-jaccard`，要求 `|float(jf_str) - num/den| ≤ 1e-5`（`%.6g` 在 `[0,1]` 区间最大舍入误差
    `≤ 5e-6`），golden 生成器已对每一个非空 JF 可比案例强制断言该不等式并落盘 `jf_merge_j_observed` 原文。
  - 对空集输入（JF 无对应可比行或 `jf_merge_j_observed = null` 的案例），以 SPEC 精确有理数规则为准（分母 0 → `0.0`）。
- `similarity` 的 CLI 退出码：成功 `0`；未知 metric、元数 ≠ 2、输入 `k`/`canonical` 不兼容等分别按 §3 返回 `2` 或 `4`。

## 6. 与 meryl 1.4.2 的显式分歧登记表（受控差异）

除下表列出的受控分歧外，所有 21 个 meryl 共享算子（11 个集合语义 + 6 个比较 + 6 个算术，含别名对应）在 meryl 可表达的
非溢出 `u32` 值域内必须与 meryl 1.4.2 二进制输出**逐键 100% 相同**。golden JSON 中每条 `meryl_cases` 记录都带有
`meryl_agrees_with_spec` 布尔值，由生成器机械计算并自审（`expect_agree` 声明与实测计算不符则生成直接失败）：

### 6.1 三类受控语义分歧（`meryl_agrees_with_spec = false`，必须带 `divergence_reason`）

| `divergence_reason` 代码 | meryl 1.4.2 实测行为 | SPEC 冻结行为 | 设计理由 |
|---|---|---|---|
| `u32_wrap_vs_u64_exact` | meryl 值按 `u32`（模 `2^32`）存储/输出：`multiply 5000000000` 在 count=1 上输出 `705032704`（`5×10^9 mod 2^32`）；`multiply 65536` 在 count=65536 上算得 `2^32` 回绕为 `0` 并**把该键静默丢掉**；`increase(2^32-1)` 在 count=1 上回绕成 `0` 丢键 | 精确 `u64` 计算（如 `2^32` 输出 `4294967296` 不丢键）；仅当结果 `> u64::MAX` 时返回 `rc=5 OVERFLOW` | 满足 Phase 20 `5e9` 精确 `u64` 契约与 G1 溢出护栏，禁止计数回绕和丢键 |
| `zero_divisor_usage_error` | meryl 1.4.2 对 `divide 0`、`modulo 0`、`divide-round 0` 返回 **`rc = 0`** 且输出为空（把除零静默变成空结果） | 静态校验返回 **`rc = 2` `USAGE_ERROR`**（不读文件、不产输出） | 静默吞掉除零错误极易掩盖参数拼写错误；显式非零退出且绝不 panic |
| `canonical_mix_rejected` | meryl 1.4.2 的数据库头不存 canonical 标志，将 canonical `count` 库与 `count-forward` 库一起 `union-sum` 时返回 **`rc = 0`** 混合两套链向 | 拒绝混合 canonical 模式，返回 **`rc = 4` `INPUT_INVALID`**（不写输出） | 混合链向导致同一物理 k-mer 分裂为两个序列，生物意义上错误；符合 master plan 混并拒绝硬门 |

### 6.2 非分歧错误案例的退出码映射（`meryl_agrees_with_spec = true`）

meryl 对所有命令行解析/输入校验错误统一 `exit(1)`；rustkmer 使用 §3 的细分退出码（`2`/`4`/`5`）。
因此当 `spec_expected.status == "error"` 时，golden 的 `meryl_agrees_with_spec` 定义为 **`meryl_rc != 0`（双方都拒绝且不产合法结果）**；
`meryl_rc` 原值如实落盘。当前 meryl 实测两类共同拒绝案例：
- `validation.unary_with_two_inputs`：一元过滤传 2 个输入库，meryl `checkInputs` 报错 `exit(1)`，SPEC 报 `rc=2`。
- `validation.k_mismatch.two_dbs`：k=7 与 k=5 数据库合并，meryl 报 `ERROR: kmer size mismatch: 7 != 5` 并 `exit(1)`，SPEC 报 `rc=4`。

### 6.3 meryl 1.4.2 运行与 CLI 边界事实（供 oracle/基准脚本使用，不改变 SPEC 语义）

以下事实均在本机 meryl 1.4.2 `h59c66c8_0`（`linux-aarch64`）实测确认，是采集 golden 和后续 G10 基准必须知道的：
1. **非 `count` 算子 `output` 物化成数据库会触发断言崩溃**：如 `meryl multiply 10 A.meryl output out.meryl`、
   `meryl intersect [less-than 4 A] B output out.meryl` 均触发
   `stuffedBits-v1-binary.C:100: Assertion 'width < 65' failed`（SIGABRT，`rc=134`）。而 `count`/`count-forward`
   写库正常（先建直方图计算桶位宽），`print` 走文本流完全绕开该二进制打包器。
   → golden 生成器**只用 `count`/`count-forward` 建输入库**，算子结果全部通过 `print` 文本采集。
2. **`print` 修饰符的绑定时机**：`meryl print <op> ...` 中 `print` 绑定到**遇到第一个非选项 token 时栈顶的操作**。
   - 单层算子直接作用于数据库路径时栈顶就是根算子（`meryl print <op> [X] db1 db2 ...` 结果精确，`print to (stdout)`）。
   - 若写成 `meryl print <op> [child op ...] ...`，`print` 会绑到第一个子操作而非根；正确做法是把 `print <out_prefix>`
     放在**所有子括号闭合之后**的 argv 末尾，此时 `initialize("print")` 的 `terminateOperation()` 已把栈弹回根节点。
3. **`print <文件名>` 写 64 个分桶文件**：meryl 的 `openPerThreadOutput` 按 `%s.%02d` 写出 `<prefix>.00`…`<prefix>.63`；
   每个前缀桶属于固定分片，跨文件键集合互不重叠，合并这些文件即为完整根输出。生成器额外断言 stderr 中根缩进处出现
   `    print to <out_prefix>`（4 个空格）确保 printer 挂在根上、没有额外输入混入根算子。
4. **参数 token 必须单个 argv 传入**：`merylCommandBuilder::initialize` 每次处理一个 argv token；方括号附在子表达式首尾 token
   上（如 `"[multiply"`, `"10"`, `"A.meryl]"`；嵌套时末尾多个 `]` 依次弹栈，源码逐字符统计 `_terminating`）。
   以 `-` 开头的负数字符串不被 `isNumber` 接受，会被当成文件名或 `print` 输出名（这也是 §3 要求 rustkmer 严格拒绝负参数的原因）。
5. **多输入内存与耗时线性暴涨**：在本机实测，仅含 2 个 k-mer 的小 `.meryl` 库做 `union-sum`/`intersect`/`difference`：
   - `N = 10`：wall 约 `2.7s`，峰值 RSS 约 **10.67 GB**（`~1 GB`/输入库）；
   - `N = 50`：wall 约 `12.2s`；
   - `N ≥ 64`：在进入 `PROCESSING TREE` 前的单线程初始化阶段每秒分配约数 GB 内存，`>15s` 未完成。
   因此 meryl golden 案例的 N-ary 输入个数控制在 `N ≤ 4`（最多少量 `≤ 12`）以保证秒级可复现；rustkmer 自身 N 元上限
   定为 `256`（由流式 k 路归并支持，内存为 MB 级缓冲而非 GB/库哈希表）。后续 G10 门禁（10 和 50 个 Benchmark A 规模库）
   必须在固定容器中用 meryl 默认参数实测 wall/RSS 基线归档后再比较（脚本不得对 meryl 施加人为不利参数，也不得在跑 meryl 时并行起其他 meryl 进程抢内存）。

## 7. AST JSON Schema、文本语法与求值顺序（供 21b 实现）

### 7.1 AST JSON 编码（golden 与 21b `Expr` serde 序列化 1:1 同构）

- **叶节点**：`{"db": "<path_or_profile_id>"}`（内联计数叶为 `{"count": "<seq_path>"}`，21a golden 只用 `db`）。
- **N 元集合节点**：`{"op": "<set_op>", "args": [<node>, …]}`；仅 `subtract` 可额外携带 `"clamp_min": true`
  （默认省略等价于 `false`）。
- **一元参数节点**（6 比较 + 6 算术）：`{"op": "<op_name>", "param": <u64 整数>, "args": [<node>]}`；
  仅 `decrease` 可额外携带 `"clamp_min": true`。
- **`similarity` 节点**：`{"op": "similarity", "metric": "<metric 标识>", "args": [A, B]}`（恰好 2 个参数，无 `param`/`clamp_min`）。
- 严格字段校验：除上述允许键外出现任何多余键（如给 `subtract` 传 `param`、给集合算子传 `clamp_min`、叶节点同时带
  `"db"` 和 `"op"`、`clamp_min` 非布尔值）一律判 `rc=2 USAGE_ERROR`。JSON 布尔值不得冒充整数 `param`（在 Rust
  `serde_json::Value` 或类型化反序列化中用 `as_u64()` 检查并排除 `is_boolean()`，在 Python 用 `isinstance(x, bool)` 排除）。
  `clamp_min: false` 与省略等价，序列化输出时统一省略 `false`。别名 `union-sum` 在解析后规范化为 `sum` 节点，序列化输出 `"sum"`。

### 7.2 CLI 文本 AST 语法（`algebra` 与 `filter` 子命令）

冻结为**函数式调用 + 可选 `|` 管道语法糖**，不采用 meryl 的方括号 shell 敏感语法：

```text
expr        := term ('|' pipe_stage)*
term        := call | path_literal
pipe_stage  := call_with_tail | name '(' ')'      // 如 expr | greater-than(5) 或 expr | sum(b.rkdb)
call        := name '(' [ arg_list ] ')'
call_with_tail := name '(' param ',' arg_list ')' // 在管道 RHS 中也可写 greater-than(5)（param-only 形式）
arg_list    := arg (',' arg)*
arg         := expr
path_literal:= bare_path | quoted_string | count '(' seq_path ')'
```

语义展开规则（无歧义）：
1. `|` 优先级最低、左结合：`a | f(5)` 展开为 `f(5, a)`（一元算子带 1 个显式参数 `X` 时）；`a | sum(b, c)`
   展开为 `sum(a, b, c)`（把左侧表达式插到 N 元算子参数列表**最前面** —— 注意：这保证 `a | subtract(b)` 的语义是
   “`a` 减 `b`”（`a` 是首库），符合管道直觉）。`a | label-op` 类零参数过滤写法仅用于无参数的一元节点（当前 23 个算子
   都需要参数或为 N 元集合节点，N 元节点无参括号 `sum()` 在 RHS 仍需要左值插入后才满足元数，因此 `a | sum` 简写与 `a | sum()` 等价于 `sum(a)`）。
2. 二元形式的一元算子参数位置固定为 **`op(param, child_expr)`**（如 `greater-than(5, sum(a.rkdb, b.rkdb))`），
   与 golden AST 的 `{"op": ..., "param": 5, "args": [child]}` 一一对应。
3. 路径字面量：不含空白、括号、逗号、竖线、引号的 bare token 视为数据库路径；含特殊字符或空格的路径用单引号或双引号
   包裹：**单引号 `'...'` 内反斜杠 `\` 为纯字面量（不做转义，直接读到下一个 `'` 结束，POSIX/SQL 约定，Windows 原生路径如
   `'D:\work\reads.fq'` 无需任何转义）**；**双引号 `"..."` 内支持 `\"` 与 `\\` 两种转义，其它未知 `\x` 返回 `rc=2`**。
   `count(path)` 作为内联计数叶（路径规则同上）。
4. **静态参数顺序**：一元参数节点在文本语法中也接受 `op(child_expr, param)` 吗？**不接受**——只接受 `op(param, child)`
   与管道形式 `child | op(param)`，避免双位置解析歧义。
5. 嵌套深度：根节点深度为 `1`，叶节点深度为其所在层数；任意节点深度 `> 128` → `rc=2 USAGE_ERROR`。
   解析器必须显式跟踪 `depth` 参数（禁止无界递归导致栈溢出；`depth > 128` 立即报错退出解析）。
6. 严格 token 终结：解析完一个完整表达式后必须到达 EOF（或管道串结束），多余 token 立即报 `rc=2 USAGE_ERROR`；
   未知算子名立即报 `rc=2 USAGE_ERROR`。

### 7.3 CLI 入口形态与元数覆盖

- `rustkmer algebra '<expr>' -o out.rkdb [--format-version 2|3] [-k K] [-C|--canonical | --no-canonical] [-t N] [--no-clobber] [-q]`：
  执行 §7 任意合法表达式并写出 `.rkdb`。`-o` 对非 `similarity` 根节点必填。内联 `count(path)` 叶的 `k` 与 canonical 由 `-k` / `-C` / `--no-canonical`
  指定，未显式给出时继承 `db` 叶的对应值（无 `db` 叶时 canonical 默认 `false` 与 `count` CLI 一致；无 `db` 叶且缺 `-k` 时返回 `rc=2`）。
  内联计数在内存完成（`CountEngine` 计算后排序为有序 `u64` 对，不落中间 `.rkdb` 文件），按规范化后的路径缓存，同一规范路径在整次执行中只计数一次。
  `similarity` 根节点改用 `-o <stats.txt>`（可选，省略则写 stdout）与 `--json <report.json>`（可选），禁止写 `.rkdb`（`-o` 后缀为 `.rkdb` 报 `rc=2`）。
- `rustkmer filter '<expr>' -i in.rkdb -o out.rkdb [--format-version 2|3] [--no-clobber] [-q]`：单输入阈值/算术便捷入口。
  `'<expr>'` 是一到多个一元算子管道阶段（如 `greater-than(5)` 或 `decrease(2) | at-least(3)`），等价于把 `-i` 输入作为左值依次执行管道
  `in | greater-than(5)`。出现非一元阶段或一元阶段缺参数一律 `rc=2 USAGE_ERROR`。
- `rustkmer merge --op <name> -i in1.rkdb in2.rkdb ... -o out.rkdb [--param X] [--clamp-min] [--format-version 2|3] [--no-clobber]`：
  - `--op` 为 23 个规范算子名或别名 `union-sum` 之一（`similarity` 与 `label-*` 不走 `merge --op`）。
  - 一元参数算子（6 比较 + 6 算术）选项统一为 **`--param <u64>`**（严格十进制无符号整数，负数/浮点/`>u64::MAX`/缺参均 `rc=2`）；
    一元算子在 `merge --op` 下要求恰好 1 个 `-i` 输入（否则 `rc=2`）。
  - N 元算子禁止携带 `--param`；`--clamp-min` 仅允许 `--op subtract` 或 `--op decrease`。
  - `merge --op` 下 N 元算子允许 `N = 1`（遵循 §4.1），要求 `1 ≤ N ≤ 256` 个 `-i` 输入；不带 `--op` 的默认 `merge` 在 21b 保持原有路由与至少 2 输入校验完全不变（21c 再收敛）。

## 8. 求值阶段与错误优先级（确定性）

严格按以下三阶段顺序执行，保证同一表达式在任何机器、任何线程数下报同一个错：

1. **阶段 1：静态 AST 语法与参数校验（不读任何输入文件）**
   按前序遍历顺序（根 → `args[0]` → …）检查节点结构、`op` 已知、`args` 元数、`param` 为 `u64` 非布尔整数、
   `divide`/`divide-round`/`modulo` 的 `X ≠ 0`、`clamp_min` 只允许出现在 `subtract`/`decrease`、深度 `≤ 128`。
   第一个静态违规返回 `rc=2 USAGE_ERROR`。
   → 因此 `divide(0, sum(overflowing...))` 返回 `rc=2` 而不是 `rc=5`（golden `order.static_usage_beats_overflow` 锁定）。
2. **阶段 2：叶输入加载与头部兼容性校验**
   按左到右叶遍历顺序检查引用存在且数据库头可读；全部叶的 `k` 与 `canonical` 一致。任何失败返回 `rc=4 INPUT_INVALID`。
   （在此阶段**不做**数据值运算，因此叶兼容性错误优先于数据溢出。）
3. **阶段 3：流式求值与 checked 算术**
   按子节点 `args` 从左到右顺序求值；任一子节点报错立即向父传播（最左错误优先）；算术溢出返回 `rc=5 OVERFLOW`。
   只有阶段 1–3 全部成功后，才提交输出文件。

## 9. 输出格式选择与计数宽度契约

与现有 `src/cli/commands/merge.rs:144–155` 的 `execute_merge` 分派保持一致：
- `merge --op` 的输出格式 `--format-version {2,3}` 未显式给出时：若任一输入数据库为 v3（或内联叶规整为 v3），按现有
  v3 路径写出精确 `u64`；否则默认写 v2。
- 以 **v2** 格式写出时，若任一输出键 count `> u32::MAX`（`4,294,967,295`），必须报 **`rc=5 OVERFLOW`** 且不产生输出文件；
  以 **v3** 格式写出时完整保存精确 `u64` 计数（`u64 > 5e9` 精确往返）。若 v3 输出所有键 count 之和超过
  `u64::MAX`（v3 头部 `total_observations: u64` 格式字段上限），同样报 **`rc=5 OVERFLOW`** 并原子丢弃临时文件、不留输出文件。
- **`merge` 默认收敛（21c 已实施）**：不带 `--op` 且未走下方显式兼容分支的 `merge`（包括 `--merge-mode auto|memory|streaming`）
  统一路由到流式 `Op::Sum`（`src/algebra`）执行器，与 `merge --op sum` 的**合并数学（键集合与精确 `u64` count）完全一致**，
  v2 输出与 Phase 20 前参考合并字节级一致，v2 输出默认仍为 `--format-version` 或 `2`（保持 Phase 20 CLI 默认与 `gate_bin_v2` 钉版契约），
  `--format-version 3` 输出精确 `u64`（`5e9` 等 `>u32` 计数无损）。
  - `--merge-mode` 与 `--max-memory`（合法性校验）、`--temp-dir` 参数继续接受；统一流式路径使用 `AtomicFileWriter` 在目标同目录原子暂存。
  - 唯一保留的显式兼容分支：`merge --use-prefix-cache` 在**全 v2 输入且 v2 输出**时保留其历史混合 canonical 自动 canonicalize 后求和路由
    （该行为被不可修改的审计上游契约 `POS_MERGE_MC_PREFIX_CACHE_EXACT` 以及集成测试显式锁定）；`--use-prefix-cache` 在 v3 输入或
    v3 输出时也走统一流式 `Op::Sum` 执行器（要求输入 canonical 一致，混 canonical 按 `INPUT_INVALID` 拒绝）。
  - 库级 `RKDatabase::merge_databases*`（`MergeConfig` 准入控制与路由选择）供 PyO3 `PyDatabase.merge`（`MERGE-04` 契约测试锁定路由副作用）使用，不在 21c 改动。

## 10. Golden JSON 文件结构与自洽契约

顶层字段（`meta`, `profiles`, `meryl_cases`, `spec_only_cases`, `similarity_cases`）：

1. `meta`：`schema_version = 1`、`spec_id = "rustkmer-algebra-semantics-v1"`、`meryl_version = "meryl 1.4.2"`、
   `meryl_binary_sha256`（本机 sha256 指纹，供 provenance 审计；跨架构 meryl 1.4.2 校验语义时 `--check` 核对
   `--version` 字符串与全部案例输出一致）、`max_ast_depth = 128`、`max_nary_inputs = 256` 等。
2. `profiles`：meryl 实测输入库的规范 profile 描述 `{name: {"k": int, "canonical": bool, "counts": {key: count}}}`。
   每个 profile 的 `counts` 都是 `meryl print` 读回并 canonical 归一化后**逐键验证过的真实库内容**（所有 `count ≥ 1`），
   canonical profile 的键均为标准 ASCII `min(k, rc(k))` 代表元。
3. `meryl_cases`（每条都真实在 meryl 1.4.2 二进制上执行过）：
   - `id`（唯一）、`group`（`set`/`ambiguity`/`noncanonical`/`order`/`threshold`/`arith`/`divergence`/`validation`/`compose`）、
     `description`、`ast`（JSON AST，`{"db": name}` 引用 `profiles`）；
   - `meryl_rc`（整数）、`meryl_output`（规范排序后的 `[[key, count], …]`；`meryl_rc ≠ 0` 时为 `null`）、
     可选 `meryl_error_summary`（去除临时目录路径并排序去重的简短错误摘要，保证跨运行确定性）；
   - `spec_expected`（`{"status": "ok", "output": [[key, count], …]}` 或 `{"status": "error", "exit_code": int, "error_code": str}`）；
   - `meryl_agrees_with_spec`（布尔）以及仅在它为 `false` 时出现的 `divergence_reason`（值必须属于 §6.1 三类代码之一）。
4. `spec_only_cases`：meryl 无法表达或没有对应选项的纯 SPEC 锁定案例（如 count `> u32::MAX` / `5e9` 精确 `u64`、
   `u64::MAX` 溢出返回 `rc=5`、`--clamp-min`、N=0/256/257 元数边界、深度 128/129 边界、除零与溢出优先级、`k`/`canonical`
   混用 `rc=4`）。每条自带独立 `profiles` 与 `spec_expected`，直接由参考求值器计算并落盘，不伪装 meryl 输出。
5. `similarity_cases`：每条记录 `id`、`metric`（§5 四个标识之一）、`inputs`（经 JF `dump` 实测确认的 `A`、`B` 计数映射）、
   精确有理数 `spec_expected_ratio = {"num", "den"}`、以及 JF `merge -j` 原始字符串 `jf_merge_j_observed`
   （对非空可比输入已验证与精确值误差 `≤ 1e-5`）。

**复现命令**（本机）：

```bash
python3 scripts/bench/p21a_meryl_golden.py --generate \
  --meryl-bin /tmp/p19-competitors/bin/meryl \
  --jf-bin /home/forrest/.local/bin/jellyfish

python3 scripts/bench/p21a_meryl_golden.py --check \
  --meryl-bin /tmp/p19-competitors/bin/meryl \
  --jf-bin /home/forrest/.local/bin/jellyfish
```

`--check` 在相同 meryl 1.4.2 二进制与 JF 上重跑全部案例，并要求生成的 golden JSON **逐字节相等**（任何未解释的偏差立即失败退出）。

## 11. 标签位集模式（`--labels` / `label-*` / `popcount`）：21d 冻结语义专章（FROZEN）

meryl 1.4.2 本机 CLI 的 `merylCommandBuilder.C` 操作符字符串表及 `-help` 均**不包含 label 运算子命令**（实测 `-l` 参数
报 `rc=1`），因此本节不伪造 meryl label golden。标签语义采用与 meryl `(value, label)` 双通道模型一致的位运算数学定义，
以**纯 Python 位运算参考求值器 + 独立 `set` 集合暴力 oracle 在 2–25 输入 × 随机子集上 100% 对拍**作为正确性基准，
黄金文件为 `tests/fixtures/algebra/p21d_label_golden.json`（`scripts/bench/p21d_label_golden.py --generate` 生成、
`--check` 纯 Python 逐字节复现校验，不依赖外部竞品二进制）。

### 11.1 根样本表 `S`、基础样本在场位集与位序约定

1. **根样本表 `S = (S_0, …, S_{N_root-1})`**：对根 AST 做**前序遍历**（节点自身 → `args[0]` → … → `args[m-1]`），
   按叶节点的规范化标识符（Rust CLI 中为 `fs::canonicalize` 后的路径字符串，`Db` 与 `Count` 统一按同一规范化路径去重；
   golden/Python 参考求值器中为 `"db:<name>"` 或 `"count:<name>"`）首次出现顺序去重排列，下标 `i ∈ [0, N_root)` 即样本编号。
   同一叶在 AST 中被引用多次只占**一个**样本位；`bit i` 对应根样本 `S_i`。
2. **基础样本在场位集 `B(x)`**：`bit i = 1` 当且仅当键 `x` 在根样本 `S_i` 中存在（即输入库 `S_i` 中存在该键，存储 count `≥ 1`），
   否则 `0`；所有 `i ≥ N_root` 的未用高位恒为 `0`。
3. **内部位宽与序列化编码**：
   - 位图按 64 位字划分：样本 `i` 对应第 `w = i / 64` 个 64 位字的第 `b = i % 64` 位（LSB 为 `b = 0`）。
   - `N_root ≤ 64` 时等价为单个 `u64` 位图 `mask`（`bit i` 即 `(mask >> i) & 1`，`[N_root, 64)` 高位必须为 `0`）。
   - `64 < N_root ≤ 256` 时为**定长小端字节数组**，长度 `B = ceil(N_root / 8)` 字节：字节 `j`（`0 ≤ j < B`）的第 `b` 位
     对应样本 `i = 8*j + b`；最后一个字节中样本下标 `≥ N_root` 的未用高位**必须清零为 `0`**。
     该字节数组与按小端序把四个 `u64` 字展开后取前 `B` 字节完全一致。
4. **标签的规范文本/JSON 编码 `label_hex`**：定长 `B = ceil(N_root / 8)` 字节数组按**下标 `0..B-1` 顺序**每字节编码为两位小写
   十六进制，前缀 `"0x"`（固定长度 `2 + 2*B` 个字符，保留前导零，例如 `N_root = 1` 且样本 0 位为 1 时为 `"0x01"`；
   `N_root = 65` 且仅样本 64 位为 1 时，9 字节数组为 `[0,0,0,0,0,0,0,0,1]`，编码为 `"0x000000000000000001"`）。
   该编码可直接按字节还原并验证长度恰为 `ceil(N_root/8)`、末尾未用高位全为 `0`。

### 11.2 标签通道的激活与组合式传播规则

1. **标签通道激活条件（满足其一）**：AST 中包含任一 `label-and`/`label-or`/`label-xor`/`label-not`/`popcount` 节点；
   或 CLI 传入 `--labels` / `--labels-out`。标签通道激活时，阶段 1 静态校验额外要求 **`1 ≤ N_root ≤ 256`**
   （`N_root > 256` 或 `N_root = 0` → `rc=2 USAGE_ERROR`，在任何输入文件读取之前返回）。
   **非标签表达式且未传 `--labels`/`--labels-out` 时不激活标签通道**，结果与 21b/21c 完全一致（不施加 `N_root ≤ 256` 的额外限制；
   此时 Python 参考求值器 `eval_label_ast` 返回 `"labels": null`，Rust `LabelEvalResult.label_channel_active` 为 `false` 且 `labels` 为空向量，
   仅为启用 `--labels-out` 才会在标签通道激活时对输出键生成位图 hex）。
2. **节点同时携带 `(count_val, label)` 两个通道**；每个节点只输出满足其键域且 `count_val ≥ 1` 的键。
   **标签非零不变量**：任何节点在其输出键域内的键 `x` 都满足 `label(x) ≠ 0`（因所有叶标签非零且各算子规则保持），
   且所有标签位 `i ≥ N_root` 恒为 `0`。
3. **叶节点与 23 个普通算子的传播规则**（保证局部可流式求值、不受外部无关分支影响）：
   - **叶节点**：叶 `S_i` 对其输出键 `x` 发出**单样本位标签** `label(x) = (1 << i)`（只标记该叶本身是样本 `i`；
     `count_val(x)` = 输入库精确 count）。
   - **普通 N 元集合算子**（`sum`/`union`/`intersect`/`difference` 等）：`count_val` 按 §4 原公式计算；若结果 `≥ 1`，
     标签为**所有在输出域中包含该键 `x` 的直接子流标签的按位 OR**（即在第 `j` 个子流输出中不含 `x` 时该子流槽位标签按 `0` 计，
     对全部槽位做 OR）；普通过滤/算术一元算子同理，`count_val` 按 §4 原公式计算，标签原样透传 `label(x) = label_child(x)`。
     注意：被上游过滤算子筛掉、未出现在子流输出域中的键**不向父节点贡献标签位**（与 meryl action tree 逐节点处理键流一致）。

### 11.3 标签算子精确表（`.rkdb` `count` 列语义唯一写死）

下表中，对第 `j` 个子表达式，`x` 不在其输出键域内时记其标签槽位 `L_j(x) = 0`，`count` 槽位 `C_j(x) = 0`；
`full_mask` 为低 `N_root` 位全 1、其余高位全 0 的位图。

| 算子名 | JSON AST 结构 | 元数约束 | 输出键域（键 `x` 保留条件） | 输出标签 `label_out(x)` | 默认写入 `.rkdb` 的 `count` 列 |
|---|---|---|---|---|---|
| `label-and` | `{"op":"label-and","args":[…]}` | `1..=256` | `AND_j L_j(x) ≠ 0`（任子缺失使 `L_j=0`，故等价于全部子输出含 `x` 且按位 AND 非零） | `AND_j L_j(x)` | **`popcount(label_out)`** |
| `label-or` | `{"op":"label-or","args":[…]}` | `1..=256` | `OR_j L_j(x) ≠ 0`（等价于并集键域上按位 OR 非零的子集） | `OR_j L_j(x)` | **`popcount(label_out)`** |
| `label-xor` | `{"op":"label-xor","args":[…]}` | `1..=256` | `XOR_j L_j(x) ≠ 0`（标签位集奇偶 XOR 非零子集；**不同于** §4.1 的 `symmetric-difference`） | `XOR_j L_j(x)`（按位奇偶 XOR） | **`popcount(label_out)`** |
| `label-not` | `{"op":"label-not","args":[x]}` | 恰 `1`（禁止 `param`/`clamp_min`） | 在 `x` 子输出键域内且 `full_mask ^ L(x) ≠ 0` | `full_mask ^ L(x)`（仅在 `N_root` 位内取反） | **`popcount(label_out)`** |
| `popcount` | `{"op":"popcount","param":K,"args":[x]}` | 恰 `1`，`param=K` 为 `u64`（禁止 `clamp_min`） | 在 `x` 子输出键域内且 `popcount(L(x)) ≥ K` | `L(x)`（透传不改标签） | **保留子表达式的数值 `count_val`**（纯过滤） |

补充规则：
- `label-xor` 操作的是**标签位图**而非键集：两个输入标签在第 `j` 位都为 `1` 时该位 XOR 后为 `0`（例如 `label-xor(A, A)` 标签全 0，
  输出为空库）。在叶输入上因不同叶标签位互不相交，`label-xor` 与 `label-or` 数值相同；在 `label-or`/`label-not` 复合标签上按 XOR 真值表计算。
- 标签算子输出标签 popcount 恒在 `[1, N_root]` 内（非零才保留），永不溢出 `u32`/`u64`。

### 11.4 `popcount ≥ K` 的边界 `K` 与 `--labels` 输出覆盖

1. `popcount` 的 `param = K` 允许任意 `u64` 值（`0 ≤ K ≤ 2^64-1`，`K = 0` **合法**，不同于除法禁止 0）：
   - **`K = 0`**：条件 `popcount ≥ 0` 恒真，保留子表达式**全部**输出键，`count` 列保留子表达式原数值 `count_val`。
   - **`K = N_root`**：仅保留输出标签在全部 `N_root` 个样本位上都为 1 的键（对普通子表达式即根样本中该子树所引用的样本位全覆盖的子集）；
     `count` 列保留子表达式原数值 `count_val`。
   - **`K > N_root`**：因标签 popcount 上界为 `N_root < K`，输出键集恒为**空**（成功返回 `rc=0` 并写出空数据库，**不报参数错误**）。
2. **`--labels` CLI 输出模式开关**（可用于 `algebra` 与 `merge`，是显式输出格式选择，与默认表不冲突）：
   - 开启 `--labels` 后，最终写入 `.rkdb` 的 `count` 列统一改写为顶层最终标签的 **`popcount(label_top(x))`**（非零才写出，
     全部保留键的 `.rkdb` count 即其标签样本位数）。
   - `merge --labels`（不带 `--op`）在默认 `sum` 合并键域上输出 `count = popcount(B(x))`，即该键出现在多少个输入库中
     （对直接叶列表等价于 `merge --op union` 的数值）。`merge --labels --op <op>` 先按 `<op>` 求键域再按 `--labels` 改写 count。
   - `--labels` 允许与 `label-*`/`popcount` 组合（例如 `algebra 'popcount(30, sum(...))' --labels` 输出每个入选键的标签位数）；
     未加 `--labels` 时 `popcount` 默认保留原数值 `count_val`（见 §11.3 表）。

### 11.5 `--labels-out` 标签位集明细导出（不修改 `.rkdb` 格式）

`.rkdb` v2/v3 物理格式为 `(key, count)` 两列，不新增标签列；为让用户取得完整标签位图，`algebra` 与 `merge` 支持可选
`--labels-out <path.tsv>`（路径不得与 `-o` 相同，否则 `rc=2 USAGE_ERROR`）：
- 单独给 `--labels-out`（不给 `--labels`）会激活标签通道计算标签，但**不改写** `.rkdb` 默认 `count` 列规则；
  同时给 `--labels` 则按 §11.4 改写 `.rkdb` count 列。
- `label_mode` 为非 `.rkdb` 根节点（`similarity(...)`）时不允许 `--labels`/`--labels-out` → `rc=2 USAGE_ERROR`。
- 输出 TSV 文本采用原子写（成功才提交，失败不残留半截文件），内容为 UTF-8 行：
  - 注释头行（`#` 开头）记录格式版本与根样本顺序：首行 `# rustkmer-labels-v1 n_samples=<N_root>`，随后每行
    `# sample <i>\t<kind(db|count)>\t<canonical_path>`；
  - 数据行按规范 `key` 升序每行一条：`key<TAB>count_out<TAB>popcount<TAB>label_hex`，其中 `count_out` 与写入 `.rkdb` 的
    `count` 完全一致，`popcount` 为 `label_top(x)` 的位数，`label_hex` 按 §11.1-4 编码（未用高位已清零）。

### 11.6 AST JSON、文本语法、CLI 归属与错误优先级

1. **JSON Schema 严格扩展**（并入 §7.1 严格多余字段拒绝规则）：
   - `label-and`/`label-or`/`label-xor`：只允许键 `{"op","args"}`，`args` 长度 `1..=256`；禁止 `param`/`clamp_min`。
   - `label-not`：只允许键 `{"op","args"}`，`args` 长度恰 `1`；禁止 `param`/`clamp_min`。
   - `popcount`：只允许键 `{"op","param","args"}`，`args` 长度恰 `1`，`param` 为 `u64` 非布尔整数；禁止 `clamp_min`。
2. **文本语法**（并入 §7.2 函数式与 `|` 管道规则）：
   - 参数式一元 `popcount`：仅接受 `popcount(K, child)` 与管道 `child | popcount(K)`（`K` 为十进制 `u64` 字面量，允许 `0`）。
   - 无参一元 `label-not`：接受 `label-not(child)` 与管道 `child | label-not()`（也接受无括号简写 `child | label-not`，
     与 §7.2 `a | sum`/`sum()` 规则一致）；`label-not` 不接受数值参数（`label-not(5, x)` 或 `x | label-not(5)` 报 `rc=2`）。
   - N 元 `label-and(...)`/`label-or(...)`/`label-xor(...)`：参数列表为 1–256 个子表达式；管道形式 `a | label-or(b, c)`
     展开为 `label-or(a, b, c)`（左值插入最前，与 `sum` 一致）；无参 `()` 在管道中 `a | label-or()` 展开为 `label-or(a)`。
3. **CLI 入口归属**：
   - `algebra` 完整支持上述 5 个标签算子与 `--labels`、`--labels-out`；根为 `similarity(...)` 时禁止这两个 flag（`rc=2`）。
   - `filter` 支持一元参数阶段 `popcount(K)`（如 `popcount(1)`；作用于 `-i` 单叶输入，此时标签模式下根样本表 `N_root = 1`，
     故 `popcount(0)` 与 `popcount(1)` 均原样保留输入，`popcount(K≥2)` 输出空库）；`filter` 拒绝 `label-and/or/xor/not`（`rc=2`）。
   - `merge` 支持 `--labels` 与 `--labels-out`；`merge --op` 仅接受原 23 个规范算子（含 `sum`/`union-sum`），
     传 `--op popcount` 或 `--op label-*` 一律报 **`rc=2 USAGE_ERROR`**。
4. **错误优先级**（严格沿用 §8 三阶段）：
   - 阶段 1（静态，不读任何输入文件）：算子名/元数/`param` 合法性/`clamp_min` 禁用/深度 `> 128`/`similarity` 根带 `--labels*`/
     `labels-out` 与 `output` 同路径 → **`rc=2 USAGE_ERROR`**；标签通道激活时 `N_root > 256`（或 `0`）也在阶段 1 报 `rc=2`。
   - 阶段 2（叶加载与 `k`/`canonical` 兼容）：与 §2/§8 完全相同，违规 **`rc=4 INPUT_INVALID`**（优先级高于数据值溢出）。
   - 阶段 3（流式求值）：普通算术子表达式 `u64` 溢出（如 `label-or(multiply(...), ...)` 内部 `multiply` 溢出）→ **`rc=5 OVERFLOW`**，
     按 `args` 从左到右顺序传播（最左错误优先），所有失败路径原子输出不提交、不覆盖预存文件。

## 12. Phase 21a 冻结验证清单

21a 的完成判定（后续 CI 自动执行，不依赖外部 meryl 安装）：

1. 提交的 `tests/fixtures/algebra/p21a_meryl_golden.json` 通过纯 Rust 契约测试 `tests/algebra_meryl_golden_tests.rs`：
   - 独立用 Rust 实现的 SPEC 参考求值器对 `meryl_cases` 与 `spec_only_cases` **全部**逐条求值，结果（含 `status`、键集合、
     精确 `u64` count 或 `exit_code`/`error_code`）与 JSON 中的 `spec_expected` 100% 相等；
   - `similarity_cases` 用 Rust 有理数计算结果与 `spec_expected_ratio` 精确相等，且非空可比项满足
     `|jf - num/den| ≤ 1e-5`；
   - 23 个规范算子（含 `sum` 与 `union-sum` 两种拼写）在 `meryl_cases` 中都存在真实 meryl 运行且与 SPEC 一致的案例；
   - 所有 `meryl_agrees_with_spec == false` 案例的 `divergence_reason` 严格属于三类受控分歧代码，且各分歧类别在 golden
     中都有非空样本与 meryl 实际行为证据。
2. `scripts/bench/tests/test_p21a_meryl_golden.py`（stdlib `unittest`，被 CI `benchmark.yml` 的
   `python3 -m unittest discover -s scripts/bench/tests -t .` 自动执行）通过：覆盖参考求值器独立真值用例、
   golden schema/整数类型（排除 bool）/排序不变量，并在本机存在 meryl 且显式开启 `RUSTKMER_P21A_LIVE_MERYL=1` 时
   执行完整 `--check` 字节级复现校验（本地交付前已运行通过）。
3. `scripts/audit_gate` 受保护文件、`upstream/`、`Cargo.lock` 零改动，无新增依赖，`check_zero_c.py` 通过。
