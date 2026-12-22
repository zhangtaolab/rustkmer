# Phase 05 Plan Check — Counting Throughput Optimization

**Verdict: CHECK FAIL** (7 blocking issues — all cheap to fix: 5 verify-gate baseline/annotation defects, 1 vacuous gate, 1 factual host-state error). The planner's A1→A1′ design correction is **technically sound and independently reproduced**; it is NOT a blocker and is within D-01 discretion.

- Repo: `/home/forrest/Github/rustkmer` · branch `dev` · HEAD `05d7ce2` · date 2026-12-22
- Plans reviewed: 05-01 (wave 1, 2 tasks), 05-02 (wave 2, 3), 05-03 (wave 3, 3), 05-04 (wave 4, 2 gated)
- Method: role taxonomy (`agents/gsd-plan-checker.md`) + `gsd_run query verify.plan-structure` (deterministic) + read-only source grounding (grep/test -f/git/sha256/cargo-free) + an independent scratch math probe re-deriving A1 vs A1′. No source modified, no builds/tests run, no commits, no subagents.

---

## A1 → A1′ adjudication (the key deviation)

**Sound. Adequately evidenced. Within D-01. Not a D-01..D-05 violation.**

Independent read-only probe (`cache/scratch/plancheck05/a1_adjudicate.py`, GF(2) store-high/imply-low + triangular probing, no repo code touched) reproduces the planner's findings:

| Claim | Planner | Independent re-derivation |
|---|---|---|
| A1 j-search vacuous (always j=0) | accepted j mean 1.000 | `accepted_j!=0 = 0` over 3000 slots ✓ |
| A1 mis-reconstructs at load | 553/3000 (k=21,lsize=13,load 0.366) | **535/3000** (same config; exact count RNG-dependent, flaw confirmed) ✓ |
| A1′ recon exact at load | recon_bad=0 | **0/3000** same config; sweep k∈{1,5,15,21}, lsize 10..16, load→0.95 → **0 failures** ✓ |
| A1′ same-raw aliasing | 2524 distinct, 0 merges | **2524 occupied, 0 merges, 0 recon_bad** ✓ |
| A1′ k=31/32 at floor | recon/lookup/falsehit=0 | math-only reconstruct **0/2000** each (lsize 30/32, raw_bits=32) ✓ |
| Capacity floor raw_bits=2k−lsize≤32 | k=31→lsize≥30 | k=21→≥10, k=31→≥30, k=32→≥32 ✓ |
| Memory 36 / 52.9 / 36.1 GiB | 9 B/slot | counting **36.00**, keys-only **52.90**, bucketed **36.10** GiB; ratios 0.80/0.42/1.17/0.80 ✓ |

- The algebra confirms vacuity: for the pseudo-inverse construction `home(Kc_j) ≡ (s−T_j) mod 2^lsize` for **every** j (the `M_high·raw` term cancels), so j-search cannot discriminate the true reprobe step. A1′ stores j+1 in the sidecar and verifies `(home_query + T[jw−1]) & mask == s`; `(home,raw)` is injective ⇒ exact lookup, no aliasing. The `Inv·T_j` "linearity" shortcut is correctly rejected (integer add mod 2^lsize ≠ GF(2) XOR).
- Documentation: RESEARCH line-13 SUPERSEDED banner + Plan 01 `<objective>`/`<design_correction_evidence>`/`<locked_constraints>` carry the correction, probe scripts, revised memory math, and floor arithmetic consistently across all four plans.
- D-01 discretion: CONTEXT line 38 explicitly delegates "probe sequence … atomic packing bit-widths … growth/rehash" to the planner provided counts stay byte-identical and API/format preserved. The sidecar is auxiliary to the packed `[raw|count]` word; counts/format/API are preserved. The D-01 headline "linear probing" is overridden by that discretion clause (triangular probing). **No violation.**

---

## BLOCKING issues (fix before execution)

1. **05-02 Task 2, acceptance L150 — fn-count gate has a wrong baseline AND is vacuous.**
   `grep -c 'fn ' tests/dense_differential_tests.rs -ge 12 [HEAD=6 EXPECT>=12]`. Measured at HEAD: **16** (6 `#[test]` + 10 helper `fn` lines), not 6. So 16≥12 already holds at HEAD (measures nothing) and the printed value contradicts the notation.
   *Fix:* anchor to test count — `grep -c '#\[test\]' tests/dense_differential_tests.rs -ge 12 [HEAD=6 EXPECT>=12]` (measured `#[test]`=6), or correct the fn-line baseline to `[HEAD=16 EXPECT>=22]`.

2. **05-03 Task 1, acceptance L112 — fn-count gate baseline wrong.**
   `grep -c 'fn ' tests/parallel_count_tests.rs -ge 10 [HEAD=5 EXPECT>=10]`. Measured at HEAD: **9** (5 `#[test]` + 4 helpers), not 5. Printed value ≠ notation HEAD.
   *Fix:* `grep -c '#\[test\]' … -ge 10 [HEAD=5 EXPECT>=10]` (measured `#[test]`=5), or `[HEAD=9 EXPECT>=10]`.

3. **05-02 Task 3, acceptance L173 — B1 (probe error): already-true guard, no GUARD MUTATION.**
   `grep -c 'DashMap' tests/dense_memory_tests.rs -eq 0 [HEAD=0 EXPECT==0]` already holds at HEAD.
   *Fix:* add `GUARD MUTATION: <ref>` naming the mutation that turns it red (e.g. reintroducing a `DashMap` reference in the file), per `planner-verify-command-grounding.md`.

4. **05-02 Task 3, acceptance L175 — B1 + R1 (probe errors): already-true exact-count gate.**
   `grep -c 'fn slot_layout…\|fn real_counter…\|fn k21_counting…' -eq 3 [HEAD=3 EXPECT==3]` already holds; R1 flags exact `grep -c` counts as a line-count trap.
   *Fix:* add `GUARD MUTATION: <ref>` (deleting any of the 3 tests turns it red) and replace `-eq 3` with three per-name `-ge 1` gates (or `grep -n` + read line numbers).

5. **05-03 Task 3, acceptance L172 — B1 (probe error): already-true guard, no GUARD MUTATION.**
   `cargo tree -e normal | grep -cE 'flurry|scc|papaya|atomig|crossbeam-epoch|elsa' -eq 0 [HEAD=0 EXPECT==0]` already holds at HEAD.
   *Fix:* add `GUARD MUTATION: <ref>` (adding any forbidden crate turns it red).

6. **05-04 Task 1, acceptance L95 — B1 (probe error): already-true guard, no GUARD MUTATION.**
   `grep -cE 'mmap|memmap' src/hash/compact.rs -eq 0 [HEAD=0 EXPECT==0]` already holds at HEAD (file absent → 0).
   *Fix:* add `GUARD MUTATION: <ref>` (introducing an mmap turns it red).

7. **05-03 L74 + L165 — factual host-state error (contradicted by live measurement).**
   Plan asserts "jellyfish is ABSENT on this host (Phase 4 verified) → verdict user-scheduled on a host with jellyfish" and the runbook content repeats "absent here → deferred". Live check: **jellyfish 2.3.1 IS present** at `/home/forrest/.local/bin/jellyfish` (`jellyfish --version` → 2.3.1); RESEARCH §19 also records it present. The Phase-4 "absent" state is stale (user installed it post-UAT and ran the CRR comparison on this host).
   *Fix:* correct `measurement_grounding` + runbook content to "jellyfish 2.3.1 present on this host". The verdict stays **user-scheduled per D-04 because the user stopped the prior jellyfish leg** — not because jellyfish is absent. (Numeric/Factual-Claim-Authority: measurement contradicts plan ⇒ blocker; prescribe the measured value.)

> Issues 3–6 are annotation-level (add `GUARD MUTATION` refs); 1–2 are baseline corrections; 7 is a one-line factual fix. None require redesign. `verify.plan-structure` returns `valid:false` for 05-02/03/04 until these are resolved.

---

## WARNINGs (annotate; non-blocking)

- **W1 (top) — 05-03 Task 2 micro-slice can pass vacuously.** The `<automated>` micro-slice asserts totals (340062/24102) + sha (9c3c20a6…) but does **not** pin compact engagement, and the task mandates no fresh `cargo build --release`. A stale pre-refactor release binary (still "release", so `measure.py`'s guard passes) reproduces the DashMap reference sha ⇒ the "allocated k=31 compact end-to-end proof" passes without compact engaged. *Fix:* build release immediately before measuring AND assert counting-phase peak ≥ ~8 GiB (or log/assert `compact_capacity()==Some(2^30)`) so the gate cannot pass on a DashMap fallback. (Counting peak is recorded, so this is hardening, not a guaranteed goal failure — hence WARNING.)
- **W2 — Cargo.toml fingerprint notation wrong + malformed (01 L132, 02 L118, 03 L173, 04 L98).** `[HEAD=6f66729966994976 EXPECT=unchanged]` matches neither the git blob (`cf2ce5a057550118…`) nor sha256 (`24fd9932353ef342…`); `EXPECT=unchanged`/`EXPECT=exists` are malformed ops (probe `baseline_statuses`). The gate itself (`git diff --name-only Cargo.toml` empty) is a valid regression guard, true at HEAD. *Fix:* correct/drop the fingerprint, use a well-formed op, and add `GUARD MUTATION` for the already-true unchanged guard.
- **W3 — `files_modified` frontmatter omissions.** 05-02 Task 1 edits `pyo3/src/counter.rs` (doc comment) but it is absent from frontmatter `files_modified`; 05-04 Task 2 edits `scripts/bench/measure_rss.py`, also absent. Wave-overlap/commit-scope guards read frontmatter. *Fix:* add both paths.
- **W4 — "TempPolicy" analog name does not exist (05-04 throughout).** The real RAII temp pattern is `TempFileManager` (`src/database/streaming_merge.rs`) + `src/database/temp_lifecycle.rs` (`MERGE_TEMP_PREFIX`, startup sweep). `grep TempPolicy src/` → no match. *Fix:* name the real types in `read_first`/action so grounding resolves (pattern exists; only the name is wrong).
- **W5 — read_first line drift (05-02 facade_grounding).** "increment :355-360" → actual `increment` at **:247** (:355-360 is `get_count`); "CounterTable enum :45-68" → enum at **:37**, `Dense` :40 / `Wide` :42; `get_stats :505` → actual **:500**. Symbol names are exact and `@file` context covers them, so recoverable. *Fix:* correct the line refs (other anchors — new :162-166, increment_no_total :279-353 + verbatim message :336, for_each_entry :484, merge :746-831, builder :891, memory test :1479-1565 + 0.4..=0.7 band :1548 — verified accurate).
- **W6 — RESEARCH §18 "Open Questions (planner decisions)" not annotated resolved.** No `(RESOLVED)` suffix / inline markers. All seven are resolved in plan content (load 0.7 + HashFull wording → 02 routing/01 decision 1; doubling deferred → 01; bucketed gated in-phase → 04 decision 3; memory constants deliberate → 02 T3; Relaxed A/B deferred → 01; oracle retention → 02 decision 6; seed fixed + env override, no CLI flag → 01 decision 7). *Fix:* annotate §18 with resolution pointers (documentation hygiene; no unresolved ambiguity enters execution).
- **W7 — 05-03 Task 3 `<automated>` swallows cargo-tree stderr.** `cargo tree -e normal 2>/dev/null | grep -cE …` prints a count without asserting `==0`; a cargo-tree failure yields empty input → `0` → reads as pass. Backstopped by the Cargo.toml-diff gate + the L172 acceptance criterion. *Fix:* don't suppress stderr; assert the count explicitly.
- **W8 — R4 tail-pipe exit masking (all plans, probe WARNING).** `cargo test … 2>&1 | tail -N` reports `tail`'s status, so a failing test reads clean. *Fix:* `set -o pipefail` or capture-then-filter (`out=$(cmd) && tail <<<"$out"`).
- **W9 — 05-02 #429 comment-echo (probe WARNING).** Negative-grep target "discipline" unquoted in `<action>`. *Fix:* quote the literal / rephrase by concept.

## INFO

- 05-04 temp-disk "~27 GiB" is 27.2 GB decimal = **25.4 GiB**; the precheck overestimates (safe direction; host has 1.5 TB free).
- 05-03 baseline "dev 601 / release 600" vs RESEARCH "598": working-tree untracked parallel-session tests inflate the cargo-discovered count; the plan explicitly anticipates drift ("update recorded baseline deliberately"). Record the committed-tree baseline.
- Phase gates (full workspace suite, clippy, wheel, 4M slice) exceed 60 s but are annotated "phase gate / generous timeout"; each task's quick `<automated>` verify is fast. Nyquist 8b satisfied via annotation.
- A1′ B/distinct computes 17.04 (plan 17.06) — rounding, immaterial.

---

## Coverage summary (passes)

- **Structure/frontmatter:** all 4 plans carry phase/plan/type/wave/depends_on/files_modified/autonomous/requirements/estimate/must_haves; every task has files/action/verify(`<automated>`+`<fails_when>`)/acceptance_criteria/done (+reversibility). `type="tracer"` (01 T1) accepted by the probe. Estimates 50k/38k/42k/30k all < 100k budget (`estimate-check`, ratio ≤0.5, over_budget=false).
- **Decision coverage D-01..D-05:** D-01 compact lock-free core (01) + facade (02); D-02 Dense-only, Wide untouched (01/02/03/04, k=64 alignment test); D-03 measure-first gate, window-spill deferred (03 measures → 04 gated, satisfied-without-change path); D-04 CRR verdict user-scheduled, never auto-launched, yeast methodology_validation (01/02/03 runbook/04); D-05 pure-Rust/zero-new-dep/no-unsafe/no-FFI gates + Cargo.toml-unchanged (all). A1′ within D-01 discretion.
- **Requirement coverage:** BENCH-02 primary (01 core→02 wiring→03 measurement+runbook→04 bucketed); guards BENCH-01/03/04 (03), DENSE-01/02/03 (01/02/03/04), FOUND-01/03 (03 wheel/suite; 01/02/03/04 byte-identity). Union of frontmatter `requirements` covers the ROADMAP Phase-5 list.
- **Wave dependencies:** 1→2→3→4 linear, acyclic, wave=max(deps)+1; 04 gated on 03's `report-rss-compact.md` measurement. Consistent.
- **Nyquist 05-V1..V10:** V1→02T2, V2→02T1/03T1/04, V3/V4/V5→01T2 (creates `hash::compact::tests::{reconstruct,overflow,empty_marker}` exactly), V6→03T1, V7→02T3, V8→03T2 (creates sampler), V9→03T3 MANUAL/user-scheduled, V10→03T3. Every MISSING/W0 reference is created by the task that verifies it (tracer pattern). Every task has `<automated>`; no 3-consecutive gap.
- **Verify-command grounding:** all test targets exist or are plan-created (`compact_table_tests`, `hash::compact`, `hash::table`, `dense_differential_tests` [6 tests], `dense_memory_tests` [3], `parallel_count_tests` [5], `golden_sha256_tests` [5]); script anchors verified (`measure.py` `_check_release_binary`:35/`TIME_FORMAT`:31, `cold_cache.py` `evict`:26/`--self-test`:123, `compare_jellyfish.py` `verdict_status`:122, `run_bench.py --synthetic/--repeats/--threads`, PROTOCOL §5:200-217); micro-slice sha `9c3c20a6…` + 482082 B + totals 340062/24102 confirmed; CRR part_001 present (2.78 GB). No command references a path no plan creates.
- **Threat model:** all 4 plans carry STRIDE registers incl. **T-05-SC supply chain** (zero-new-dep mitigation); T-05-01..09 distributed.
- **Parallel-session exclusion:** `.gitignore`, `docs/`, `src/cli/args.rs`, `src/cli/commands/mod.rs`, `src/lib.rs`, `src/main.rs`, `.planning/config.json`, `.planning/state.json`, new commands (histogram/profile/smudgeplot…) are modified/untracked in the working tree but appear in **no** plan's `files_modified` or task `<files>`. `src/hash/mod.rs` (01) and `pyo3/src/counter.rs` (02) are not parallel-session files. Clean.
- **HERMES.md:** absent at repo root → dimension skipped.

## Evidence appendix

- `gsd_run query verify.plan-structure`: 05-01 `valid:true` (2 malformed notations); 05-02 `valid:false` (R1 + B1×2); 05-03 `valid:false` (B1×1); 05-04 `valid:false` (B1×1). R4 tail-pipe WARNING on all. Full JSON: `cache/scratch/plancheck05/struct-0{1..4}.json`.
- Measured HEAD baselines: `grep -c 'fn '` differential=**16**, parallel=**9**; `#[test]` differential=6, parallel=5, golden=5, memory=3; memory `DashMap`=0, `capacity`=0, 3-names=3; `pub mod compact`=0; table `CompactTable`/`new_dashmap_oracle`/`compact_capacity`=0; compact.rs/compact_table_tests/measure_rss/make_crr_slice/CRR_VERDICT/report-rss-compact all absent.
- Cargo.toml: git blob `cf2ce5a0575501180c17755bda8422587ae35b8f`, sha256 `24fd9932353ef342…` (plan fingerprint `6f66729966994976` matches neither).
- jellyfish: `/home/forrest/.local/bin/jellyfish` → `jellyfish 2.3.1` (present).
- Independent A1/A1′ probe output: `cache/scratch/plancheck05/a1_adjudicate.py` (results tabulated above).

---

# RE-CHECK — ITERATION 2 (after planner revision iteration 1)

**Verdict: CHECK FAIL** — 1 blocker remains: the 05-03 Task 3 cargo-tree gate's baseline is factually wrong and the gate is unsatisfiable under D-05. Blockers #1–#4, #6, #7 genuinely resolved; all 9 warnings addressed; no regression in previously-passing dimensions; A1′ re-affirmed sound. The revision introduced no new defect — the remaining blocker was latent in iteration 1 (its "already holds at HEAD (0 == 0)" premise was itself a measurement artifact) and is exposed by live measurement with the now-correct capture-first command.

- Repo: `/home/forrest/Github/rustkmer` · branch `dev` · HEAD `05d7ce2` (unchanged) · date 2026-12-22
- Method: focused re-check — re-ran `gsd-tools.cjs query verify.plan-structure` on all 4 plans (**valid:true, errors:[], warnings:[]** each; JSON: `cache/scratch/plancheck05-iter2/struct-0{1..4}.json`), read the actual acceptance/grounding lines, live read-only re-measurement of every revised gate baseline. No source/plan modified by this check, no builds/tests run, no commits.

## Per-blocker resolution (iteration-1 numbering)

| # | Issue | Status | Evidence (live-measured at HEAD) |
|---|-------|--------|----------------------------------|
| 1 | 02-T2 fn-count gate | **RESOLVED** | 02 L151 now `grep -c '#\[test\]' tests/dense_differential_tests.rs -ge 12 [HEAD=6 EXPECT>=12]`; measured `#[test]`=6 (fn-lines=16 acknowledged in the annotation). 6≥12 false at HEAD → non-vacuous; notation matches. |
| 2 | 03-T1 fn-count gate | **RESOLVED** | 03 L112 now `grep -c '#\[test\]' tests/parallel_count_tests.rs -ge 10 [HEAD=5 EXPECT>=10]`; measured `#[test]`=5 (fn-lines=9 acknowledged). Non-vacuous; notation matches. |
| 3 | 02-T3 DashMap==0 no annotation | **RESOLVED** | 02 L174 `[HEAD=0 EXPECT==0 GUARD MUTATION: reintroducing a DashMap reference … turns the count >=1]`; measured DashMap=0; `planner-discipline-allow` comment present. |
| 4 | 02-T3 `-eq 3` line-count trap | **RESOLVED** | 02 L176–178: three per-name `-ge 1` gates, each `[HEAD=1 EXPECT>=1 GUARD MUTATION: deleting or renaming this test drops the count to 0]`; measured 1/1/1. No `-eq 3` anywhere in the four plans. |
| 5 | 03-T3 cargo-tree==0 no annotation | **NOT RESOLVED — see blocker below** | GUARD MUTATION annotation added (03 L174) and W7 capture-first form correct, BUT live count=1 at HEAD, not 0. |
| 6 | 04-T1 mmap==0 no annotation / absent-file baseline | **RESOLVED** | 04 L96 `[HEAD=error:2 EXPECT==0 GUARD MUTATION: introducing an mmap/memmap reference … turns the count >=1]`; measured: compact.rs absent → grep exits 2. Correct absent-file baseline. |
| 7 | 03 jellyfish "absent" factual error | **RESOLVED** | 03 L74 (measurement_grounding) + L167 (runbook) both state "jellyfish 2.3.1 IS PRESENT … user-scheduled because the user STOPPED the prior jellyfish leg, NOT because jellyfish is absent". Live: `/home/forrest/.local/bin/jellyfish --version` → 2.3.1. |

## BLOCKER (1) — 05-03 Task 3 cargo-tree gate: wrong baseline, unsatisfiable under D-05

```yaml
issue:
  plan: "05-03"
  task: 3
  dimension: verify_command_format_sanity / numeric_factual_claim_authority
  severity: blocker
  required_property: "Every acceptance gate's HEAD baseline equals the live-measured value at HEAD, and every acceptance criterion is satisfiable by the plan's own actions without violating locked constraints."
  description: >
    03 L174 asserts `cargo tree -e normal | grep -cE 'flurry|scc|papaya|atomig|crossbeam-epoch|elsa'`
    -eq 0 [HEAD=0 EXPECT==0]. Live measurement at HEAD 05d7ce2 prints **1**:
    `crossbeam-epoch v0.9.21` is a PRE-EXISTING transitive dependency
    (rustkmer -> rayon 1.8 [Cargo.toml:56, committed] -> rayon-core 1.13.0 ->
    crossbeam-deque 0.8.8 -> crossbeam-epoch 0.9.21; pinned in Cargo.lock;
    Cargo.toml/Cargo.lock clean vs HEAD; cargo tree exits 0). The exact automated
    command (L170 capture-first `tree=$(cargo tree -e normal) && ! printf … | grep -E …`)
    exits **1 on the untouched tree**. The plan forbids Cargo.toml edits (D-05 +
    its own unchanged gate), so the executor cannot turn this gate green.
    Iteration-1's B1 premise "already holds at HEAD (0 == 0)" was a measurement
    artifact (cargo-tree failure with swallowed stderr reads as 0 — the W7 mode);
    the annotation fix alone does not resolve it.
  fix_hint: >
    NON-BINDING — any mechanism reaching the property: re-baseline to the measured
    value ([HEAD=1 EXPECT==1] with GUARD MUTATION "adding any NEW forbidden crate
    raises the count >=2"), or exclude the pre-existing rayon-transitive
    crossbeam-epoch from the alternation (flurry/scc/papaya/atomig/elsa measured
    absent), or diff the tree against a recorded HEAD snapshot. Do NOT remove
    crossbeam-epoch/rayon — that violates D-05 and the Cargo.toml-unchanged gate.
```

## Warnings W1–W9 — all addressed (verified, not self-report)

- **W1 ✓** 03-T2: fresh `cargo build --release` mandate (action L134) + counting-peak >= 8 GiB compact-engagement assertion in action (L135), acceptance (L146–147), fails_when (L140), and automated (L139 `cargo build --release && … --micro-slice`); the `--micro-slice` mode itself carries the assertion (L130). A stale/DashMap-fallback binary cannot pass.
- **W2 ✓** malformed fingerprint dropped; all four Cargo.toml gates now `git diff --name-only Cargo.toml` empty `[HEAD=0 EXPECT==0 GUARD MUTATION: any edit …]` (01 L132 / 02 L119 / 03 L175 / 04 L99); live diff = 0 lines. Well-formed op + annotation.
- **W3 ✓** 02 frontmatter `files_modified` includes `pyo3/src/counter.rs`; 04 includes `scripts/bench/measure_rss.py`.
- **W4 ✓** 04 names the real types: `TempFileManager` (streaming_merge.rs:125, Drop :197) + `temp_lifecycle.rs` (MERGE_TEMP_PREFIX :52, :39–113) — anchors live-verified; "TempPolicy" explicitly labeled a RESEARCH misnomer (04 L78).
- **W5 ✓** 02 facade_grounding corrected: enum :37 / Dense :40 / Wide :42 / increment :247 / get_count :355 / pyo3 get_stats :500 — all live-verified against source.
- **W6 ✓** RESEARCH §18 heading now "ALL RESOLVED (annotated 2026-12-22, plan revision iteration 1)" with 7 inline RESOLVED markers + plan pointers (L601–609).
- **W7 ✓** 03-T3 automated captures the tree first (`tree=$(cargo tree -e normal) && ! printf … | grep -E …`), no stderr suppression, explicit absence assertion; acceptance note requires a cargo-tree failure to FAIL the gate. (This correct form is what exposed the true baseline of 1.)
- **W8 ✓** 12/12 `<automated>` blocks across the four plans begin `set -o pipefail` (grep-verified: 0 without).
- **W9 ✓** discipline literals handled: 02-T3 action rephrased by concept ("sharded-map type name"); `planner-discipline-allow` comments on gated literals (01 unsafe / 02 DashMap / 04 mmap); probe warnings:[] on all plans.

## No regression in previously-passing dimensions

- Structure/frontmatter: `verify.plan-structure` re-run independently → valid:true ×4, errors:[], warnings:[], baseline_findings:[]; task counts 2/3/3/2; GUARD MUTATION counts 01×1 / 02×5 / 03×2 / 04×2 (as reported).
- D-01..D-05 coverage intact (CONTEXT unchanged; A1′ within the D-01 discretion clause, CONTEXT L38). Requirement coverage: ROADMAP L164 = BENCH-02 primary + BENCH-01/03/04 guards — exactly the frontmatter union (+ DENSE/FOUND guards).
- Waves 1→2→3→4 acyclic, wave=max(deps)+1; 04 precondition-gated on 03's report-rss-compact.md with satisfied-without-change path (04 L44/L74/L81).
- Nyquist V1..V10 mapping unchanged; Wave-0 created by the verifying tasks (01-T2 exact names reconstruct/overflow/empty_marker; 03-T2 sampler); every task has `<automated>`; no 3-consecutive gap.
- Verify-command grounding: remaining revised baselines live-confirmed (02 L150 oracle/compact_capacity count=0; all plan-created files absent at HEAD → HEAD=absent/error:N notations correct); micro-slice reference re-verified (sha 9c3c20a6…, 482082 B, totals 340062/24102); count.rs:318 marker + compare_jellyfish.py verdict_status :120–129 present.
- Threat model T-05-SC in all four plans; parallel-session files in no plan's files_modified/task files; all plan-modified paths clean in the working tree (no commit-scope contamination).
- A1′ design content unchanged (objective/design_correction_evidence/locked_constraints + RESEARCH L13 SUPERSEDED banner consistent) → re-affirmed SOUND, within D-01; no re-probe needed.

## Residual INFO (non-blocking)

- Absent-file count-gate notation style is inconsistent (HEAD=0 at 01 L167 / 04 L95,L122 vs HEAD=error:2 at 04 L96 vs HEAD=absent elsewhere). Probe accepts all; gates are substantively non-vacuous. Cosmetic only.
- 03 measurement_grounding calls the count.rs:318 marker `log::info`; the source is `eprintln!`. Marker text/line/stderr behavior are correct — the sampler design is unaffected. Pre-existing descriptive nit.
- 04-T2's automated micro-slice re-check has no fresh-build mandate of its own, but the `--micro-slice` mode's internal >=8 GiB engagement assertion excludes a pre-refactor DashMap binary, and the bucketed-write proof is the 4M acceptance run backstopped by fails_when ("bucketed write peak not lower than keys-only"). Not a W1-class vacuity hole.

## Recommendation

1 blocker requires revision (05-03 Task 3 cargo-tree gate baseline/satisfiability). All other iteration-1 findings confirmed closed. Returning to planner with the single feedback item; after that fix, the plans are ready for execution.

---

## ORCHESTRATOR VERIFICATION — ITERATION 2 REVISION → CHECK PASS (2026-12-22)

Planner revision iteration 2 applied the checker's recommended fix verbatim (single point, 3 pinpoint edits to 05-03; A1′ + all other content untouched). Orchestrator independently verified with real commands at HEAD 05d7ce2 on the untouched tree (not self-report):

- Full forbidden alternation `cargo tree -e normal | grep -cE 'flurry|scc|papaya|atomig|crossbeam-epoch|elsa'` = **1** (sole match `crossbeam-epoch v0.9.21`; provenance `crossbeam-epoch <- crossbeam-deque <- rayon-core <- rayon <- rustkmer`, Cargo.lock-pinned) — reproduces the blocker.
- Reduced alternation (crossbeam-epoch removed) `grep -cE 'flurry|scc|papaya|atomig|elsa'` = **0** (flurry/scc/papaya/atomig/elsa all absent).
- Capture-first gate `tree=$(cargo tree -e normal) && ! printf '%s\n' "$tree" | grep -E 'flurry|scc|papaya|atomig|elsa'` → **GATE_EXIT=0** on the untouched tree; cargo tree itself exit 0, stderr empty (no W7 swallowed-stderr artifact).
- 05-03 L170 `<automated>` + L174 acceptance updated consistently: `-eq 0 [HEAD=0 EXPECT==0 @05d7ce2 GUARD MUTATION: adding any of flurry/scc/papaya/atomig/elsa to Cargo.toml raises the count >=1]` + factual note that crossbeam-epoch is rayon's pre-existing epoch-GC transitive (deliberately NOT forbidden).
- `verify.plan-structure 05-03-PLAN.md` → **valid:true, errors:[], warnings:[]**.
- count.rs:318 confirmed `eprintln!("Counting completed successfully!")`; 05-03 L69 grounding corrected `log::info` → `eprintln!` (residual INFO closed).
- `git diff --name-only Cargo.toml Cargo.lock` empty — D-05 preserved; crossbeam-epoch/rayon NOT removed.

All iteration-2 confirmed-passing dimensions remain intact (6/7 blockers closed + 9 warnings addressed + no regression in structure/D-01..D-05/requirements/waves/nyquist/grounding/threat-model/parallel-session-exclusion + A1′ SOUND within D-01). The sole residual blocker is resolved exactly per the checker's fix_hint and live-verified.

**VERDICT: CHECK PASS.** Four plans (05-01..05-04, waves 1→4, 04 measurement-gated) are ready for execution. Revision loop closed at iteration 2 of max 3.
