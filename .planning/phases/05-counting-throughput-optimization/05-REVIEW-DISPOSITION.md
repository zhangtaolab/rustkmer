---
phase: "05"
review: 05-REVIEW.md
titles: json
findings:
  - id: P5-M1
    severity: medium
    disposition: deferred
    title: "Builder max_count ceiling can be silently exceeded after a merge"
  - id: P5-L1
    severity: low
    disposition: deferred
    title: "Full-guard can return a spurious HashTableOverflow for an existing key at exactly 100% load"
  - id: P5-L2
    severity: low
    disposition: deferred
    title: "Compact core public API lacks a key-range debug_assert (release silently truncates out-of-range keys)"
  - id: P5-L3
    severity: low
    disposition: deferred
    title: "Disk precheck aggregates all local filesystems and is blind to tmpfs"
  - id: P5-L4
    severity: low
    disposition: deferred
    title: "Bucket uniformity premise overstates balance for canonical keys (peak bucket ~2x estimate)"
open: 0
total: 5
deferred: 5
recorded: 2026-12-22T09:05:00.000Z
---

# Phase 05: Code Review Disposition

Code review (gsd-code-reviewer, HEAD 23375e1): Critical 0 · High 0 · Medium 1 · Low 4 (+3 info verified-correct notes). All six key correctness invariants verified correct (A1' reconstruction under aliasing, concurrency linearization + aarch64 ordering, byte-identity ascending-bucket concatenation, RAII temp cleanup, u32 saturation→Err, no new unsafe/FFI/mmap). Review is advisory/non-blocking; every finding below is production-safe and deferred as future hardening with rationale.

| Finding | Severity | Disposition | Source |
|---------|----------|-------------|--------|
| P5-M1 | medium | deferred | Production CLI/Python use max_count=u32::MAX (unaffected). Faithfully mirrors the pre-existing DashMap merge quirk; differential oracle agrees. Documented predicate divergence (table.rs:85-88). Recommended fix (== → >= + clamp in compact.rs:808/876/898, table.rs:471/495/518) is future hardening outside Phase 5 byte-identity scope; niche custom-max_count(<u32::MAX)+merge path only. |
| P5-L1 | low | deferred | Loud typed Err, no corruption; probe-limit 126 practically precludes exactly-100% load. Defense-in-depth hardening (compact.rs:773/873 stale-w==0 + post-insert Relaxed occupied load). |
| P5-L2 | low | deferred | Facade guards out-of-range keys via key_limit spill (table.rs:454) so production is safe; core pub-API key-range debug_assert (compact.rs:762-764/866-867/829-831) is defense-in-depth, future hardening. |
| P5-L3 | low | deferred | Documented caveat; host /tmp is ext4 (verified). sys-info multi-FS overestimate / tmpfs-RAM blindness (compact.rs:1069-1097); errors surface + RAII cleans. tmpfs-aware precheck is future hardening. |
| P5-L4 | low | deferred | Doc-only; canonical prefix skew → peak bucket ~213 MB vs ~106 MB estimate (compact.rs:1037-1038/1031), harmless vs 45.19 GiB gate (~36.1 GiB measured end-to-end). Correct the doc estimate in future. |

Dispositions: `open` (recorded, not yet triaged), `fixed`, `skipped`, `deferred`.
All 5 findings triaged `deferred` (advisory, production-safe, documented rationale above). The 3 info notes are verified-correct observations, not findings. No Critical/High standing; phase may advance. P5-M1 is the only Medium and is recommended for a future hardening pass (>= + clamp) with differential-oracle re-verification.
