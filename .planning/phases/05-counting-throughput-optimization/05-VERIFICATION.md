---
phase: 05-counting-throughput-optimization
verified: 2026-12-22T09:03:17Z
status: human_needed
score: 14/15 must-haves verified
covered_files:
  - ".planning/phases/05-counting-throughput-optimization/05-01-PLAN.md"
  - ".planning/phases/05-counting-throughput-optimization/05-01-SUMMARY.md"
  - ".planning/phases/05-counting-throughput-optimization/05-02-PLAN.md"
  - ".planning/phases/05-counting-throughput-optimization/05-02-SUMMARY.md"
  - ".planning/phases/05-counting-throughput-optimization/05-03-PLAN.md"
  - ".planning/phases/05-counting-throughput-optimization/05-03-SUMMARY.md"
  - ".planning/phases/05-counting-throughput-optimization/05-04-PLAN.md"
  - ".planning/phases/05-counting-throughput-optimization/05-04-SUMMARY.md"
  - "pyo3/src/counter.rs"
  - "pyo3/tests/test_counter.py"
  - "scripts/bench/CRR_VERDICT.md"
  - "scripts/bench/make_crr_slice.py"
  - "scripts/bench/measure_rss.py"
  - "src/cli/commands/count.rs"
  - "src/hash/compact.rs"
  - "src/hash/mod.rs"
  - "src/hash/table.rs"
  - "src/kmer/encoding.rs"
  - "tests/compact_table_tests.rs"
  - "tests/dense_differential_tests.rs"
  - "tests/dense_memory_tests.rs"
  - "tests/dense_merge_integration_tests.rs"
  - "tests/parallel_count_tests.rs"
covered_digest: "v4:sha256:de0c89d7b8ae6f349ff334d4af97e8cac7136cb5654c1b3bd6b4f051c29a6edf"
behavior_unverified: 0
overrides_applied: 0
human_verification:
  - test: "用户调度公平 CRR1936095 BENCH-02 verdict 实测运行（D-04 / 05-V9 MANUAL）。严格按 scripts/bench/CRR_VERDICT.md §2b：先 cargo build --release 并记录 git SHA + rustc；rustkmer count -k 31 -C --threads 8 --size 3000000000 --format binary -i CRR1936095_r1.part_001..006.fq.gz -o crr.rkdb；jellyfish count -m 31 -s 8589934592 -t 8 -C -g generators -G 2 -o crr.jf（-s 经 jellyfish mem -m 31 --mem 80G 定尺寸，无盘 spill）；两者 k=31 -C、8 线程、解压计入、每 repeat 冷缓存 evict、median-of-3、新鲜进程；>4GiB 必须 systemd-run --user --scope MemoryMax escape；随后 python3 scripts/bench/compare_jellyfish.py --dataset part_001..006 --threads 8 --repeats 3 --mem-budget 80G 产出 verdict。绝不自动启动。"
    expected: "count_validation total_kmers==24827078404 / unique_kmers==2268474698；verdict_status 仅在 input_scope==CRR1936095 且双工具实测时产 match/beat/slower。BENCH-02 关闭需同时满足：(1) 端到端 peak RSS ≤ jellyfish 45.19 GiB（分桶投影 36.116 GiB=0.7992x 已低于，待实测确认）；(2) wall parity ratio<3.04、stretch≤1.0（MEDIUM/LOW 信心，未测）。"
    why_human: "D-04 锁定决策：用户曾停止前次 jellyfish leg，~3h 的公平 CRR verdict 运行由用户调度，任何 plan/script/自动化钩子均不得自动启动。当前 36.116 GiB 是 4M-slice 外推投影（methodology_validation），非公平 CRR 实测；wall parity 未测；前次公平基线 (git d3f3b06) verdict=slower（3.0352x wall / 1.879x RSS）。验证者不能也不应自动启动该测量。"
---

# Phase 5: Counting Throughput Optimization 验证报告

**Phase Goal:** 以紧凑开放寻址无锁 k-mer 表（Chorus3 启发）替换分片 DashMap，关闭 BENCH-02/SC2（在 CRR1936095 上 match/beat Jellyfish2），将峰值 RSS 压向 jellyfish ~45 GiB、计数 wall 压向 parity，同时保留 .rkdb 格式与 CLI+Python 兼容性。建立在 --threads 修复 + 批量全局 total (c8dd57c) 与滚动 canonical 编码器 (19bec60) 之上。
**Verified:** 2026-12-22T09:03:17Z
**Status:** human_needed
**Re-verification:** No — 初次验证（磁盘无 05-VERIFICATION.md；Convergence Evidence Gate #3304 不适用）
**Mode:** INITIAL
**Branch / HEAD:** dev @ 70dad0c（与 dispatch 一致；phase 提交 8ff3d22..23375e1 + 审计 70dad0c；pre-phase base 353d6eb = 8ff3d22 之父）

> **对抗性立场已应用。** SUMMARY 声明未被信任。每条 must-have 均从 ROADMAP 目标 + PLAN `must_haves` 目标backward 重新推导，再对照磁盘代码、git 历史与接线核验。重型行为门（全套件/differential/golden/clippy/fmt/wheel/pytest/4M 实测）采信 orchestrator 已验证的真实工具输出（遵守 target 锁，不在并行会话期间跑完整 cargo 重建）；验证者独立以只读 grep/文件检查确认了产物存在性、实质内容、生产接线、测试存在性与 golden fixture 字节未改，并独立运行了 verdict 结构守卫自检（无 cargo、无数据、无测量）。

## Goal Achievement

### Observable Truths

Roadmap Phase 5 无显式 SC 列表，其目标引用 Phase-4 SC2 / BENCH-02 里程碑判据。truths 由 4 个 PLAN frontmatter（T1–T13）+ roadmap 目标派生（T14 CLI/Python 保留、T15 BENCH-02/SC2 实测关闭）合并去重而来。

| # | Truth | Status | Evidence（命令 → 真实输出 / 代码锚点） |
|---|-------|--------|----------------------------------|
| 1 | **T1 (05-01)** compact 表对 k≤32 精确 u32 饱和计数，排序 .rkdb 与独立 oracle 字节一致 | ✓ VERIFIED | `tests/compact_table_tests.rs` 11 个 `#[test]`（tracer 对独立 BTreeMap oracle）；`dense_differential_tests` 18/0；golden 5/5 release+dev 未改；micro-slice sha256 `9c3c20a6a14151bc934933d33502ac9e2236840b5d2b23ce89e4018c8b6d0ee4` 字节一致，totals 340062/24102（`report-rss-micro-slice.json` `sha256_byte_identical_to_reference:true`）。 |
| 2 | **T2 (05-01)** 加载时经 reprobe sidecar 精确重建每个占用槽，无 same-raw 别名合并不同键 | ✓ VERIFIED | `compact.rs:917 reconstruct` + `Inv=[M_low⁻¹\|M_low⁻¹·M_high]`；单元门 `reconstruct`/`aliasing_same_raw`/`empty_marker`（compact lib 8/0）；`tracer_same_raw_aliasing_keeps_distinct_counts`（700 键共享 2 raw，distinct counts + absent 不误命中 + 字节一致）；REVIEW 不变量#1 确认 (home,raw) 单射、sidecar home-compare 整数模减。 |
| 3 | **T3 (05-01)** 低于容量下限是文档化设计约束（typed error / DashMap 回退），非静默失败 | ✓ VERIFIED | `CompactError::BelowCapacityFloor` + `validate_capacity`；单元门 `capacity_floor_and_clamp`；`table.rs:231` 路由先做 floor 检查，不满足→DashMap 回退（非静默截断）。 |
| 4 | **T4 (05-02)** KmerCounter 在可表示时将 k≤32 路由到 CompactTable，公共签名不变，DashMap 保留为 oracle + 低于下限回退 | ✓ VERIFIED | `table.rs:52` `CounterTable::Compact{table,spill,key_limit}`、`:231` 路由、`:263 new_dashmap_oracle`、`:291 compact_capacity`；Wide 臂未改（D-02）；`pyo3/src/counter.rs` 仅文档 diff（`Arc<RustPyCounter>` + `&self` API 不变）。 |
| 5 | **T5 (05-02)** compact 计数在 canonical/non-canonical、overflow、小容量、Wide、回退各 regime 与 DashMap oracle 及独立 u128 参考差分一致 | ✓ VERIFIED | `cargo test --test dense_differential_tests` → 18/0（compact==DashMap oracle==u128==golden bytes，orchestrator 已验证）；18 个 `#[test]` 含 3 分桶 + 3 helper。 |
| 6 | **T6 (05-02)** memory_usage 模型 + dense 内存测试有意更新并文档化（非静默删除） | ✓ VERIFIED | `table.rs:1901` 注释 `memory_usage == capacity * 9`（占用无关）；`dense_memory_tests` 4/0，k21/k64 ratio 0.2727，`stored_key_bytes()==8`；测试头部文档明示 Phase 5 有意更新（pitfall 15 / 05-V7），3 个既有测试保留。 |
| 7 | **T7 (05-03)** 并发 compact 计数精确保 total/unique，热键精确，插入竞争绝不重复计 unique | ✓ VERIFIED | `parallel_count` 10/0+1 ignored；6 stress 测试（`hot_key_exact` 8×25000==200000、`insert_race_unique_once` unique==96 各 count==8、`sidecar_publication`、`conservation`、`threads_1_vs_n`）；facade 仅在 `CountOutcome::Inserted` bump unique（`table.rs:457`，pitfall 16）；REVIEW 不变量#2 确认 aarch64 AcqRel CAS / Release sidecar / Acquire load 正确。 |
| 8 | **T8 (05-03)** 在内存受限 scope 下用 cgroup 采样器对真实 k=31 compact slice 诚实测量计数与写两阶段峰值 RSS，与重构前参考字节一致 | ✓ VERIFIED | `scripts/bench/measure_rss.py`（cgroup v2 `memory.peak`/`memory.current` ~100ms 采样 + systemd-run MemoryMax escape）；micro sha 字节一致；4M counting peak 9.309 GiB（≥8 反空洞地板，验证 9 B/slot × 2^30 模型）、procRSS 9.082 GiB；报告诚实标注 cgroup 为 page-cache 超集上界、GNU-time maxrss 为公平指标（`report-rss-compact.md:25`）。 |
| 9 | **T9 (05-03)** 零新依赖 / 无新 unsafe / 无 C-C++ FFI；wheel 构建；全套件+golden+fmt+clippy 绿 | ✓ VERIFIED | `git diff 353d6eb HEAD -- Cargo.toml Cargo.lock` 空（字节未改）；`compact.rs`/`table.rs` mmap grep=0、unsafe 仅文档注释（compact.rs:6）、FFI grep=0；forbidden-crate cargo-tree (flurry\|scc\|papaya\|atomig\|elsa)=0；wheel `pyrustkmer-0.5.0-cp311` 构建+安装；suite 639/0/3（39 binaries）、clippy --workspace --all-targets -D warnings=0、fmt --check=0、pytest 125/63 skipped/0。 |
| 10 | **T10 (05-03)** BENCH-02 verdict 运行用户调度、绝不自动启动；yeast 保持 methodology_validation | ✓ VERIFIED | `CRR_VERDICT.md` 顶部「DOCUMENTATION ONLY / 无自动化钩子」；`compare_jellyfish.py:120 verdict_status` 结构守卫 + `:148 _assert_verdict_guard`；**验证者独立运行** `python3 scripts/bench/compare_jellyfish.py --guard-self-test` → `GUARD SELF-TEST OK (24 cases)` exit 0；未启动任何 CRR 运行；所有报告标注 methodology_validation。 |
| 11 | **T11 (05-04)** 门控触发→前缀分桶排序写将写阶段额外内存 ~16.9→~0.1 GiB，端到端投影 ~36.1 GiB | ✓ VERIFIED（机制+slice 实测；CRR 数字为投影） | 前置门 FIRED（keys-only 投影 52.901 GiB > 45.19）；`table.rs:766 for_each_sorted_bucketed` 生产 sorted 分支接线（公共签名 + count.rs 调用模式不变）；4M procRSS 9.082 < 10.955 keys-only、temp spill 2.927 GiB 证明分桶路径运行；投影 36.116 GiB=0.7992x jellyfish 明确标注「projection, NOT measured / methodology_validation」（`report-rss-compact.md:41,58`）。 |
| 12 | **T12 (05-04)** 分桶输出与 keys-only 排序输出及 golden fixture 字节一致 | ✓ VERIFIED | 3 分桶差分测试（`bucketed_sorted_write_bytes_equal_keys_only_and_golden` == keys-only == DashMap == committed golden，sha256 相等，多桶非空洞 span 19–21）；golden 5/5 未改；升序桶拼接⇒全局升序（REVIEW 不变量#3，`compact.rs:1109 shift=2k−8`、`:1223 sort_unstable_by_key`）。 |
| 13 | **T13 (05-04)** 临时桶文件 RAII（TempFileManager + temp_lifecycle），绝不 mmap，bounded read_exact | ✓ VERIFIED | `compact.rs:1101` TempFileManager + `create_merge_temp_subdir`（Drop 清树）+ 启动 `sweep_stale_merge_dirs`；mmap grep=0；bounded `read_exact`（`compact.rs:1204`，`as_chunks::<12>` 无余数）；`bucketed_temp_files_raii_cleanup_success_and_error`（success/emit-error/empty 均留空根）。 |
| 14 | **T14 (roadmap 目标)** CLI flags + Python API 表面保留，.rkdb v2 字节一致 | ✓ VERIFIED | `count.rs` diff 仅 3 insertions/3 deletions（clippy lint）；`for_each_entry:778` 委托 `format.rs` canonical writer 不变；`--sort` no-op 别名 / `--no-sort` / `--threads` / `--size` / `--format` 保留；`pyo3/src/counter.rs` 仅文档 diff；pytest 125/63/0；golden 5/5 字节一致（`git diff tests/fixtures/` 空）。 |
| 15 | **T15 (roadmap 目标 / BENCH-02 / Phase-4 SC2)** 公平 CRR1936095 实测 match/beat verdict（wall + peak RSS） | ? UNCERTAIN（待用户调度实测，D-04） | 实现前置全部交付并验证；分桶投影内存 beats（36.116 GiB=0.7992x）但**非实测**；wall parity MEDIUM/LOW 信心、未测；前次公平基线 (git d3f3b06) verdict=slower（rk 3.0352x wall / 1.879x RSS）。jellyfish 2.3.1 已就位 `/home/forrest/.local/bin/jellyfish`、CRR read-1 part_001..006 本地就位，但 verdict 运行用户调度（用户曾停止 jellyfish leg），绝不自动启动。**NOT FAILED**（无代码缺口；测量受锁定用户决策门控）→ Human Verification #1。 |

**Score:** 14/15 truths verified（0 present-behavior-unverified）。唯一非验证 truth（T15 / BENCH-02 / SC2 里程碑）为 **? UNCERTAIN — 待用户调度实测（D-04 / 05-V9 MANUAL）**，而非 ✗ FAILED：其延迟是阶段合同的显式文档化部分（05-CONTEXT D-04、05-VALIDATION 05-V9、CRR_VERDICT.md），且 `verdict_status` 结构守卫防止伪造里程碑 verdict。路由至 Human Verification #1。

**实现目标 vs 里程碑判据（诚实区分）：** 实现目标——紧凑无锁表替换 DashMap、峰值 RSS 压向 jellyfish、.rkdb + CLI/Python 保留、字节一致——**已达成并验证**（T1–T14）。BENCH-02 里程碑**关闭**仍待用户调度的公平 CRR verdict 实测；36.116 GiB 投影仅为 methodology_validation，**不得**据此宣称 BENCH-02 已关闭。

### Required Artifacts

全部产物存在、实质（无 stub/placeholder）、git 跟踪、生产接线。

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `src/hash/compact.rs` | 紧凑开放寻址无锁核心（A1′） | ✓ EXISTS+SUBSTANTIVE+WIRED | 1500+ 行；AtomicU64 word (raw:30\|count:32) + AtomicU8 reprobe sidecar（4 处）；GF(2) HashMatrix/InvMatrix；8 单元门；bucket 45 处；无 unsafe/FFI/mmap。 |
| `src/hash/table.rs` | facade 路由 + DashMap oracle/回退 + 分桶委托 + 内存模型 | ✓ EXISTS+SUBSTANTIVE+WIRED | Compact 变体:52、路由:231、new_dashmap_oracle:263、compact_capacity:291、for_each_sorted_bucketed:766、memory_usage capacity*9:1901；Wide 未改。 |
| `src/hash/mod.rs` | `pub mod compact` 导出 | ✓ WIRED | `pub mod compact;` + CompactTable 导出。 |
| `tests/compact_table_tests.rs` | 独立 oracle tracer + 别名/overflow/重建门 | ✓ EXISTS+SUBSTANTIVE | 11 `#[test]`；独立 BTreeMap oracle（非自证）。 |
| `tests/dense_differential_tests.rs` | compact==DashMap==u128==golden 差分 | ✓ EXISTS+SUBSTANTIVE | 18 `#[test]`（含 3 分桶 + 3 helper）。 |
| `tests/dense_memory_tests.rs` | 内存模型有意更新 | ✓ EXISTS+SUBSTANTIVE | 4 `#[test]`；ratio 0.2727、stored_key_bytes==8、capacity*9 文档。 |
| `tests/parallel_count_tests.rs` | 并发守恒/热键/竞争 stress | ✓ EXISTS+SUBSTANTIVE | 11 `#[test]`，1 `#[ignore]`（仅 D-10 一次性基线捕获生成器，非需求测试）。 |
| `scripts/bench/measure_rss.py` | cgroup v2 两阶段峰值采样 + scope escape | ✓ EXISTS+SUBSTANTIVE+WIRED | 53761 B；evict() 冷缓存；--report-only-4m；--self-test。 |
| `scripts/bench/make_crr_slice.py` | 完整性背书的 4M slice 生成 | ✓ EXISTS+SUBSTANTIVE | 6315 B；allowlist-only read、read-only source、atomic replace、mtime=0。 |
| `scripts/bench/CRR_VERDICT.md` | 用户调度公平 verdict runbook（仅文档） | ✓ EXISTS+SUBSTANTIVE | 11401 B；§2b 精确命令、§3 结构守卫、§5 诚实接受判据；无自动化钩子。 |
| `pyo3/src/counter.rs` | Python 表面保留 | ✓ WIRED（仅文档 diff） | `Arc<RustPyCounter>` + `&self` API 不变；doc 更新描述 compact 内部可变性。 |
| `target/benchmarks/report-rss-compact.md` / `.json` | 两阶段峰值 + 投影（methodology_validation） | ✓ EXISTS | 诚实标注投影非实测、cgroup 上界 vs GNU-time 公平指标。 |
| `target/benchmarks/report-rss-micro-slice.json` | 字节一致回归门 | ✓ EXISTS | sha256_byte_identical_to_reference:true、totals_match:true、ok:true。 |

### Key Link Verification

| From | To | Via | Status | Details |
|------|----|----|--------|---------|
| `compact.rs` | `src/kmer/encoding.rs` | RollingKmerEncoder canonical u64 keys | ✓ WIRED | 滚动 canonical 编码器 (19bec60) 供键；encoding.rs 仅 2 行行为保持改动。 |
| `table.rs` | `compact.rs` | `CounterTable::Compact` 委托 + capacity-floor 路由 | ✓ WIRED | :231 路由、:766 分桶委托、:457 unique-on-Inserted。 |
| `dense_differential_tests.rs` | `table.rs` | `new_dashmap_oracle()` | ✓ WIRED | :263 oracle 构造；18/0 差分。 |
| `count.rs` | `format.rs` | `for_each_entry` → `KmerEntry::write_to` | ✓ WIRED | :778-779 canonical writer 单一字节源（FOUND-03）。 |
| `compact.rs` 分桶 | `streaming_merge.rs` / `temp_lifecycle.rs` | TempFileManager RAII + 启动 sweep | ✓ WIRED | :1101 复用 Phase-3 MERGE-03 模式；命名匹配 sweep 选择子。 |
| `measure_rss.py` | `cold_cache.py` | `evict()` 每 repeat 前 | ✓ WIRED | fsync + posix_fadvise(DONTNEED)，无 root。 |
| `CRR_VERDICT.md` | `compare_jellyfish.py` | `verdict_status` 结构守卫 (T-04-10) | ✓ WIRED | :120 唯一 verdict 生产者；--guard-self-test 24 cases OK（验证者独立运行）。 |

### Data-Flow Trace (Level 4)

| Artifact | Data Variable | Source | Produces Real Data | Status |
|----------|---------------|--------|--------------------|--------|
| `compact.rs` | word=(raw<<32)\|count, sidecar j+1 | RollingKmerEncoder canonical key → CAS insert | 是（真实计数，非占位） | ✓ |
| `measure_rss.py` | counting_peak / procRSS / temp spill | cgroup v2 memory.peak + GNU time %M + 采样 | 是（4M 实测 9.309/9.082/2.927 GiB） | ✓ |
| `report-rss-compact.md` | CRR 投影 36.116 GiB | 4M-slice 外推 × CRR distinct 2268474698 | 投影（明确标注非实测） | ✓（诚实标注） |
| `compare_jellyfish.py` | verdict_status | input_scope + actually_measured + medians | 结构守卫：仅实测 CRR 产里程碑 | ✓ |

### Behavioral Spot-Checks

重型行为门采信 orchestrator 已验证真实工具输出（遵守 target 锁，不在并行会话期间跑完整 cargo 重建）；验证者独立只读核验接线/产物/测试存在性/golden 字节未改。

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| 差分一致性（核心正确性） | `cargo test --test dense_differential_tests` | 18/0（compact==DashMap==u128==golden） | ✓ PASS（orchestrator 验证） |
| compact 单元门 | `cargo test --lib hash::compact` | 8/0（reconstruct/overflow/empty_marker/aliasing/capacity_floor/hot_key/sidecar/env_seed） | ✓ PASS（orchestrator 验证；验证者确认 8 `#[test]`） |
| 并发守恒 | `cargo test --test parallel_count_tests` | 10/0+1 ignored | ✓ PASS（orchestrator 验证） |
| 内存模型 | `cargo test --test dense_memory_tests` | 4/0（ratio 0.2727） | ✓ PASS（orchestrator 验证） |
| 字节一致回归 | `cargo test --release --test golden_sha256_tests` | 5/5 release + 5/5 dev，未再生成 | ✓ PASS（orchestrator 验证；验证者确认 fixtures diff 空） |
| 全套件 | `cargo test --workspace` | 639/0/3（39 binaries） | ✓ PASS（orchestrator 验证） |
| Python 表面 | pyo3 pytest | 125 passed / 63 skipped / 0 failed | ✓ PASS（orchestrator 验证） |
| lint/格式 | `cargo clippy --workspace --all-targets -- -D warnings` / `cargo fmt --check` | 0 / 0 | ✓ PASS（orchestrator 验证） |
| micro-slice 字节一致 | measure_rss.py micro | sha 9c3c20a6 字节一致，340062/24102 | ✓ PASS（报告 JSON） |
| 4M 两阶段峰值 | measure_rss.py 4M（3 cold repeats, MemoryMax=16G） | counting 9.309 GiB、procRSS 9.082（vs 10.955）、wall 79.28s（vs 122.24）、spill 2.927 GiB | ✓ PASS（报告 md/json） |

### Probe Execution

| Probe | Command | Result | Status |
|-------|---------|--------|--------|
| verdict 结构守卫真值表（验证者独立运行，无 cargo/数据/测量） | `python3 scripts/bench/compare_jellyfish.py --guard-self-test` | `GUARD SELF-TEST OK (24 cases: milestone verdicts only for measured CRR1936095; yeast -> methodology_validation; absent/unmeasured -> deferred)` exit 0 | ✓ PASS |
| 决策覆盖门（非阻塞） | `gsd_run query check.decision-coverage-verify <phaseDir> <05-CONTEXT.md>` | `{skipped:false, blocking:false, total:4, honored:4, not_honored:[]}` exit 0 | ✓ PASS |
| Cargo 字节未改 | `git diff --name-only 353d6eb HEAD -- Cargo.toml Cargo.lock` | 空 | ✓ PASS |
| golden fixtures 未改 | `git diff --name-only 353d6eb HEAD -- tests/fixtures/` | 空 | ✓ PASS |
| mmap/unsafe/FFI | grep compact.rs/table.rs | mmap=0；unsafe 仅文档注释；FFI=0 | ✓ PASS |

### Requirements Coverage

交叉核验每个 plan-frontmatter requirement ID（并集 9 个）对照 REQUIREMENTS.md。

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| **BENCH-02**（primary） | 05-01/02/03/04 | 公平方法学下 CRR1936095 match/beat Jellyfish2（**实测**判据） | **? NEEDS HUMAN — 未关闭** | 实现+分桶写交付；投影内存 beats（0.7992x）但非实测；wall parity MEDIUM/LOW 未测；前次基线 slower。REQUIREMENTS.md 仍 `[ ]` open（一致）。待用户调度公平 CRR verdict（D-04）→ Human Verification #1。**不得宣称已关闭。** |
| **BENCH-01**（guard） | 05-03 | 可复现 harness 测 count+merge wall+peak，CI 回归门 | ✓ SATISFIED（守卫保持） | Phase 4 交付；`run_bench.py --synthetic` OK（05-03）；`performance-regression.yml` 完整（10892 B）。 |
| **BENCH-03**（guard） | 05-03/04 | 报告 peak memory  alongside wall | ✓ SATISFIED | `measure_rss.py` 两阶段峰值 + report-rss-compact.md 同行呈现 wall+RSS。 |
| **BENCH-04**（guard） | 05-03 | 全数据缺失时优雅降级 slice/synthetic | ✓ SATISFIED | `make_crr_slice.py` + `run_bench.py --synthetic`；compare 缺失→deferred exit 0 不伪造。 |
| **DENSE-01** | 05-01/02/03 | k≤32 存 u64(8B) 非 u128，约减半内存 | ✓ SATISFIED（守卫保持+改进） | Phase 3 交付；Phase 5 compact 9 B/slot、`stored_key_bytes()==8`、ratio 0.2727。 |
| **DENSE-02** | 05-01/02 | dense 对读者透明，.rkdb v2 兼容 | ✓ SATISFIED | golden 5/5 未改、字节一致；读者路径未变。 |
| **DENSE-03** | 05-01/02/04 | u64 下 canonicalization 正确，计数与 u128 精确一致 | ✓ SATISFIED | differential compact==u128==oracle 18/0。 |
| **FOUND-01**（guard） | 05-03 | Rust CI fmt/clippy/test/wheel on PRs | ✓ SATISFIED（守卫保持） | Phase 1 交付；`ci.yml` 完整（4336 B）；clippy 0/fmt 0/suite 639/wheel 构建。 |
| **FOUND-03**（guard） | 05-01/02/03/04 | .rkdb 写逻辑合并单一真源 | ✓ SATISFIED | `count.rs:778` 委托 `format.rs`；compact + 分桶复用同一 canonical writer。 |

**全部 9 个 requirement ID 已交代。** 8 个 SATISFIED（回归守卫保持），BENCH-02 为唯一未关闭（NEEDS HUMAN，待用户调度实测）。

> **文档漂移（信息性，非验证缺口）：** REQUIREMENTS.md 可追溯表仍把 BENCH-02 映射到 Phase 4「Deferred (verdict)」、DENSE→Phase 3、BENCH→Phase 4、FOUND→Phase 1，无 Phase 5 行（表上次更新 2026-07-01，早于本阶段）。该表由并行会话/orchestrator 拥有。BENCH-02 复选框 `[ ]` open 与「未关闭」评估**一致**。无需验证者改动。

### Decision Coverage（D-01..D-05，05-CONTEXT.md）

非阻塞门 `check.decision-coverage-verify`：4/4 可追踪决策 honored（exit 0）。验证者另手动确认全部 5 条：

| 决策 | 内容 | 是否遵守 | 证据 |
|------|------|----------|------|
| D-01 | 以紧凑开放寻址无锁表替换 DashMap | ✓ | compact 为生产 Dense 核心；DashMap 保留 oracle/回退/Wide。 |
| D-02 | Dense(k≤32) 优先，Wide 兼容不重写 | ✓ | Wide 臂未改；compact 仅 k≤32。 |
| D-03 | 先测 RSS 再决定 window-partition+spill | ✓ | measure_rss.py 实测；分桶写门控按投影>45.19 触发；window-spill 仍 deferred。 |
| D-04 | CRR verdict 用户调度，绝不自动启动 | ✓ | CRR_VERDICT.md 仅文档无钩子；验证者未启动任何 CRR 运行。 |
| D-05 | 纯 Rust，无 C/C++ FFI，零新依赖 | ✓ | Cargo 字节未改；无 unsafe/FFI/mmap；forbidden-crate cargo-tree=0。 |

### Anti-Patterns Found / Review Disposition

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| — | — | 无新 unsafe / FFI / mmap（D-05） | none | compact.rs:6 「unsafe」为文档注释；核心纯 safe Rust atomics。 |
| `tests/parallel_count_tests.rs` | 233 | `#[ignore]` | none（非缺陷） | 仅 `capture_parallel_count_baseline` 一次性 D-10 基线捕获生成器，非需求证明测试；无需求测试被禁用。 |
| `src/hash/compact.rs` | 808/876/898 | P5-M1 builder max_count 上限 merge 后可被静默突破 | medium（advisory，deferred） | 既有 sharded 臂怪癖的忠实镜像（table.rs:85-88 文档化）；生产 CLI/PyO3 用 u32::MAX，突破不可能；differential oracle 一致。非 must-have 失败。 |
| `src/hash/compact.rs` | 773/873 | P5-L1 恰 100% 负载时对已存在键可能伪 HashTableOverflow | low（advisory，deferred） | 响亮 Err、无计数 corruption；load-0.7 定尺寸下探针耗尽先于满，实际不可达。 |
| `src/hash/compact.rs` | 762/866/829 | P5-L2 核心 pub API 缺 key-range debug_assert | low（advisory，deferred） | facade 边界已守卫（table.rs:454 key_limit spill）；生产安全；纵深防御缺口。 |
| `src/hash/compact.rs` | 1069-1097 | P5-L3 磁盘预检聚合所有文件系统、tmpfs 盲区 | low（advisory，deferred） | 本机 /tmp 为 ext4（已验证），生产测量不受影响；文档化单文件系统 caveat。 |
| `src/hash/compact.rs` | 1037-1038 | P5-L4 桶「均匀前提」高估平衡（峰值桶 ~2× 估计） | low（advisory，deferred） | 峰值桶 ~213 MB vs ~106 MB 估计；对 45.19 GiB 门无害（一次一桶 resident）；仅文档估计乐观。 |

**代码审查（05-REVIEW.md，advisory，blocking:false，HEAD 23375e1）：** 0 critical / 0 high / 1 medium / 4 low / 3 info。6 条关键正确性不变量全部核验正确（A1′ 重建、并发线性化+aarch64 ordering、字节一致、RAII 清理、u32 饱和→Err、无新 unsafe/FFI/mmap）。5 条发现全部 deferred（05-REVIEW-DISPOSITION.md `open:0`），为未来加固建议，**非 must-have 失败、不阻塞**。安全门 05-SECURITY.md `threats_open:0`（SECURED 10/10）。

### Regression vs Phases 01–04

前序 VERIFICATION.md 均 `passed`（01: 11/11、02: 4/4、03: 12/12、04: 17/18）。Phase 5 未回归：

- **Phase 1（FOUND）**：`ci.yml` 完整、clippy 0/fmt 0、golden 字节一致、`count.rs:778` 仍委托 format.rs（FOUND-03）。
- **Phase 2（PCOUNT）**：parallel_count 10/0、pytest 125/63/0（PCOUNT-03/04 保持）。**有意演进**：PCOUNT-02 的 DashMap 分片机制被 compact 无锁表替换（即本阶段目标），其可观察意图（无锁竞争并行计数）由 compact 保持；DashMap 保留为 oracle/回退/Wide。非回归。
- **Phase 3（memory safety / MERGE-03）**：dense_memory 4/0、分桶写复用 TempFileManager + temp_lifecycle RAII（既有模式）、全套件 639/0/3。
- **Phase 4（BENCH）**：harness/CI 回归门完整；**SC2/BENCH-02 里程碑从未实测关闭**——Phase 4 时 jellyfish 缺失+数据在用户 Mac（UNCERTAIN/deferred），Phase 5 jellyfish 已就位但 verdict 用户调度（D-04）。本评估与之一致：BENCH-02 仍 open。

> 注：04-VERIFICATION.md frontmatter `status:passed` 与其正文 `Status:human_needed`（T2/SC2 UNCERTAIN）存在前序报告内部不一致；属 Phase 4 报告自身问题，验证者不改前序报告。本 Phase 5 报告 frontmatter 与正文一致为 `human_needed`。

### Human Verification Required

**#1 — BENCH-02 / SC2 公平 CRR1936095 实测 verdict（精确待办动作）**

- **做什么：** 由**用户调度**（D-04，绝不自动启动）公平 CRR1936095 verdict 运行，严格按 `scripts/bench/CRR_VERDICT.md` §2b：
  1. `cargo build --release` 先行，记录 git SHA + rustc 版本。
  2. rustkmer：`count -k 31 -C --threads 8 --size 3000000000 --format binary -i /home/forrest/Data/tmp/CRR1936095_r1.fq.gz.split/CRR1936095_r1.part_00{1,2,3,4,5,6}.fq.gz -o crr.rkdb`（真实 .gz 路径，非 stdin 管道）。
  3. jellyfish：`count -m 31 -s 8589934592 -t 8 -C -g generators -G 2 -o crr.jf`（`-s` 经 `jellyfish mem -m 31 --mem 80G` 定尺寸，无盘 spill/auto-merge；generators 使解压计入）。
  4. 两者 k=31 -C、8 线程、解压计入、每 repeat 冷缓存 `cold_cache.py::evict`、median-of-3、新鲜进程、顺序运行；>4GiB 必须 `systemd-run --user --scope -p MemoryMax=<budget>` escape；**绝不**改 perf_event_paranoid/系统设置。
  5. `python3 scripts/bench/compare_jellyfish.py --dataset part_001..006 --threads 8 --repeats 3 --mem-budget 80G` 产出 verdict（可先 `--dry-run` / `--guard-self-test`）。
- **期望：** `count_validation` total==24827078404 / unique==2268474698；`verdict_status` 仅在 `input_scope==CRR1936095` 且双工具实测时产 match/beat/slower。**BENCH-02 关闭需同时满足**：(1) 端到端 peak RSS ≤ jellyfish 45.19 GiB（分桶投影 36.116 GiB=0.7992x 已低于，待实测确认）；(2) wall parity ratio<3.04、stretch≤1.0（MEDIUM/LOW 信心）。披露 sort 不对称（rustkmer 默认 sorted vs jellyfish hash-ordered）；比较解码 (k-mer,count) 集合而非文件字节。
- **为何需人工：** D-04 锁定决策——用户曾停止前次 jellyfish leg，~3h verdict 运行由用户调度，任何自动化不得启动。当前 36.116 GiB 是 4M-slice 外推投影（methodology_validation），**非**公平 CRR 实测；wall parity 未测；前次公平基线 (d3f3b06) verdict=slower（3.0352x wall / 1.879x RSS）。yeast 永远仅 methodology_validation，绝不满足 BENCH-02。验证者不能也不应自动启动该测量。

### Gaps Summary

**无代码缺口（no gaps）。** 全部 14 条实现 truths VERIFIED，产物存在+实质+接线，关键链接 WIRED，无阻塞反模式，0 critical/high 审查发现，安全门 threats_open:0，决策覆盖 4/4 honored，前序阶段无回归。

唯一未决项为 **BENCH-02 / SC2 里程碑实测关闭**（T15，? UNCERTAIN）：实现目标已达成并验证，但公平 CRR1936095 match/beat verdict 须由用户调度实测（D-04 / 05-V9 MANUAL）方可关闭。分桶 36.116 GiB 投影仅为 methodology_validation，**不得**据此宣称 BENCH-02 已关闭。该项非代码缺口（无物可修），而是受锁定用户决策门控的外部测量，故路由 **human_needed** 而非 gaps_found。精确待办见 Human Verification #1。

**状态判定（Step 9 决策树）：** 规则1（任何 truth FAILED / 产物 MISSING/STUB / 链接 NOT_WIRED / 阻塞反模式）→ 否。规则2（Step 8 存在人工验证项）→ 是（T15 用户调度实测）。故 **status: human_needed**。

---

_Verified: 2026-12-22T09:03:17Z_
_Verifier: Hermes (gsd-verifier)_
