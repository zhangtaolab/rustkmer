---
phase: "5"
slug: "counting-throughput-optimization"
status: verified
# threats_open = count of OPEN threats at or above workflow.security_block_on severity (the blocking gate)
threats_open: 0
asvs_level: 1
created: "2026-12-22"
---

# Phase 5 — Security

> Per-phase security contract: threat register, accepted risks, and audit trail.
> Phase 5 = compact open-addressing lock-free k-mer table (A1′) replacing sharded DashMap + 256-prefix-bucketed sorted write.
> Register authored at plan time (`register_authored_at_plan_time: true`): T-05-01..03 in 05-01-PLAN, T-05-04..05 in 05-02-PLAN, T-05-06..07 in 05-03-PLAN, T-05-08..09 in 05-04-PLAN; **T-05-SC (supply-chain) declared in all four plans** (deduplicated to one threat).
> Config: `security_enforcement: true`, `security_asvs_level: 1` (grep-level presence verification), `security_block_on: high`.

---

## Trust Boundaries

| Boundary | Description | Data Crossing |
|----------|-------------|---------------|
| CLI/FASTQ input → encoder → table | Untrusted sequence content becomes canonical u64 keys; adversarial input could target capacity/probe limits | canonical k-mer keys (u64/u128) |
| rayon worker threads → shared atomics | Concurrent insert/increment on packed words + reprobe sidecar; publication ordering is a correctness boundary | AtomicU64 words + AtomicU8 sidecar |
| table → format.rs writer | Reconstructed keys must be exact or output bytes corrupt | (key,count) pairs → .rkdb v2 records |
| facade routing → compact/DashMap | Capacity-floor decision must not silently drop counts or change semantics | routing at lsize ≥ 2k−32 |
| differential test → oracle | A self-fulfilling oracle (compact vs itself) would hide corruption | independent DashMap + u128 references |
| measurement script → host memory | A >4 GiB run without the scope escape OOM-kills the worker / destabilizes the host | cgroup v2 memory.peak/current |
| slice generator → real CRR data | Reads real data read-only; must not corrupt the source or fabricate totals | CRR1936095 part_001 (allowlisted, md5-verified) |
| verdict reporting → milestone claim | A fabricated/yeast verdict would falsely close BENCH-02 | verdict_status labels |
| bucketed writer → temp disk | ~27 GiB temp files at CRR; disk exhaustion or leaked files | 12-byte spill records in RAII temp files |
| bucket ordering → output bytes | Wrong bucket/within-bucket order corrupts the sorted .rkdb contract | ascending 256-bucket gather |
| cargo installs → build | Tampered/forbidden crate or C/C++ FFI would violate D-05 (pure Rust, no new deps) | dependency graph / native code |

---

## Threat Register

| Threat ID | Category | Component | Severity | Disposition | Mitigation | Status |
|-----------|----------|-----------|----------|-------------|------------|--------|
| T-05-01 | D (DoS) | compact.rs sizing / --size | medium | mitigate | Capacity floor + pow2 pre-size (load ~0.7) + occupancy guard + typed HashFull ("raise --size"); next_pow2 overflow guarded | closed |
| T-05-02 | T (Tampering) | CAS insert/increment + sidecar publication + reconstruction | high | mitigate | Same-slot CAS retry; unique only on insert winner; home-compare anti-aliasing; Release-after-AcqRel sidecar, Acquire reads w/ bounded retry; stored-j reconstruction | closed |
| T-05-03 | D (DoS) | hot path under panic=abort | medium | mitigate | No unwrap/expect/panic in CAS path; typed errors; triangular limit clamped for tiny tables | closed |
| T-05-04 | T (Tampering) | differential oracle integrity | high | mitigate | Independent new_dashmap_oracle() + u128 reference + committed golden fixtures; compact_capacity() engagement asserts (non-vacuous) | closed |
| T-05-05 | I (Info disclosure) | error messages / Python surface | low | accept | Overflow/HashFull messages carry only counts/capacity (no sequence content); Python API + CLI flags unchanged | closed |
| T-05-06 | D (DoS) | measurement runs / host memory | medium | mitigate | systemd-run --user --scope MemoryMax bounds >4 GiB runs; micro-slice before 4M; cold-cache evict per repeat; release-only guard; scope smoke test | closed |
| T-05-07 | T (Tampering) | verdict / honest reporting | high | mitigate | compare_jellyfish.py verdict_status structural guard (T-04-10); CRR user-scheduled (D-04), never auto-launched; yeast → methodology_validation; sort asymmetry disclosed | closed |
| T-05-08 | D (DoS) | temp-file disk / leak | medium | mitigate | Disk precheck with clear Err; TempFileManager RAII + temp_lifecycle startup sweep (MERGE-03); bounded read_exact one bucket at a time; NEVER mmap | closed |
| T-05-09 | T (Tampering) | bucketed byte-order | high | mitigate | Ascending bucket order + within-bucket sort_unstable ⇒ globally ascending; differential bucketed==keys-only==golden; golden 5/5; format.rs canonical writer reused | closed |
| T-05-SC | T (Tampering) | cargo installs (supply chain / FFI) | high | mitigate | Zero new deps (D-05); Cargo.toml+lock byte-unchanged gate; forbidden-crate cargo-tree gate; pure safe std Rust, no C/C++ FFI; GF(2)+PRNG hand-rolled; compression FFI pre-existing/out-of-scope | closed |

*Status: open · closed · open — below high threshold (non-blocking)*
*Severity: critical > high > medium > low — only open threats at or above workflow.security_block_on (high) count toward threats_open*
*Disposition: mitigate (implementation required) · accept (documented risk) · transfer (third-party)*

### Verification Evidence (ASVS L1 — mitigation present in cited files; verified 2026-12-22 at HEAD 23375e1, branch dev)

- **T-05-01** — `src/hash/compact.rs:600-613` `validate_capacity` (typed `InvalidCapacity`/`BelowCapacityFloor`, pure math floor `lsize ≥ 2k−32`); `:576` triangular-limit clamp `while limit >= 1 && TRIANGULAR[limit] >= capacity`; `:773` occupancy load guard; `:741-750` typed `full_error` "raise --size to increase capacity" (counts/capacity/load only). `src/hash/table.rs:113-122` `compact_target_capacity`: exact `u128` `div_ceil(7)` (target load ~0.7), `next_power_of_two` overflow guarded at `:117-118` (saturates to `usize::MAX`, then `CompactTable::new` rejects >2^32 → DashMap fallback, no panic).
- **T-05-02** — `src/hash/compact.rs:777/:877` insert CAS-from-0 `AcqRel`; `:780/:879` sidecar `Release` store AFTER winning CAS; `:723-736` `await_sidecar` `Acquire` loads with bounded retry-on-same-slot (spin→yield, converges, no deletes); `:798-803` home-compare verification defeats same-raw aliasing; `:806-819` increment contention retries the SAME slot (never advances probe); `:512-513` reconstruct via stored `j` (integer subtraction, no vacuous j-search). `src/hash/table.rs:457` unique bumped ONLY on `CountOutcome::Inserted`. Gates present: unit `hot_key_contention`/`sidecar_publication`/`aliasing_same_raw` (compact.rs test module), 6 stress tests `tests/parallel_count_tests.rs:574-879` (each asserts `compact_capacity().is_some()`), differential suite (T-05-04). Orchestrator-verified: full suite 639/0/3, golden 5/5.
- **T-05-03** — grep `unwrap(|expect(|panic!|unreachable!` in `src/hash/compact.rs`: ALL 36 matches at line ≥1258, i.e. inside `#[cfg(test)]` (starts :1258); ZERO in production code (lines 1-1257). Typed errors for overflow (`:809-812`), full (`:741-750`), merge overflow (`:899`), zero-count (`:864`), floor (`:613`). Clamp `:576`; exhaustive small-table units in test module (`capacity_floor_and_clamp`).
- **T-05-04** — `src/hash/table.rs:263` `new_dashmap_oracle` (independent retained DashMap), `:291` `compact_capacity` observation. `tests/dense_differential_tests.rs:122` `u128_reference_map` (pure u128 encode→canonical→BTreeMap, no KmerCounter); engagement asserts `compact_capacity().is_some()` at `:561/:566/:683/:878/:960/:1020`; committed golden fixture read at `:984` (`tests/fixtures/golden_k21_canon_sorted.rkdb`); bucketed==keys-only on the SAME live table via `compact_for_each_sorted_keys_only` (`:941/:1057`). 18 differential tests pass (orchestrator-verified suite).
- **T-05-05** — accept disposition; documented in Accepted Risks Log below. Message-content check: overflow `compact.rs:809-812` carries only `max_count`; full error `:741-750` only limit/capacity/load; merge `:899` static string; disk precheck `:1075-1087` only byte counts/paths — no sequence content anywhere. Python surface: `git diff 353d6eb..23375e1 -- pyo3/src/counter.rs` is a doc-comment-only change (7+/3−, `PyCounter.inner` docs); wheel build + pytest 125/0 orchestrator-verified (FOUND-01).
- **T-05-06** — `scripts/bench/measure_rss.py:273-276` `systemd-run --user --scope -p MemoryMax=<N>`; `:318` cgroup v2 `memory.peak` sampling; `:252-253` fresh `cargo build --release` immediately before measuring + `measure._check_release_binary` release-only guard (also `:271`); `:539/:629` `cold_cache.evict` before repeats; `:456-516` `--self-test` sampler+scope smoke test (known-size allocator, MemoryMax=1G); micro-slice gate (`:523+`) runs before the 4M acceptance run. Orchestrator-verified: no CRR verdict auto-launch (D-04).
- **T-05-07** — `scripts/bench/compare_jellyfish.py:122-145` `verdict_status` structural guard: not-measured→`deferred`, scope≠CRR1936095→`methodology_validation`, milestone match/beat/slower ONLY for actually-measured CRR with both medians; `:148-154` `_assert_verdict_guard` belt-and-braces assertion at report-emit. `scripts/bench/CRR_VERDICT.md:1-9` "MANUAL / USER-SCHEDULED … DOCUMENTATION ONLY. No plan, task, script, or automation hook may auto-launch"; yeast stays `methodology_validation` (`:33`); sort-asymmetry disclosure + integrity allowlist (`compare_jellyfish.py:98-108`). 05-03/05-04 SUMMARYs explicitly state BENCH-02 NOT claimed.
- **T-05-08** — `src/hash/compact.rs:1068-1097` disk precheck (`sys_info::disk_info`, pre-existing dep; worst-case `len()×12 B`; clear `Err` if insufficient, warn+skip if undeterminable); `:1100-1105` `sweep_stale_merge_dirs` + process-unique `create_merge_temp_subdir` + `TempFileManager::new(subdir,"sort")`; `:1206-1222` bounded chunked `read_exact` into ONE bucket's Vec (never all buckets); `:1183-1191` truncated-length guard; `:1231-1232` RAII drop on every exit path. Pre-existing infra confirmed: `src/database/streaming_merge.rs:125/:143/:197` (struct/new/`impl Drop`), `src/database/temp_lifecycle.rs:52/:110/:145` (`MERGE_TEMP_PREFIX`/subdir/sweep). `grep mmap|memmap src/hash/*.rs` = **0** (never mmap). RAII cleanup proven on success AND emit-error by `bucketed_temp_files_raii_cleanup_success_and_error` (`tests/dense_differential_tests.rs:1080`).
- **T-05-09** — `src/hash/compact.rs:1114-1128` bucket temp files created in ascending index order 0..n_buckets; `:1143` bucket = top 8 key bits (`shift = 2k−8`, 256 buckets); `:1170` ascending read loop `for path in &paths`; `:1223` `sort_unstable_by_key`; `:1225` emit through the SAME callback as keys-only (format.rs canonical writer is the single byte-source). `src/hash/table.rs:766` pure-compact SORTED branch delegates to `for_each_sorted_bucketed`; unsorted/Wide/spill branches unchanged. Differential proof: `bucketed_sorted_write_bytes_equal_keys_only_and_golden` (`tests/dense_differential_tests.rs:955`, bytes == keys-only == DashMap oracle == golden fixture), `bucketed_sorted_write_multibucket_synthetic_and_filtered` (`:1014`). Orchestrator-verified: golden 5/5 unchanged, suite 639/0/3.
- **T-05-SC** — (1) `git diff 353d6eb 23375e1 -- Cargo.toml Cargo.lock` = **empty** (byte-unchanged pre-phase→HEAD across all 4 waves; re-verified this audit). (2) `Cargo.lock` grep `flurry|scc|papaya|atomig|elsa` = **0** (orchestrator `cargo tree -e normal` gate also 0). (3) `crossbeam-epoch 0.9.21` present only as `crossbeam-deque` dependency (`Cargo.lock:452-468`) → rayon-transitive epoch-GC, allowed, not a concurrent-hashmap crate. (4) `grep -nE 'unsafe\{|unsafe fn|unsafe impl|extern "C"|link\(|std::ffi|bindgen|libc::|cc::|cxx' src/hash/*.rs` = **0** (compact.rs:6 is a doc comment: "no `unsafe`, no C/C++ FFI, no new crate (D-05)"). (5) `src/hash/compact.rs:97-109` imports = `std` + internal crate modules ONLY; SplitMix64 PRNG hand-rolled (`:207-210`), GF(2) Gauss-Jordan inverse ported to pure Rust — no `rand`/external crate. (6) Compression FFI `xz2/bzip2/flate2` pre-existing (`Cargo.toml:74-76`), out of scope; `sys-info 0.9` (`:89`), `tempfile 3.12` (`:97`), `dashmap 6.2.1` (`:61`) all pre-existing — zero new deps. (7) No install task in any plan; package-legitimacy gate N/A (no new crates).

---

## Accepted Risks Log

| Risk ID | Threat Ref | Rationale | Accepted By | Date |
|---------|------------|-----------|-------------|------|
| AR-05-01 | T-05-05 (low, I) | Overflow/HashFull/merge error messages carry only counts/capacity/load — never sequence content — matching the pre-existing CLI surface; Python API + CLI flags unchanged (pyo3 edit is doc-comment-only; wheel + pytest 125/0 verified). Residual info-disclosure risk is negligible for a local CLI counting tool; no new disclosure surface introduced. Disposition `accept` declared at plan time in 05-02-PLAN `<threat_model>`. | Phase 5 planner (05-02-PLAN); documented by gsd-security-auditor | 2026-12-22 |

*Accepted risks do not resurface in future audit runs.*

---

## Security Audit Trail

| Audit Date | Threats Total | Closed | Open | Run By |
|------------|---------------|--------|------|--------|
| 2026-12-22 | 10 | 10 | 0 | gsd-security-auditor (Hermes subagent, /gsd-secure-phase 5) |

### Audit scope & method

- Read-only analysis at HEAD `23375e1` (branch `dev`; no branch/worktree changes, no source edits, no commits by this audit). Lightweight greps/reads only; heavy gates relied on orchestrator-verified results (parallel audit batch shares `target/`): full suite **639/0/3**, clippy `--workspace --all-targets -D warnings` **0**, golden **5/5**, fmt **0**, forbidden-crate `cargo tree` **0**, Cargo.toml+lock **byte-unchanged**, unsafe/FFI grep **0**, mmap grep **0**.
- Re-verified lightweight this audit: Cargo.toml/lock diff pre-phase(`353d6eb`)..HEAD empty; Cargo.lock forbidden-crate absence + crossbeam-epoch rayon provenance; src/hash unsafe/FFI/mmap greps = 0; per-threat mitigation patterns at file:line above; pyo3 doc-only diff; verdict guard + runbook text.
- Register origin: plan-time (`<threat_model>` in all 4 PLANs) → verify-mitigations mode (no blind new-threat scan). ASVS L1 grep-depth per config.
- **Unregistered flags:** none — no `## Threat Flags` section in any of the 4 SUMMARYs; no new attack surface reported by executors.

### Informational observations (non-blocking, not threat gaps)

1. `RUSTKMER_COMPACT_HASH_SEED` env override (`compact.rs:122/:193-203`) is a new input surface but was declared at plan time (05-01 key-decisions): fuzzing-only, no CLI flag, invalid/unset → fixed default seed, never panics. Sorted output bytes are seed-independent (sort by key), so no integrity/disclosure impact.
2. 05-03 documented deviation: the plan's micro-slice "≥8 GiB counting peak" engagement floor was unsatisfiable (lazy zero pages) and was relocated to the 4M slice (measured 9.309 GiB ≥ 8 GiB); production code untouched, correction documented in 05-03-SUMMARY. Measurement-methodology fix, not a mitigation gap.
3. Bucketed spill uses `std::env::temp_dir()` via the established MERGE-03 pattern (process-unique `tempfile::TempDir` subdir + RAII Drop + startup sweep) — the plan-declared lifecycle policy; no hand-rolled temp handling.

---

## Sign-Off

- [x] All threats have a disposition (mitigate / accept / transfer)
- [x] Accepted risks documented in Accepted Risks Log
- [x] `threats_open: 0` confirmed
- [x] `status: verified` set in frontmatter

**Approval:** verified 2026-12-22

**Verdict: SECURED** — 10/10 threats closed (9 mitigate verified in code, 1 accept documented). `threats_open: 0` (block_on: high; zero open threats at any severity). Phase 5 security gate passes; BENCH-02 milestone claim itself remains user-scheduled (D-04, 05-V9 MANUAL) and is outside this security gate.
