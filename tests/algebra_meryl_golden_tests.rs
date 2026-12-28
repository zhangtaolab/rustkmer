//! Phase 21a contract tests: meryl 1.4.2 golden corpus + algebra semantics SPEC lock.
//!
//! Pure Rust and self-contained (runs on Linux, macOS and Windows CI without meryl
//! installed). Independently implements the frozen SPEC formulas from
//! `docs/algebra-semantics-spec.md` and checks them against every case in
//! `tests/fixtures/algebra/p21a_meryl_golden.json`.

use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const GOLDEN_JSON: &str = include_str!("fixtures/algebra/p21a_meryl_golden.json");
const U64_MAX: u64 = u64::MAX;
const MAX_AST_DEPTH: u64 = 128;
const MAX_NARY_INPUTS: usize = 256;

#[derive(Debug, Deserialize)]
struct Profile {
    k: u64,
    canonical: bool,
    counts: BTreeMap<String, u64>,
}

#[derive(Debug, Deserialize)]
struct GoldenDoc {
    meta: Value,
    profiles: BTreeMap<String, Profile>,
    meryl_cases: Vec<Value>,
    spec_only_cases: Vec<Value>,
    similarity_cases: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Ok(BTreeMap<String, u64>),
    Err(i32, &'static str),
}

fn err(code: i32, name: &'static str) -> Outcome {
    Outcome::Err(code, name)
}

fn ok_out(map: BTreeMap<String, u64>) -> Outcome {
    // Invariant: only positive u64 counts are ever emitted.
    Outcome::Ok(map.into_iter().filter(|(_, c)| *c > 0).collect())
}

const SET_OPS: [&str; 12] = [
    "sum",
    "union-sum",
    "union",
    "union-min",
    "union-max",
    "intersect",
    "intersect-min",
    "intersect-max",
    "intersect-sum",
    "difference",
    "subtract",
    "symmetric-difference",
];

const COMPARISON_OPS: [&str; 6] = [
    "less-than",
    "greater-than",
    "at-least",
    "at-most",
    "equal-to",
    "not-equal-to",
];

const ARITHMETIC_OPS: [&str; 6] = [
    "increase",
    "decrease",
    "multiply",
    "divide",
    "divide-round",
    "modulo",
];

fn is_valid_u64_param(v: &Value) -> Option<u64> {
    if v.is_boolean() || v.is_null() || v.is_string() || v.is_f64() {
        return None;
    }
    v.as_u64()
}

/// Static AST validation (SPEC §7.1, §8 stage 1).
fn validate_ast(node: &Value, depth: u64) -> Option<Outcome> {
    if depth > MAX_AST_DEPTH {
        return Some(err(2, "USAGE_ERROR"));
    }
    let obj = match node.as_object() {
        Some(o) => o,
        None => return Some(err(2, "USAGE_ERROR")),
    };
    if obj.contains_key("db") {
        if obj.len() != 1 || !obj.get("db").is_some_and(|v| v.is_string()) {
            return Some(err(2, "USAGE_ERROR"));
        }
        return None;
    }
    let op = match obj.get("op").and_then(Value::as_str) {
        Some(op) => op,
        None => return Some(err(2, "USAGE_ERROR")),
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "op" | "args" | "param" | "clamp_min") {
            return Some(err(2, "USAGE_ERROR"));
        }
    }
    let args = match obj.get("args").and_then(Value::as_array) {
        Some(a) => a,
        None => return Some(err(2, "USAGE_ERROR")),
    };
    let has_clamp = obj.contains_key("clamp_min");
    if has_clamp && !obj.get("clamp_min").is_some_and(Value::is_boolean) {
        return Some(err(2, "USAGE_ERROR"));
    }

    if SET_OPS.contains(&op) {
        if obj.contains_key("param") || !(1..=MAX_NARY_INPUTS).contains(&args.len()) {
            return Some(err(2, "USAGE_ERROR"));
        }
        if has_clamp && op != "subtract" {
            return Some(err(2, "USAGE_ERROR"));
        }
    } else if COMPARISON_OPS.contains(&op) {
        if args.len() != 1 || obj.get("param").and_then(is_valid_u64_param).is_none() || has_clamp {
            return Some(err(2, "USAGE_ERROR"));
        }
    } else if ARITHMETIC_OPS.contains(&op) {
        let p = match obj.get("param").and_then(is_valid_u64_param) {
            Some(p) if args.len() == 1 => p,
            _ => return Some(err(2, "USAGE_ERROR")),
        };
        if has_clamp && op != "decrease" {
            return Some(err(2, "USAGE_ERROR"));
        }
        if matches!(op, "divide" | "divide-round" | "modulo") && p == 0 {
            return Some(err(2, "USAGE_ERROR"));
        }
    } else {
        return Some(err(2, "USAGE_ERROR"));
    }

    for child in args {
        if let Some(e) = validate_ast(child, depth + 1) {
            return Some(e);
        }
    }
    None
}

fn collect_db_refs<'a>(node: &'a Value, out: &mut Vec<&'a str>) {
    if let Some(name) = node.get("db").and_then(Value::as_str) {
        out.push(name);
        return;
    }
    if let Some(args) = node.get("args").and_then(Value::as_array) {
        for c in args {
            collect_db_refs(c, out);
        }
    }
}

fn eval_ok(node: &Value, profiles: &BTreeMap<String, Profile>) -> Outcome {
    if let Some(name) = node.get("db").and_then(Value::as_str) {
        let counts = profiles
            .get(name)
            .expect("validated profile exists")
            .counts
            .iter()
            .filter(|(_, c)| **c > 0)
            .map(|(k, c)| (k.clone(), *c))
            .collect();
        return ok_out(counts);
    }

    let op = node.get("op").and_then(Value::as_str).unwrap();
    let mut evaluated: Vec<BTreeMap<String, u64>> = Vec::new();
    for child in node.get("args").and_then(Value::as_array).unwrap() {
        match eval_ok(child, profiles) {
            Outcome::Ok(m) => evaluated.push(m),
            e @ Outcome::Err(_, _) => return e,
        }
    }

    if SET_OPS.contains(&op) {
        let clamp = node
            .get("clamp_min")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut keys = BTreeSet::new();
        for m in &evaluated {
            for k in m.keys() {
                keys.insert(k.clone());
            }
        }
        let mut out = BTreeMap::new();
        for key in keys {
            let present: Vec<u64> = evaluated
                .iter()
                .filter_map(|m| m.get(&key).copied())
                .collect();
            match op {
                "sum" | "union-sum" => {
                    let mut sum: u64 = 0;
                    for c in &present {
                        sum = match sum.checked_add(*c) {
                            Some(s) => s,
                            None => return err(5, "OVERFLOW"),
                        };
                    }
                    out.insert(key, sum);
                }
                "union" => {
                    out.insert(key, present.len() as u64);
                }
                "union-min" => {
                    out.insert(key, *present.iter().min().unwrap());
                }
                "union-max" => {
                    out.insert(key, *present.iter().max().unwrap());
                }
                "intersect" | "intersect-min" | "intersect-max" | "intersect-sum" => {
                    if present.len() != evaluated.len() {
                        continue;
                    }
                    match op {
                        "intersect" => {
                            out.insert(key, present[0]);
                        }
                        "intersect-min" => {
                            out.insert(key, *present.iter().min().unwrap());
                        }
                        "intersect-max" => {
                            out.insert(key, *present.iter().max().unwrap());
                        }
                        _ => {
                            let mut sum: u64 = 0;
                            for c in &present {
                                sum = match sum.checked_add(*c) {
                                    Some(s) => s,
                                    None => return err(5, "OVERFLOW"),
                                };
                            }
                            out.insert(key, sum);
                        }
                    }
                }
                "difference" => {
                    if evaluated[0].contains_key(&key)
                        && !evaluated[1..].iter().any(|m| m.contains_key(&key))
                    {
                        let c0 = evaluated[0][&key];
                        out.insert(key, c0);
                    }
                }
                "subtract" => {
                    if let Some(&c0) = evaluated[0].get(&key) {
                        let sub: u128 = evaluated[1..]
                            .iter()
                            .filter_map(|m| m.get(&key))
                            .map(|v| u128::from(*v))
                            .sum();
                        if u128::from(c0) > sub {
                            out.insert(key, (u128::from(c0) - sub) as u64);
                        } else if clamp {
                            out.insert(key, 1);
                        }
                    }
                }
                "symmetric-difference" => {
                    if present.len() == 1 {
                        out.insert(key, present[0]);
                    }
                }
                _ => unreachable!(),
            }
        }
        return ok_out(out);
    }

    let param = node.get("param").and_then(is_valid_u64_param).unwrap();
    let mut out = BTreeMap::new();
    if COMPARISON_OPS.contains(&op) {
        for (k, &c) in &evaluated[0] {
            let keep = match op {
                "less-than" => c < param,
                "greater-than" => c > param,
                "at-least" => c >= param,
                "at-most" => c <= param,
                "equal-to" => c == param,
                "not-equal-to" => c != param,
                _ => unreachable!(),
            };
            if keep {
                out.insert(k.clone(), c);
            }
        }
        return ok_out(out);
    }

    let clamp = node
        .get("clamp_min")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    for (k, &c) in &evaluated[0] {
        match op {
            "increase" => match c.checked_add(param) {
                Some(v) => {
                    out.insert(k.clone(), v);
                }
                None => return err(5, "OVERFLOW"),
            },
            "decrease" => {
                if c > param {
                    out.insert(k.clone(), c - param);
                } else if clamp {
                    out.insert(k.clone(), 1);
                }
            }
            "multiply" => match c.checked_mul(param) {
                Some(0) => {}
                Some(v) => {
                    out.insert(k.clone(), v);
                }
                None => return err(5, "OVERFLOW"),
            },
            "divide" => {
                let q = c / param;
                if q > 0 {
                    out.insert(k.clone(), q);
                }
            }
            "divide-round" => {
                let mut q = c / param;
                let r = c % param;
                if r >= param - r {
                    q += 1;
                }
                out.insert(k.clone(), q.max(1));
            }
            "modulo" => {
                let r = c % param;
                if r > 0 {
                    out.insert(k.clone(), r);
                }
            }
            _ => unreachable!(),
        }
    }
    ok_out(out)
}

fn eval_spec_ast(node: &Value, profiles: &BTreeMap<String, Profile>) -> Outcome {
    if let Some(e) = validate_ast(node, 1) {
        return e;
    }
    let mut refs = Vec::new();
    collect_db_refs(node, &mut refs);
    if refs.is_empty() {
        return err(2, "USAGE_ERROR");
    }
    let mut first: Option<&Profile> = None;
    for name in refs {
        let p = match profiles.get(name) {
            Some(p) => p,
            None => return err(4, "INPUT_INVALID"),
        };
        if let Some(f) = first {
            if p.k != f.k || p.canonical != f.canonical {
                return err(4, "INPUT_INVALID");
            }
        } else {
            first = Some(p);
        }
    }
    eval_ok(node, profiles)
}

fn assert_matches_spec_expected(outcome: &Outcome, expected: &Value) -> String {
    match outcome {
        Outcome::Ok(map) => {
            if expected.get("status").and_then(Value::as_str) != Some("ok") {
                return format!("expected error JSON, Rust SPEC gave Ok({} keys)", map.len());
            }
            let rows = expected
                .get("output")
                .and_then(Value::as_array)
                .expect("spec_expected.output array");
            if rows.len() != map.len() {
                return format!("key count mismatch: json={} rust={}", rows.len(), map.len());
            }
            let mut prev: Option<String> = None;
            for (i, row) in rows.iter().enumerate() {
                let arr = row.as_array().expect("[key, count] row");
                let k = arr[0].as_str().expect("string key").to_string();
                let c = arr[1].as_u64().expect("u64 count (bool not allowed)");
                assert!(c >= 1, "golden row count must be >= 1, got {c} for {k}");
                if let Some(p) = &prev {
                    assert!(p < &k, "golden output keys must be strictly sorted");
                }
                prev = Some(k.clone());
                let rk = map.keys().nth(i).unwrap();
                let rv = map.values().nth(i).unwrap();
                if &k != rk || c != *rv {
                    return format!("first mismatch at index {i}: json=({k},{c}) rust=({rk},{rv})");
                }
            }
            String::new()
        }
        Outcome::Err(code, err_code) => {
            if expected.get("status").and_then(Value::as_str) != Some("error") {
                return format!("expected ok JSON, Rust SPEC gave Err({code},{err_code})");
            }
            let ec = expected.get("exit_code").and_then(Value::as_i64);
            let name = expected.get("error_code").and_then(Value::as_str);
            if ec != Some(i64::from(*code)) || name != Some(*err_code) {
                return format!(
                    "error code mismatch: json=({ec:?},{name:?}) rust=({code},{err_code})"
                );
            }
            String::new()
        }
    }
}

fn parse_golden() -> GoldenDoc {
    let mut de = serde_json::Deserializer::from_str(GOLDEN_JSON);
    de.disable_recursion_limit();
    GoldenDoc::deserialize(&mut de).expect("valid golden JSON")
}

fn revcomp(s: &str) -> String {
    s.chars()
        .rev()
        .map(|c| match c {
            'A' => 'T',
            'T' => 'A',
            'C' => 'G',
            'G' => 'C',
            other => panic!("invalid base {other}"),
        })
        .collect()
}

fn canon_key(s: &str) -> String {
    let r = revcomp(s);
    if s < r.as_str() {
        s.to_string()
    } else {
        r
    }
}

fn collect_ops(node: &Value, out: &mut BTreeSet<String>) {
    if let Some(op) = node.get("op").and_then(Value::as_str) {
        out.insert(op.to_string());
        if let Some(args) = node.get("args").and_then(Value::as_array) {
            for c in args {
                collect_ops(c, out);
            }
        }
    }
}

fn find_meryl_case<'a>(cases: &'a [Value], id: &str) -> &'a Value {
    cases
        .iter()
        .find(|c| c.get("id").and_then(Value::as_str) == Some(id))
        .unwrap_or_else(|| panic!("missing meryl case id {id}"))
}

fn meryl_output_map(case: &Value) -> BTreeMap<String, u64> {
    let arr = case
        .get("meryl_output")
        .and_then(Value::as_array)
        .expect("meryl_output array for rc=0 case");
    arr.iter()
        .map(|row| {
            (
                row[0].as_str().unwrap().to_string(),
                row[1].as_u64().unwrap(),
            )
        })
        .collect()
}

fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

fn eval_similarity_ratio(
    metric: &str,
    a: &BTreeMap<String, u64>,
    b: &BTreeMap<String, u64>,
) -> (u128, u128) {
    let ka: BTreeSet<&String> = a.keys().filter(|k| a[*k] > 0).collect();
    let kb: BTreeSet<&String> = b.keys().filter(|k| b[*k] > 0).collect();
    let inter = ka.intersection(&kb).count() as u128;
    let union = ka.union(&kb).count() as u128;
    let (num, den) = match metric {
        "jaccard" => (inter, union),
        "weighted-jaccard" => {
            let keys: BTreeSet<&String> = ka.union(&kb).copied().collect();
            let mut lo: u128 = 0;
            let mut hi: u128 = 0;
            for k in keys {
                let ca = a.get(k).copied().unwrap_or(0);
                let cb = b.get(k).copied().unwrap_or(0);
                lo += u128::from(ca.min(cb));
                hi += u128::from(ca.max(cb));
            }
            (lo, hi)
        }
        "containment-a-in-b" => (inter, ka.len() as u128),
        "containment-b-in-a" => (inter, kb.len() as u128),
        other => panic!("unexpected metric {other}"),
    };
    if den == 0 {
        return (0, 1);
    }
    let g = gcd_u128(num, den);
    (num / g, den / g)
}

#[test]
fn golden_meta_profiles_and_canonical_json_shape() {
    let doc = parse_golden();

    assert_eq!(doc.meta["schema_version"].as_u64(), Some(1));
    assert_eq!(
        doc.meta["spec_id"].as_str(),
        Some("rustkmer-algebra-semantics-v1")
    );
    assert_eq!(doc.meta["meryl_version"].as_str(), Some("meryl 1.4.2"));
    assert_eq!(
        doc.meta["meryl_binary_sha256"].as_str(),
        Some("9c080f1b6f8c556010b4133099fc9299aabd81a1861b50082b5bbaa17f5a668d"),
        "pinned meryl 1.4.2 binary fingerprint"
    );
    assert_eq!(doc.meta["max_ast_depth"].as_u64(), Some(128));
    assert_eq!(doc.meta["max_nary_inputs"].as_u64(), Some(256));

    for (name, p) in &doc.profiles {
        for (k, &c) in &p.counts {
            assert!(c >= 1, "profile {name} has non-positive count for {k}");
            assert_eq!(k.len() as u64, p.k, "profile {name} k mismatch on {k}");
            if p.canonical {
                assert_eq!(
                    canon_key(k),
                    *k,
                    "profile {name} key {k} not ASCII canonical"
                );
            }
        }
    }

    assert!(
        doc.meryl_cases.len() >= 250,
        "expected broad meryl golden coverage, got {}",
        doc.meryl_cases.len()
    );
    assert!(!doc.spec_only_cases.is_empty());
    assert!(!doc.similarity_cases.is_empty());
}

#[test]
fn rust_spec_evaluator_matches_all_golden_expected_values() {
    let doc = parse_golden();

    for case in &doc.meryl_cases {
        let id = case["id"].as_str().unwrap();
        let ast = &case["ast"];
        let outcome = eval_spec_ast(ast, &doc.profiles);
        let msg = assert_matches_spec_expected(&outcome, &case["spec_expected"]);
        assert!(msg.is_empty(), "meryl case {id}: {msg}");
    }

    for case in &doc.spec_only_cases {
        let id = case["id"].as_str().unwrap();
        let profiles: BTreeMap<String, Profile> =
            serde_json::from_value(case["profiles"].clone()).expect("spec-only profiles");
        let outcome = eval_spec_ast(&case["ast"], &profiles);
        let msg = assert_matches_spec_expected(&outcome, &case["spec_expected"]);
        assert!(msg.is_empty(), "spec-only case {id}: {msg}");
    }

    for case in &doc.similarity_cases {
        let id = case["id"].as_str().unwrap();
        let metric = case["metric"].as_str().unwrap();
        let a: BTreeMap<String, u64> =
            serde_json::from_value(case["inputs"]["A"].clone()).expect("A counts");
        let b: BTreeMap<String, u64> =
            serde_json::from_value(case["inputs"]["B"].clone()).expect("B counts");
        let (num, den) = eval_similarity_ratio(metric, &a, &b);
        let exp_num: u128 = case["spec_expected_ratio"]["num"]
            .to_string()
            .parse()
            .unwrap();
        let exp_den: u128 = case["spec_expected_ratio"]["den"]
            .to_string()
            .parse()
            .unwrap();
        assert_eq!(
            (num, den),
            (exp_num, exp_den),
            "similarity ratio mismatch in {id}"
        );

        if let Some(jf_s) = case["jf_merge_j_observed"].as_str() {
            let jf_val: f64 = jf_s.parse().expect("JF numeric string");
            let exact_val = exp_num as f64 / exp_den as f64;
            assert!(
                (jf_val - exact_val).abs() <= 1e-5,
                "JF merge -j mismatch in {id}: jf={jf_val} exact={exact_val}"
            );
        }
    }
}

#[test]
fn meryl_observations_and_divergence_flags_are_self_consistent() {
    let doc = parse_golden();
    let allowed_div: BTreeSet<&str> = [
        "u32_wrap_vs_u64_exact",
        "zero_divisor_usage_error",
        "canonical_mix_rejected",
    ]
    .into_iter()
    .collect();

    let mut seen_div = BTreeSet::new();
    let mut seen_ops = BTreeSet::new();
    let mut ids = BTreeSet::new();

    for case in &doc.meryl_cases {
        let id = case["id"].as_str().unwrap();
        assert!(ids.insert(id), "duplicate golden case id {id}");
        collect_ops(&case["ast"], &mut seen_ops);

        let rc = case["meryl_rc"].as_i64().expect("meryl_rc integer");
        let agrees = case["meryl_agrees_with_spec"]
            .as_bool()
            .expect("agrees bool");
        let spec = &case["spec_expected"];
        let spec_ok = spec["status"].as_str() == Some("ok");

        if agrees {
            assert!(
                case.get("divergence_reason").is_none(),
                "{id}: agreeing case must not carry divergence_reason"
            );
            if spec_ok {
                assert_eq!(rc, 0, "{id}: agreeing ok case must have meryl rc=0");
                assert_eq!(
                    case["meryl_output"], spec["output"],
                    "{id}: meryl observed output must equal SPEC output when agreeing"
                );
            } else {
                assert_ne!(
                    rc, 0,
                    "{id}: agreeing error case must have nonzero meryl rc"
                );
                assert!(case["meryl_output"].is_null());
            }
        } else {
            let div = case["divergence_reason"]
                .as_str()
                .expect("diverging case must name divergence_reason");
            assert!(allowed_div.contains(div), "{id}: unknown divergence {div}");
            seen_div.insert(div);
            match div {
                "u32_wrap_vs_u64_exact" => {
                    assert_eq!(rc, 0, "{id}: u32 wrap divergence has meryl rc=0");
                    assert!(spec_ok);
                    assert_ne!(
                        case["meryl_output"], spec["output"],
                        "{id}: outputs must differ"
                    );
                }
                "zero_divisor_usage_error" => {
                    assert_eq!(rc, 0, "{id}: meryl returns 0 on divide/modulo 0");
                    assert!(!spec_ok && spec["exit_code"].as_i64() == Some(2));
                }
                "canonical_mix_rejected" => {
                    assert_eq!(rc, 0, "{id}: meryl mixes canonical flags with rc=0");
                    assert!(!spec_ok && spec["exit_code"].as_i64() == Some(4));
                }
                _ => unreachable!(),
            }
        }
    }

    assert_eq!(
        seen_div, allowed_div,
        "all 3 declared divergence classes must be exercised"
    );

    // All canonical set operators (11 + `union-sum` alias spelling), comparisons and arithmetic
    // operators must appear in meryl-executed golden cases.
    for op in SET_OPS
        .iter()
        .chain(COMPARISON_OPS.iter())
        .chain(ARITHMETIC_OPS.iter())
    {
        assert!(
            seen_ops.contains(*op),
            "operator {op} missing from meryl golden"
        );
    }

    assert!(doc.spec_only_cases.len() >= 30);
}

#[test]
fn star_ambiguity_goldens_prove_documented_meryl_behaviour() {
    let doc = parse_golden();

    // 1. symmetric-difference is "present in exactly one input" (NOT parity XOR).
    let c_m1 = &doc.profiles["c_m1"].counts;
    let c_m2 = &doc.profiles["c_m2"].counts;
    let c_m3 = &doc.profiles["c_m3"].counts;
    let sd3 = meryl_output_map(find_meryl_case(
        &doc.meryl_cases,
        "ambiguity.symmetric_difference_3_of_3_excluded",
    ));
    for k in c_m1
        .keys()
        .filter(|k| c_m2.contains_key(*k) && c_m3.contains_key(*k))
    {
        assert!(
            !sd3.contains_key(k),
            "key {k} present in all 3 inputs (odd multiplicity) must be excluded by meryl symmetric-difference"
        );
    }
    for k in c_m1
        .keys()
        .filter(|k| c_m2.contains_key(*k) || c_m3.contains_key(*k))
    {
        assert!(
            !sd3.contains_key(k),
            "key {k} present in >=2 inputs must also be excluded by meryl symmetric-difference"
        );
    }
    // Non-emptiness: single-input-only keys survive with original count.
    assert!(
        !sd3.is_empty(),
        "3-input symmetric-difference must retain unique-only keys"
    );
    for (k, &v) in &sd3 {
        let n_present = [&c_m1, &c_m2, &c_m3]
            .iter()
            .filter(|m| m.contains_key(k))
            .count();
        assert_eq!(
            n_present, 1,
            "{k} in meryl symmetric-difference but n_present={n_present}"
        );
        assert_eq!(
            v,
            c_m1.get(k)
                .or_else(|| c_m2.get(k))
                .or_else(|| c_m3.get(k))
                .copied()
                .unwrap()
        );
    }

    // 2. union-min ignores missing inputs (never substitutes 0).
    let hs = &doc.profiles["c_high_sparse"].counts;
    let os = &doc.profiles["c_other_sparse"].counts;
    let umin = meryl_output_map(find_meryl_case(
        &doc.meryl_cases,
        "ambiguity.union_min_ignores_missing_not_zero",
    ));
    for (k, &c0) in hs {
        let c1 = os.get(k).copied();
        let exp = c1.map_or(c0, |x| c0.min(x));
        assert_eq!(umin.get(k).copied(), Some(exp), "union-min key {k}");
        assert!(exp >= 1);
    }
    for (k, &c1) in os {
        if !hs.contains_key(k) {
            assert_eq!(umin.get(k).copied(), Some(c1));
        }
    }
    let missing_70k: Vec<&String> = hs
        .keys()
        .filter(|k| !os.contains_key(*k) && hs[*k] == 70000)
        .collect();
    assert!(
        !missing_70k.is_empty(),
        "fixture must include 70000-count key absent in other input"
    );
    assert_eq!(
        umin.get(missing_70k[0]).copied(),
        Some(70000),
        "meryl union-min must ignore missing input rather than use 0"
    );

    // 3. subtract drops zero and negative results and never invents first-absent keys.
    let ca = &doc.profiles["c_a"].counts;
    let cb = &doc.profiles["c_b"].counts;
    let cc = &doc.profiles["c_c"].counts;
    let sub = meryl_output_map(find_meryl_case(
        &doc.meryl_cases,
        "ambiguity.subtract_negative_and_zero_dropped",
    ));
    for (k, &c0) in ca {
        let s = cb.get(k).copied().unwrap_or(0) + cc.get(k).copied().unwrap_or(0);
        if c0 > s {
            assert_eq!(sub.get(k).copied(), Some(c0 - s));
        } else {
            assert!(
                !sub.contains_key(k),
                "subtract must drop {k} when c0<=sum_others"
            );
        }
    }
    for (k, &v) in &sub {
        assert!(ca.contains_key(k) && v >= 1);
    }

    // 4. intersect count equals first input's count (not min), difference is membership exclusion.
    let inter = meryl_output_map(find_meryl_case(
        &doc.meryl_cases,
        "ambiguity.intersect_count_is_first_input_not_min",
    ));
    assert!(!inter.is_empty());
    for (k, &v) in &inter {
        assert_eq!(v, ca[k]);
        assert!(ca.contains_key(k) && cb.contains_key(k));
    }
    let diff = meryl_output_map(find_meryl_case(
        &doc.meryl_cases,
        "ambiguity.difference_is_membership_not_subtraction",
    ));
    for (k, &v) in &diff {
        assert!(ca.contains_key(k) && !cc.contains_key(k));
        assert_eq!(v, ca[k]);
    }

    // 5. u32 wrap-to-zero actually dropped a key in meryl while SPEC kept it at 2^32.
    let wrap_case = find_meryl_case(
        &doc.meryl_cases,
        "divergence.multiply.u32_wrap_to_zero_drops_key_in_meryl",
    );
    let m_out = meryl_output_map(wrap_case);
    let s_out: BTreeMap<String, u64> = wrap_case["spec_expected"]["output"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r[0].as_str().unwrap().to_string(), r[1].as_u64().unwrap()))
        .collect();
    let dropped: Vec<&String> = s_out.keys().filter(|k| !m_out.contains_key(*k)).collect();
    assert!(
        !dropped.is_empty(),
        "wrap-to-zero case must actually drop at least one key in meryl"
    );
    for k in dropped {
        assert_eq!(
            s_out[k],
            1u64 << 32,
            "{k} must wrap exactly to 2^32 in SPEC u64"
        );
        assert_eq!(
            (s_out[k] as u128) % (1u128 << 32),
            0,
            "meryl u32 wrap modulus check"
        );
    }

    // 6. Non-canonical golden cases preserve forward strand identities (not canonicalized).
    let nc_a = &doc.profiles["nc_a"].counts;
    assert!(
        nc_a.keys().any(|k| canon_key(k) != *k),
        "nc_a must contain non-canonical forward strands"
    );
    let nc_union = meryl_output_map(find_meryl_case(
        &doc.meryl_cases,
        "noncanonical.set.union.two_basic",
    ));
    assert!(!nc_union.is_empty());
    assert!(nc_union.keys().any(|k| nc_a.contains_key(k)));
}

#[test]
fn similarity_metrics_cover_all_four_definitions_and_edge_cases() {
    let doc = parse_golden();
    let mut metrics = BTreeSet::new();
    let mut jf_checked = 0usize;
    for case in &doc.similarity_cases {
        metrics.insert(case["metric"].as_str().unwrap().to_string());
        if case["jf_merge_j_observed"].is_string() {
            jf_checked += 1;
        }
    }
    let expected: BTreeSet<String> = [
        "jaccard",
        "weighted-jaccard",
        "containment-a-in-b",
        "containment-b-in-a",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    assert_eq!(metrics, expected);
    assert_eq!(
        jf_checked, 8,
        "expected JF merge -j cross-checked jaccard/wJaccard on 4 non-empty pairs"
    );
}

#[test]
fn spec_only_u64_overflow_and_depth_boundaries_are_exact() {
    let doc = parse_golden();
    let find = |id: &str| -> &Value {
        doc.spec_only_cases
            .iter()
            .find(|c| c["id"].as_str() == Some(id))
            .unwrap_or_else(|| panic!("missing spec_only case {id}"))
    };

    let overflow_cases = [
        "u64.overflow.sum_u64_max_plus",
        "u64.overflow.intersect_sum",
        "u64.overflow.increase",
        "u64.overflow.multiply",
    ];
    for id in overflow_cases {
        assert_eq!(
            find(id)["spec_expected"],
            serde_json::json!({"status": "error", "exit_code": 5, "error_code": "OVERFLOW"}),
            "case {id} must be exact OVERFLOW rc=5"
        );
    }

    // Spec only case profiles must never overflow u64 in their stored counts.
    for case in &doc.spec_only_cases {
        for (_, prof) in case["profiles"].as_object().unwrap() {
            for (_, v) in prof["counts"].as_object().unwrap() {
                assert!(
                    v.as_u64().is_some(),
                    "count must be valid u64 and not boolean"
                );
            }
        }
    }

    // Sanity: rust evaluator is exercised on a >u64::MAX division-round avoiding overflow.
    assert_eq!(
        find("u64.overflow.divide_round_no_false_overflow")["spec_expected"]["status"].as_str(),
        Some("ok")
    );

    let _ = U64_MAX;
}
