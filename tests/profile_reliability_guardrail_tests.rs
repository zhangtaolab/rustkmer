//! Phase 18 §3.5-B `profile` reliability guardrail CLI contract tests.
//! Uses small archived synthetic histograms so debug `cargo test` stays fast.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/profile")
        .join(name)
}

fn run_profile(input: &Path, out_dir: &Path, extra: &[&str]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.arg("profile")
        .arg("-i")
        .arg(input)
        .arg("-o")
        .arg(out_dir)
        .arg("-k")
        .arg("31")
        .arg("-p")
        .arg("2")
        .args(extra);
    cmd.output().expect("spawn rustkmer profile")
}

fn snapshot_dir(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut map = std::collections::BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            map.insert(
                entry.file_name().to_string_lossy().into_owned(),
                fs::read(entry.path()).unwrap(),
            );
        }
    }
    map
}

#[test]
fn err05_default_exit_6_and_flag_exit_8_write_identical_complete_diagnostics() {
    let tmp = tempfile::tempdir().unwrap();
    let od = tmp.path().join("out");
    let input = fixture("err05_200k.hist");

    let r6 = run_profile(&input, &od, &[]);
    assert_eq!(
        r6.status.code(),
        Some(6),
        "err05 default must return 6; stderr={}",
        String::from_utf8_lossy(&r6.stderr)
    );
    let snap6 = snapshot_dir(&od);
    for required in [
        "summary.txt",
        "report.json",
        "candidates.json",
        "model.tsv",
        "progress.txt",
        "plot.svg",
        "plot.log.svg",
    ] {
        assert!(
            snap6.contains_key(required),
            "missing report file {required}"
        );
    }
    let report: serde_json::Value =
        serde_json::from_slice(&snap6["report.json"]).expect("valid report.json");
    assert_eq!(report["grade"], "low");
    assert_eq!(report["reliability"]["grade"], "low");
    assert_eq!(report["reliability"]["error_kmer_fraction_ok"], false);
    let ekf = report["reliability"]["error_kmer_fraction"]
        .as_f64()
        .unwrap();
    assert!(ekf > 0.10, "err05 error_kmer_fraction={ekf}");
    assert!(report["options"]["kmer_length"] == 31);

    let r8 = run_profile(&input, &od, &["--write-low-confidence", "--overwrite"]);
    assert_eq!(
        r8.status.code(),
        Some(8),
        "--write-low-confidence on err05 must return 8; stderr={}",
        String::from_utf8_lossy(&r8.stderr)
    );
    let snap8 = snapshot_dir(&od);
    assert_eq!(
        snap6, snap8,
        "--write-low-confidence must produce the exact same complete report bundle"
    );
}

#[test]
fn profile_no_legacy_allow_low_confidence_alias_and_help_states_lambda_meaning() {
    let help = Command::new(bin())
        .args(["profile", "--help"])
        .output()
        .expect("profile --help");
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("haploid effective k-mer coverage"));
    assert!(!help_text.contains("allow-low-confidence"));

    let tmp = tempfile::tempdir().unwrap();
    let out = run_profile(
        &fixture("err05_200k.hist"),
        &tmp.path().join("alias_out"),
        &["--allow-low-confidence"],
    );
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn err05_nonempty_output_dir_still_returns_3_before_fit() {
    let tmp = tempfile::tempdir().unwrap();
    let od = tmp.path().join("nonempty");
    fs::create_dir(&od).unwrap();
    fs::write(od.join("sentinel.txt"), b"untouched").unwrap();

    let out = run_profile(&fixture("err05_200k.hist"), &od, &[]);
    assert_eq!(
        out.status.code(),
        Some(3),
        "non-empty output directory must return rc=3 even when fit would be low confidence; stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("OUTPUT_EXISTS"));
    assert_eq!(
        fs::read(od.join("sentinel.txt")).unwrap(),
        b"untouched".to_vec()
    );
    assert!(!od.join("report.json").exists());
}

#[test]
fn clean_diploid_default_zero_lambda_recovers_truth_and_thread_determinism() {
    let tmp = tempfile::tempdir().unwrap();
    let input = fixture("clean_0err_200k.hist");
    let od1 = tmp.path().join("t1");
    let od20 = tmp.path().join("t20");

    let r1 = run_profile(&input, &od1, &["--threads", "1"]);
    assert_eq!(
        r1.status.code(),
        Some(0),
        "clean diploid default rc=0; stderr={}",
        String::from_utf8_lossy(&r1.stderr)
    );
    let r20 = run_profile(&input, &od20, &["--threads", "20"]);
    assert_eq!(r20.status.code(), Some(0));

    let j1: serde_json::Value =
        serde_json::from_slice(&fs::read(od1.join("report.json")).unwrap()).unwrap();
    let j20: serde_json::Value =
        serde_json::from_slice(&fs::read(od20.join("report.json")).unwrap()).unwrap();
    assert_eq!(j1["parameters"], j20["parameters"]);
    assert_eq!(j1["selected"], j20["selected"]);
    assert_eq!(j1["estimates"], j20["estimates"]);
    assert!(matches!(j1["grade"].as_str(), Some("high" | "medium")));

    let l_est = j1["estimates"]["genome_haploid_length"]["estimate"]
        .as_f64()
        .unwrap();
    assert!((l_est / 200_000.0 - 1.0).abs() <= 0.05, "L={l_est}");
    let iv = &j1["estimates"]["genome_haploid_length"];
    let ciw = (iv["max"].as_f64().unwrap() - iv["min"].as_f64().unwrap()) / l_est;
    assert!(ciw > 0.0 && ciw <= 0.15, "ciw={ciw}");
    assert_eq!(j1["reliability"]["jacobian_se_ok"], true);

    let ri = j1["selected"]["round_index"].as_u64().unwrap();
    assert_eq!(
        j1["selected"]["round_number"].as_u64().unwrap(),
        ri + 1,
        "round_number must be 1-based"
    );
    let summary = fs::read_to_string(od1.join("summary.txt")).unwrap();
    assert!(summary.contains(&format!("round_index={ri}")));
    assert!(summary.contains("Haploid effective k-mer coverage (lambda)"));
    if summary.contains("Warnings: none") {
        let tail = summary.split("Warnings: none").last().unwrap();
        assert!(!tail.lines().any(|l| l.trim_start().starts_with("- ")));
    }
    let cands: serde_json::Value =
        serde_json::from_slice(&fs::read(od1.join("candidates.json")).unwrap()).unwrap();
    assert!(cands["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["round_index"].as_u64() == Some(ri)));
}

#[test]
fn meryl_format_matches_transposed_rk_jf_and_reversed_as_default_rejected_rc4() {
    let tmp = tempfile::tempdir().unwrap();
    let rk_path = tmp.path().join("input_rk.hist");
    let rk_text = fs::read_to_string(fixture("clean_0err_200k.hist")).unwrap();
    fs::write(&rk_path, rk_text.as_bytes()).unwrap();

    let mut meryl_lines = vec!["frequency\tcount".to_string()];
    for line in rk_text.lines() {
        let s = line.trim();
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = s.split_whitespace().collect();
        if parts.len() != 2 {
            continue;
        }
        if let (Ok(c), Ok(f)) = (parts[0].parse::<u64>(), parts[1].parse::<u64>()) {
            meryl_lines.push(format!("{f}\t{c}"));
        }
    }
    let meryl_path = tmp.path().join("meryl.hist");
    fs::write(&meryl_path, format!("{}\n", meryl_lines.join("\n"))).unwrap();

    let od_m = tmp.path().join("pm");
    let od_r = tmp.path().join("pr");
    let rm = run_profile(
        &meryl_path,
        &od_m,
        &["--hist-format", "meryl", "--threads", "1"],
    );
    assert_eq!(
        rm.status.code(),
        Some(0),
        "meryl profile rc=0; stderr={}",
        String::from_utf8_lossy(&rm.stderr)
    );
    let rr = run_profile(&rk_path, &od_r, &["--threads", "1"]);
    assert_eq!(rr.status.code(), Some(0));
    let jm: serde_json::Value =
        serde_json::from_slice(&fs::read(od_m.join("report.json")).unwrap()).unwrap();
    let jr: serde_json::Value =
        serde_json::from_slice(&fs::read(od_r.join("report.json")).unwrap()).unwrap();
    assert_eq!(jm["parameters"], jr["parameters"]);

    let wrong = run_profile(&meryl_path, &tmp.path().join("wrong"), &[]);
    assert_eq!(
        wrong.status.code(),
        Some(4),
        "reversed columns as default rk-jf must be rejected rc=4; stderr={}",
        String::from_utf8_lossy(&wrong.stderr)
    );
    let stderr = String::from_utf8_lossy(&wrong.stderr).to_ascii_lowercase();
    assert!(stderr.contains("meryl") || stderr.contains("column"));
}
