# Deferred Items — Phase 03 (Memory Safety)

## Triage 2026-12-20 (orchestrator, verified against code + gates)

Re-examined every deferred item against the post-gap-closure tree (HEAD `35d95af`→`73d4b90`).
**Five "open" items were already resolved by gap-closure and are now marked accordingly;**
one blocking gate (rustfmt) was fixed this triage; the rest are explicitly dispositioned.

| # | Item | Verified state | Disposition |
|---|------|----------------|-------------|
| 1 | clippy `useless_borrows_in_formatting` (fasta/fastq) | `cargo clippy --all-targets -- -D warnings` exits **0** | **resolved** |
| 2 | `mod common;` registers 20 extra helper tests | harmless pre-existing convention (golden/round_trip do same) | **waived** (cosmetic) |
| 3 | `external_sort_merge_output.tmp` loose in temp_dir / fixed-name collision | now written into RAII `merge_temp_subdir_path()`; fail-closed `None` arm (WR-05, `format.rs:1796`) | **resolved** |
| 4 | `merge_prefix_buckets` returns `Ok` despite `error_count>0` (silent k-mer loss) | now returns `Err` + `preserve_on_failure` (WR-04/CR-03, `prefix_cache_merge.rs:593-627`) | **resolved** |
| 5 | `cargo fmt --all --check` drift | **8 files / 32 hunks** (gap-closure added drift beyond the original 2) | **fixed** `73d4b90` (98+/98-, formatting-only; 598/0/3 + clippy + fmt all green) |
| 6 | BLOCKER-1 `KmerKey` 32-byte dense width | `KmerKey` **deleted**; width on concrete `CounterTable` Dense/Wide (03-06, `lib.rs:38`, `table.rs:22`) | **resolved** |
| 7 | `memory_usage()` modelled estimate, not measurement | still modelled (24 B overhead constant) | **defer → Phase 4 benchmark** |
| 8 | dense u64 only on `KmerCounter`; merge/read paths still u128 | still u128 elsewhere | **defer → follow-up plan (Phase 4)** |
| 9 | grep `#[ignore]` matches prose, not attributes | zero real `#[ignore]` in the 5 files; 3 doc-comment hits | **closed** (classify as closed stubs; keep comments) |

**Review findings still open (03-REVIEW-DISPOSITION.md = deferred), decision pending:**
- **WR-07** (Warning) — hashmap per-bucket route fail-OPEN on damaged shard tail (`prefix_cache_merge.rs:703`), asymmetry with the fixed streaming reader (`:974-980`). Damaged-input only; ≤1 k-mer/shard. Small fix mirrors streaming. **Recommend fix-now** (same data-loss class as CR-01).
- **IN-06** (Info) — `Drop` close-failure log names parent dir, not subdir (`prefix_cache_merge.rs:1358-1362`). Trivial, zero-risk. **Recommend fix-now or defer.**
- **IN-07** (Info) — atomic writer no parent-dir fsync after rename (`format.rs:1546/1551`). Consistent with existing route, not a regression. **Recommend defer (Phase 4 hardening).**

## Deferred Items

- `cargo clippy --all-targets -- -D warnings` fails on 4 pre-existing
  `clippy::useless_borrows_in_formatting` errors in `src/io/fasta.rs` and
  `src/io/fastq.rs` (lines 153, 215, 342 + one in fasta.rs), introduced by a
  toolchain bump (local rustc 1.99.0; the Phase 1 clippy sweep ran on an
  older toolchain where this lint did not fire).
  status: resolved (2026-12-20 — `cargo clippy --all-targets -- -D warnings` exits 0, verified)
  **What:** Not caused by plan 03-01 — those files are untouched by this phase's
  merge work. But plan 03-01 Task 2 lists `cargo clippy --all-targets -- -D warnings
  exits 0` as a blocking acceptance criterion, so the gate cannot pass while
  these stand. Tracked here and handled as a Rule 3 (blocking) fix inside Task 2
  rather than silently skipped.
  **How to reproduce:** `cargo clippy --all-targets -- -D warnings` from the repo root.

- `tests/merge_routing_tests.rs` declares `mod common;`, which compiles the
  shared `tests/common/{memory,performance,temp_files}.rs` helper modules into
  this test binary. That registers 20 extra `common::*::tests::*` test cases in
  `cargo test --test merge_routing_tests` output (they are the shared module's
  own unit tests, not merge-routing coverage).
  status: waived (2026-12-20 triage — cosmetic test-count noise; harmless pre-existing convention)
  **What:** Pre-existing convention — `tests/golden_tests.rs` and
  `tests/round_trip_tests.rs` do the same. Harmless (they pass), but it makes
  the per-target test count noisy. Not worth a deviation; a future cleanup could
  move the factories into a `common/factories.rs` submodule that carries no
  `#[cfg(test)]` tests.
  **Also:** `tests/merge_cleanup_tests.rs` (plan 03-02) does the same, for the
  same reason.

- `merge_databases_prefix_cache` writes its intermediate result to
  `config.temp_dir.join("external_sort_merge_output.tmp")` — **outside** the
  process-unique `rustkmer-merge-<rand>/` subdir plan 03-02 introduced, and it
  is never removed.
  status: resolved (2026-12-20 — WR-05: result now written into RAII `merge_temp_subdir_path()` subdir, fail-closed `None` arm; `format.rs:1796-1802`)
  **What:** Found during plan 03-02 while moving every *shard* under the
  subdir. Two consequences, both pre-existing and neither introduced or worsened
  by 03-02:
  1. The file is roughly the size of the entire merged dataset and survives the
     merge — the same disk-exhaustion class MERGE-03 targets (threat T-03-05),
     so MERGE-03 is only partly met for this artifact.
  2. Its name is fixed, so two concurrent prefix-cache merges writing to the
     same `temp_dir` collide on it — the same cross-merge collision D-06 was
     chosen to remove (threat T-03-06).
  **Why deferred rather than fixed here:** plan 03-02's `<behavior>` block
  enumerates its scope precisely (shards under the subdir, RAII on the merger,
  the sweep, `RECORD_SIZE`), and this is the merge *result* handoff rather than
  a shard. Fixing it means changing where `merge_databases_prefix_cache` reads
  its result back from — a call-site decision the plan did not delegate.
  **Suggested fix (small):** write the intermediate result into
  `merger.merge_temp_subdir_path()` instead of `config.temp_dir`, or delete it
  immediately after `RKDatabase::from_file_path(&temp_output)` succeeds.
  **How to reproduce:** run a `--use-prefix-cache` merge and list `$TMPDIR` for
  `external_sort_merge_output.tmp` afterwards.

- `ExternalSortMerger::merge_prefix_buckets` logs per-bucket failures and then
  returns `Ok(())` regardless of how many buckets failed
  (`prefix_cache_merge.rs`, the `error_count` block).
  status: resolved (2026-12-20 — WR-04/CR-03: returns `Err` when `error_count>0` + `preserve_on_failure`; `prefix_cache_merge.rs:593-627`)
  **What:** Found during plan 03-02 while replacing the success-only cleanup
  gate. If any prefix bucket's merge errors, `error_count > 0` is only logged —
  the function still reports success, so `external_sort_merge` continues into
  `concatenate_final_output` and writes a **partial** `.rkdb` with a
  `total_kmers` header that reflects only the buckets that happened to succeed.
  The result is silent k-mer loss dressed up as a successful merge.
  **Why deferred rather than fixed here:** pre-existing, unrelated to temp-file
  lifecycle, and fixing it changes merge *outcomes* (merges that currently
  "succeed" partially would start failing) — a behavioral decision outside this
  plan's scope. Note plan 03-01 fixed two comparable latent data-loss bugs on
  the **streaming** path precisely because it promotes that path to default;
  the prefix-cache path is not the promoted default, so the same urgency does
  not apply here.
  **Suggested fix:** return `Err` when `error_count > 0`, after the loop, so
  `concatenate_final_output` never runs on partial bucket output.

- `cargo fmt --all --check` (a Phase 1 CI gate, `.github/workflows/ci.yml:37`)
  still fails on pre-existing rustfmt drift in `src/cli/commands/count.rs` and
  `tests/parallel_count_tests.rs`.
  status: fixed (2026-12-20, commit 73d4b90 — drift had grown to 8 files/32 hunks; `cargo fmt --all`, formatting-only 98+/98-; fmt gate + 598/0/3 + clippy all green)
  **What:** Carried from plan 03-01, re-confirmed by plan 03-03. Neither file is
  modified by any Phase 3 plan, so per the scope boundary they were left alone.
  Plan 03-03 DID close the third instance: `src/hash/table.rs` had drift and is
  now rustfmt-clean, because plan 03-03 edits that file for the `KmerKey` swap.
  **Caution for whoever closes this:** `rustfmt src/lib.rs` follows `mod`
  declarations and will silently reformat `src/cli/commands/count.rs` as a side
  effect. That happened during plan 03-03 and was reverted; format the two files
  explicitly instead, or run a plain `cargo fmt` so the diff is deliberate.
  **How to reproduce:** `cargo fmt --all --check` from the repo root.
  **Suggested fix:** `cargo fmt` (one commit, no semantic change — the drift is
  purely line-wrapping).

## Added by Nyquist validation audit (2026-10-07)

- **BLOCKER-1 — `KmerKey` is 32 bytes, so DENSE-01's dense width INCREASES
  counting memory rather than halving it, and the assertion that "proves" it
  cannot fail.** (Supersedes the scope of the `memory_usage()` modelled-estimate
  entry below — read that entry's 0.6×/0.818× framing as applying to the
  *model* only; the real footprint is worse than either figure.)
  status: resolved (2026-12-20 — BLOCKER-1 closed by 03-06: `KmerKey` deleted, width on concrete `CounterTable` Dense/Wide; mutation-proven, RSS ratio 0.5152; see 03-VALIDATION.md)
  **What:** `KmerKey` is an enum with a `u128` variant, so it inherits
  `u128`'s 16-byte alignment and pads to **32 bytes** (measured:
  `size_of::<KmerKey>() == 32`). For the k ≤ 32 case DENSE-01 targets, the real
  per-entry key+count is 36 B versus the pre-Phase-3 20 B — a 1.80× ratio,
  where the model claims 12 B (0.60×). The doc rationale at
  `src/hash/key.rs:31-34` ("the discriminant never adds live storage cost") is
  incorrect: the discriminant is paid on every entry, since the layout is fixed
  at compile time and the `U128` variant forces the alignment.
  **Why the tests miss it:** `KmerCounter::key_bytes()`
  (`src/hash/table.rs:361`) derives the width from `self.kmer_length`, never
  from a stored `KmerKey`, and no test inspects a `KmerKey` value (no
  `size_of` assertion, no variant accessor). So `dense_counter_memory_usage_halved_for_k21`
  (`src/hash/table.rs:1018`), `tests/dense_differential_tests.rs:237,247` and
  `tests/dense_merge_integration_tests.rs:457` all stay green under the mutation
  "always store `KmerKey::U128`". They restate the branch condition rather than
  observing the branch.
  **Scope:** DENSE-01 only. DENSE-02 (golden sha256) and DENSE-03 (decoded-level
  differential) remain sound — see `03-VALIDATION.md` §BLOCKER-1.
  **Suggested fix:** monomorphize the table over the key width (or use two
  concrete counter types selected at `new()`), keeping
  `get_all_counts() -> Vec<(u128, u32)>` unchanged for D-05/DENSE-02. Re-open
  the "Pattern 1 Option A" trade-off from 03-RESEARCH.

- `KmerCounter::memory_usage()` is a *modelled* estimate, not a measurement.
  Plan 03-03 made it branch on the DENSE-01 storage width (24 B overhead + 8 B
  key + 4 B count for k ≤ 32; 24 + 16 + 4 above), and the 24-byte
  `HASH_OVERHEAD_PER_ENTRY` constant is inherited verbatim from the pre-Phase-3
  `len * (24 + 20)` formula.
  status: deferred (2026-12-20 triage → Phase 4 benchmark: replace modelled estimate with real measurement)
  **What:** The DENSE-01 "roughly half the counting memory" claim is provable
  against the *keyed payload* (20 B → 12 B, a 0.6× ratio, which
  `dense_counter_memory_usage_halved_for_k21` asserts) but NOT against the
  overhead-inclusive total (36/44 = 0.818×), because the modelled hash/shard
  overhead is width-independent. Real dashmap/hashbrown slot overhead is not a
  flat 24 bytes — it depends on control-byte layout and load factor — so the
  reported total has never been a tight bound, before or after this plan.
  **Why deferred:** measuring actual per-entry cost means either a
  `stats_alloc`-style allocator hook or an empirical heap-delta measurement,
  both well outside plan 03-03's scope (which is a key-type swap).
  **Who cares:** anything reading `PyCounterStats.memory_usage` from Python sees
  a modelled number that under-reports the saving. Phase 4's benchmark is the
  right place to replace the model with a measurement.

- The dense `u64` width applies only to `KmerCounter`. Every other in-memory
  k-mer structure still uses `u128` — `merge_databases_inmemory`'s
  `HashMapBrown<u128, u32>` accumulator (`src/database/format.rs`), the
  `RKDatabase` read path, and `merge_prefix_buckets`' bucket buffers.
  status: deferred (2026-12-20 triage → follow-up plan / Phase 4: apply width-selection to merge accumulator + read path, gated by decoded-level differential)
  **What:** Plan 03-03's DENSE-01 scope was the counting hot path
  (`src/hash/table.rs`). An in-memory *merge* of two k=21 databases therefore
  still materializes 16-byte keys, so MERGE-01-scale merges do not yet get the
  memory win. This is consistent with 03-CONTEXT's discretion note ("whether
  dense u64 also applies to the in-memory `RKDatabase`/`DatabaseQuery` read path:
  out of scope unless the change is zero-cost while touching the counter") — it
  was not zero-cost, and it is a different module.
  **Why deferred:** each structure needs its own width-selection point and its
  own decoded-level differential; bundling them would have put DENSE-01's
  sharpness behind untested breadth.
  **Suggested fix:** a follow-up plan applying the same `KmerKey` pattern to
  `merge_databases_inmemory`'s accumulator, reusing `tests/dense_differential_tests.rs`'s
  decoded-level comparison as the gate.

## Added by plan 03-04 (wave-merge gate)

- The plan's literal acceptance-criteria grep for open stubs matches *prose*, not
  attributes. `grep -rn '#\[ignore\]' tests/merge_routing_tests.rs
  tests/dense_differential_tests.rs tests/dense_proptest_tests.rs
  tests/golden_sha256_tests.rs tests/merge_cleanup_tests.rs` returns 3 hits
  (`merge_routing_tests.rs:43`, `:181`, `golden_sha256_tests.rs:27`) — all
  inside `//!` / `///` doc comments that *describe* the Wave-0 scaffold history
  ("began `#[ignore]`d so the target compiled against the PRE-fix API").
  status: closed (2026-12-20 triage — zero real `#[ignore]` attributes; 3 doc-comment hits are closed-stub history, keep them; do not un-ignore Phase 1/2 generators)
  **What:** There are **zero** `#[ignore]` attributes in those 5 files. The
  attribute-shaped grep (`grep -rnE '^\s*#\s*\[\s*ignore'`) returns no matches,
  and `cargo test --test <each>` reports `0 ignored` for all five. The only two
  real `#[ignore = "..."]` attributes in the repo are the Phase 1/2 run-once
  generators (`tests/golden_generate.rs:169`,
  `tests/parallel_count_tests.rs:229`), which this plan is explicitly not
  authorized to un-ignore.
  **Why logged:** `/gsd-verify-work` should classify these three matches as
  closed stubs, not open ones. Do not "fix" them by deleting the explanatory
  doc comments — the history is worth keeping — and do not un-ignore the two
  Phase 1/2 generators.

- Verified, NOT a new defect: the streaming merge leaves **no** stray chunk
  files in `config.temp_dir` on the normal return path. A probe merge (8
  k-mers, `chunk_size: 2`, real temp dir) left only its input `.rkdb` behind —
  `TempFileManager`'s `Drop` cleans up correctly.
  status: closed
  **What:** This closes the *normal-path* half of plan 03-02's open item that
  "streaming_merge chunks (`rustkmer_sort_*.chunk`) land loose in temp_dir and
  are NOT covered by the orphan sweep". Normal cleanup is fine; what remains
  open is **only** the sweep-coverage gap — a merge SIGKILLed or
  `panic = "abort"`ed (this project's release profile) leaves chunks in
  `temp_dir` that `sweep_stale_merge_dirs` will never reclaim, because it only
  removes `rustkmer-merge-*` *directories* and never looks at loose `*.chunk`
  files. **How to reproduce:** the earlier plan 03-02 item stands; this note
  only narrows its scope so nobody re-investigates the RAII path.

- Verification technique worth reusing: a plan's "streaming route" arm is only
  proven if the **route itself** is asserted. Plan 03-04's first draft used a
  hard-coded `max_memory_usage: 1024`; the golden fixture's 20 unique k-mers
  estimate to only 960 bytes, so every "streaming" arm silently ran the
  in-memory path and the whole cross-plan composition claim was vacuous. A
  mutation test (drop the first k-mer the streaming merge emits — the exact bug
  class plan 03-01 shipped fixes for) passed against it, which is how the flaw
  was found.
  status: closed
  **What:** `tests/dense_merge_integration_tests.rs` now derives the
  over-budget budget from `RKDatabase::estimate_total_kmers` and *proves* the
  route with the `temp_dir` probe `tests/merge_routing_tests.rs` established
  (nonexistent `temp_dir` => streaming was entered, `Ok` => in-memory).
  `assert_route` fails loudly if a future fixture-size change pushes an arm
  back under the budget. The same trap applies to any future phase test that
  wants to exercise a specific merge path at toy scale.

## Added by plan 03-05 (PyO3 merge parity)

> **Resolved 2026-12-20 (commit `5f72d8e`, WINDOWS #4/#5/#11 fixed).** Both packaging
> items below are fixed: `python-source` removed from `pyo3/pyproject.toml` and
> `Cargo.toml [package.metadata.maturin]`; the `--cov*` addopts gate removed; bindings
> adapted to pyo3 0.30. `maturin develop --release` / `maturin build` succeed and
> `pytest tests/test_database_merge.py` → 12 passed (full pyo3 suite 125 passed / 63 skipped).
> Kept below for history. A pyo3 pytest CI job is still not configured (optional follow-up).

- `maturin develop` and `maturin build` both refuse to run in this repository.
  `pyo3/pyproject.toml` sets `python-source = "."` with
  `module-name = "pyrustkmer"`, but the mixed-layout package directory
  `pyo3/pyrustkmer/` has **never existed** in git history
  (`git log --all -- pyo3/pyrustkmer` returns nothing). maturin validates this
  pairing before building anything and exits 1.
  status: fixed (2026-12-20, commit 5f72d8e)
  **What:** `.github/workflows/ci.yml`'s `pyo3-build` job — a FOUND-01 merge
  gate — runs `maturin build` as its final step, so that job cannot be green as
  configured. It also means the repo has no working *documented* path for
  building the extension locally, which is why plan 03-05's `<verify>` command
  had to be replaced (see Deviations 2 and 3 in `03-05-SUMMARY.md`).
  **How to reproduce:** `cd pyo3 && maturin build` -> "python-source is set to
  `.../pyo3`, but the python module at `.../pyo3/pyrustkmer` does not exist."
  **Suggested fix (one line):** delete the `python-source` key from
  `[tool.maturin]` — this is a pure-Rust extension module with no Python
  sources to package, so maturin's mixed layout does not apply. Not done here:
  a packaging-config change is outside MERGE-04's scope and would alter the
  artifact CI publishes.
  **Workaround that works today:** build the cdylib and install it by hand —
  `cd pyo3 && PYO3_PYTHON=<venv>/bin/python cargo build --release --features
  extension-module`, then copy `target/release/libpyrustkmer.so` to
  `<venv>/lib/pythonX.Y/site-packages/pyrustkmer.so`. **`PYO3_PYTHON` must be
  set**: without it `pyo3-build-config` picks up whatever interpreter is
  discoverable through `PATH`/`CONDA_PREFIX`, and the resulting `.so` fails to
  import with `ImportError: undefined symbol: PyUnicode_EqualToUTF8AndSize`
  (seen on this machine, where the ambient interpreter is 3.14 and the venv is
  3.11).

- `pyo3/pyproject.toml`'s `[tool.pytest.ini_options] addopts` hard-codes
  `--cov=pyrustkmer ... --cov-fail-under=80`, so **every** pytest run under
  `pyo3/` exits 1 even when all tests pass: `pyrustkmer` is a compiled
  extension, so coverage is structurally 0.00% and `fail-under` always trips.
  Verified pre-existing — `pytest tests/test_counter.py` on an unmodified tree
  reports "85 passed" and then "FAIL Required test coverage of 80% not
  reached", exit 1.
  status: fixed (2026-12-20, commit 5f72d8e)
  **What:** the plan's criterion "pytest tests/test_database_merge.py exits 0"
  is unsatisfiable for *any* test file in this crate. Plan 03-05 ran the suite
  with `-o addopts=""` and documented the substitution. Compounding it,
  `.github/workflows/ci.yml` has **no** pyo3 pytest job at all (only clippy +
  `maturin build`), so the 124-test `pyo3/tests/` suite is developer-run only
  and nothing in CI would have caught this.
  **Suggested fix:** drop the `--cov*` flags from `addopts` (or move them to an
  opt-in extra), and consider adding a pyo3 pytest CI job now that the Python
  surface carries 11 new contract tests. Not done here: editing the crate's
  test configuration is outside MERGE-04's scope and would change the quality
  bar every later contributor runs under.
