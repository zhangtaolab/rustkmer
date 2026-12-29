//! Phase 16 hard-gate property and CLI tests:
//! - >=5,000 random DB/query groups against an independent brute-force reference.
//! - Compares key set, count, hamming_distance, effective_mutations, match_type exactly.
//! - Python `Counter` oracle cross-check on 256 random groups in one batch.
//! - Non-canonical cross-strand exclusion (`{TTTTT:8}` queried `AAAAA` m=0 -> empty).
//! - Pattern (`AA{N2}TT`, `A{N2}T{N2}`, `AANNTT`, multi `{N}` groups) vs regex brute force
//!   on sorted and unsorted databases via `prefix-query -f json`.
//! - Fuzzy single/batch JSON metadata and exit codes (`0`/`7`/`4` with `--allow-partial`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rustkmer::database::format::RKDatabase;
use rustkmer::fuzzy::{FuzzyQuery, FuzzyQueryEngine, MatchType};
use serde_json::{json, Value};
use tempfile::TempDir;

const ACGT: &[u8; 4] = b"ACGT";

struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % (n as u64)) as usize
    }
}

fn rc(s: &str) -> String {
    s.bytes()
        .rev()
        .map(|b| match b {
            b'A' => 'T',
            b'T' => 'A',
            b'C' => 'G',
            b'G' => 'C',
            other => other as char,
        })
        .collect()
}

fn canon(s: &str) -> String {
    let r = rc(s);
    if r.as_str() < s {
        r
    } else {
        s.to_string()
    }
}

fn random_dna(rng: &mut SplitMix64, k: usize) -> String {
    (0..k).map(|_| ACGT[rng.below(4)] as char).collect()
}

fn non_n_mismatches(a: &str, b: &str) -> usize {
    a.as_bytes()
        .iter()
        .zip(b.as_bytes().iter())
        .filter(|(x, y)| **y != b'N' && x != y)
        .count()
}

fn all_mismatches(a: &str, b: &str) -> usize {
    a.as_bytes()
        .iter()
        .zip(b.as_bytes().iter())
        .filter(|(x, y)| x != y)
        .count()
}

#[derive(Debug, PartialEq, Eq)]
struct ExpectedHit {
    count: u64,
    eff: usize,
    hd: usize,
    mt: &'static str,
}

/// Independent brute-force reference: scans each DB key directly on allowed strands.
fn brute_fuzzy(
    db_map: &HashMap<String, u32>,
    canonical: bool,
    query_upper: &str,
    m: usize,
) -> HashMap<String, ExpectedHit> {
    let mut out = HashMap::new();
    for (s, &cnt) in db_map {
        let eff_fwd = non_n_mismatches(s, query_upper);
        let (matched, best_eff) = if canonical {
            let eff_rev = non_n_mismatches(&rc(s), query_upper);
            let be = eff_fwd.min(eff_rev);
            (be <= m, be)
        } else {
            (eff_fwd <= m, eff_fwd)
        };
        if matched {
            let hd = all_mismatches(s, query_upper);
            let mt = if s == query_upper && !query_upper.contains('N') {
                "Exact"
            } else if best_eff == 0 || query_upper.contains('N') {
                "Wildcard"
            } else {
                "Substitution"
            };
            out.insert(
                s.clone(),
                ExpectedHit {
                    count: u64::from(cnt),
                    eff: best_eff,
                    hd,
                    mt,
                },
            );
        }
    }
    out
}

fn check_against_reference(
    res: &rustkmer::fuzzy::FuzzyQueryResultData,
    db_map: &HashMap<String, u32>,
    expected: &HashMap<String, ExpectedHit>,
    ctx: &str,
) {
    assert_eq!(
        res.individual_matches.len(),
        expected.len(),
        "match count mismatch at {ctx}"
    );
    assert_eq!(res.total_matches, expected.len(), "total_matches at {ctx}");
    let mut seen = HashSet::new();
    let mut got_map: HashMap<String, ExpectedHit> = HashMap::new();
    for m in &res.individual_matches {
        assert!(
            seen.insert(m.sequence.clone()),
            "duplicate key {} at {}",
            m.sequence,
            ctx
        );
        assert!(
            db_map.contains_key(&m.sequence),
            "non-DB key {} returned at {}",
            m.sequence,
            ctx
        );
        let mt = match m.match_type {
            MatchType::Exact => "Exact",
            MatchType::Wildcard => "Wildcard",
            MatchType::Substitution => "Substitution",
        };
        got_map.insert(
            m.sequence.clone(),
            ExpectedHit {
                count: m.count,
                eff: m.effective_mutations,
                hd: m
                    .hamming_distance
                    .expect("hamming_distance must be Some integer"),
                mt,
            },
        );
    }
    assert_eq!(&got_map, expected, "per-key hit fields mismatch at {ctx}");
    let expected_sum: u64 = expected.values().map(|h| h.count).sum();
    assert_eq!(res.total_count, expected_sum, "total_count sum at {ctx}");
}

#[test]
fn brute_force_oracle_6000_random_groups() {
    let mut rng = SplitMix64(0x1234_5678_9ABC_DEF0);
    let batch_sizes = [1usize, 3, 17, 1000];
    let mut non_vacuous_hit_cases = 0usize;

    for case_idx in 0..6_000usize {
        let k = 3 + rng.below(5); // k in 3..=7
        let canonical = rng.below(2) == 0;
        let sorted = rng.below(2) == 0;
        let target_size = 1 + rng.below(150);

        let mut db_map: HashMap<String, u32> = HashMap::new();
        for _ in 0..target_size {
            let raw = random_dna(&mut rng, k);
            let key = if canonical { canon(&raw) } else { raw };
            let cnt = 1 + rng.below(60) as u32;
            *db_map.entry(key).or_insert(0) += cnt;
        }

        // Random query (often seeded from a DB key so hits are non-vacuous, sometimes rc strand).
        let mut q = if !db_map.is_empty() && rng.below(2) == 0 {
            let keys: Vec<&String> = db_map.keys().collect();
            let mut base = keys[rng.below(keys.len())].clone();
            if canonical && rng.below(2) == 0 {
                base = rc(&base);
            }
            base
        } else {
            random_dna(&mut rng, k)
        };
        let n_wild = rng.below(4).min(k); // 0..=3 N positions (bounded by k)
        for _ in 0..n_wild {
            let pos = rng.below(k);
            q.replace_range(pos..pos + 1, "N");
        }

        // Respect public guard m <= k/2 while covering m in 0..=3.
        let m_max = (k / 2).min(3);
        let m = rng.below(m_max + 1);
        let batch_size = batch_sizes[rng.below(batch_sizes.len())];

        let pairs: Vec<(u128, u32)> = db_map
            .iter()
            .map(|(s, &c)| (rustkmer::kmer::encoding::encode_kmer_u128(s).unwrap(), c))
            .collect();
        let db = RKDatabase::from_kmer_pairs(pairs, k as u8, canonical, sorted).unwrap();
        let engine = FuzzyQueryEngine::new(db).with_batch_size(batch_size);
        let query = FuzzyQuery::with_params(&q, k, m, Some(200_000), false, batch_size);
        let res = engine
            .execute_query(&query)
            .expect("valid random fuzzy query");

        let expected = brute_fuzzy(&db_map, canonical, &q, m);
        if !expected.is_empty() {
            non_vacuous_hit_cases += 1;
        }
        check_against_reference(
            &res,
            &db_map,
            &expected,
            &format!("case={} q={} m={}", case_idx, q, m),
        );
    }

    assert!(
        non_vacuous_hit_cases > 4_000,
        "oracle corpus must be non-vacuous, got only {} non-empty cases",
        non_vacuous_hit_cases
    );
}

#[test]
fn python_counter_oracle_256_groups() {
    let mut rng = SplitMix64(0xCAFE_F00D_1234_5678);
    let mut cases_json = Vec::new();
    let mut rust_meta = Vec::new();

    for _ in 0..256usize {
        let k = 4 + rng.below(3); // k in 4..=6
        let canonical = rng.below(2) == 0;
        let mut db_map: HashMap<String, u32> = HashMap::new();
        for _ in 0..(40 + rng.below(40)) {
            let raw = random_dna(&mut rng, k);
            let key = if canonical { canon(&raw) } else { raw };
            *db_map.entry(key).or_insert(0) += (1 + rng.below(20)) as u32;
        }
        let q = if rng.below(2) == 0 {
            random_dna(&mut rng, k)
        } else {
            let mut v = random_dna(&mut rng, k);
            v.replace_range(0..1, "N");
            v
        };
        let m = rng.below(3);
        cases_json.push(json!({
            "db": db_map,
            "canonical": canonical,
            "query": q,
            "m": m,
        }));
        rust_meta.push((db_map, canonical, q, m));
    }

    let py = r#"
import sys, json
from collections import Counter

comp = str.maketrans("ACGT", "TGCA")
def rc(s):
    return s.translate(comp)[::-1]
def canon(s):
    return min(s, rc(s))
def non_n_mis(s, q):
    return sum(1 for a, b in zip(s, q) if b != 'N' and a != b)
def all_mis(s, q):
    return sum(1 for a, b in zip(s, q) if a != b)

cases = json.loads(sys.argv[1])
out = []
for case in cases:
    q = case["query"].upper()
    canonical = case["canonical"]
    m = case["m"]
    # Build via Counter to independently model DB key counts.
    cnt = Counter()
    for s, v in case["db"].items():
        cnt[canon(s) if canonical else s] += v
    exp = {}
    for s, c in cnt.items():
        ef = non_n_mis(s, q)
        be = min(ef, non_n_mis(rc(s), q)) if canonical else ef
        if be <= m:
            mt = "Exact" if (s == q and 'N' not in q) else ("Wildcard" if (be == 0 or 'N' in q) else "Substitution")
            exp[s] = [c, be, all_mis(s, q), mt]
    out.append(exp)
print(json.dumps(out))
"#;
    let arg = serde_json::to_string(&cases_json).unwrap();
    let output = Command::new("python3").arg("-c").arg(py).arg(&arg).output();
    let Ok(out) = output else {
        eprintln!("python3 unavailable; Python oracle skipped");
        return;
    };
    assert!(
        out.status.success(),
        "python oracle failed: {:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    let expected_list: Vec<HashMap<String, Vec<Value>>> =
        serde_json::from_slice(&out.stdout).unwrap();

    for (idx, ((db_map, canonical, q, m), exp_json)) in
        rust_meta.into_iter().zip(expected_list).enumerate()
    {
        let pairs: Vec<(u128, u32)> = db_map
            .iter()
            .map(|(s, &c)| (rustkmer::kmer::encoding::encode_kmer_u128(s).unwrap(), c))
            .collect();
        let db = RKDatabase::from_kmer_pairs(pairs, (q.len()) as u8, canonical, true).unwrap();
        let res = FuzzyQueryEngine::new(db)
            .execute_query(&FuzzyQuery::with_params(
                &q,
                q.len(),
                m,
                Some(100_000),
                false,
                7,
            ))
            .unwrap();

        let mut expected_rust: HashMap<String, ExpectedHit> = HashMap::new();
        for (k, arr) in exp_json {
            expected_rust.insert(
                k,
                ExpectedHit {
                    count: arr[0].as_u64().unwrap(),
                    eff: arr[1].as_u64().unwrap() as usize,
                    hd: arr[2].as_u64().unwrap() as usize,
                    mt: match arr[3].as_str().unwrap() {
                        "Exact" => "Exact",
                        "Wildcard" => "Wildcard",
                        _ => "Substitution",
                    },
                },
            );
        }
        // Also cross-check independent Rust brute reference equals Python reference!
        let rust_brute = brute_fuzzy(&db_map, canonical, &q, m);
        assert_eq!(
            rust_brute, expected_rust,
            "Rust brute vs Python Counter mismatch case {idx}"
        );
        check_against_reference(&res, &db_map, &expected_rust, &format!("py case {idx}"));
    }
}

#[test]
fn non_canonical_cross_strand_never_matches() {
    let pairs = vec![(
        rustkmer::kmer::encoding::encode_kmer_u128("TTTTT").unwrap(),
        8u32,
    )];
    let db = RKDatabase::from_kmer_pairs(pairs, 5, false, true).unwrap();
    let engine = FuzzyQueryEngine::new(db);
    let res = engine
        .execute_query(&FuzzyQuery::with_params(
            "AAAAA",
            5,
            0,
            Some(100_000),
            false,
            100,
        ))
        .unwrap();
    assert_eq!(res.total_matches, 0);
    assert_eq!(res.total_count, 0);
    assert!(res.individual_matches.is_empty());
    // Even m=2 on non-canonical AAAAA vs TTTTT (distance 5) -> still 0; m must be <= k/2=2.
    let res2 = engine
        .execute_query(&FuzzyQuery::with_params(
            "AAAAA",
            5,
            2,
            Some(100_000),
            false,
            100,
        ))
        .unwrap();
    assert!(res2
        .individual_matches
        .iter()
        .all(|m| m.sequence != "TTTTT"));
}

// ---------------- Pattern & CLI differential tests ----------------

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run rustkmer CLI")
}

fn stderr_s(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn build_db_from_pairs(
    dir: &Path,
    name: &str,
    k: usize,
    pairs: &[(String, u32)],
    canonical: bool,
    sorted: bool,
) -> PathBuf {
    let fa = dir.join(format!("{}.fa", name));
    let mut text = String::new();
    for (idx, (seq, cnt)) in pairs.iter().enumerate() {
        for rep in 0..*cnt {
            text.push_str(&format!(">{}_{}\n{}\n", idx, rep, seq));
        }
    }
    fs::write(&fa, text).unwrap();
    let out = dir.join(format!("{}.rkdb", name));
    let k_str = k.to_string();
    let mut args = vec!["count", "--format-version", "2", "-k", k_str.as_str()];
    if canonical {
        args.push("-C");
    }
    if !sorted {
        args.push("--no-sort");
    }
    args.push("-i");
    args.push(fa.to_str().unwrap());
    args.push("-o");
    args.push(out.to_str().unwrap());
    let r = run_cli(&args);
    assert!(
        r.status.success(),
        "count {} failed: {}",
        name,
        stderr_s(&r)
    );
    out
}

/// Test-local independent `{N}`/`{Nm}`/bare-N expander (written independently of library parser).
fn expand_test_pattern(p: &str) -> String {
    let up = p.to_ascii_uppercase();
    let mut out = String::new();
    let chars: Vec<char> = up.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '{' {
            let mut j = i + 1;
            let mut inner = String::new();
            while j < chars.len() && chars[j] != '}' {
                inner.push(chars[j]);
                j += 1;
            }
            let num: usize = if inner.len() == 1 {
                1
            } else {
                inner[1..].parse().unwrap()
            };
            for _ in 0..num {
                out.push('N');
            }
            i = j + 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

#[test]
fn prefix_patterns_sorted_unsorted_match_bruteforce() {
    let dir = TempDir::new().unwrap();
    let raw: Vec<(String, u32)> = vec![
        ("AAATTT".into(), 10),
        ("AATTTT".into(), 20),
        ("AATGTT".into(), 30),
        ("CAAAAA".into(), 40),
        ("ATTTTT".into(), 50),
        ("ATCGTT".into(), 60),
        ("ATTTTA".into(), 15),
        ("AATTTA".into(), 25),
    ];
    let sdb = build_db_from_pairs(dir.path(), "hyb_s", 6, &raw, false, true);
    let udb = build_db_from_pairs(dir.path(), "hyb_u", 6, &raw, false, false);

    let mut patterns = vec![
        "AA{N2}TT".to_string(),
        "A{N5}".to_string(),
        "A{N2}T{N2}".to_string(),
        "AAA{N}C{N}".to_string(),
        "AANNTT".to_string(),
        "AA".to_string(),
        "ATTTTT".to_string(),
    ];
    let mut rng = SplitMix64(0xBEEF_2026_1234);
    for _ in 0..80 {
        // Build random pattern of expanded length 6 mixing ACGT, bare N, {N}, {N2}.
        let mut p = String::new();
        let mut len = 0usize;
        while len < 6 {
            match rng.below(4) {
                0 if len <= 5 => {
                    let n = if len == 5 { 1 } else { 1 + rng.below(2) };
                    if n == 1 {
                        p.push_str("{N}");
                    } else {
                        p.push_str("{N2}");
                    }
                    len += n;
                }
                1 => {
                    p.push('N');
                    len += 1;
                }
                _ => {
                    p.push(ACGT[rng.below(4)] as char);
                    len += 1;
                }
            }
        }
        patterns.push(p);
    }

    let oracle_map: HashMap<String, u64> = raw
        .iter()
        .map(|(s, c)| (s.clone(), u64::from(*c)))
        .collect();

    for pat in &patterns {
        let expanded = expand_test_pattern(pat);
        assert!(
            expanded.len() <= 6,
            "test generator overlong pattern {}",
            pat
        );
        let exp: HashMap<String, u64> = oracle_map
            .iter()
            .filter(|(s, _)| {
                if expanded.len() == 6 {
                    s.as_bytes()
                        .iter()
                        .zip(expanded.as_bytes())
                        .all(|(a, b)| *b == b'N' || a == b)
                } else {
                    !expanded.contains('N') && s.starts_with(&expanded)
                }
            })
            .map(|(s, &c)| (s.clone(), c))
            .collect();

        for db in [&sdb, &udb] {
            for hybrid_flag in [false, true] {
                let mut args = vec![
                    "prefix-query",
                    db.to_str().unwrap(),
                    "-p",
                    pat.as_str(),
                    "-f",
                    "json",
                    "-q",
                ];
                if hybrid_flag {
                    args.push("--hybrid");
                }
                let r = run_cli(&args);
                assert!(
                    r.status.success(),
                    "pattern {} failed: {}",
                    pat,
                    stderr_s(&r)
                );
                let j: Value = serde_json::from_slice(&r.stdout).expect("valid prefix JSON");
                let matches = j["results"]["matches"].as_array().unwrap();
                assert_eq!(
                    j["results"]["total_matches"].as_u64().unwrap(),
                    matches.len() as u64
                );
                let got: HashMap<String, u64> = matches
                    .iter()
                    .map(|m| {
                        (
                            m["kmer"].as_str().unwrap().to_string(),
                            m["count"].as_u64().unwrap(),
                        )
                    })
                    .collect();
                assert_eq!(
                    got,
                    exp,
                    "pattern {} db {} hybrid={} mismatch",
                    pat,
                    db.display(),
                    hybrid_flag
                );
            }
        }
    }

    // Profile output must never contain hardcoded speedup claim.
    let prof = run_cli(&[
        "prefix-query",
        sdb.to_str().unwrap(),
        "-x",
        "AA",
        "--profile",
        "-q",
    ]);
    // Note -q suppresses profile; run also without -q to check stderr profile text.
    assert!(prof.status.success());
    let prof2 = run_cli(&[
        "prefix-query",
        sdb.to_str().unwrap(),
        "-x",
        "AA",
        "--profile",
    ]);
    assert!(prof2.status.success());
    assert!(!stderr_s(&prof2).contains("10-100x"));
}

#[test]
fn fuzzy_cli_and_batch_exit_code_contracts() {
    let dir = TempDir::new().unwrap();
    let db_pairs = vec![
        ("ACGTA".to_string(), 2u32),
        ("ACGCA".to_string(), 3u32),
        ("GGTTT".to_string(), 7u32),
        ("TACGT".to_string(), 3u32),
    ];
    let db = build_db_from_pairs(dir.path(), "fz_db", 5, &db_pairs, false, true);
    let dbs = db.to_str().unwrap();

    // D13: ACGTA -m 1 exact labels and integer hamming_distance; neighbors within m.
    let r = run_cli(&["fuzzy-query", dbs, "ACGTA", "-m", "1", "-f", "json"]);
    assert!(r.status.success(), "fuzzy failed: {}", stderr_s(&r));
    let j: Value = serde_json::from_slice(&r.stdout).unwrap();
    let ms = j["individual_matches"].as_array().unwrap();
    assert!(ms.len() >= 2);
    assert_eq!(j["total_matches"].as_u64().unwrap(), ms.len() as u64);
    let mut sum = 0u64;
    for m in ms {
        assert!(
            m["hamming_distance"].is_u64(),
            "hamming_distance must be int: {m}"
        );
        assert!(m["effective_mutations"].is_u64());
        let mt = m["match_type"].as_str().unwrap();
        assert!(matches!(mt, "Exact" | "Wildcard" | "Substitution"));
        let seq = m["sequence"].as_str().unwrap();
        let hd = seq
            .bytes()
            .zip(b"ACGTA".iter())
            .filter(|(a, b)| a != *b)
            .count() as u64;
        assert_eq!(m["hamming_distance"].as_u64().unwrap(), hd);
        sum += m["count"].as_u64().unwrap();
    }
    assert_eq!(j["total_count"].as_u64().unwrap(), sum);
    assert!(ms.iter().any(|m| m["match_type"] != "Exact"));

    // D13b: wildcard N at m=0 returns ACGT* keys labeled Wildcard (not Exact).
    let w = run_cli(&["fuzzy-query", dbs, "ACGTN", "-m", "0", "-f", "json"]);
    assert!(w.status.success());
    let wj: Value = serde_json::from_slice(&w.stdout).unwrap();
    let wms = wj["individual_matches"].as_array().unwrap();
    assert_eq!(wms.len(), 1); // Only ACGTA starts with ACGT in this DB.
    assert_eq!(wms[0]["sequence"], "ACGTA");
    assert_eq!(wms[0]["match_type"], "Wildcard");
    assert_eq!(wms[0]["hamming_distance"], 1);

    // C8A: profile has real timing fields, no fake strings.
    let prof = run_cli(&[
        "fuzzy-query",
        dbs,
        "ACGTA",
        "-m",
        "1",
        "-f",
        "json",
        "--profile",
    ]);
    assert!(prof.status.success());
    let pe = stderr_s(&prof);
    assert!(!pe.contains("Cache hits: N/A"));
    assert!(!pe.contains("Processing Mode: Sequential"));
    assert!(pe.contains("Result Aggregation:"));

    // Guard checks preserved.
    assert!(
        run_cli(&["fuzzy-query", dbs, "AACTG", "-m", "4", "-f", "json", "-q"])
            .status
            .code()
            != Some(0)
    );
    let rcap = run_cli(&[
        "fuzzy-query",
        dbs,
        "AACTG",
        "-m",
        "2",
        "-M",
        "5",
        "-f",
        "json",
        "-q",
    ]);
    assert_ne!(rcap.status.code(), Some(0));
    assert!(
        stderr_s(&rcap).contains("Too many variants generated")
            || String::from_utf8_lossy(&rcap.stdout).contains("Too many variants generated")
    );
    let rb0 = run_cli(&[
        "fuzzy-query",
        dbs,
        "AACTG",
        "-m",
        "1",
        "-b",
        "0",
        "-f",
        "json",
        "-q",
    ]);
    assert_ne!(rb0.status.code(), Some(0));

    // D15 batch: 3 input queries, 1 fails -> default rc=7 + truthful JSON; allow-partial rc=0; fail-fast rc=4.
    let qfile = dir.path().join("fqb.txt");
    fs::write(&qfile, "ACGTA\nBAD\nACGTN\n").unwrap();
    let qs = qfile.to_str().unwrap();

    let fb = run_cli(&[
        "fuzzy-query-batch",
        dbs,
        "-s",
        qs,
        "--default-mutations",
        "1",
        "-f",
        "json",
    ]);
    assert_eq!(
        fb.status.code(),
        Some(7),
        "expected rc=7, stderr={}",
        stderr_s(&fb)
    );
    let fj: Value = serde_json::from_slice(&fb.stdout).expect("valid JSON on partial failure");
    assert_eq!(fj["batch_metadata"]["total_queries"], 3);
    assert_eq!(fj["batch_metadata"]["failed_queries"], 1);
    assert_eq!(fj["batch_metadata"]["status"], "partial");
    let acgtn_entry = fj["query_results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["query"] == "ACGTN")
        .expect("ACGTN entry present");
    let acgtn_ms = acgtn_entry["result"]["individual_matches"]
        .as_array()
        .unwrap();
    assert!(acgtn_ms
        .iter()
        .all(|m| m["match_type"] != "Exact" || m["sequence"] == "ACGTN"));
    assert!(stderr_s(&fb).contains("Failed queries: 1"));

    let fa = run_cli(&[
        "fuzzy-query-batch",
        dbs,
        "-s",
        qs,
        "--default-mutations",
        "1",
        "--allow-partial",
        "-f",
        "json",
    ]);
    assert_eq!(fa.status.code(), Some(0));
    let faj: Value = serde_json::from_slice(&fa.stdout).unwrap();
    assert_eq!(faj["batch_metadata"]["status"], "partial");

    let ff = run_cli(&[
        "fuzzy-query-batch",
        dbs,
        "-s",
        qs,
        "--default-mutations",
        "1",
        "--fail-fast",
        "-f",
        "json",
    ]);
    assert_eq!(
        ff.status.code(),
        Some(4),
        "fail-fast must return 4, stderr={}",
        stderr_s(&ff)
    );

    // Canonical C1/C1B behavior via CLI JSON.
    let q5 = "AAATTT";
    let mut ckeys: HashMap<String, u32> = HashMap::new();
    let mut idx = 0u32;
    for pos in 0..6 {
        for b in b"ACGT" {
            let mut v = q5.as_bytes().to_vec();
            v[pos] = *b;
            let s = String::from_utf8(v).unwrap();
            let ck = canon(&s);
            if let std::collections::hash_map::Entry::Vacant(e) = ckeys.entry(ck) {
                idx += 1;
                e.insert(10 + idx);
            }
        }
    }
    ckeys.insert("AAATTT".to_string(), 99);
    let c_pairs: Vec<(String, u32)> = ckeys.iter().map(|(s, &c)| (s.clone(), c)).collect();
    let cdb = build_db_from_pairs(dir.path(), "can6", 6, &c_pairs, true, true);
    let cr = run_cli(&[
        "fuzzy-query",
        cdb.to_str().unwrap(),
        q5,
        "-m",
        "1",
        "-f",
        "json",
        "-q",
    ]);
    assert!(
        cr.status.success(),
        "canonical fuzzy failed: {}",
        stderr_s(&cr)
    );
    let cj: Value = serde_json::from_slice(&cr.stdout).unwrap();
    let exp_keys: HashSet<String> = ckeys
        .keys()
        .filter(|ck| all_mismatches(ck, q5) <= 1 || all_mismatches(&rc(ck), q5) <= 1)
        .cloned()
        .collect();
    assert_eq!(exp_keys.len(), 10);
    let got_seqs: Vec<&str> = cj["individual_matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["sequence"].as_str().unwrap())
        .collect();
    assert_eq!(got_seqs.len(), exp_keys.len());
    assert_eq!(
        got_seqs.iter().copied().collect::<HashSet<_>>(),
        exp_keys.iter().map(|s| s.as_str()).collect::<HashSet<_>>()
    );
}
