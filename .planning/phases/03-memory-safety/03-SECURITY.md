---
phase: "03"
slug: "memory-safety"
status: verified
# threats_open = count of OPEN threats at or above workflow.security_block_on severity (the blocking gate)
threats_open: 0
asvs_level: 1
created: "2026-12-20"
---

# Phase 03 — Security

> Per-phase security contract: threat register, accepted risks, and audit trail.
> Register authored at plan time (all 16 plans carry a threat_model block); verified against implementation at HEAD `ffc61a0` (branch `dev`) by gsd-security-auditor, ASVS L1, block_on=high. Orchestrator independently spot-checked all critical-severity mitigations.

---

## Trust Boundaries

| Boundary | Description | Data Crossing |
|----------|-------------|---------------|
| `.rkdb` file on disk → header/estimator | Untrusted/corrupt path; `DatabaseHeader::read_from` validates magic + version before any field is trusted; estimator reads 42 bytes only | k-mer counts / header fields (non-sensitive) |
| CLI `--max-memory` / Python `max_memory` string → MergeConfig | `parse_memory_size` validates before estimator comparison; PyO3 boundary rejects malformed input with PyValueError | user budget string |
| Python caller → PyDatabase.merge kwargs | `merge_mode` ∈ {auto, memory, streaming} validated at binding; paths existence-checked | merge config / paths (trusted local input) |
| `std::env::temp_dir()` → merge temp subdir | Process-unique `rustkmer-merge-<rand8>` naming, `O_CREAT\|O_EXCL`, 0600 perms; startup TTL sweep | intermediate shard records |
| k-mer encoding u128 → stored u64 key (Dense) | `debug_assert!` narrowing guard in Dense arm; encoder k≤32 invariant; zero-extension on write back to u128 | encoded k-mer integers |
| shard / chunk file → batch decoder | Bare 20-byte records; persistent per-file buffer carries partial tail; fail-closed on mid-record EOF (streaming route) | on-disk records (untrusted if damaged) |
| budget selection → route selection | One `resolve_merge_route` shared by both entry points; output byte-identical across routes | routing decision |
| merged iterator → destination `.rkdb` | Atomic temp+rename writer; mid-merge failure leaves destination untouched/absent | merged output bytes |

---

## Threat Register

| Threat ID | Category | Component | Severity | Disposition | Mitigation | Status |
|-----------|----------|-----------|----------|-------------|------------|--------|
| T-03-01 | Tampering | estimator header read | medium | mitigate | `DatabaseHeader::read_from` magic+version (format.rs:250-263); header-only estimate :908-938 | closed |
| T-03-02 | DoS | estimator OOM vector | high | mitigate | header-only 42 B read; no `from_file_path` in resolve_merge_route (format.rs:1211-1216); merge_routing_tests | closed |
| T-03-03 | Info Disclosure | reject-path error message | low | accept | Err byte counts non-sensitive local CLI data (see Accepted Risks) | closed |
| T-03-04 | Tampering | temp-file symlink TOCTOU | medium | mitigate | `tempfile::Builder.rand_bytes(8).tempdir_in` O_CREAT\|O_EXCL (temp_lifecycle.rs:110-122) | closed |
| T-03-05 | DoS | orphaned shards disk exhaustion | high | mitigate | process-unique subdir + 7-day TTL startup sweep (temp_lifecycle.rs:94/:145-291); orphan_subdir_swept_on_next_start | closed |
| T-03-06 | Tampering | cross-process merge collision | medium | mitigate | rand_bytes(8) = 2^64 namespace (temp_lifecycle.rs:58/:114); two_concurrent_merges_do_not_collide | closed |
| T-03-07 | Tampering | sweep removes non-rustkmer dir | low | accept | rustkmer-specific prefix + 7-day TTL (see Accepted Risks) | closed |
| T-03-08 | EoP | temp file permissions | low | mitigate | tempfile default 0600 (temp_lifecycle.rs:112-115, format.rs:1502-1504); Probe I3 confirmed | closed |
| T-03-09 | Tampering | u128→u64 narrowing truncation | medium | mitigate | `debug_assert!` in Dense narrow_to_dense (table.rs:224-230); encoder k≤32 (encoding.rs:14/:50-52) | closed |
| T-03-10 | Tampering | on-disk format drift (DENSE-02) | high | mitigate | zero-extension write (table.rs:342-344); 12 golden sha256 baselines (golden_sha256_tests.rs) | closed |
| T-03-11 | Repudiation | canonicalization under u64 (DENSE-03) | high | mitigate | decoded-level differential D-13 matrix + proptest (dense_differential_tests.rs:31/:103-108) | closed |
| T-03-12 | Info Disclosure | stale k-mer data exposure | low | accept | KmerKey swap no retention change (see Accepted Risks) | closed |
| T-03-13 | Tampering | composition regression 03-01×03-03 | high | mitigate | end-to-end count→.rkdb→merge→decoded chain (dense_merge_integration_tests.rs:31-35/:282-332) | closed |
| T-03-14 | Tampering | wave-2 gate regression | high | mitigate | cargo test 598/0/3 + parallel_count + golden_sha256 gates green | closed |
| T-03-15 | Tampering | invalid merge_mode string | medium | mitigate | VALID_MERGE_MODES reject → PyValueError "merge_mode" (pyo3/src/database.rs:1404-1410) | closed |
| T-03-16 | Tampering | malformed max_memory string | low | mitigate | parse_memory_size → PyValueError "max_memory" (pyo3/src/database.rs:1414-1424) | closed |
| T-03-17 | DoS | unbounded Python in-memory merge | high | mitigate | bounded merge_databases_to_path dispatch (pyo3/src/database.rs:1458); D-02 reject + auto hard-route | closed |
| T-03-18 | Spoofing | path traversal via databases list | low | accept | local tool trusted paths; path-exists check present (see Accepted Risks) | closed |
| T-03-20 | Tampering | CounterTable::Dense narrowing | high | mitigate | guard moved into Dense arm (table.rs:224-230 called :263/:325/:649); should_panic test :1207-1208 | closed |
| T-03-21 | Tampering | stored_key_bytes/uses_dense_storage drift | medium | mitigate | read live variant not kmer_length (table.rs:188-192/:199-200); dense_memory_tests ratio | closed |
| T-03-22 | Info Disclosure | — | — | no-op | no new boundary; key-width change only | closed |
| T-03-23 | DoS | increment atomicity | medium | mitigate | bump_entry! macro one chain per arm (table.rs:69-83/:260/:277/:646/:664); overflow msg unchanged | closed |
| T-03-24 | Tampering | KmerEntry::read_from heuristic | critical | mitigate | plain u32::from_le_bytes (format.rs:386), inverse of write_to :344-347; no BigEndian heuristic; merge_route_parity_tests:98-101 | closed |
| T-03-25 | Repudiation | route-dependent output | high | mitigate | designated counts + route-execution probe (merge_route_parity_tests.rs:98-101/:348-355/:404-434) | closed |
| T-03-26 | DoS | StreamingMergeIterator refill | medium | mitigate | pending_error + Some(Err), heap cleared (streaming_merge.rs:502-537) | closed |
| T-03-27 | Tampering | merge_sorted_chunks first-entry read | medium | mitigate | match→Err naming chunk path (streaming_merge.rs:354-367); truncation check :338-346 | closed |
| T-03-28 | Tampering | get_all_counts dense widening | high | mitigate | hand-built reference + k32 high-bytes-zero tests (golden_sha256_tests.rs); widening table.rs:342-344 | closed |
| T-03-29 | Repudiation | golden_sha256 false docstring | medium | mitigate | false "differential" claim removed (golden_sha256_tests.rs:13-29) | closed |
| T-03-30 | Tampering | golden_manifest regeneration | medium | accept | manifest NOT regenerated; D-10 forbids re-capture (see Accepted Risks) | closed |
| T-03-31 | DoS | merge route materialization | critical | mitigate | all three sites header-only (format.rs:1396-1399/:1725-1728, prefix_cache_merge.rs:119/:126); chunked sort | closed |
| T-03-32 | Tampering | crafted total_kmers | medium | mitigate | saturating fold (format.rs:1216), saturating_mul :976; live-structure constants :49-60 | closed |
| T-03-33 | EoP | prefix-cache floor exceeds budget | medium | mitigate | PREFIX_CACHE_MIN_BUFFER_MB=1 (format.rs:36/:1753); log::info naming both values :1738-1743 | closed |
| T-03-34 | Tampering | fixed-basename intermediate | medium | mitigate | intermediate in process-unique RAII subdir (format.rs:1790-1791); Drop reclaims | closed |
| T-03-35 | DoS | merge_databases(&[]) panic | low | mitigate | empty-input guard hoisted to merge_prologue (format.rs:1168-1172), both entry points :1033/:1120 | closed |
| T-03-37 | Tampering | streaming placeholder header | critical | mitigate | field-for-field == from_kmer_pairs incl file_size:0 (format.rs:1420-1431/:669-680); byte-agreement test + golden | closed |
| T-03-38 | DoS | streaming merge peak | critical | mitigate | entry-by-entry no collection (format.rs:1519-1524); streaming_merge_peak_memory_is_bounded_by_chunk_not_dataset | closed |
| T-03-39 | Repudiation | resolve_merge_route divergence | high | mitigate | one resolve_merge_route (format.rs:1197) called by both :1035/:1122; byte-agreement test | closed |
| T-03-40 | Tampering | output_path write | medium | mitigate | WR-02 atomic supersedes File::create; flush+seek+re-header+sync_all (format.rs:1526/:1533-1540); Err propagates :1521 | closed |
| T-03-41 | Info Disclosure | — | — | no-op | no new boundary; output permissions unchanged | closed |
| T-03-42 | Tampering | merge_prefix_buckets error handling | critical | mitigate | error_count>0 → Err naming failed count + preserved paths (prefix_cache_merge.rs:593-626); ? before concatenate :212/:216 | closed |
| T-03-43 | Repudiation | failed-bucket recovery path | high | mitigate | should_remove_shards false for Err (prefix_cache_merge.rs:44-46/:500); preservation log :504-514; truth-table test :1405-1418 | closed |
| T-03-44 | Tampering | concatenate integrity comparison | high | mitigate | writer-fed AtomicU64 :86/:485-490 + Mutex<BTreeSet> :93/:447-455; two cross-phase checks :1132-1147; tautology deleted :1097-1102 | closed |
| T-03-45 | DoS | concatenate read_to_end | high | mitigate | fixed RECORD_SIZE*100_000 block copy (prefix_cache_merge.rs:1020/:1046-1061); data_size from bytes written :1051 | closed |
| T-03-46 | Tampering | extended sweep file branch | medium | mitigate | TTL gate spares fresh files (temp_lifecycle.rs:213-217); symlink refusal entry.file_type() :188-199/:240-251 | closed |
| T-03-47 | DoS | loose sort chunk leak | medium | mitigate | stale rustkmer_sort_*.chunk reclamation (temp_lifecycle.rs:181-231/:69); logged :284-290 | closed |
| T-03-48 | Tampering | read_batch_from_file_sync batch tail | critical | mitigate | persistent per-file buffer no clear (prefix_cache_merge.rs:919-983); whole-record drain :961-969; both call sites :820/:860; CR-01 gates | closed |
| T-03-49 | Repudiation | merge exit status on corrupt stream | high | mitigate | mid-record EOF → Err fail-closed (prefix_cache_merge.rs:974-980); non-Interrupted errors propagate :949-955; batch_reader_rejects_shard_truncated_at_eof. Scope = streaming decoder; hashmap residual = WR-07 (unregistered, non-blocking) | closed |
| T-03-50 | Tampering | per-bucket streaming count folds | medium | mitigate | saturating_add at all folds (prefix_cache_merge.rs:711/:844/:867/:881, format.rs:1625, streaming_merge.rs:547); saturation tests | closed |
| T-03-51 | Tampering | mixed-canonical shard writes | critical | mitigate | canonicalize ONCE → stored for bucket+write (prefix_cache_merge.rs:298-304/:317); canonical_kmer_u128 infallible; CR-02 gate + raw control | closed |
| T-03-52 | Tampering | split_files_by_prefix prefix guard | medium | mitigate | always-true guard removed, invariant documented (prefix_cache_merge.rs:306-316/:985-988/:106); explicit-error requirement recorded | closed |
| T-03-53 | Tampering | per-bucket hashmap count fold | medium | mitigate | saturating_add hashmap fold (prefix_cache_merge.rs:711); hashmap_per_bucket_count_saturates_like_the_other_routes | closed |
| T-03-54 | Repudiation | failed-bucket preservation promise | high | mitigate | preserve_on_failure=true on Err (prefix_cache_merge.rs:618); Drop keep :1327-1347; failed_bucket_shards_survive_drop | closed |
| T-03-55 | Tampering | recovery data destroyed by Drop | high | mitigate | Drop consults keep_intermediate\|\|preserve_on_failure (prefix_cache_merge.rs:1327/:1333-1334); delete only when neither :1350-1364 | closed |
| T-03-56 | DoS | accumulated preserved shards | medium | mitigate | keep() mechanism bounded by startup TTL sweep (temp_lifecycle.rs:94/:145, format.rs:1180); sweep is panic=abort backstop | closed |
| T-03-57 | Tampering | flat fixed-name temp fallback | medium | mitigate | None arm fail-closed Err (format.rs:1792-1796); unreachable!() rejected under panic=abort (Cargo.toml:119) | closed |
| T-03-58 | Tampering | streaming route input admission | high | mitigate | one validate_headers_strict shared (format.rs:758-809); memory :741, streaming :1400 before sort :1403-1409; cross-route parity gate | closed |
| T-03-59 | Tampering | streaming output destination | high | mitigate | write_streaming_output_atomic (format.rs:1491-1553); temp in dest dir :1502-1511, persist after write+sync :1540-1551; atomic-writer gates | closed |
| T-03-60 | Repudiation | failed merge destination state | medium | mitigate | failure leaves destination untouched/absent (format.rs:1433-1439/:1470-1476); no fabricated empty-DB; same gates as T-03-59 | closed |
| T-03-61 | Tampering | iterator post-error continuation | medium | mitigate | sticky terminated + state clear + pending_error (streaming_merge.rs:418/:467-472/:520-528); iterator_emits_no_records_after_a_read_error | closed |
| T-03-62 | DoS | RSS gate flake under parallelism | low | mitigate | binary-wide SERIAL mutex all 6 tests (merge_bounded_memory_tests.rs:90/:313/:427/:489/:563/:590/:635); 26 passed default parallelism | closed |
| T-03-63 | Repudiation | false sweep-coverage doc claim | low | mitigate | docs label MERGE_CHUNK_PREFIX forward-looking (temp_lifecycle.rs:27-32/:71-83); selection+symlink-refusal test :311-373 | closed |
| T-03-SC (03-01) | Tampering | cargo installs | n/a | no-change | no Cargo.toml change | closed |
| T-03-SC (03-02) | Tampering | tempfile promoted dev→dep | high | mitigate | tempfile="3.12" [dependencies] (Cargo.toml:97); legitimacy OK 03-RESEARCH.md:100-106; lock resolves 3.27.0 (^3.12-compatible) | closed |
| T-03-SC (03-03) | Tampering | cargo installs | n/a | no-change | KmerKey pure Rust; no dep change | closed |
| T-03-SC (03-04) | Tampering | cargo installs | n/a | no-change | no Cargo.toml change | closed |
| T-03-SC (03-05) | Tampering | cargo installs | n/a | no-change | pyo3 depends on rustkmer by path | closed |
| T-03-SC (03-06) | Tampering | cargo installs | high | no-new-dep | dashmap already direct dep (Cargo.toml:61); legitimacy OK 03-RESEARCH.md:75 | closed |
| T-03-SC (03-07) | Tampering | cargo installs | high | no-new-dep | no new deps; tempfile present (Cargo.toml:97) | closed |
| T-03-SC (03-08) | Tampering | cargo installs | high | no-new-dep | no new deps | closed |
| T-03-SC (03-09) | Tampering | cargo installs | high | no-new-dep | MergeStrategy reused (merge_config.rs:62-71); no new deps | closed |
| T-03-SC (03-10) | Tampering | cargo installs | high | no-new-dep | MergeStrategy/MergeConfig pre-existing (merge_config.rs:8/:62) | closed |
| T-03-SC (03-11) | Tampering | cargo installs | high | no-new-dep | TTL via existing sweep_stale_merge_dirs param; no time-manipulation crate | closed |
| T-03-SC (03-12) | Tampering | cargo installs | high | no-new-dep | existing per-file buffer + std I/O | closed |
| T-03-SC (03-13) | Tampering | cargo installs | high | no-new-dep | reuses canonical_kmer_u128 (canonical.rs:72) | closed |
| T-03-SC (03-14) | Tampering | cargo installs | high | no-new-dep | no new deps | closed |
| T-03-SC (03-15) | Tampering | cargo installs | high | no-new-dep | tempfile regular dep (Cargo.toml:97) | closed |
| T-03-SC (03-16) | Tampering | cargo installs | high | no-new-dep | std Mutex + std I/O; dev-deps pre-existing (Cargo.toml:99-114) | closed |

*Status: open · closed · open — below high threshold (non-blocking)*
*Severity: critical > high > medium > low — only open threats at or above workflow.security_block_on (high) count toward threats_open*
*Disposition: mitigate (implementation required) · accept (documented risk) · transfer (third-party) · no-op (no new boundary) · no-change/no-new-dep (supply chain)*
*Register: 61 numbered threats (T-03-01..T-03-63; T-03-19/T-03-36 never registered) + 16 per-plan T-03-SC rows = 77 rows, all closed.*

---

## Accepted Risks Log

| Risk ID | Threat Ref | Rationale | Accepted By | Date |
|---------|------------|-----------|-------------|------|
| AR-03-01 | T-03-03 | Reject-path Err includes byte counts (estimate/budget) — non-sensitive local-CLI data, user-supplied budget; matches existing anyhow verbosity. ASVS L1 acceptable. | Phase 03 plan-time (03-01-PLAN) | 2026-12-20 |
| AR-03-02 | T-03-07 | Sweep targets only the rustkmer-specific `rustkmer-merge-` prefix; 7-day TTL protects in-flight merges. Another tool using the exact prefix is out of scope. ASVS L1 acceptable. | Phase 03 plan-time (03-02-PLAN) | 2026-12-20 |
| AR-03-03 | T-03-12 | KmerKey width swap changes no retention semantics — same DashMap lifecycle; u64 path uses less RAM but leaves no stale data (overwrite semantics unchanged). | Phase 03 plan-time (03-03-PLAN) | 2026-12-20 |
| AR-03-04 | T-03-18 | Local tool; user-supplied paths are trusted input. Path-exists PyFileNotFoundError check present anyway; reader validates magic+version. ASVS L1 acceptable. | Phase 03 plan-time (03-05-PLAN) | 2026-12-20 |
| AR-03-05 | T-03-30 | Golden manifest NOT regenerated — Phase 1 D-10 forbids re-capturing a golden; a regenerated manifest would erase the only ground truth. `git status --porcelain tests/fixtures/` clean is an acceptance criterion. | Phase 03 plan-time (03-08-PLAN) | 2026-12-20 |

*Accepted risks do not resurface in future audit runs.*

---

## Deferred Unregistered Findings (non-blocking)

Review findings dispositioned `deferred` in 03-REVIEW-DISPOSITION.md (ledger open:0 = no undecided findings). Verified present in code at HEAD; below block_on=high, so they do NOT count toward threats_open and do not block ship. Disposition owned by orchestrator/user.

| Finding | Severity | Site | Nature | Blocking? |
|---------|----------|------|--------|-----------|
| WR-07 | medium (Warning) | prefix_cache_merge.rs:698/:703 | Hashmap per-bucket route fail-OPEN on a 1..19-byte damaged shard tail (`while offset + RECORD_SIZE <= buffer.len()`, no modulo check); streaming route :974-980 is fail-closed. Distinct unregistered surface — T-03-48/T-03-49 are scoped to the streaming batch decoder (03-12-PLAN), present and covering all cited call sites. Requires already-damaged input; loses ≤1 incomplete record/shard, no misalignment amplification; valid-input merges unaffected. Recommended fix: mirror `buffer.len() % RECORD_SIZE != 0 → Err` into the hashmap route + a damaged-shard hashmap gate. | No (< high) |
| IN-06 | low (Info) | prefix_cache_merge.rs:1354-1364 | Drop close-failure log names parent dir (shard_dir() None-fallback :186 after take()). Cosmetic error-path label; pre-existing at base b82a228, not a regression. | No |
| IN-07 | low (Info) | format.rs:1540/:1545 | No parent-directory fsync after atomic rename (file.sync_all + tmp.persist). Durability edge consistent with existing prefix-cache route (format.rs:1815); not a regression; WR-02 process-level failure preservation unaffected. | No |

*No SUMMARY.md `## Threat Flags` sections exist in the phase; the three findings above are the complete unregistered set.*

---

## Security Audit Trail

| Audit Date | Threats Total | Closed | Open | Run By |
|------------|---------------|--------|------|--------|
| 2026-12-20 | 77 | 77 | 0 | gsd-security-auditor (deleg_8855536e) + orchestrator spot-check |

---

## Sign-Off

- [x] All threats have a disposition (mitigate / accept / transfer / no-op / no-change)
- [x] Accepted risks documented in Accepted Risks Log (5 plan-time accepts)
- [x] `threats_open: 0` confirmed (WR-07 medium / IN-06 / IN-07 low are below block_on=high, non-blocking)
- [x] `status: verified` set in frontmatter

**Approval:** verified 2026-12-20

## Security Audit 2026-12-20

| Metric | Count |
|---|---|
| threats_found | 77 |
| closed | 77 |
| open | 0 |
| accepted_risks | 5 |
| unregistered_nonblocking | 3 |
