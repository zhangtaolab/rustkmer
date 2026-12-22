# Phase 5: Counting Throughput Optimization - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-22
**Phase:** 05-counting-throughput-optimization
**Areas discussed:** Table architecture, Storage-path scope, Memory-bounding strategy, Verification methodology

---

## Table architecture

| Option | Description | Selected |
|--------|-------------|----------|
| 自研开放寻址无锁表 | key+count 打包单原子字（jellyfish 式，~20B/entry→~45GB，去 shard 锁） | ✓ |
| 现成并发 hashmap crate | 打包可控性低，未必达内存目标 | |
| 保留 DashMap 仅压缩 value | 改动最小，收益有限 | |

**User's choice:** 自研开放寻址无锁表（key+count 打包单原子字）
**Notes:** Recommended option confirmed. jellyfish-proven packing; targets the measured 85 GiB→~45 GiB RSS gap and removes per-shard RwLock contention.

---

## Storage-path scope

| Option | Description | Selected |
|--------|-------------|----------|
| Dense(k≤32) 优先，Wide 保持兼容与差分对齐 | CRR k=31 是 Dense；覆盖 BENCH-02 | ✓ |
| Dense + Wide 同时重写 | 更广，风险/工作量更大 | |

**User's choice:** Dense(k≤32) 优先，Wide(k>32) 保持兼容与差分对齐
**Notes:** Recommended option confirmed.

---

## Memory-bounding strategy

| Option | Description | Selected |
|--------|-------------|----------|
| 先 compact 表，实测 RSS 后再决定 window-spill | 先测量，避免过早复杂化 | ✓ |
| compact + window-spill 一起做 | RSS 绝对有界，但 N 遍重流、更复杂 | |

**User's choice:** 先 compact 表，实测 RSS 后再决定是否加 window-spill
**Notes:** Recommended option confirmed. Window-spill (Chorus3 bounded.rs) deferred pending measured RSS.

---

## Verification methodology

| Option | Description | Selected |
|--------|-------------|----------|
| slice 快速迭代 + CRR 裁决跑由用户决定时机 | 用户刚停了 jellyfish；尊重其时机 | ✓ |
| 立即跑 CRR median-of-3 完整裁决 | ~3 小时 | |

**User's choice:** slice 快速迭代验证 + CRR 裁决跑由用户决定时机
**Notes:** Recommended option confirmed. User stopped the jellyfish leg of the prior re-run; the verdict run is user-scheduled, not auto-launched.

---

## Claude's Discretion

- Internal table layout (probe sequence, deletion policy, atomic packing bit-widths, growth/rehash) — Claude decides, provided counts stay byte-identical and public API/format preserved.

## Deferred Ideas

- Window-partition + spill (pending measured RSS, D-03).
- Wide (k>32) rewrite (kept compatible, D-02).
- rusty-alloc allocator A/B (optional follow-up).
- Parallel decompression (separate throughput lever).
- CRR median-of-3 verdict run (user-scheduled, D-04).
