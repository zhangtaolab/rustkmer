---
phase: 03
review: 03-REVIEW.md
titles: json
findings:
  - id: CR-01
    severity: critical
    disposition: fixed
    title: "Per-bucket streaming merge silently corrupts any shard larger than one ~4 MB batch"
  - id: CR-02
    severity: critical
    disposition: fixed
    title: "Mixed-canonical prefix-cache merge stores raw k-mers but labels the output canonical"
  - id: CR-03
    severity: critical
    disposition: fixed
    title: "Failed-bucket shard \"preservation\" is deleted by RAII Drop on every public path (new in 03-11)"
  - id: WR-01
    severity: warning
    disposition: fixed
    title: "Streaming route performs no cross-input compatibility validation; Python silently merges incompatible k-mer sizes"
  - id: WR-02
    severity: warning
    disposition: fixed
    title: "Streaming to-path truncates the destination up front; a mid-merge failure leaves a partial file that reads as a valid empty database"
  - id: WR-03
    severity: warning
    disposition: fixed
    title: "`StreamingMergeIterator` takes `pending_error` immediately, so its termination guard is unreachable and iteration after an error silently truncates"
  - id: WR-04
    severity: warning
    disposition: fixed
    title: "Impossible-state guard `if prefix < self.num_buckets` (and a silent-drop else)"
  - id: WR-05
    severity: warning
    disposition: fixed
    title: "Impossible `None` arm of `merge_temp_subdir_path()` reintroduces the flat fixed-name collision it was meant to remove"
  - id: WR-06
    severity: warning
    disposition: fixed
    title: "`MERGE_CHUNK_PREFIX` sweep branch has no writer in the tree or history (phantom requirement)"
  - id: IN-01
    severity: info
    disposition: fixed
    title: "Dead, non-saturating accumulator `_total_input_kmers`"
  - id: IN-02
    severity: info
    disposition: fixed
    title: "Misleading floor log \"(set by the user's max_memory budget)\""
  - id: IN-03
    severity: info
    disposition: fixed
    title: "RSS measurement validity depends on an unenforced `--test-threads=1`"
  - id: IN-04
    severity: info
    disposition: fixed
    title: "Redundant double `merge_prologue` in the `merge_databases` shim"
  - id: IN-05
    severity: info
    disposition: fixed
    title: "Per-bucket count accumulation is non-saturating, unlike the other routes"
  - id: WR-07
    severity: warning
    disposition: deferred
    title: "Hashmap per-bucket route is fail-OPEN on a damaged shard tail (asymmetry with the fixed streaming reader)"
  - id: IN-06
    severity: info
    disposition: deferred
    title: "`Drop` close-failure warning names the wrong directory (pre-existing)"
  - id: IN-07
    severity: info
    disposition: deferred
    title: "Atomic writer does not fsync the parent directory after rename (durability nuance)"
open: 0
total: 17
recorded: 2026-12-20T12:39:27Z
---

# Phase 03: Code Review Disposition

| Finding | Severity | Disposition | Source |
|---------|----------|-------------|--------|
| CR-01 | critical | fixed | gap-closure 03-12; reviewer Probe B/E exact conservation |
| CR-02 | critical | fixed | gap-closure 03-13; reviewer Probe C canonical collapse |
| CR-03 | critical | fixed | gap-closure 03-14; reviewer Probe A/G post-Drop survival |
| WR-01 | warning | fixed | gap-closure 03-15; shared strict validator + message parity |
| WR-02 | warning | fixed | gap-closure 03-15; atomic temp+rename, destination preserved |
| WR-03 | warning | fixed | gap-closure 03-16; sticky iterator termination |
| WR-04 | warning | fixed | gap-closure 03-13; impossible guard removed |
| WR-05 | warning | fixed | gap-closure 03-14; fail-closed None arm |
| WR-06 | warning | fixed | gap-closure 03-16; sweep docs corrected + branch tested |
| IN-01 | info | fixed | gap-closure 03-15; dead accumulator removed |
| IN-02 | info | fixed | gap-closure 03-14; truthful floor log |
| IN-03 | info | fixed | gap-closure 03-16; SERIAL mutex RSS gate |
| IN-04 | info | fixed | gap-closure 03-15; double prologue documented intentional |
| IN-05 | info | fixed | gap-closure 03-12/03-13; saturating folds |
| WR-07 | warning | deferred | damaged-shard-only fail-open asymmetry; non-blocking follow-up hardening (align hashmap reader with streaming fail-closed + preservation) |
| IN-06 | info | deferred | pre-existing error-path log mislabel; optional cleanup |
| IN-07 | info | deferred | parent-dir fsync durability nuance; consistent with existing route, optional hardening |

Dispositions: `open` (recorded, not yet triaged), `fixed`, `skipped`, `deferred`.
Set `deferred` by hand and put the reason in the Source cell; both are preserved. A `|` in the reason is kept as prose and escaped on the next run.
This ledger supersedes the pre-gap-closure disposition (all 14 prior rows were `open`). The post-execution review (commit `1328755`) empirically re-examined and closed all 14 prior findings; WR-07/IN-06/IN-07 are new, non-blocking, and deferred to follow-up hardening.
