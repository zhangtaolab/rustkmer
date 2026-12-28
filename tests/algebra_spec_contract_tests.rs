//! End-to-end SPEC contract tests for Phase 21b production algebra engine.
//!
//! Runs every case in the frozen 21a golden fixture against the real `src/algebra`
//! implementation over real `.rkdb` files on disk (v2 and v3 mixed), verifies AST
//! JSON/text grammar strictness, and checks CLI exit codes and atomic output.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use rustkmer::algebra::{
    compute_similarity, evaluate_to_sorted_vec, evaluate_with_loader, execute_to_path, parse_expr,
    parse_filter_expr, Expr, NaryOp, OutputConfig, SimilarityMetric, SimilarityRatio, UnaryOp,
};
use rustkmer::database::format::{DatabaseHeader, KmerEntry};
use rustkmer::database::format_v3::{write_v3_sorted_to_file, V3Metadata};
use rustkmer::database::pairs_io::read_db_pairs_u64;
use rustkmer::io::atomic::{AtomicFileWriter, OverwritePolicy};
use serde::Deserialize;
use serde_json::{json, Value};
use tempfile::TempDir;

fn load_golden() -> Value {
    let raw = include_str!("fixtures/algebra/p21a_meryl_golden.json");
    let mut de = serde_json::Deserializer::from_str(raw);
    de.disable_recursion_limit();
    Value::deserialize(&mut de).expect("golden JSON must parse")
}

fn key_u128(s: &str) -> u128 {
    let mut acc: u128 = 0;
    for b in s.bytes() {
        let v = match b {
            b'A' | b'a' => 0u128,
            b'C' | b'c' => 1u128,
            b'G' | b'g' => 2u128,
            b'T' | b't' => 3u128,
            other => panic!("invalid base {other} in key {s}"),
        };
        acc = (acc << 2) | v;
    }
    acc
}

fn key_str(k: u128, len: usize) -> String {
    let bases = b"ACGT";
    let mut out = vec![b'A'; len];
    let mut v = k;
    for pos in (0..len).rev() {
        out[pos] = bases[(v & 3) as usize];
        v >>= 2;
    }
    String::from_utf8(out).expect("ascii bases")
}

fn profile_sum_fits_v3(p: &Value) -> bool {
    let counts = profile_map(p);
    let s: u128 = counts.values().map(|&c| u128::from(c)).sum();
    s <= u128::from(u64::MAX)
}

fn profile_map(p: &Value) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    if let Some(obj) = p["counts"].as_object() {
        for (k, v) in obj {
            let c = v.as_u64().expect("u64 count");
            if c >= 1 {
                out.insert(k.clone(), c);
            }
        }
    }
    out
}

fn write_db_file(
    path: &Path,
    k: u16,
    canonical: bool,
    counts: &HashMap<String, u64>,
    fmt: u16,
    unsorted_v2: bool,
) -> PathBuf {
    if fmt == 3 {
        let mut pairs: Vec<(u128, u64)> = counts.iter().map(|(s, &c)| (key_u128(s), c)).collect();
        pairs.sort_unstable_by_key(|p| p.0);
        let meta = V3Metadata::new(k, canonical).expect("v3 meta");
        write_v3_sorted_to_file(path, k, canonical, meta, pairs).expect("write v3");
    } else {
        let mut pairs: Vec<(u128, u64)> = counts.iter().map(|(s, &c)| (key_u128(s), c)).collect();
        pairs.sort_unstable_by_key(|p| p.0);
        if unsorted_v2 {
            pairs.reverse();
        }
        let mut hdr = DatabaseHeader::new(k as u8, pairs.len() as u64, canonical);
        hdr.sorted = !unsorted_v2;
        let mut atomic =
            AtomicFileWriter::new(path, OverwritePolicy::AllowOverwrite).expect("atomic writer");
        hdr.write_to(&mut atomic).expect("header write");
        for (key, c) in &pairs {
            KmerEntry::new(*key, u32::try_from(*c).expect("fits u32"))
                .write_to(&mut atomic)
                .expect("entry write");
        }
        atomic.commit().expect("commit");
    }
    path.to_path_buf()
}

fn remap_db_nodes(v: &Value, paths: &HashMap<String, PathBuf>) -> Value {
    if let Some(obj) = v.as_object() {
        if obj.len() == 1 {
            if let Some(Value::String(name)) = obj.get("db") {
                if let Some(p) = paths.get(name) {
                    return json!({"db": p.to_string_lossy().into_owned()});
                }
            }
        }
        let mut out = serde_json::Map::new();
        for (k, val) in obj {
            out.insert(k.clone(), remap_db_nodes(val, paths));
        }
        return Value::Object(out);
    }
    if let Some(arr) = v.as_array() {
        return Value::Array(arr.iter().map(|x| remap_db_nodes(x, paths)).collect());
    }
    v.clone()
}

fn expected_pairs_u128(exp_output: &Value) -> Vec<(u128, u64)> {
    let mut out: Vec<(u128, u64)> = exp_output
        .as_array()
        .expect("output array")
        .iter()
        .map(|item| {
            let s = item[0].as_str().expect("key string");
            let c = item[1].as_u64().expect("count u64");
            (key_u128(s), c)
        })
        .collect();
    out.sort_unstable_by_key(|p| p.0);
    out
}

fn referenced_db_names(ast: &Value) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    match ast {
        Value::Object(m) => {
            if let Some(Value::String(s)) = m.get("db") {
                out.insert(s.clone());
            }
            for v in m.values() {
                out.extend(referenced_db_names(v));
            }
        }
        Value::Array(a) => {
            for v in a {
                out.extend(referenced_db_names(v));
            }
        }
        _ => {}
    }
    out
}

fn run_golden_case_suite(cases: &[Value], label: &str, global_profiles: &Value) {
    let tmp = TempDir::new().expect("tempdir");
    let mut ok_count = 0usize;
    let mut err_count = 0usize;

    for (idx, case) in cases.iter().enumerate() {
        let cid = case["id"].as_str().unwrap_or("<no-id>");
        let mut merged_profiles = serde_json::Map::new();
        if let Some(gp) = global_profiles.as_object() {
            for (k, v) in gp {
                merged_profiles.insert(k.clone(), v.clone());
            }
        }
        if let Some(lp) = case["profiles"].as_object() {
            for (k, v) in lp {
                merged_profiles.insert(k.clone(), v.clone());
            }
        }

        let ref_names = referenced_db_names(&case["ast"]);
        let all_diskable = ref_names.iter().all(|pname| {
            merged_profiles
                .get(pname)
                .map(profile_sum_fits_v3)
                .unwrap_or(false)
        });

        // Path A: production streaming executor over in-memory leaf loader (always runs,
        // including abstract synthetic u64 profiles whose total sum exceeds u64::MAX).
        type LoaderEntry = (u16, bool, Vec<(u128, u64)>);
        let mut loader_data: HashMap<PathBuf, LoaderEntry> = HashMap::new();
        for pname in &ref_names {
            let Some(pval) = merged_profiles.get(pname) else {
                // Deliberately missing profile reference (expected rc=4 INPUT_INVALID).
                continue;
            };
            let k = pval["k"].as_u64().unwrap() as u16;
            let canonical = pval["canonical"].as_bool().unwrap_or(true);
            let mut pairs: Vec<(u128, u64)> = profile_map(pval)
                .into_iter()
                .map(|(s, c)| (key_u128(&s), c))
                .collect();
            pairs.sort_unstable_by_key(|x| x.0);
            loader_data.insert(PathBuf::from(&pname), (k, canonical, pairs));
        }

        // Path B: real on-disk .rkdb leaves (only when every input profile is physically writable).
        let mut disk_paths: HashMap<String, PathBuf> = HashMap::new();
        if all_diskable {
            for pname in &ref_names {
                let pval = merged_profiles.get(pname).unwrap();
                let k = pval["k"].as_u64().unwrap() as u16;
                let canonical = pval["canonical"].as_bool().unwrap_or(true);
                let counts = profile_map(pval);
                let fits_v2 = counts.values().all(|&c| c <= u64::from(u32::MAX));
                let fmt = if fits_v2 && (idx + pname.len()) % 3 == 0 {
                    2
                } else {
                    3
                };
                let unsorted = fmt == 2 && (idx + pname.len()) % 7 == 0;
                let fpath = tmp.path().join(format!("{label}_{idx}_{pname}.rkdb"));
                write_db_file(&fpath, k, canonical, &counts, fmt, unsorted);
                disk_paths.insert(pname.clone(), fpath);
            }
        }

        let out_path = tmp.path().join(format!("{label}_{idx}_out.rkdb"));
        let spec_exp = &case["spec_expected"];
        let exp_code = spec_exp["exit_code"].as_i64().map(|v| v as i32);
        let exp_ec = spec_exp["error_code"].as_str();

        let loader_ast = remap_db_nodes(
            &case["ast"],
            &ref_names
                .iter()
                .map(|n| (n.clone(), PathBuf::from(n)))
                .collect(),
        );
        let parsed = Expr::from_json_value(&loader_ast);
        let expr = match parsed {
            Ok(e) => e,
            Err(e) => {
                assert_eq!(
                    spec_exp["status"].as_str(),
                    Some("error"),
                    "{label} case {cid} static parse failed unexpectedly: {e}"
                );
                assert_eq!(
                    e.exit_code(),
                    exp_code,
                    "{label} case {cid} static exit code"
                );
                assert_eq!(
                    e.error_code(),
                    exp_ec.unwrap(),
                    "{label} case {cid} static error_code"
                );
                assert!(!out_path.exists());
                err_count += 1;
                continue;
            }
        };

        let json_str = expr.to_json_string().expect("to_json_string");
        let reparsed = Expr::from_json_str(&json_str).expect("roundtrip parse");
        assert_eq!(expr, reparsed, "JSON roundtrip changed AST for {cid}");

        let mem_result = evaluate_with_loader(&expr, |p| Ok(loader_data.get(p).cloned()));
        match mem_result {
            Ok((mem_pairs, _)) => {
                assert_eq!(
                    spec_exp["status"].as_str(),
                    Some("ok"),
                    "{label} case {cid} expected error {spec_exp}, got {} pairs",
                    mem_pairs.len()
                );
                ok_count += 1;
                let exp = expected_pairs_u128(&spec_exp["output"]);
                assert_eq!(
                    mem_pairs, exp,
                    "{label} case {cid}: in-memory streaming output mismatch"
                );
            }
            Err(e) => {
                assert_eq!(
                    spec_exp["status"].as_str(),
                    Some("error"),
                    "{label} case {cid} unexpected streaming error: {e}"
                );
                assert_eq!(
                    e.exit_code(),
                    exp_code,
                    "{label} case {cid} exit code mismatch"
                );
                assert_eq!(
                    e.error_code(),
                    exp_ec.unwrap(),
                    "{label} case {cid} error_code mismatch"
                );
                assert!(!out_path.exists());
                err_count += 1;
            }
        }

        if all_diskable {
            let disk_ast = remap_db_nodes(&case["ast"], &disk_paths);
            let disk_expr = Expr::from_json_value(&disk_ast).unwrap();
            if let Ok((vec_pairs, _)) = evaluate_to_sorted_vec(&disk_expr, &Default::default()) {
                let fmt = if vec_pairs.iter().any(|&(_, c)| c > u64::from(u32::MAX)) {
                    3
                } else {
                    2
                };
                let (summary, _) = execute_to_path(
                    &disk_expr,
                    &out_path,
                    &Default::default(),
                    &OutputConfig {
                        format_version: Some(fmt),
                        overwrite: OverwritePolicy::AllowOverwrite,
                    },
                    label,
                )
                .expect("disk write of valid diskable case");
                assert_eq!(summary.format_version, fmt);
                assert_eq!(summary.distinct_keys, vec_pairs.len() as u64);
                let disk_pairs =
                    read_db_pairs_u64(&out_path).expect("read written output database");
                assert_eq!(vec_pairs, disk_pairs, "{label} case {cid}: disk mismatch");
            } else {
                let out_v3 = out_path.with_extension("err.rkdb");
                let res = execute_to_path(
                    &disk_expr,
                    &out_v3,
                    &Default::default(),
                    &OutputConfig {
                        format_version: Some(3),
                        overwrite: OverwritePolicy::AllowOverwrite,
                    },
                    label,
                );
                let fe = res.expect_err("disk write should fail on same case");
                assert_eq!(fe.exit_code(), exp_code);
                assert_eq!(fe.error_code(), exp_ec.unwrap());
                assert!(!out_v3.exists(), "partial file left for {cid}");
            }
        }
    }
    assert!(
        ok_count > 0 && err_count > 0,
        "{label}: coverage skew ok={ok_count} err={err_count}"
    );
}

#[test]
fn meryl_golden_cases_match_production_on_disk_v2_v3() {
    let g = load_golden();
    let cases = g["meryl_cases"].as_array().unwrap();
    assert_eq!(cases.len(), 271);
    // Separate pass for error cases through the file-writing entry to assert atomicity.
    run_golden_case_suite(cases, "meryl", &g["profiles"]);
}

#[test]
fn spec_only_golden_cases_match_production_and_u64() {
    let g = load_golden();
    let cases = g["spec_only_cases"].as_array().unwrap();
    assert_eq!(cases.len(), 32);
    run_golden_case_suite(cases, "spec_only", &g["profiles"]);
}

#[test]
fn golden_error_cases_return_exact_exit_codes_and_preserve_existing_file() {
    let g = load_golden();
    let mut error_cases = Vec::new();
    for key in ["meryl_cases", "spec_only_cases"] {
        for c in g[key].as_array().unwrap() {
            if c["spec_expected"]["status"] == "error" {
                error_cases.push(c);
            }
        }
    }
    assert!(
        error_cases.len() >= 24,
        "expected >=24 golden error cases, got {}",
        error_cases.len()
    );
    for case in error_cases {
        let tmp = TempDir::new().unwrap();
        let mut paths = HashMap::new();
        let g_prof = g["profiles"].as_object().unwrap();
        let mut all_prof = serde_json::Map::new();
        for (k, v) in g_prof {
            all_prof.insert(k.clone(), v.clone());
        }
        if let Some(pm) = case["profiles"].as_object() {
            for (k, v) in pm {
                all_prof.insert(k.clone(), v.clone());
            }
        }
        let mut all_diskable = true;
        for pname in referenced_db_names(&case["ast"]) {
            let Some(pval) = all_prof.get(&pname) else {
                all_diskable = false;
                continue;
            };
            if !profile_sum_fits_v3(pval) {
                all_diskable = false;
                continue;
            }
            let k = pval["k"].as_u64().unwrap() as u16;
            let canonical = pval["canonical"].as_bool().unwrap_or(true);
            let counts = profile_map(pval);
            let p = tmp.path().join(format!("{pname}.rkdb"));
            write_db_file(&p, k, canonical, &counts, 3, false);
            paths.insert(pname.clone(), p);
        }
        let remapped = remap_db_nodes(&case["ast"], &paths);
        let exp_code = case["spec_expected"]["exit_code"].as_i64().unwrap() as i32;
        let exp_ec = case["spec_expected"]["error_code"].as_str().unwrap();

        if all_diskable {
            // Route 1: JSON parse/static validation + file execution.
            let out = tmp.path().join("out.rkdb");
            let r1 = Expr::from_json_value(&remapped).and_then(|expr| {
                execute_to_path(
                    &expr,
                    &out,
                    &Default::default(),
                    &OutputConfig {
                        format_version: Some(3),
                        overwrite: OverwritePolicy::AllowOverwrite,
                    },
                    "test",
                )
                .map(|x| x.0)
                .map(|_| ())
            });
            let e1 = r1
                .err()
                .unwrap_or_else(|| panic!("case {} expected err", case["id"]));
            assert_eq!(e1.exit_code(), Some(exp_code), "case {}", case["id"]);
            assert_eq!(e1.error_code(), exp_ec, "case {}", case["id"]);
            assert!(
                !out.exists(),
                "failed case {} created partial output",
                case["id"]
            );

            // Route 2: pre-existing output must remain byte-identical on failure.
            fs::write(&out, b"PRE_EXISTING_SENTINEL_BYTES").unwrap();
            let r2 = Expr::from_json_value(&remapped).and_then(|expr| {
                execute_to_path(
                    &expr,
                    &out,
                    &Default::default(),
                    &OutputConfig {
                        format_version: Some(3),
                        overwrite: OverwritePolicy::AllowOverwrite,
                    },
                    "test",
                )
                .map(|_| ())
            });
            assert_eq!(
                r2.err().and_then(|e| e.exit_code()),
                Some(exp_code),
                "case {}",
                case["id"]
            );
            assert_eq!(fs::read(&out).unwrap(), b"PRE_EXISTING_SENTINEL_BYTES");
        } else {
            // Non-diskable or missing-profile case: verify via the in-memory loader entry point.
            let names = referenced_db_names(&case["ast"]);
            let in_map: HashMap<PathBuf, Value> = names
                .iter()
                .filter_map(|n| all_prof.get(n).map(|v| (PathBuf::from(n), v.clone())))
                .collect();
            let self_map: HashMap<String, PathBuf> = names
                .iter()
                .map(|n| (n.clone(), PathBuf::from(n)))
                .collect();
            let ast_loader = remap_db_nodes(&case["ast"], &self_map);
            let expr_res = Expr::from_json_value(&ast_loader);
            let r = match expr_res {
                Ok(expr) => evaluate_with_loader(&expr, |p| {
                    let Some(pv) = in_map.get(p) else {
                        return Ok(None);
                    };
                    let k = pv["k"].as_u64().unwrap() as u16;
                    let canonical = pv["canonical"].as_bool().unwrap_or(true);
                    let mut pairs: Vec<(u128, u64)> = profile_map(pv)
                        .into_iter()
                        .map(|(s, c)| (key_u128(&s), c))
                        .collect();
                    pairs.sort_unstable_by_key(|x| x.0);
                    Ok(Some((k, canonical, pairs)))
                }),
                Err(e) => Err(e),
            };
            let e = r.expect_err("expected error");
            assert_eq!(e.exit_code(), Some(exp_code));
            assert_eq!(e.error_code(), exp_ec);
        }
    }
}

#[test]
fn golden_similarity_cases_match_exact_rationals_and_cli() {
    let g = load_golden();
    let cases = g["similarity_cases"].as_array().unwrap();
    assert_eq!(cases.len(), 24);
    let tmp = TempDir::new().unwrap();
    for (i, c) in cases.iter().enumerate() {
        let inp = &c["inputs"];
        let k = inp["k"].as_u64().unwrap() as u16;
        let canonical = inp["canonical"].as_bool().unwrap_or(true);
        let metric_name = c["metric"].as_str().unwrap();
        let metric = SimilarityMetric::from_name(metric_name).unwrap();
        let to_map = |v: &Value| -> HashMap<String, u64> {
            v.as_object()
                .unwrap()
                .iter()
                .map(|(ks, cv)| (ks.clone(), cv.as_u64().unwrap()))
                .collect()
        };
        let ma = to_map(&inp["A"]);
        let mb = to_map(&inp["B"]);
        let pa = write_db_file(
            &tmp.path().join(format!("sim_a_{i}.rkdb")),
            k,
            canonical,
            &ma,
            3,
            false,
        );
        let pb = write_db_file(
            &tmp.path().join(format!("sim_b_{i}.rkdb")),
            k,
            canonical,
            &mb,
            3,
            false,
        );
        let ratio = compute_similarity(&Expr::db(&pa), &Expr::db(&pb), metric, &Default::default())
            .unwrap();
        let exp = &c["spec_expected_ratio"];
        assert_eq!(
            ratio,
            SimilarityRatio {
                num: exp["num"].as_u64().unwrap() as u128,
                den: exp["den"].as_u64().unwrap() as u128,
            },
            "similarity mismatch on {}",
            c["id"]
        );

        if i % 6 == 0 {
            let stats_out = tmp.path().join(format!("sim_stats_{i}.txt"));
            let json_out = tmp.path().join(format!("sim_stats_{i}.json"));
            let expr_txt = format!(
                "similarity({}, '{}', '{}')",
                metric_name,
                pa.display(),
                pb.display()
            );
            let st = Command::new(env!("CARGO_BIN_EXE_rustkmer"))
                .args(["algebra", &expr_txt, "-o"])
                .arg(&stats_out)
                .arg("--json")
                .arg(&json_out)
                .status()
                .expect("run algebra similarity");
            assert!(st.success(), "similarity CLI failed for {}", c["id"]);
            let jv: Value = serde_json::from_str(&fs::read_to_string(&json_out).unwrap()).unwrap();
            assert_eq!(jv["num"], json!(exp["num"].as_u64().unwrap().to_string()));
            assert_eq!(jv["den"], json!(exp["den"].as_u64().unwrap().to_string()));

            let rk_out = tmp.path().join(format!("bad_{i}.rkdb"));
            let st2 = Command::new(env!("CARGO_BIN_EXE_rustkmer"))
                .args(["algebra", &expr_txt, "-o"])
                .arg(&rk_out)
                .status()
                .expect("run algebra similarity bad ext");
            assert_eq!(st2.code(), Some(2), "similarity -> .rkdb must exit 2");
            assert!(!rk_out.exists());
        }
    }
}

#[test]
fn json_schema_strictness_rejects_invalid_shapes() {
    let bad = vec![
        json!({"db": "a", "op": "sum", "args": []}),
        json!({"op": "subtract", "param": 3, "args": [{"db": "a"}, {"db": "b"}]}),
        json!({"op": "sum", "args": [{"db": "a"}], "clamp_min": true}),
        json!({"op": "increase", "param": 1, "args": [{"db": "a"}], "clamp_min": true}),
        json!({"op": "subtract", "args": [{"db": "a"}], "clamp_min": "yes"}),
        json!({"op": "multiply", "param": true, "args": [{"db": "a"}]}),
        json!({"op": "multiply", "param": 1.5, "args": [{"db": "a"}]}),
        json!({"op": "multiply", "param": -1, "args": [{"db": "a"}]}),
        json!({"op": "multiply", "param": "5", "args": [{"db": "a"}]}),
        json!({"op": "divide", "param": 0, "args": [{"db": "a"}]}),
        json!({"op": "modulo", "param": 0, "args": [{"db": "a"}]}),
        json!({"op": "divide-round", "param": 0, "args": [{"db": "a"}]}),
        json!({"op": "sum", "args": []}),
        json!({"op": "median", "args": [{"db": "a"}]}),
        json!({"db": ""}),
        json!([1, 2, 3]),
    ];
    for v in bad {
        let err = Expr::from_json_value(&v).expect_err("expected schema rejection");
        assert_eq!(err.exit_code(), Some(2), "for value {v}");
    }

    // N-ary arity 257 rejected; 256 accepted; depth 129 rejected; 128 accepted.
    let leaf = json!({"db": "x"});
    let arr257: Vec<Value> = (0..257).map(|_| leaf.clone()).collect();
    assert_eq!(
        Expr::from_json_value(&json!({"op": "sum", "args": arr257}))
            .unwrap_err()
            .exit_code(),
        Some(2)
    );
    let arr256: Vec<Value> = (0..256).map(|_| leaf.clone()).collect();
    assert!(Expr::from_json_value(&json!({"op": "sum", "args": arr256})).is_ok());

    // similarity JSON node strict roundtrip and field rejection.
    let sim_ok = json!({"op": "similarity", "metric": "weighted-jaccard", "args": [{"db": "a"}, {"db": "b"}]});
    let se = Expr::from_json_value(&sim_ok).unwrap();
    assert_eq!(
        Expr::from_json_str(&se.to_json_string().unwrap()).unwrap(),
        se
    );
    assert!(Expr::from_json_value(
        &json!({"op": "similarity", "metric": "cosine", "args": [{"db": "a"}, {"db": "b"}]})
    )
    .is_err());
    assert!(Expr::from_json_value(
        &json!({"op": "similarity", "metric": "jaccard", "args": [{"db": "a"}]})
    )
    .is_err());

    let mut n128 = leaf.clone();
    for _ in 0..127 {
        n128 = json!({"op": "increase", "param": 0, "args": [n128]});
    }
    assert!(Expr::from_json_str(&serde_json::to_string(&n128).unwrap()).is_ok());
    let n129 = json!({"op": "increase", "param": 0, "args": [n128]});
    assert_eq!(
        Expr::from_json_str(&serde_json::to_string(&n129).unwrap())
            .unwrap_err()
            .exit_code(),
        Some(2)
    );
}

#[test]
fn text_grammar_pipes_quotes_params_and_depth() {
    let a = Expr::db("a.rkdb");
    let b = Expr::db("b.rkdb");
    assert_eq!(
        parse_expr("a.rkdb | sum(b.rkdb)").unwrap(),
        Expr::nary(NaryOp::Sum, vec![a.clone(), b.clone()])
    );
    assert_eq!(
        parse_expr("a.rkdb | sum").unwrap(),
        Expr::nary(NaryOp::Sum, vec![a.clone()])
    );
    assert_eq!(
        parse_expr("a.rkdb | sum()").unwrap(),
        Expr::nary(NaryOp::Sum, vec![a.clone()])
    );
    assert_eq!(
        parse_expr("a.rkdb | sum(b.rkdb) | greater-than(5)").unwrap(),
        Expr::unary(
            UnaryOp::GreaterThan,
            5,
            vec![Expr::nary(NaryOp::Sum, vec![a.clone(), b.clone()])]
        )
    );
    assert_eq!(
        parse_expr("a.rkdb | subtract(b.rkdb)").unwrap(),
        Expr::nary(NaryOp::Subtract, vec![a.clone(), b.clone()])
    );
    assert_eq!(
        parse_expr("subtract(sum(a.rkdb, b.rkdb), c.rkdb) | at-most(100)").unwrap(),
        Expr::unary(
            UnaryOp::AtMost,
            100,
            vec![Expr::nary(
                NaryOp::Subtract,
                vec![
                    Expr::nary(NaryOp::Sum, vec![a.clone(), b.clone()]),
                    Expr::db("c.rkdb"),
                ]
            )]
        )
    );

    // Quoted paths: single quotes are raw literal (Windows backslashes preserved), double quotes support \" and \\.
    let weird = parse_expr(r#"sum('my file, (x)|y.rkdb', "q\"z.rkdb")"#).unwrap();
    assert_eq!(
        weird,
        Expr::nary(
            NaryOp::Sum,
            vec![Expr::db("my file, (x)|y.rkdb"), Expr::db("q\"z.rkdb")]
        )
    );
    let winp = parse_expr(r"count('D:\Users\me\reads file.fq')").unwrap();
    assert_eq!(
        winp,
        Expr::Count(std::path::PathBuf::from(r"D:\Users\me\reads file.fq"))
    );
    let win_db2 = parse_expr("sum('C:\\a\\b.rkdb', \"D:\\\\c\\\\d.rkdb\")").unwrap();
    assert_eq!(
        win_db2,
        Expr::nary(
            NaryOp::Sum,
            vec![Expr::db(r"C:\a\b.rkdb"), Expr::db(r"D:\c\d.rkdb")]
        )
    );
    assert_eq!(
        parse_expr(r#"greater-than("\q", a)"#)
            .unwrap_err()
            .exit_code(),
        Some(2)
    );

    // Alias union-sum normalizes to Sum.
    assert_eq!(
        parse_expr("union-sum(a.rkdb, b.rkdb)").unwrap(),
        Expr::nary(NaryOp::Sum, vec![a.clone(), b.clone()])
    );

    let bad_texts = [
        "greater-than(a.rkdb, 5)",
        "greater-than(5)",
        "greater-than(-1, a.rkdb)",
        "greater-than(1.5, a.rkdb)",
        "greater-than(1e3, a.rkdb)",
        "greater-than(18446744073709551616, a.rkdb)",
        "divide(0, a.rkdb)",
        "divide(0, sum(a.rkdb, nonexistent.rkdb))",
        "sum(a.rkdb, b.rkdb) trailing",
        "sum()",
        "sum(a.rkdb) | greater-than",
        "sum(a.rkdb) | greater-than(5, b.rkdb)",
        "sum(a.rkdb) | unknown-op(5)",
        "count()",
        "count(a.fa, b.fa)",
        "similarity(unknown-metric, a.rkdb, b.rkdb)",
        "",
    ];
    for t in bad_texts {
        let err = parse_expr(t).expect_err("expected text parse failure");
        assert_eq!(err.exit_code(), Some(2), "expected rc=2 for text: {t}");
    }

    // Depth via text nesting (increase(0, ...) x127 wraps leaf at depth 128).
    let mut txt = "a.rkdb".to_string();
    for _ in 0..127 {
        txt = format!("increase(0, {txt})");
    }
    assert!(parse_expr(&txt).is_ok());
    let txt129 = format!("increase(0, {txt})");
    assert_eq!(parse_expr(&txt129).unwrap_err().exit_code(), Some(2));

    // filter subcommand single-input convenience forms.
    let f1 = parse_filter_expr("greater-than(5)", Path::new("in.rkdb")).unwrap();
    assert_eq!(
        f1,
        Expr::unary(UnaryOp::GreaterThan, 5, vec![Expr::db("in.rkdb")])
    );
    let f2 = parse_filter_expr("decrease(2) | at-least(3)", Path::new("in.rkdb")).unwrap();
    assert_eq!(
        f2,
        Expr::unary(
            UnaryOp::AtLeast,
            3,
            vec![Expr::unary(UnaryOp::Decrease, 2, vec![Expr::db("in.rkdb")])]
        )
    );
    assert_eq!(
        parse_filter_expr("sum(a.rkdb)", Path::new("in.rkdb"))
            .unwrap_err()
            .exit_code(),
        Some(2)
    );
}

fn write_small_fastq(path: &Path, records: &[(String, usize)]) {
    let mut content = String::new();
    let mut idx = 0usize;
    for (kmer, reps) in records {
        for _ in 0..*reps {
            content.push_str(&format!("@r{idx}\n{kmer}\n+\n{}\n", "I".repeat(kmer.len())));
            idx += 1;
        }
    }
    let mut f = File::create(path).unwrap();
    f.write_all(content.as_bytes()).unwrap();
}

#[test]
fn cli_merge_op_filter_algebra_exit_codes_and_atomicity() {
    let tmp = TempDir::new().unwrap();
    let k = 7u16;
    let mut ma: HashMap<String, u64> = HashMap::new();
    ma.insert("AAAAAAA".into(), 10);
    ma.insert("AAAAAAC".into(), 3);
    ma.insert("CCCCCCC".into(), 5);
    let mut mb: HashMap<String, u64> = HashMap::new();
    mb.insert("AAAAAAA".into(), 4);
    mb.insert("AAAAAAC".into(), 6);
    mb.insert("GGGGGGG".into(), 9);

    let pa = write_db_file(&tmp.path().join("a.rkdb"), k, true, &ma, 2, false);
    let pb = write_db_file(&tmp.path().join("b.rkdb"), k, true, &mb, 3, false);

    // merge --op sum (mixed v2+v3 inputs -> default output format v3 per SPEC §9).
    let out_sum = tmp.path().join("sum.rkdb");
    let st = Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .arg("merge")
        .arg("--op")
        .arg("sum")
        .arg("-i")
        .arg(&pa)
        .arg(&pb)
        .arg("-o")
        .arg(&out_sum)
        .arg("-q")
        .status()
        .unwrap();
    assert!(st.success());
    assert_eq!(
        read_db_pairs_u64(&out_sum).unwrap(),
        vec![
            (key_u128("AAAAAAA"), 14),
            (key_u128("AAAAAAC"), 9),
            (key_u128("CCCCCCC"), 5),
            (key_u128("GGGGGGG"), 9),
        ]
    );

    // merge --op with single input N=1 allowed (legacy merge with 1 input still rejected).
    let out_n1 = tmp.path().join("n1.rkdb");
    assert!(Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .arg("merge")
        .arg("--op")
        .arg("symmetric-difference")
        .arg("-i")
        .arg(&pa)
        .arg("-o")
        .arg(&out_n1)
        .arg("-q")
        .status()
        .unwrap()
        .success());
    assert_eq!(
        read_db_pairs_u64(&out_n1).unwrap(),
        read_db_pairs_u64(&pa).unwrap()
    );
    let legacy_single = tmp.path().join("legacy_single.rkdb");
    assert!(!Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .arg("merge")
        .arg("-i")
        .arg(&pa)
        .arg("-o")
        .arg(&legacy_single)
        .arg("-q")
        .status()
        .unwrap()
        .success());
    assert!(!legacy_single.exists());

    // CLI option misuse -> rc=2 USAGE_ERROR.
    for args in [
        vec!["merge", "--op", "sum", "--param", "3"],
        vec!["merge", "--op", "union", "--clamp-min"],
        vec!["merge", "--op", "increase"],
        vec!["merge", "--op", "greater-than", "--param", "-3"],
        vec!["merge", "--op", "divide", "--param", "0"],
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rustkmer"));
        for a in &args {
            cmd.arg(a);
        }
        cmd.arg("-i")
            .arg(&pa)
            .arg("-o")
            .arg(tmp.path().join("bad.rkdb"));
        let out = cmd.output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "args {:?} stderr: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // filter subcommand.
    let out_f = tmp.path().join("filtered.rkdb");
    assert!(Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(["filter", "decrease(4) | greater-than(0)", "-i"])
        .arg(&pa)
        .arg("-o")
        .arg(&out_f)
        .arg("-q")
        .status()
        .unwrap()
        .success());
    assert_eq!(
        read_db_pairs_u64(&out_f).unwrap(),
        vec![(key_u128("AAAAAAA"), 6), (key_u128("CCCCCCC"), 1)]
    );

    // algebra with pipes + inline count() leaves (count called twice on same path is cached & exact).
    let fa = tmp.path().join("reads.fq");
    write_small_fastq(
        &fa,
        &[
            ("AAAAAAA".to_string(), 2),
            ("CCCCCCC".to_string(), 1),
            ("TTTTTTT".to_string(), 4),
        ],
    );
    let out_alg = tmp.path().join("alg_out.rkdb");
    let expr_txt = format!(
        "subtract(sum('{}', '{}'), count('{}')) | at-least(1)",
        pa.display(),
        pb.display(),
        fa.display()
    );
    assert!(Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(["algebra", &expr_txt, "-o"])
        .arg(&out_alg)
        .args(["-k", "7", "-C", "-q"])
        .status()
        .unwrap()
        .success());
    // Expected: sum(a,b) - count -> keys where positive. Under canonical -C, TTTTTTT maps to
    // canonical AAAAAAA, so count(fa) gives AAAAAAA=2+4=6 and CCCCCCC=1.
    let got = read_db_pairs_u64(&out_alg).unwrap();
    let got_map: HashMap<String, u64> = got.into_iter().map(|(k, c)| (key_str(k, 7), c)).collect();
    assert_eq!(
        got_map,
        HashMap::from([
            ("AAAAAAA".to_string(), 8u64),
            ("AAAAAAC".to_string(), 9u64),
            ("CCCCCCC".to_string(), 4u64),
            ("GGGGGGG".to_string(), 9u64),
        ])
    );

    // Repeated count() leaves equal multiply(2, count()).
    let e_twice = format!("sum(count('{p}'), count('{p}'))", p = fa.display());
    let e_mult = format!("multiply(2, count('{p}'))", p = fa.display());
    let o1 = tmp.path().join("twice.rkdb");
    let o2 = tmp.path().join("mult.rkdb");
    for (e, o) in [(&e_twice, &o1), (&e_mult, &o2)] {
        assert!(Command::new(env!("CARGO_BIN_EXE_rustkmer"))
            .args(["algebra", e, "-o"])
            .arg(o)
            .args(["-k", "7", "-C", "--format-version", "3", "-q"])
            .status()
            .unwrap()
            .success());
    }
    assert_eq!(
        fs::read(&o1).unwrap(),
        fs::read(&o2).unwrap(),
        "identical algebra trees should produce identical v3 bytes"
    );

    // k mismatch and canonical mix rejected with rc=4 INPUT_INVALID.
    let mut nc_map = HashMap::new();
    nc_map.insert("AAAAAAA".to_string(), 2u64);
    let pnc = write_db_file(&tmp.path().join("nc.rkdb"), k, false, &nc_map, 3, false);
    let out_mixed = tmp.path().join("mixed.rkdb");
    let cmix = Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .arg("merge")
        .arg("--op")
        .arg("sum")
        .arg("-i")
        .arg(&pa)
        .arg(&pnc)
        .arg("-o")
        .arg(&out_mixed)
        .output()
        .unwrap();
    assert_eq!(cmix.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&cmix.stderr).contains("INPUT_INVALID"));
    assert!(!out_mixed.exists());

    // Static usage error beats missing-file Stage 2 error (SPEC §8).
    let c_static = Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args([
            "algebra",
            "divide(0, sum('/no/such/file_a.rkdb', '/no/such/file_b.rkdb'))",
            "-o",
        ])
        .arg(&out_mixed)
        .output()
        .unwrap();
    assert_eq!(c_static.status.code(), Some(2));
    assert!(!out_mixed.exists());

    // v2 u32 overflow returns rc=5 without partial output and preserves pre-existing file.
    let mut big_a = HashMap::new();
    big_a.insert("AAAAAAA".to_string(), u64::from(u32::MAX));
    let mut big_b = HashMap::new();
    big_b.insert("AAAAAAA".to_string(), 1u64);
    let pba = write_db_file(&tmp.path().join("ba.rkdb"), k, true, &big_a, 2, false);
    let pbb = write_db_file(&tmp.path().join("bb.rkdb"), k, true, &big_b, 2, false);
    let ovf_out = tmp.path().join("ovf_v2.rkdb");
    let covf = Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .arg("merge")
        .arg("--op")
        .arg("sum")
        .arg("-i")
        .arg(&pba)
        .arg(&pbb)
        .arg("-o")
        .arg(&ovf_out)
        .arg("--format-version")
        .arg("2")
        .output()
        .unwrap();
    assert_eq!(
        covf.status.code(),
        Some(5),
        "stderr {}",
        String::from_utf8_lossy(&covf.stderr)
    );
    assert!(String::from_utf8_lossy(&covf.stderr).contains("OVERFLOW"));
    assert!(!ovf_out.exists());

    fs::write(&ovf_out, b"KEEP_ME").unwrap();
    let covf2 = Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .arg("merge")
        .arg("--op")
        .arg("sum")
        .arg("-i")
        .arg(&pba)
        .arg(&pbb)
        .arg("-o")
        .arg(&ovf_out)
        .arg("--format-version")
        .arg("2")
        .output()
        .unwrap();
    assert_eq!(covf2.status.code(), Some(5));
    assert_eq!(fs::read(&ovf_out).unwrap(), b"KEEP_ME");

    // --format-version 3 keeps exact u64 4,294,967,296.
    let covf3 = Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .arg("merge")
        .arg("--op")
        .arg("sum")
        .arg("-i")
        .arg(&pba)
        .arg(&pbb)
        .arg("-o")
        .arg(&ovf_out)
        .arg("--format-version")
        .arg("3")
        .arg("--no-clobber")
        .output()
        .unwrap();
    assert_eq!(
        covf3.status.code(),
        Some(3),
        "NoClobber on existing file must exit 3"
    );
    assert_eq!(fs::read(&ovf_out).unwrap(), b"KEEP_ME");
}

#[test]
fn inline_count_and_large_arity_fd_limits_cli() {
    let tmp = TempDir::new().unwrap();
    let bin = env!("CARGO_BIN_EXE_rustkmer");

    // Non-canonical forward counting via inline count() with --no-canonical.
    let fa = tmp.path().join("fwd.fq");
    write_small_fastq(
        &fa,
        &[("ACGTACG".to_string(), 3), ("TTTTAAA".to_string(), 2)],
    );
    // Write expected forward DB via `rustkmer count` without -C for ground truth.
    let ground_db = tmp.path().join("ground_fwd.rkdb");
    assert!(Command::new(bin)
        .args(["count", "-k", "7", "-i"])
        .arg(&fa)
        .arg("-o")
        .arg(&ground_db)
        .arg("--format-version")
        .arg("3")
        .arg("-q")
        .status()
        .unwrap()
        .success());
    let expected_ground = read_db_pairs_u64(&ground_db).unwrap();

    // Pure inline count without -k must fail rc=2 USAGE_ERROR.
    let expr_pure = format!("multiply(2, count('{}'))", fa.display());
    let out_pure = tmp.path().join("pure_count.rkdb");
    let p1 = Command::new(bin)
        .args(["algebra", &expr_pure, "-o"])
        .arg(&out_pure)
        .output()
        .unwrap();
    assert_eq!(
        p1.status.code(),
        Some(2),
        "pure count without -k must exit 2"
    );
    assert!(!out_pure.exists());

    // With -k 7 --no-canonical -> exact 2x forward counts.
    let p2 = Command::new(bin)
        .args(["algebra", &expr_pure, "-o"])
        .arg(&out_pure)
        .args(["-k", "7", "--no-canonical", "--format-version", "3", "-q"])
        .status()
        .unwrap();
    assert!(p2.success());
    let want_2x: Vec<(u128, u64)> = expected_ground.iter().map(|&(k, c)| (k, c * 2)).collect();
    assert_eq!(read_db_pairs_u64(&out_pure).unwrap(), want_2x);

    // count() missing sequence file -> rc=4 INPUT_INVALID.
    let p_miss = Command::new(bin)
        .args(["algebra", "count('/no/such/reads_file.fq')", "-o"])
        .arg(tmp.path().join("miss.rkdb"))
        .args(["-k", "7"])
        .output()
        .unwrap();
    assert_eq!(p_miss.status.code(), Some(4));

    // merge --op sum with no -i at all -> rc=2 USAGE_ERROR.
    let p_no_i = Command::new(bin)
        .args(["merge", "--op", "sum", "-o"])
        .arg(tmp.path().join("noi.rkdb"))
        .output()
        .unwrap();
    assert_eq!(p_no_i.status.code(), Some(2));

    // 256 distinct leaf DB files under `ulimit -n 64` (proves zero persistent fd usage).
    #[cfg(unix)]
    {
        let mut counts1 = HashMap::new();
        counts1.insert("AAAAAAA".to_string(), 1u64);
        let shared = write_db_file(
            &tmp.path().join("shared_leaf.rkdb"),
            7,
            true,
            &counts1,
            3,
            false,
        );
        // Use 256 path arguments; many can be distinct hard links to exercise 256 distinct PathBuf keys.
        let mut leaf_args: Vec<String> = Vec::new();
        for i in 0..256 {
            let lp = tmp.path().join(format!("leaf_{i:03}.rkdb"));
            fs::hard_link(&shared, &lp).unwrap();
            leaf_args.push(lp.to_string_lossy().into_owned());
        }
        let big_out = tmp.path().join("n256_out.rkdb");
        let shell_script = "ulimit -n 64 && exec \"$@\"";
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(shell_script)
            .arg("sh")
            .arg(bin)
            .arg("merge")
            .arg("--op")
            .arg("sum");
        cmd.arg("-i");
        for la in &leaf_args {
            cmd.arg(la);
        }
        cmd.arg("-o")
            .arg(&big_out)
            .arg("--format-version")
            .arg("3")
            .arg("-q");
        let out = cmd.output().expect("run ulimit 64 merge 256 leaves");
        assert!(
            out.status.success(),
            "256-leaf merge under ulimit -n 64 failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            read_db_pairs_u64(&big_out).unwrap(),
            vec![(key_u128("AAAAAAA"), 256u64)]
        );
    }
}
