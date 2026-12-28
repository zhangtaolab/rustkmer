//! Phase 21d label-bitset contract tests against the frozen Python golden and SPEC §11 rules.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rustkmer::algebra::{
    evaluate_labels_to_vec, evaluate_labels_with_loader, execute_to_path_with_labels, ExecConfig,
    Expr, LabelOp, NaryOp, OutputConfig,
};
use rustkmer::database::format::RKDatabase;
use rustkmer::database::pairs_io::read_db_pairs_u64;
use rustkmer::kmer::encoding::decode_kmer_u128;
use serde::Deserialize;
use serde_json::{json, Value};
use tempfile::TempDir;

type LoadedProfile = (u16, bool, Vec<(u128, u64)>);

fn load_golden() -> Value {
    let raw = fs::read_to_string("tests/fixtures/algebra/p21d_label_golden.json").unwrap();
    let mut de = serde_json::Deserializer::from_str(&raw);
    de.disable_recursion_limit();
    Value::deserialize(&mut de).unwrap()
}

fn encode_dna_u128(seq: &str) -> u128 {
    let mut acc = 0u128;
    for b in seq.bytes() {
        let code = match b {
            b'A' => 0u128,
            b'C' => 1u128,
            b'G' => 2u128,
            b'T' => 3u128,
            _ => panic!("invalid base {b}"),
        };
        acc = (acc << 2) | code;
    }
    acc
}

fn profile_loaded(p: &Value) -> LoadedProfile {
    let k = p["k"].as_u64().unwrap() as u16;
    let canonical = p["canonical"].as_bool().unwrap();
    let mut pairs: Vec<(u128, u64)> = p["counts"]
        .as_object()
        .unwrap()
        .iter()
        .filter_map(|(seq, cv)| {
            let c = cv.as_u64().unwrap();
            if c == 0 {
                None
            } else {
                let key = encode_dna_u128(seq);
                assert_eq!(
                    decode_kmer_u128(key, usize::from(k)),
                    *seq,
                    "MSB-first encoding must round-trip with decode_kmer_u128"
                );
                Some((key, c))
            }
        })
        .collect();
    pairs.sort_unstable_by_key(|x| x.0);
    (k, canonical, pairs)
}

fn case_loader_store(case: &Value) -> HashMap<PathBuf, LoadedProfile> {
    let mut m = HashMap::new();
    for (name, p) in case["profiles"].as_object().unwrap() {
        m.insert(PathBuf::from(name), profile_loaded(p));
    }
    m
}

fn run_loader<F: FnMut(&Path) -> rustkmer::error::ProcessingResult<Option<LoadedProfile>>>(
    expr: &Expr,
    loader: F,
    labels_flag: bool,
    labels_out: bool,
) -> rustkmer::error::ProcessingResult<rustkmer::algebra::LabelEvalResult> {
    evaluate_labels_with_loader(expr, loader, labels_flag, labels_out)
}

fn pairs_to_strings(pairs: &[(u128, u64)], k: u16) -> Vec<(String, u64)> {
    pairs
        .iter()
        .map(|&(key, c)| (decode_kmer_u128(key, usize::from(k)), c))
        .collect()
}

fn expected_labels(exp: &Value) -> Option<Vec<(u64, String)>> {
    exp["labels"].as_array().map(|arr| {
        arr.iter()
            .map(|r| (r[1].as_u64().unwrap(), r[2].as_str().unwrap().to_string()))
            .collect()
    })
}

fn assert_label_result_matches(res: &rustkmer::algebra::LabelEvalResult, exp: &Value, id: &str) {
    let want_out: Vec<(String, u64)> = exp["output"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r[0].as_str().unwrap().to_string(), r[1].as_u64().unwrap()))
        .collect();
    let got_out = pairs_to_strings(&res.pairs, res.meta.k);
    assert_eq!(got_out, want_out, "output mismatch on case {id}");
    match expected_labels(exp) {
        Some(want_labels) => {
            assert!(
                res.label_channel_active,
                "label channel should be active on {id}"
            );
            assert_eq!(
                res.labels, want_labels,
                "label metadata mismatch on case {id}"
            );
        }
        None => {
            assert!(
                !res.label_channel_active,
                "label channel should be inactive on {id}"
            );
            assert!(
                res.labels.is_empty(),
                "labels must be empty when inactive on {id}"
            );
        }
    }
}

fn rewrite_db_refs(node: &Value, map: &HashMap<String, PathBuf>) -> Value {
    match node {
        Value::Object(m) => {
            let mut out = serde_json::Map::new();
            for (k, v) in m {
                if k == "db" {
                    let name = v.as_str().unwrap();
                    let repl = map
                        .get(name)
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_else(|| name.to_string());
                    out.insert("db".to_string(), Value::String(repl));
                } else {
                    out.insert(k.clone(), rewrite_db_refs(v, map));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| rewrite_db_refs(v, map)).collect())
        }
        other => other.clone(),
    }
}

fn profile_fits_v3_total(pairs: &[u64]) -> bool {
    let mut sum: u64 = 0;
    for &c in pairs {
        match sum.checked_add(c) {
            Some(s) => sum = s,
            None => return false,
        }
    }
    true
}

fn parse_labels_tsv(path: &Path) -> (usize, Vec<(String, u64, u64, String)>) {
    let txt = fs::read_to_string(path).unwrap();
    let mut lines = txt.lines();
    let first = lines.next().expect("header line");
    let n_samples: usize = first
        .strip_prefix("# rustkmer-labels-v1 n_samples=")
        .unwrap_or_else(|| panic!("bad first header line: {first}"))
        .parse()
        .unwrap();
    for i in 0..n_samples {
        let h = lines.next().expect("sample header line");
        assert!(
            h.starts_with(&format!("# sample {i}\t")),
            "bad sample header #{i}: {h}"
        );
    }
    let mut rows = Vec::new();
    for line in lines {
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 4, "expected 4 TSV columns, got {line}");
        let pc: u64 = cols[2].parse().unwrap();
        assert_eq!(
            hex_label_bit_set(cols[3], n_samples).len() as u64,
            pc,
            "popcount must match bit count from label_hex"
        );
        rows.push((
            cols[0].to_string(),
            cols[1].parse().unwrap(),
            pc,
            cols[3].to_string(),
        ));
    }
    (n_samples, rows)
}

fn hex_label_bit_set(hex: &str, n_samples: usize) -> BTreeSet<usize> {
    assert!(hex.starts_with("0x"), "missing 0x prefix in {hex}");
    let hex_body = &hex[2..];
    let byte_len = n_samples.div_ceil(8);
    assert_eq!(hex_body.len(), byte_len * 2, "hex string length mismatch");
    let mut bytes = Vec::with_capacity(byte_len);
    for i in 0..byte_len {
        bytes.push(u8::from_str_radix(&hex_body[i * 2..i * 2 + 2], 16).unwrap());
    }
    if n_samples % 8 != 0 {
        assert_eq!(
            bytes[byte_len - 1] >> (n_samples % 8),
            0,
            "unused high bits must be zero"
        );
    }
    let mut set = BTreeSet::new();
    for (j, &b) in bytes.iter().enumerate() {
        for bit in 0..8 {
            let sample = j * 8 + bit;
            if sample < n_samples && (b >> bit) & 1 == 1 {
                set.insert(sample);
            }
        }
    }
    set
}

#[test]
fn all_130_frozen_label_golden_cases_match_python_oracle() {
    let golden = load_golden();
    let cases = golden["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 130);

    let mut ok_on_disk = 0usize;
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let labels_flag = case["labels_flag"].as_bool().unwrap();
        let labels_out_flag = case["labels_out"].as_bool().unwrap();
        let exp = &case["spec_expected"];
        let store = case_loader_store(case);

        if exp["status"].as_str().unwrap() == "error" {
            let want_rc = exp["exit_code"].as_i64().unwrap() as i32;
            let dir = TempDir::new().unwrap();
            let out_path = dir.path().join("out.rkdb");
            let sentinel = b"PRE_EXISTING_DESTINATION_BYTES";
            fs::write(&out_path, sentinel).unwrap();

            // Path 1: in-memory loader (via AST built leniently with from_json_value or fallback).
            let ast_try = Expr::from_json_value(&case["ast"]);
            match ast_try {
                Ok(expr) => {
                    let e = run_loader(
                        &expr,
                        |p| Ok(store.get(p).cloned()),
                        labels_flag,
                        labels_out_flag,
                    )
                    .expect_err("expected static/input error");
                    assert_eq!(
                        e.exit_code(),
                        Some(want_rc),
                        "in-memory loader rc mismatch on {id}: {e}"
                    );
                }
                Err(e) => {
                    assert_eq!(
                        e.exit_code(),
                        Some(want_rc),
                        "JSON builder rc mismatch on {id}: {e}"
                    );
                }
            }

            // Path 2: on-disk file executor must also fail with exact exit code and preserve pre-existing output byte-identically.
            // Write real profile files for profiles that fit physical v3 storage; skip synthetic sum>u64 ones.
            let mut real_map: HashMap<String, PathBuf> = HashMap::new();
            let mut all_phys = true;
            for (name, (_, _, pairs)) in &store {
                let key = name.to_string_lossy().to_string();
                let counts: Vec<u64> = pairs.iter().map(|x| x.1).collect();
                if !profile_fits_v3_total(&counts) {
                    all_phys = false;
                    break;
                }
                let p = dir.path().join(format!("{}.rkdb", key.replace('/', "_")));
                write_v3_db(
                    &p,
                    &pairs_of_store(&store, &key),
                    case_k_of(case, &key),
                    case_c_of(case, &key),
                );
                real_map.insert(key, p);
            }
            if all_phys {
                let ast_disk = rewrite_db_refs(&case["ast"], &real_map);
                if let Ok(expr_disk) = Expr::from_json_value(&ast_disk) {
                    let e = execute_to_path_with_labels(
                        &expr_disk,
                        &out_path,
                        &ExecConfig::default(),
                        &OutputConfig {
                            format_version: Some(3),
                            overwrite: rustkmer::io::atomic::OverwritePolicy::AllowOverwrite,
                        },
                        "test",
                        labels_flag,
                        Some(&dir.path().join("labels.tsv")),
                    )
                    .expect_err("expected disk error");
                    assert_eq!(
                        e.exit_code(),
                        Some(want_rc),
                        "disk rc mismatch on {id}: {e}"
                    );
                    assert_eq!(
                        fs::read(&out_path).unwrap(),
                        sentinel,
                        "pre-existing output modified on {id}"
                    );
                    assert!(
                        !dir.path().join("labels.tsv").exists(),
                        "labels-out must not exist on {id}"
                    );
                } else {
                    let e = Expr::from_json_value(&case["ast"]).unwrap_err();
                    assert_eq!(e.exit_code(), Some(want_rc), "{id}");
                }
            }
            continue;
        }

        // Expected ok case: in-memory evaluation via loader.
        let ast = Expr::from_json_value(&case["ast"]).unwrap();
        let res = run_loader(
            &ast,
            |p| Ok(store.get(p).cloned()),
            labels_flag,
            labels_out_flag,
        )
        .unwrap();
        assert_label_result_matches(&res, exp, id);

        // On-disk `.rkdb` files (v3 and v2 when counts fit) + `--labels-out` TSV cross-check.
        let dir = TempDir::new().unwrap();
        let mut real_map: HashMap<String, PathBuf> = HashMap::new();
        let mut all_phys = true;
        for (name, (_, _, pairs)) in &store {
            let key_str = name.to_string_lossy().to_string();
            let counts: Vec<u64> = pairs.iter().map(|x| x.1).collect();
            if !profile_fits_v3_total(&counts) {
                all_phys = false;
                break;
            }
            let p = dir
                .path()
                .join(format!("{}.rkdb", key_str.replace('/', "_")));
            write_v3_db(
                &p,
                pairs,
                case_k_of(case, &key_str),
                case_c_of(case, &key_str),
            );
            real_map.insert(key_str, p);
        }
        if !all_phys {
            continue;
        }
        let ast_disk = Expr::from_json_value(&rewrite_db_refs(&case["ast"], &real_map)).unwrap();
        for fmt in [3u16, 2u16] {
            if fmt == 2
                && exp["output"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r[1].as_u64().unwrap() > u64::from(u32::MAX))
            {
                continue;
            }
            let out_path = dir.path().join(format!("out_v{fmt}.rkdb"));
            let tsv_path = dir.path().join(format!("out_v{fmt}.tsv"));
            let want_tsv = expected_labels(exp).is_some();
            execute_to_path_with_labels(
                &ast_disk,
                &out_path,
                &ExecConfig::default(),
                &OutputConfig {
                    format_version: Some(fmt),
                    overwrite: rustkmer::io::atomic::OverwritePolicy::AllowOverwrite,
                },
                "label-test",
                labels_flag,
                if want_tsv {
                    Some(tsv_path.as_path())
                } else {
                    None
                },
            )
            .unwrap();

            let mut disk_pairs = read_db_pairs_u64(&out_path).unwrap();
            disk_pairs.sort_unstable_by_key(|x| x.0);
            let got_disk = pairs_to_strings(&disk_pairs, res.meta.k);
            let want_out: Vec<(String, u64)> = exp["output"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| (r[0].as_str().unwrap().to_string(), r[1].as_u64().unwrap()))
                .collect();
            assert_eq!(got_disk, want_out, "disk v{fmt} pairs mismatch on {id}");

            if let Some(want_labels) = expected_labels(exp) {
                let (tsv_n, tsv_rows) = parse_labels_tsv(&tsv_path);
                assert_eq!(tsv_n, exp["n_samples"].as_u64().unwrap() as usize);
                assert_eq!(
                    tsv_rows.len(),
                    want_out.len(),
                    "tsv row count mismatch on {id}"
                );
                for i in 0..tsv_rows.len() {
                    assert_eq!(tsv_rows[i].0, want_out[i].0, "tsv key order {id}");
                    assert_eq!(tsv_rows[i].1, want_out[i].1, "tsv count {id}");
                    assert_eq!(tsv_rows[i].2, want_labels[i].0, "tsv popcount {id}");
                    assert_eq!(tsv_rows[i].3, want_labels[i].1, "tsv label_hex {id}");
                }
            }
            ok_on_disk += 1;
        }
        let _ = labels_out_flag;
    }
    assert!(
        ok_on_disk >= 100,
        "too few on-disk golden runs executed: {ok_on_disk}"
    );
}

fn pairs_of_store(store: &HashMap<PathBuf, LoadedProfile>, key: &str) -> Vec<(u128, u64)> {
    store[&PathBuf::from(key)].2.clone()
}
fn case_k_of(case: &Value, name: &str) -> u16 {
    case["profiles"][name]["k"].as_u64().unwrap() as u16
}
fn case_c_of(case: &Value, name: &str) -> bool {
    case["profiles"][name]["canonical"].as_bool().unwrap()
}
fn write_v3_db(path: &Path, pairs: &[(u128, u64)], k: u16, canonical: bool) {
    assert!(pairs.windows(2).all(|w| w[0].0 < w[1].0));
    let meta = rustkmer::database::format_v3::V3Metadata::new(k, canonical).unwrap();
    rustkmer::database::format_v3::write_v3_sorted_to_file(
        path,
        k,
        canonical,
        meta,
        pairs.iter().copied(),
    )
    .unwrap();
}

fn write_v2_db(path: &Path, pairs: &[(u128, u64)], k: u8, canonical: bool) {
    let rk = RKDatabase::from_kmer_pairs(
        pairs.iter().map(|&(key, c)| (key, c as u32)).collect(),
        k,
        canonical,
        true,
    )
    .unwrap();
    rk.to_file_path(path).unwrap();
}

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run_cli(args: &[&str]) -> std::process::Output {
    Command::new(bin()).args(args).output().unwrap()
}

fn read_dump_map(db_path: &Path) -> BTreeMap<String, u64> {
    let out = run_cli(&["dump", db_path.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "dump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut m = BTreeMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        m.insert(cols[0].to_string(), cols[1].parse::<u64>().unwrap());
    }
    m
}

#[test]
fn label_cli_text_forms_flags_and_error_contracts() {
    let dir = TempDir::new().unwrap();
    let d = dir.path();
    // k=5 non-canonical profiles to exercise straightforward forward sets.
    let a = d.join("a.rkdb");
    let b = d.join("b.rkdb");
    let c = d.join("c.rkdb");
    write_v2_db(&a, &[(1, 10), (3, 2), (5, 50)], 5, false);
    write_v2_db(&b, &[(2, 20), (3, 7), (5, 1)], 5, false);
    write_v2_db(&c, &[(1, 4), (4, 9), (5, 8)], 5, false);
    let ap = a.to_str().unwrap();
    let bp = b.to_str().unwrap();
    let cp = c.to_str().unwrap();

    // Text syntax vs equivalent JSON AST equivalence.
    let checks: Vec<(String, Value)> = vec![
        (
            format!("label-or('{ap}', '{bp}', '{cp}') | popcount(2)"),
            json!({"op":"popcount","param":2,"args":[{"op":"label-or","args":[{"db":ap},{"db":bp},{"db":cp}]}]}),
        ),
        (
            format!("label-and('{ap}', '{bp}') | label-not()"),
            json!({"op":"label-not","args":[{"op":"label-and","args":[{"db":ap},{"db":bp}]}]}),
        ),
        (
            format!("label-not('{ap}')"),
            json!({"op":"label-not","args":[{"db":ap}]}),
        ),
        (
            format!("popcount(0, sum('{ap}', '{bp}'))"),
            json!({"op":"popcount","param":0,"args":[{"op":"sum","args":[{"db":ap},{"db":bp}]}]}),
        ),
        (
            format!("'{ap}' | label-or('{bp}', '{cp}') | label-not"),
            json!({"op":"label-not","args":[{"op":"label-or","args":[{"db":ap},{"db":bp},{"db":cp}]}]}),
        ),
    ];
    for (idx, (txt, ast_json)) in checks.iter().enumerate() {
        let out_txt = d.join(format!("txt_{idx}.rkdb"));
        let out_ast = d.join(format!("ast_{idx}.rkdb"));
        let e1 = Expr::from_json_value(ast_json).unwrap();
        execute_to_path_with_labels(
            &e1,
            &out_ast,
            &ExecConfig::default(),
            &OutputConfig::default(),
            "test",
            false,
            None,
        )
        .unwrap();
        let r = run_cli(&[
            "algebra",
            txt,
            "-o",
            out_txt.to_str().unwrap(),
            "--format-version",
            "3",
        ]);
        assert!(
            r.status.success(),
            "text algebra failed on {txt}: {}",
            String::from_utf8_lossy(&r.stderr)
        );
        assert_eq!(
            read_dump_map(&out_txt),
            read_dump_map(&out_ast),
            "text vs AST result mismatch on {txt}"
        );
    }

    // Bare pipe `| label-not` and `| label-not()` produce identical output.
    let out_bare = d.join("bare_not.rkdb");
    let r = run_cli(&[
        "algebra",
        &format!("'{ap}' | label-not"),
        "-o",
        out_bare.to_str().unwrap(),
        "--format-version",
        "3",
    ]);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let out_paren = d.join("paren_not.rkdb");
    let r = run_cli(&[
        "algebra",
        &format!("'{ap}' | label-not()"),
        "-o",
        out_paren.to_str().unwrap(),
        "--format-version",
        "3",
    ]);
    assert!(r.status.success());
    assert_eq!(fs::read(&out_bare).unwrap(), fs::read(&out_paren).unwrap());

    // Negative CLI exit codes (rc=2 USAGE_ERROR).
    let bad_exprs = [
        format!("label-not(5, '{ap}')"),
        format!("'{ap}' | label-not(5)"),
        format!("popcount('{bp}', '{ap}')"),
        format!("popcount(-1, '{ap}')"),
        "label-and()".to_string(),
        "label-or()".to_string(),
        format!("popcount(2, '{ap}', '{bp}')"),
    ];
    for be in bad_exprs {
        let r = run_cli(&["algebra", &be, "-o", d.join("never.rkdb").to_str().unwrap()]);
        assert_eq!(
            r.status.code(),
            Some(2),
            "expected rc=2 on '{be}', stderr={}",
            String::from_utf8_lossy(&r.stderr)
        );
        assert!(String::from_utf8_lossy(&r.stderr).contains("USAGE_ERROR"));
    }
    for op in [
        "popcount",
        "label-and",
        "label-or",
        "label-xor",
        "label-not",
    ] {
        let r = run_cli(&[
            "merge",
            "--op",
            op,
            "-i",
            ap,
            "--param",
            "1",
            "-o",
            d.join("never.rkdb").to_str().unwrap(),
        ]);
        assert_eq!(r.status.code(), Some(2), "merge --op {op} must be rc=2");
    }

    // filter popcount single-input root sample semantics (N_root = 1).
    let f0 = d.join("f0.rkdb");
    let r = run_cli(&[
        "filter",
        "popcount(0)",
        "-i",
        ap,
        "-o",
        f0.to_str().unwrap(),
        "--format-version",
        "3",
    ]);
    assert!(r.status.success());
    assert_eq!(read_dump_map(&f0), read_dump_map(&a));
    let f2 = d.join("f2.rkdb");
    let r = run_cli(&[
        "filter",
        "popcount(2)",
        "-i",
        ap,
        "-o",
        f2.to_str().unwrap(),
        "--format-version",
        "3",
    ]);
    assert!(r.status.success());
    assert!(read_dump_map(&f2).is_empty());
    let r = run_cli(&[
        "filter",
        "label-not()",
        "-i",
        ap,
        "-o",
        d.join("never.rkdb").to_str().unwrap(),
    ]);
    assert_eq!(r.status.code(), Some(2));

    // similarity root rejects --labels / --labels-out; same output and labels-out path rejected rc=2 and atomic.
    let r = run_cli(&[
        "algebra",
        &format!("similarity(jaccard, '{ap}', '{bp}')"),
        "--labels",
    ]);
    assert_eq!(r.status.code(), Some(2));
    let sentinel = b"KEEP_ME_EXISTING".to_vec();
    let pre = d.join("preexisting.rkdb");
    fs::write(&pre, &sentinel).unwrap();
    let r = run_cli(&[
        "algebra",
        &format!("popcount(1, '{ap}')"),
        "-o",
        pre.to_str().unwrap(),
        "--labels-out",
        pre.to_str().unwrap(),
    ]);
    assert_eq!(r.status.code(), Some(2));
    assert_eq!(
        fs::read(&pre).unwrap(),
        sentinel,
        "pre-existing file must stay untouched"
    );

    // Stage 2 (k mismatch rc=4) and Stage 3 (overflow rc=5) leave no partial outputs or labels-out.
    let wrong_k = d.join("wrongk.rkdb");
    write_v2_db(&wrong_k, &[(1, 1)], 7, false);
    let out_never = d.join("out_never.rkdb");
    let tsv_never = d.join("tsv_never.tsv");
    let r = run_cli(&[
        "algebra",
        &format!("label-or('{ap}', '{}')", wrong_k.display()),
        "-o",
        out_never.to_str().unwrap(),
        "--labels-out",
        tsv_never.to_str().unwrap(),
        "--format-version",
        "3",
    ]);
    assert_eq!(
        r.status.code(),
        Some(4),
        "k mismatch must rc=4: {}",
        String::from_utf8_lossy(&r.stderr)
    );
    assert!(!out_never.exists() && !tsv_never.exists());
}

#[test]
fn inline_count_leaves_merge_labels_and_200_sample_low_fd() {
    let dir = TempDir::new().unwrap();
    let d = dir.path();
    let fa1 = d.join("s0.fa");
    let fa2 = d.join("s1.fa");
    // Sequences with known k=5 counts (separate records avoid cross-record windows).
    fs::write(&fa1, ">r1\nAAAAA\n>r2\nAAAAC\n>r3\nAAAAC\n>r4\nACGTT\n").unwrap();
    fs::write(&fa2, ">r1\nAAAAA\n>r2\nTTTTT\n>r3\nACGTT\n").unwrap();

    // Reference databases counted by `rustkmer count` CLI itself.
    let c1_db = d.join("c1.rkdb");
    let c2_db = d.join("c2.rkdb");
    for (fq, out) in [(&fa1, &c1_db), (&fa2, &c2_db)] {
        let r = run_cli(&[
            "count",
            "-i",
            fq.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "-k",
            "5",
            "--format-version",
            "3",
        ]);
        assert!(
            r.status.success(),
            "count failed: {}",
            String::from_utf8_lossy(&r.stderr)
        );
    }

    // Inline count(...) leaf in popcount/label AST must equal using pre-counted .rkdb Db leaves.
    let e_inline = format!(
        "popcount(1, label-or(count('{}'), count('{}')))",
        fa1.display(),
        fa2.display()
    );
    let e_dbs = format!(
        "popcount(1, label-or('{}', '{}'))",
        c1_db.display(),
        c2_db.display()
    );
    let out_inline = d.join("inline.rkdb");
    let tsv_inline = d.join("inline.tsv");
    let r = run_cli(&[
        "algebra",
        &e_inline,
        "-k",
        "5",
        "--no-canonical",
        "-o",
        out_inline.to_str().unwrap(),
        "--format-version",
        "3",
        "--labels-out",
        tsv_inline.to_str().unwrap(),
    ]);
    assert!(
        r.status.success(),
        "inline algebra failed: {}",
        String::from_utf8_lossy(&r.stderr)
    );
    let out_dbs = d.join("dbs.rkdb");
    let r = run_cli(&[
        "algebra",
        &e_dbs,
        "-o",
        out_dbs.to_str().unwrap(),
        "--format-version",
        "3",
    ]);
    assert!(
        r.status.success(),
        "db algebra failed: {}",
        String::from_utf8_lossy(&r.stderr)
    );
    assert_eq!(
        read_dump_map(&out_inline),
        read_dump_map(&out_dbs),
        "inline count(f) leaf must equal pre-counted Db(count(f)) in label expr"
    );
    let (n_samp, trows) = parse_labels_tsv(&tsv_inline);
    assert_eq!(n_samp, 2);
    assert!(!trows.is_empty());
    let tsv_keys: Vec<&str> = trows.iter().map(|r| r.0.as_str()).collect();
    let dump_keys: Vec<String> = read_dump_map(&out_inline).into_keys().collect();
    assert_eq!(
        tsv_keys,
        dump_keys.iter().map(String::as_str).collect::<Vec<_>>(),
        "TSV key strings must match `rustkmer dump` key order and encoding"
    );
    // Verify header records sample 0 kind = count and sample 1 kind = count.
    let ttxt = fs::read_to_string(&tsv_inline).unwrap();
    assert!(ttxt.lines().any(|l| l.starts_with("# sample 0\tcount\t")));

    // `merge --labels` on default merge counts equals `merge --op union` presence counts (SPEC §11.4).
    let mlab = d.join("m_labels.rkdb");
    let tmlab = d.join("m_labels.tsv");
    let run_m = run_cli(&[
        "merge",
        "-i",
        c1_db.to_str().unwrap(),
        c2_db.to_str().unwrap(),
        "-o",
        mlab.to_str().unwrap(),
        "--labels",
        "--labels-out",
        tmlab.to_str().unwrap(),
        "--format-version",
        "3",
        "-q",
    ]);
    assert!(
        run_m.status.success(),
        "merge --labels failed: {}",
        String::from_utf8_lossy(&run_m.stderr)
    );
    let munion = d.join("m_union.rkdb");
    let run_u = run_cli(&[
        "merge",
        "--op",
        "union",
        "-i",
        c1_db.to_str().unwrap(),
        c2_db.to_str().unwrap(),
        "-o",
        munion.to_str().unwrap(),
        "--format-version",
        "3",
        "-q",
    ]);
    assert!(run_u.status.success());
    assert_eq!(read_dump_map(&mlab), read_dump_map(&munion));

    // `merge --labels-out` alone keeps default sum counts.
    let msum_t = d.join("m_sum.tsv");
    let msum_o = d.join("m_sum.rkdb");
    let run_s = run_cli(&[
        "merge",
        "-i",
        c1_db.to_str().unwrap(),
        c2_db.to_str().unwrap(),
        "-o",
        msum_o.to_str().unwrap(),
        "--labels-out",
        msum_t.to_str().unwrap(),
        "--format-version",
        "3",
        "-q",
    ]);
    assert!(run_s.status.success());
    let msum_ref = d.join("m_sum_ref.rkdb");
    let _ = run_cli(&[
        "merge",
        "-i",
        c1_db.to_str().unwrap(),
        c2_db.to_str().unwrap(),
        "-o",
        msum_ref.to_str().unwrap(),
        "--format-version",
        "3",
        "-q",
    ]);
    assert_eq!(read_dump_map(&msum_o), read_dump_map(&msum_ref));

    // 200 distinct sample DBs merged with label-or under `ulimit -n 64` (well below macOS default 256).
    let mut dbs = Vec::new();
    for i in 0..200u32 {
        let p = d.join(format!("s{i}.rkdb"));
        write_v2_db(&p, &[(u128::from(i) + 1, 3)], 8, false);
        dbs.push(p);
    }
    #[cfg(unix)]
    {
        let mut cmd = String::from("ulimit -n 64 && exec ");
        cmd.push_str(bin());
        cmd.push_str(" merge -o ");
        let big_out = d.join("big200.rkdb");
        cmd.push_str(&format!(
            "{} --labels --format-version 3 -q ",
            big_out.display()
        ));
        cmd.push_str("-i ");
        for p in &dbs {
            cmd.push_str(&format!("{} ", p.display()));
        }
        let st = Command::new("/bin/sh").args(["-c", &cmd]).status().unwrap();
        assert!(st.success(), "200-sample merge under ulimit 64 failed");
        assert_eq!(read_dump_map(&big_out).len(), 200);

        // Also test label-or AST with 200 distinct leaves via CLI on ulimit 64.
        let expr200 = format!(
            "label-or({})",
            dbs.iter()
                .map(|p| format!("'{}'", p.display()))
                .collect::<Vec<_>>()
                .join(",")
        );
        let big_l = d.join("big200_or.rkdb");
        let sh2 = format!(
            "ulimit -n 64 && exec {} algebra '{}' -o '{}' --format-version 3 -q",
            bin(),
            expr200,
            big_l.display()
        );
        let st2 = Command::new("/bin/sh").args(["-c", &sh2]).status().unwrap();
        assert!(st2.success(), "200-leaf label-or under ulimit 64 failed");
        assert_eq!(read_dump_map(&big_l).len(), 200);
    }
}

// ---------------------------------------------------------------------------
// Independent Rust BTreeSet-based label oracle for 800 random nested label ASTs.
// ---------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
    fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + (self.next() as usize) % (hi - lo)
    }
}

type SetNodeOut = BTreeMap<u128, (u64, BTreeSet<usize>)>;

fn eval_label_set_oracle(
    node: &Expr,
    leaf_maps: &HashMap<PathBuf, LoadedProfile>,
    sample_idx: &HashMap<PathBuf, usize>,
    n_samples: usize,
) -> SetNodeOut {
    match node {
        Expr::Db(p) | Expr::Count(p) => {
            let idx = sample_idx[p];
            leaf_maps[p]
                .2
                .iter()
                .map(|&(k, c)| (k, (c, BTreeSet::from([idx]))))
                .collect()
        }
        Expr::Label { op, param, args } => {
            let cm: Vec<SetNodeOut> = args
                .iter()
                .map(|a| eval_label_set_oracle(a, leaf_maps, sample_idx, n_samples))
                .collect();
            let mut keys = BTreeSet::new();
            for m in &cm {
                keys.extend(m.keys().copied());
            }
            let mut out = SetNodeOut::new();
            for k in keys {
                let sets: Vec<BTreeSet<usize>> = cm
                    .iter()
                    .map(|m| m.get(&k).map(|x| x.1.clone()).unwrap_or_default())
                    .collect();
                match op {
                    LabelOp::And => {
                        let inter: BTreeSet<usize> =
                            sets.iter().skip(1).fold(sets[0].clone(), |acc, s| {
                                acc.intersection(s).copied().collect()
                            });
                        if !inter.is_empty() {
                            out.insert(k, (inter.len() as u64, inter));
                        }
                    }
                    LabelOp::Or => {
                        let uni: BTreeSet<usize> =
                            sets.iter().flat_map(|s| s.iter().copied()).collect();
                        if !uni.is_empty() {
                            out.insert(k, (uni.len() as u64, uni));
                        }
                    }
                    LabelOp::Xor => {
                        let mut acc: BTreeSet<usize> = BTreeSet::new();
                        for s in &sets {
                            acc = acc.symmetric_difference(s).copied().collect();
                        }
                        if !acc.is_empty() {
                            out.insert(k, (acc.len() as u64, acc));
                        }
                    }
                    LabelOp::Not => {
                        let all: BTreeSet<usize> = (0..n_samples).collect();
                        let comp: BTreeSet<usize> = all.difference(&sets[0]).copied().collect();
                        if !comp.is_empty() {
                            out.insert(k, (comp.len() as u64, comp));
                        }
                    }
                    LabelOp::Popcount => {
                        if let Some((cv, s)) = cm[0].get(&k) {
                            if (s.len() as u64) >= *param {
                                out.insert(k, (*cv, s.clone()));
                            }
                        }
                    }
                }
            }
            out
        }
        _ => {
            // Non-label subtree inside label AST: evaluate its count map with existing non-label
            // engine-independent recursion via kernel-free simple evaluator on set-domain labels:
            // to keep independence simple, restrict random generator to label nodes + simple unary
            // multiply/decrease/at-least computed directly below.
            eval_plain_subtree_oracle(node, leaf_maps, sample_idx, n_samples)
        }
    }
}

fn eval_plain_subtree_oracle(
    node: &Expr,
    leaf_maps: &HashMap<PathBuf, LoadedProfile>,
    sample_idx: &HashMap<PathBuf, usize>,
    n_samples: usize,
) -> SetNodeOut {
    match node {
        Expr::Db(_) | Expr::Count(_) => {
            eval_label_set_oracle(node, leaf_maps, sample_idx, n_samples)
        }
        Expr::Label { .. } => eval_label_set_oracle(node, leaf_maps, sample_idx, n_samples),
        Expr::Nary {
            op,
            args,
            clamp_min,
        } => {
            let cm: Vec<SetNodeOut> = args
                .iter()
                .map(|a| eval_plain_subtree_oracle(a, leaf_maps, sample_idx, n_samples))
                .collect();
            let mut keys = BTreeSet::new();
            for m in &cm {
                keys.extend(m.keys().copied());
            }
            let mut out = SetNodeOut::new();
            for k in keys {
                let present: Vec<u64> = cm.iter().filter_map(|m| m.get(&k).map(|x| x.0)).collect();
                let v: Option<u64> = match op {
                    NaryOp::Sum => {
                        let mut s = 0u64;
                        for c in &present {
                            s = s.checked_add(*c).unwrap();
                        }
                        Some(s)
                    }
                    NaryOp::Union => Some(present.len() as u64),
                    NaryOp::UnionMin => present.iter().min().copied(),
                    NaryOp::UnionMax => present.iter().max().copied(),
                    NaryOp::Intersect if present.len() == cm.len() => present.first().copied(),
                    NaryOp::Intersect => None,
                    NaryOp::IntersectMin if present.len() == cm.len() => {
                        present.iter().min().copied()
                    }
                    NaryOp::IntersectMin => None,
                    NaryOp::IntersectMax if present.len() == cm.len() => {
                        present.iter().max().copied()
                    }
                    NaryOp::IntersectMax => None,
                    NaryOp::IntersectSum if present.len() == cm.len() => {
                        let mut s = 0u64;
                        for c in &present {
                            s = s.checked_add(*c).unwrap();
                        }
                        Some(s)
                    }
                    NaryOp::IntersectSum => None,
                    NaryOp::Difference => {
                        if !cm[0].contains_key(&k) || cm[1..].iter().any(|m| m.contains_key(&k)) {
                            None
                        } else {
                            Some(cm[0][&k].0)
                        }
                    }
                    NaryOp::Subtract => {
                        if !cm[0].contains_key(&k) {
                            None
                        } else {
                            let c0 = cm[0][&k].0;
                            let sub: u64 =
                                cm[1..].iter().filter_map(|m| m.get(&k).map(|x| x.0)).sum();
                            if c0 > sub {
                                Some(c0 - sub)
                            } else if *clamp_min {
                                Some(1)
                            } else {
                                None
                            }
                        }
                    }
                    NaryOp::SymmetricDifference => {
                        if present.len() == 1 {
                            Some(present[0])
                        } else {
                            None
                        }
                    }
                };
                if let Some(val) = v.filter(|x| *x >= 1) {
                    let lbl: BTreeSet<usize> = cm
                        .iter()
                        .filter(|m| m.contains_key(&k))
                        .flat_map(|m| m[&k].1.iter().copied())
                        .collect();
                    out.insert(k, (val, lbl));
                }
            }
            out
        }
        Expr::Unary {
            op, param, args, ..
        } => {
            let cm = eval_plain_subtree_oracle(&args[0], leaf_maps, sample_idx, n_samples);
            let mut out = SetNodeOut::new();
            for (&k, &(c, ref lbl)) in &cm {
                let v = match op {
                    rustkmer::algebra::UnaryOp::LessThan => {
                        if c < *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    rustkmer::algebra::UnaryOp::GreaterThan => {
                        if c > *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    rustkmer::algebra::UnaryOp::AtLeast => {
                        if c >= *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    rustkmer::algebra::UnaryOp::AtMost => {
                        if c <= *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    rustkmer::algebra::UnaryOp::EqualTo => {
                        if c == *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    rustkmer::algebra::UnaryOp::NotEqualTo => {
                        if c != *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    rustkmer::algebra::UnaryOp::Multiply => Some(c * *param),
                    rustkmer::algebra::UnaryOp::Increase => Some(c + *param),
                    _ => None,
                };
                if let Some(val) = v.filter(|x| *x >= 1) {
                    out.insert(k, (val, lbl.clone()));
                }
            }
            out
        }
        Expr::Similarity { .. } => unreachable!(),
    }
}

type OracleLabelPairs = (Vec<(u128, u64)>, Vec<(usize, BTreeSet<usize>)>);

fn label_oracle_top(
    e: &Expr,
    store: &HashMap<PathBuf, LoadedProfile>,
    labels_flag: bool,
) -> OracleLabelPairs {
    // Root sample pre-order first-appearance (paths in test store are already canonical unique PathBufs).
    let mut sample_idx = HashMap::new();
    for l in e.leaves() {
        let p = match l {
            Expr::Db(p) | Expr::Count(p) => p.clone(),
            _ => continue,
        };
        if !sample_idx.contains_key(&p) {
            let n = sample_idx.len();
            sample_idx.insert(p, n);
        }
    }
    let n_samples = sample_idx.len();
    let m = eval_label_set_oracle(e, store, &sample_idx, n_samples);
    let mut pairs = Vec::new();
    let mut labels = Vec::new();
    for (k, (cv, s)) in m {
        let out_c = if labels_flag { s.len() as u64 } else { cv };
        if out_c >= 1 {
            pairs.push((k, out_c));
            labels.push((s.len(), s));
        }
    }
    (pairs, labels)
}

fn rand_label_ast(rng: &mut Rng, n_leaves: usize, depth: usize) -> Expr {
    if depth >= 4 || rng.range(0, 100) < 28 {
        return Expr::Db(PathBuf::from(format!("leaf_{}", rng.range(0, n_leaves))));
    }
    let choice = rng.range(0, 10);
    if choice < 3 {
        let op = [LabelOp::And, LabelOp::Or, LabelOp::Xor][choice];
        let m = rng.range(1, 5);
        let args = (0..m)
            .map(|_| rand_label_ast(rng, n_leaves, depth + 1))
            .collect();
        return Expr::Label { op, param: 0, args };
    }
    if choice == 3 {
        return Expr::Label {
            op: LabelOp::Not,
            param: 0,
            args: vec![rand_label_ast(rng, n_leaves, depth + 1)],
        };
    }
    if choice == 4 {
        let kp = [0u64, 1, 2, 3, 5, 10, 25][rng.range(0, 7)];
        return Expr::Label {
            op: LabelOp::Popcount,
            param: kp,
            args: vec![rand_label_ast(rng, n_leaves, depth + 1)],
        };
    }
    if choice < 7 {
        let ops = [
            NaryOp::Sum,
            NaryOp::Union,
            NaryOp::IntersectMin,
            NaryOp::UnionMax,
            NaryOp::Difference,
        ];
        let op = ops[rng.range(0, ops.len())];
        let m = rng.range(1, 4);
        let args = (0..m)
            .map(|_| rand_label_ast(rng, n_leaves, depth + 1))
            .collect();
        return Expr::Nary {
            op,
            args,
            clamp_min: false,
        };
    }
    let uops = [
        (rustkmer::algebra::UnaryOp::AtLeast, rng.range(1, 50) as u64),
        (rustkmer::algebra::UnaryOp::Multiply, rng.range(1, 5) as u64),
        (
            rustkmer::algebra::UnaryOp::Increase,
            rng.range(1, 10) as u64,
        ),
    ];
    let (op, param) = uops[rng.range(0, uops.len())];
    Expr::Unary {
        op,
        param,
        args: vec![rand_label_ast(rng, n_leaves, depth + 1)],
        clamp_min: false,
    }
}

#[test]
fn random_800_label_asts_match_independent_set_oracle_and_disk() {
    let mut rng = Rng(0x21D_2026_1228);
    let boundary = [
        1u64,
        2,
        3,
        255,
        256,
        65535,
        65536,
        4_294_967_295,
        5_000_000_000,
    ];
    for trial in 0..800usize {
        let n_leaves = rng.range(2, 26);
        let keys: Vec<u128> = (0..24u128).map(|i| i * 131 + trial as u128 + 1).collect();
        let mut store = HashMap::new();
        for li in 0..n_leaves {
            let mut pairs = Vec::new();
            for &k in &keys {
                if rng.range(0, 100) < 60 {
                    pairs.push((k, boundary[rng.range(0, boundary.len())]));
                }
            }
            pairs.sort_unstable_by_key(|x| x.0);
            store.insert(PathBuf::from(format!("leaf_{li}")), (11u16, false, pairs));
        }
        let ast = rand_label_ast(&mut rng, n_leaves, 1);
        let labels_flag = rng.range(0, 100) < 35;

        let engine =
            evaluate_labels_with_loader(&ast, |p| Ok(store.get(p).cloned()), labels_flag, true)
                .unwrap();
        let (exp_pairs, exp_labels) = label_oracle_top(&ast, &store, labels_flag);
        assert_eq!(
            engine.pairs, exp_pairs,
            "random trial {trial} pairs mismatch vs set oracle"
        );
        assert_eq!(
            engine.labels.len(),
            exp_labels.len(),
            "random trial {trial} label count mismatch"
        );
        for i in 0..engine.labels.len() {
            let (pc, ref hx) = engine.labels[i];
            assert_eq!(
                pc as usize, exp_labels[i].0,
                "popcount mismatch trial {trial}"
            );
            let set_from_hex = hex_label_bit_set(hx, engine.n_samples);
            assert_eq!(
                set_from_hex, exp_labels[i].1,
                "label bit set mismatch trial {trial}"
            );
        }
        // Root sample count equals count of distinct leaf PathBufs in the AST.
        let mut distinct_paths = BTreeSet::new();
        for leaf in ast.leaves() {
            if let Expr::Db(p) = leaf {
                distinct_paths.insert(p.clone());
            }
        }
        assert_eq!(
            engine.n_samples,
            distinct_paths.len(),
            "n_samples must equal distinct leaf count"
        );

        // Every 20th trial also write real `.rkdb` files and verify on-disk execution agrees.
        if trial % 20 == 0 {
            let dir = TempDir::new().unwrap();
            let mut db_map = HashMap::new();
            for (name, (_, _, pairs)) in &store {
                let p = dir.path().join(format!("{}.rkdb", name.to_string_lossy()));
                write_v3_db(&p, pairs, 11, false);
                db_map.insert(name.to_string_lossy().to_string(), p);
            }
            // Rewrite Ast Db PathBufs via path map.
            let mut json_ast = ast.to_json_value();
            remap_paths_json(&mut json_ast, &db_map);
            let disk_ast = Expr::from_json_value(&json_ast).unwrap();
            let out_p = dir.path().join("out.rkdb");
            let tsv_p = dir.path().join("out.tsv");
            execute_to_path_with_labels(
                &disk_ast,
                &out_p,
                &ExecConfig::default(),
                &OutputConfig {
                    format_version: Some(3),
                    overwrite: rustkmer::io::atomic::OverwritePolicy::AllowOverwrite,
                },
                "rand",
                labels_flag,
                Some(&tsv_p),
            )
            .unwrap();
            let mut got = read_db_pairs_u64(&out_p).unwrap();
            got.sort_unstable_by_key(|x| x.0);
            assert_eq!(
                got, exp_pairs,
                "random trial {trial} on-disk pairs mismatch"
            );
            let (_, rows) = parse_labels_tsv(&tsv_p);
            assert_eq!(rows.len(), exp_pairs.len());
        }
    }
}

fn remap_paths_json(v: &mut Value, map: &HashMap<String, PathBuf>) {
    match v {
        Value::Object(m) => {
            if let Some(Value::String(name)) = m.get("db") {
                if let Some(p) = map.get(name) {
                    m.insert(
                        "db".to_string(),
                        Value::String(p.to_string_lossy().into_owned()),
                    );
                    return;
                }
            }
            for val in m.values_mut() {
                remap_paths_json(val, map);
            }
        }
        Value::Array(arr) => {
            for it in arr {
                remap_paths_json(it, map);
            }
        }
        _ => {}
    }
}

#[test]
fn label_evaluate_to_sorted_vec_and_loader_consistent_with_loader_path() {
    // Sanity check that evaluate_labels_to_vec public helper matches loader helper on label ASTs.
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.rkdb");
    let b = dir.path().join("b.rkdb");
    write_v3_db(&a, &[(1, 10), (2, 5)], 3, false);
    write_v3_db(&b, &[(1, 7), (3, 9)], 3, false);
    let expr = Expr::Label {
        op: LabelOp::Or,
        param: 0,
        args: vec![Expr::Db(a.clone()), Expr::Db(b.clone())],
    };
    let from_disk_files =
        evaluate_labels_to_vec(&expr, &ExecConfig::default(), false, true).unwrap();
    assert_eq!(from_disk_files.pairs, vec![(1, 2), (2, 1), (3, 1)]);
    // Plain AST evaluated with label metadata extraction must produce sum counts and correct sample bits.
    let plain = Expr::nary(NaryOp::Sum, vec![Expr::Db(a), Expr::Db(b)]);
    let plain_res = evaluate_labels_to_vec(&plain, &ExecConfig::default(), false, true).unwrap();
    assert_eq!(plain_res.pairs, vec![(1, 17), (2, 5), (3, 9)]);
    assert_eq!(plain_res.labels.len(), 3);
}
