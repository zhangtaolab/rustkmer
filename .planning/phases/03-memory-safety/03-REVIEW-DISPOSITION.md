---
phase: 03
review: 03-REVIEW.md
titles: json
findings:
  - id: CR-01
    severity: critical
    disposition: open
    title: "Per-bucket streaming merge silently corrupts any shard larger than one ~4 MB batch"
  - id: CR-02
    severity: critical
    disposition: open
    title: "Mixed-canonical prefix-cache merge stores raw k-mers but labels the output canonical"
  - id: CR-03
    severity: critical
    disposition: open
    title: "Failed-bucket shard \"preservation\" is deleted by RAII Drop on every public path (new in 03-11)"
  - id: WR-01
    severity: warning
    disposition: open
    title: "Streaming route performs no cross-input compatibility validation; Python silently merges incompatible k-mer sizes"
  - id: WR-02
    severity: warning
    disposition: open
    title: "Streaming to-path truncates the destination up front; a mid-merge failure leaves a partial file that reads as a valid empty database"
  - id: WR-03
    severity: warning
    disposition: open
    title: "`StreamingMergeIterator` takes `pending_error` immediately, so its termination guard is unreachable and iteration after an error silently truncates"
  - id: WR-04
    severity: warning
    disposition: open
    title: "Impossible-state guard `if prefix < self.num_buckets` (and a silent-drop else)"
  - id: WR-05
    severity: warning
    disposition: open
    title: "Impossible `None` arm of `merge_temp_subdir_path()` reintroduces the flat fixed-name collision it was meant to remove"
  - id: WR-06
    severity: warning
    disposition: open
    title: "`MERGE_CHUNK_PREFIX` sweep branch has no writer in the tree or history (phantom requirement)"
  - id: IN-01
    severity: info
    disposition: open
    title: "Dead, non-saturating accumulator `_total_input_kmers`"
  - id: IN-02
    severity: info
    disposition: open
    title: "Misleading floor log \"(set by the user's max_memory budget)\""
  - id: IN-03
    severity: info
    disposition: open
    title: "RSS measurement validity depends on an unenforced `--test-threads=1`"
  - id: IN-04
    severity: info
    disposition: open
    title: "Redundant double `merge_prologue` in the `merge_databases` shim"
  - id: IN-05
    severity: info
    disposition: open
    title: "Per-bucket count accumulation is non-saturating, unlike the other routes"
open: 14
total: 14
recorded: 2026-12-20T08:38:36Z
---

# Phase 03: Code Review Disposition

| Finding | Severity | Disposition | Source |
|---------|----------|-------------|--------|
| CR-01 | critical | open | - |
| CR-02 | critical | open | - |
| CR-03 | critical | open | - |
| WR-01 | warning | open | - |
| WR-02 | warning | open | - |
| WR-03 | warning | open | - |
| WR-04 | warning | open | - |
| WR-05 | warning | open | - |
| WR-06 | warning | open | - |
| IN-01 | info | open | - |
| IN-02 | info | open | - |
| IN-03 | info | open | - |
| IN-04 | info | open | - |
| IN-05 | info | open | - |

Dispositions: `open` (recorded, not yet triaged), `fixed`, `skipped`, `deferred`.
Set `deferred` by hand and put the reason in the Source cell; both are preserved. A `|` in the reason is kept as prose and escaped on the next run.
This ledger supersedes the 2026-10-07 disposition (commit `d467dc5` review); all prior rows were `open` and the current review re-examined them. CR-01/CR-02 are pre-existing silent-corruption defects reproduced by the reviewer; CR-03 is new in 03-11 and falsifies the WR-04 shard-preservation claim.
