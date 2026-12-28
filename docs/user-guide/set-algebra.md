# 集合代数、阈值算术与标签位集模式

RustKmer 提供单一流式 k 路归并执行器上的集合代数引擎，支持三种命令行入口（全部纯 Rust，无 C/C++ 依赖）：

- `rustkmer merge`：多库默认合并（并集求和 `sum`）与 `merge --op <name>` 平铺算子模式。
- `rustkmer algebra '<expr>'`：函数式或 `|` 管道 AST 嵌套表达式，支持内联 `count(...)` 叶与标签位集模式。
- `rustkmer filter '<expr>'`：单输入阈值/算术/`popcount` 管道便捷过滤入口。

精确公式、边界案例、退出码与 JSON AST Schema 以仓库冻结规范文件 `docs/algebra-semantics-spec.md`（`rustkmer-algebra-semantics-v1`，含 §11 标签专章）为准。`docs/algebra-semantics-spec.md` 不嵌入站点页面，可直接在仓库中阅读。

## 1. `merge` 与 `merge --op`

默认 `merge`（不带 `--op` 与 `--use-prefix-cache`）就是 `Op::Sum` 并集求和：输出键为各输入库的并集，count 为各库 count 的精确 `u64` checked 之和。`--merge-mode auto|memory|streaming` 参数继续接受并统一映射到该流式执行器。

显式 `--use-prefix-cache` 在全 v2 输入且 v2 输出时保留历史混合 canonical 自动规范化后求和路由。

`merge --op <name>` 支持 23 个规范算子及别名 `union-sum`：

| 类别 | 算子 | 键域与 count 概要 |
| --- | --- | --- |
| 并集与求和 | `sum`（`union-sum`）、`union` | 并集键；`sum` 为 count 之和，`union` 为包含该键的输入库个数 |
| 极值与交集 | `union-min`、`union-max`、`intersect`、`intersect-min`、`intersect-max`、`intersect-sum` | `union-*` 忽略缺失输入取极值；`intersect*` 要求所有库在场，`intersect` 取首库 count |
| 差集 | `difference`、`subtract`、`symmetric-difference` | `difference` 取首库中不在其余库的键（首库 count）；`subtract` 为首库减其余库和（`<=0` 默认丢键，`--clamp-min` 截到 1）；`symmetric-difference` 为**恰好出现在 1 个输入库**的键 |
| 一元比较 | `less-than`、`greater-than`、`equal-to`、`not-equal-to`、`at-least`、`at-most` | 单输入（一个 `-i`），阈值用 `--param X` 指定；保留满足条件的键及其原 count |
| 一元算术 | `increase`、`decrease`、`multiply`、`divide`、`divide-round`、`modulo` | 单输入，参数用 `--param X`；`divide`/`divide-round`/`modulo` 的 `X` 不得为 0；`u64` 溢出报 `rc=5 OVERFLOW` |

常用选项：

- `-i in1.rkdb in2.rkdb ...` 或重复 `-i`：输入 `.rkdb`（v2 与 v3 可混读，但 `k` 与 canonical 必须一致）。
- `-o out.rkdb`、`--format-version 2|3`：`merge` 默认写 v2（count 超 `u32::MAX` 原子报 `rc=5`），`--format-version 3` 写精确 `u64`；`merge --op` 未显式指定时若任一输入为 v3 则写 v3。
- `--clamp-min`：仅允许 `subtract` 或 `decrease`。
- `--no-clobber`：目标文件已存在时返回 `rc=3 OUTPUT_EXISTS`，不覆盖。

示例：

```bash
# 默认并集求和（与 merge --op sum 键值完全一致）
rustkmer merge -i s1.rkdb s2.rkdb s3.rkdb -o merged.rkdb --format-version 3

# 交集内最小覆盖深度（与 meryl intersect-min、Jellyfish merge --min 数值一致）
rustkmer merge --op intersect-min -i s1.rkdb s2.rkdb s3.rkdb -o core_min.rkdb

# 背景扣除并截断到 1
rustkmer merge --op subtract -i sample.rkdb background.rkdb --clamp-min -o clean.rkdb
```

## 2. `algebra`：函数式 AST、`count(...)` 内联叶与 `similarity`

`algebra` 支持 `op(child1, child2, ...)` 函数式写法与 `|` 管道简写：

- 一元算子二元参数位置固定为 `op(param, child)`（如 `greater-than(5, sum(a.rkdb, b.rkdb))`）或管道 `child | greater-than(5)`。
- N 元算子管道展开把左值插入参数最前面：`a | subtract(b)` 等价于 `subtract(a, b)`；`a | sum(b, c)` 等价于 `sum(a, b, c)`。
- `count(path/to/reads.fq)` 作为内联计数叶直接调用 P20 `CountEngine` 规整为有序流，无需先落中间 `.rkdb` 文件；相同规范化路径在一次执行中只计数一次。纯 `count` 叶需要 `-k K`（canonical 用 `-C` / `--no-canonical` 指定，存在数据库叶时默认继承其 k 与 canonical）。
- AST 最大嵌套深度为 `128`（根深度 1）；超限返回 `rc=2 USAGE_ERROR`。路径含空格或特殊字符时用单引号包裹（单引号内反斜杠为字面量，Windows 路径直接可用）。

```bash
# 减去背景后保留计数 > 5 的键
rustkmer algebra 'subtract(sum(a.rkdb, b.rkdb), bg.rkdb) | greater-than(5)' -o out.rkdb

# 内联计数两个测序文库后求并集最小深度
rustkmer algebra 'intersect-min(count("r1.fq.gz"), count("r2.fq.gz"))' -k 31 -C -o both.rkdb
```

`similarity` 根节点输出统计而不写 `.rkdb` 数据库：

```bash
# 四个指标：jaccard、weighted-jaccard、containment-a-in-b、containment-b-in-a
rustkmer algebra 'similarity(jaccard, a.rkdb, b.rkdb)'
rustkmer algebra 'similarity(weighted-jaccard, a.rkdb, b.rkdb)' -o sim.txt --json sim.json
```

## 3. `filter`：单输入过滤管道

`filter` 的 `<expr>` 是一到多个由 `|` 连接的一元参数阶段（含 `popcount(K)`）：

```bash
rustkmer filter 'at-least(5) | at-most(1000)' -i in.rkdb -o filtered.rkdb
```

## 4. 标签位集模式（`label-*` / `popcount` / `--labels`）

标签模式为每个键维护一组“样本标签位”，位图宽度支持最多 `256` 个根样本（`N_root ≤ 64` 时对应单个 `u64` 位图；`64 < N_root ≤ 256` 时对应定长 `ceil(N_root / 8)` 小端字节数组，未用高位恒为 0）：

- **根样本编号**：AST 各叶（`Db` 与 `count(...)`）按前序遍历首次出现的规范化路径去重编号 `0..N_root-1`。叶 `i` 发出的标签为 `1 << i`；普通算子节点的标签为实际向该键输出贡献了该键的子流标签的按位 OR（`popcount` 过滤透传子标签）。
- **`label-and` / `label-or` / `label-xor`**（1–256 个子参数）：对输入标签位图做按位 AND / OR / XOR，输出键域为结果标签非零（`popcount ≥ 1`）的键，默认写入 `.rkdb` 的 `count` 列为**标签位数的 popcount**。
- **`label-not`**（1 个子参数，无 `param`）：在根样本 `N_root` 位内对子标签取反（`full_mask ^ label`），保留结果标签非零的键，count 列为标签 popcount。
- **`popcount(K, x)` 或 `x | popcount(K)`**：筛选子输出中 `popcount(label) ≥ K` 的键，**默认保留子表达式的数值 count**（纯过滤）。`K = 0` 保留全部，`K = N_root` 取全样本覆盖核心，`K > N_root` 输出空库（成功，不报错）。
- **`--labels`**（`algebra` 与 `merge` 均支持）：把最终写入 `.rkdb` 的 `count` 列显式改写为顶层标签的 popcount。`merge --labels`（不带 `--op`）在默认求和键域上输出的 `count` 即包含该键的输入库个数。
- **`--labels-out <file.tsv>`**：把每个输出键的完整标签位图导出为 TSV（不改动 `.rkdb` 格式），列依次为 `key`、`count`、`popcount`、`label_hex`（`0x` 前缀的定长小端字节序十六进制，未用高位已清零），并带 `#` 注释头记录样本顺序。

典型跨样本颜色集合查询（例如 50 个样本中至少 30 个共有的核心 k-mer，count 保留各样本总和）：

```bash
# 保留总和 count；加 --labels 则 count 输出样本位数
rustkmer algebra "popcount(30, sum(s1.rkdb, s2.rkdb, ...))" -o core30.rkdb --format-version 3

# 导出每个核心 k-mer 的完整样本 bitset（供下游颜色集合分析）
rustkmer algebra "popcount(30, sum(...))" -o core30.rkdb --labels-out core30.labels.tsv
```

## 5. 退出码速查

| 退出码 | 含义 |
| --- | --- |
| `0` | 成功（空结果也写合法空库） |
| `2` | `USAGE_ERROR`：语法、未知算子、元数/参数非法、深度 `>128`、标签模式根样本数 `>256`、`labels-out` 与输出路径相同等 |
| `3` | `OUTPUT_EXISTS`：指定 `--no-clobber` 且目标已存在 |
| `4` | `INPUT_INVALID`：输入文件不存在/不可读、叶之间 `k` 或 canonical 不一致 |
| `5` | `OVERFLOW`：`u64` 运算溢出，或 v2 输出 count 超 `u32::MAX` |

所有写库操作均通过同目录暂存原子提交：任何错误码返回时不会留下半截输出，也不会覆盖已存在的目标文件。
