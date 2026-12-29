//! Phase 18 PR 18.1 CLI and model contract tests:
//! - smudgeplot `02-F1` global-minimum fix, `.9` float windows, 100 perturbation grids,
//!   `--input-format`, `--refine-lambda`, rc=6 atomic diagnostics, sorted/unsorted DB parity;
//! - compact engine fallback stderr warning and `--strict-engine` (P1-6);
//! - k range consistency `1..=64`, single `MergeArgs` (`P2-1`/`P2-2`), `query -L` deprecation;
//! - `histogram -i` direct streaming input byte-identical to build-then-histogram.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use clap::Parser;
use rustkmer::cli::args::{Args, Commands};
use rustkmer::database::format::RKDatabase;
use rustkmer::smudgeplot::{
    infer_lambda, local_aggregation, LambdaGridConfig, LocalAggregationConfig, SmuRow, SmuTable,
};
use serde_json::Value;

fn run_bin(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(args)
        .output()
        .expect("launch rustkmer binary")
}

fn s(p: &Path) -> &str {
    p.to_str().expect("utf8 path")
}

fn smu_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/smudgeplot")
        .join(name)
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn parse_centrality_rows(path: &Path) -> Vec<(f64, f64)> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .skip(1)
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let cols: Vec<&str> = l.split('\t').collect();
            (cols[1].parse().unwrap(), cols[2].parse().unwrap())
        })
        .collect()
}

fn assert_returned_is_global_min(report: &Value, rows: &[(f64, f64)]) {
    assert!(!rows.is_empty(), "centrality.tsv has evaluated rows");
    let min_c = rows.iter().map(|(_, c)| *c).fold(f64::INFINITY, f64::min);
    let ret_l = report["lambda"].as_f64().unwrap();
    let ret_c = rows
        .iter()
        .find(|(l, _)| (l - ret_l).abs() < 1e-9)
        .map(|(_, c)| *c)
        .expect("returned lambda must appear in evaluated centrality.tsv rows");
    assert_eq!(
        ret_c.to_bits(),
        min_c.to_bits(),
        "returned lambda {ret_l} centrality {ret_c} != global evaluated min {min_c}"
    );
}

#[test]
fn smudgeplot_02f1_three_original_inputs_return_exact_global_minimum() {
    let tmp = tempfile::tempdir().unwrap();
    let cases = [
        ("synth_lam19_6.smu", vec![], 40.0, 0.025, 2u64),
        (
            "synth_lam19_6.smu",
            vec!["--min-coverage", "15", "--max-coverage", "30"],
            20.0,
            0.05,
            2u64, // case 2 min/max custom check below does not pin copy number
        ),
        ("diploid_pairs.smu", vec![], 20.0, 0.0641525947, 2u64),
    ];

    for (idx, (fixture, extra, exp_lambda, exp_c, _)) in cases.iter().enumerate() {
        let out_dir = tmp.path().join(format!("case_{idx}"));
        let fx_path = smu_fixture(fixture);
        let mut args = vec!["smudgeplot", "--smu", s(&fx_path), "-o", s(&out_dir)];
        args.extend(extra.iter().copied());
        let out = run_bin(&args);
        assert!(
            out.status.success(),
            "case {idx} failed: {}",
            stderr_of(&out)
        );
        assert!(
            out.stdout.is_empty(),
            "stdout must carry no diagnostic noise"
        );

        let report: Value =
            serde_json::from_str(&fs::read_to_string(out_dir.join("report.json")).unwrap())
                .unwrap();
        let rows = parse_centrality_rows(&out_dir.join("centrality.tsv"));
        assert_returned_is_global_min(&report, &rows);

        let lam = report["lambda"].as_f64().unwrap();
        assert!((lam - exp_lambda).abs() < 1e-9, "case {idx} lambda={lam}");
        let ret_c = report_lambda_centrality(&report, &rows);
        assert!(
            (ret_c - exp_c).abs() < 1e-9,
            "case {idx} centrality={ret_c}"
        );

        if idx == 2 {
            assert_eq!(report["dominant_copy_number"], 2);
            let ab = report["fishnet_summary"]["structures"]
                .as_array()
                .unwrap()
                .iter()
                .find(|st| st["short_structure"] == "AB" || st["structure"] == "AB")
                .map(|st| st["fraction"].as_f64().unwrap())
                .expect("AB structure present");
            assert!(ab > 0.95, "diploid AB purity should exceed 0.95, got {ab}");
        }
    }
}

fn report_lambda_centrality(report: &Value, rows: &[(f64, f64)]) -> f64 {
    let ret_l = report["lambda"].as_f64().unwrap();
    rows.iter()
        .find(|(l, _)| (l - ret_l).abs() < 1e-9)
        .map(|(_, c)| *c)
        .unwrap()
}

#[test]
fn smudgeplot_float_windows_no_trunc_and_100_perturbed_grids_global_min() {
    // Exact `.05`/`9` float non-truncation check on report case 1 coarse -> medium window.
    let synth = SmuTable::parse_str(&fs::read_to_string(smu_fixture("synth_lam19_6.smu")).unwrap())
        .unwrap();
    let agg = local_aggregation(&synth, &LocalAggregationConfig::default()).unwrap();
    let inf = infer_lambda(&agg, &LambdaGridConfig::default()).unwrap();
    assert_eq!(inf.stages[0].best_lambda, 40.05);
    assert!((inf.stages[1].start - (40.05 - 1.9)).abs() < 1e-12);
    assert!(
        (inf.stages[1].start - (40.05_f64.trunc() - 1.9)).abs() > 0.01,
        "stage 1 start must not be centered on trunc(best)=40.0"
    );

    // 100 deterministic perturbed datasets x perturbed fractional grids.
    let base_rows: Vec<SmuRow> = synth.rows().to_vec();
    for seed in 0..100u64 {
        let mut state = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let mut next_u64 = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            state >> 33
        };
        let mut rows = Vec::with_capacity(base_rows.len());
        for r in &base_rows {
            let delta = (next_u64() % 3) as i64 - 1; // -1, 0, +1 coverage jitter
            let minor = ((r.cov_b as i64 + delta).max(1)) as u32;
            let major =
                ((r.cov_a as i64 + (next_u64() % 3) as i64 - 1).max(i64::from(minor))) as u32;
            let freq = (r.freq.max(1)) + next_u64() % 5;
            rows.push(SmuRow::new(minor, major, freq).unwrap());
        }
        let table = SmuTable::from_rows(rows).unwrap();
        let agg = local_aggregation(&table, &LocalAggregationConfig::default()).unwrap();
        let min_cov = 5.3 + (next_u64() % 40) as f64 * 0.37;
        let max_cov = min_cov + 12.7 + (next_u64() % 50) as f64 * 0.61;
        let grid = LambdaGridConfig { min_cov, max_cov };

        let inf = infer_lambda(&agg, &grid).expect("valid perturbed grid must converge");
        assert!(inf.stages.len() == 3);
        for (i, offset) in [(1usize, -1.9f64), (2usize, -0.19f64)] {
            let expected_start = inf.stages[i - 1].best_lambda + offset;
            assert!(
                (inf.stages[i].start - expected_start).abs() < 1e-9,
                "seed {seed} stage {i} start {} != float best {} + {offset}",
                inf.stages[i].start,
                inf.stages[i - 1].best_lambda
            );
        }
        let min_c = inf
            .evaluated_points()
            .map(|p| p.centrality)
            .fold(f64::INFINITY, f64::min);
        assert!(
            inf.evaluated_points()
                .any(|p| p.lambda.to_bits() == inf.lambda.to_bits() && p.centrality == min_c),
            "seed {seed}: returned lambda {} does not achieve global evaluated min centrality {min_c}",
            inf.lambda
        );
    }
}

#[test]
fn smudgeplot_rc6_diagnostics_output_dir_policy_and_refine() {
    let tmp = tempfile::tempdir().unwrap();

    // Automatic grid exceeding 10M coarse points fails arange -> rc 6 + atomic diagnostics.
    let bad_dir = tmp.path().join("no_lambda_diag");
    let out = run_bin(&[
        "smudgeplot",
        "--smu",
        s(&smu_fixture("fmlo.smu")),
        "-o",
        s(&bad_dir),
        "--min-coverage",
        "1",
        "--max-coverage",
        "25000000",
    ]);
    assert_eq!(
        out.status.code(),
        Some(6),
        "auto grid without usable lambda must exit 6, stderr={}",
        stderr_of(&out)
    );
    assert!(out.stdout.is_empty());
    assert!(
        stderr_of(&out).contains("error_code: LOW_CONFIDENCE")
            || stderr_of(&out).contains("no usable lambda")
    );
    let diag: Value =
        serde_json::from_str(&fs::read_to_string(bad_dir.join("diagnostics.json")).unwrap())
            .unwrap();
    assert_eq!(diag["status"], "no_usable_lambda");
    assert_eq!(diag["exit_code"], 6);
    assert!(diag["lambda"].is_null());
    assert!(bad_dir.join("summary.txt").is_file());
    assert!(bad_dir.join("pairs.smu").is_file());

    // Non-empty existing output dir without --overwrite -> exit 3 and files untouched.
    let sentinel = bad_dir.join("diagnostics.json");
    let before = fs::read(&sentinel).unwrap();
    let again = run_bin(&[
        "smudgeplot",
        "--smu",
        s(&smu_fixture("fmlo.smu")),
        "-o",
        s(&bad_dir),
        "--min-coverage",
        "1",
        "--max-coverage",
        "25000000",
    ]);
    assert_eq!(again.status.code(), Some(3), "{}", stderr_of(&again));
    assert_eq!(
        fs::read(&sentinel).unwrap(),
        before,
        "existing report preserved"
    );

    // Existing EMPTY directory is reusable (exit 0).
    let empty_dir = tmp.path().join("empty_reuse");
    fs::create_dir(&empty_dir).unwrap();
    let ok = run_bin(&[
        "smudgeplot",
        "--smu",
        s(&smu_fixture("fmlo.smu")),
        "-o",
        s(&empty_dir),
        "--lambda",
        "186.29",
        "--max-coverage",
        "400",
    ]);
    assert!(
        ok.status.success(),
        "empty dir must be reusable: {}",
        stderr_of(&ok)
    );

    // --overwrite on non-empty dir succeeds and replaces contents atomically.
    let overwrite_dir = tmp.path().join("overwrite_dir");
    fs::create_dir(&overwrite_dir).unwrap();
    fs::write(overwrite_dir.join("stale_marker.txt"), b"stale").unwrap();
    let ov = run_bin(&[
        "smudgeplot",
        "--smu",
        s(&smu_fixture("fmlo.smu")),
        "-o",
        s(&overwrite_dir),
        "--lambda",
        "186.29",
        "--overwrite",
    ]);
    assert!(ov.status.success(), "{}", stderr_of(&ov));
    assert!(!overwrite_dir.join("stale_marker.txt").exists());
    assert!(overwrite_dir.join("report.json").is_file());

    // Local --refine-lambda around --lambda yields refined best evaluated point.
    let ref_dir = tmp.path().join("refined");
    let ref_out = run_bin(&[
        "smudgeplot",
        "--smu",
        s(&smu_fixture("synth_lam19_6.smu")),
        "-o",
        s(&ref_dir),
        "--lambda",
        "19.4",
        "--refine-lambda",
    ]);
    assert!(ref_out.status.success(), "{}", stderr_of(&ref_out));
    let ref_rep: Value =
        serde_json::from_str(&fs::read_to_string(ref_dir.join("report.json")).unwrap()).unwrap();
    assert!(
        ref_rep["lambda_inference"].is_object(),
        "refine emits lambda inference"
    );
    let rows = parse_centrality_rows(&ref_dir.join("centrality.tsv"));
    assert_returned_is_global_min(&ref_rep, &rows);
    assert!((ref_rep["lambda"].as_f64().unwrap() - 19.6).abs() < 0.5);
}

#[test]
fn smudgeplot_input_format_and_sorted_unsorted_database_parity() {
    let tmp = tempfile::tempdir().unwrap();

    // Headered official 3-column .smu (`covB covA freq` + `#` comment).
    let headered = tmp.path().join("official_header.smu");
    fs::write(
        &headered,
        "# official smudgeplot export\ncovB covA freq\n20 40 10\n21 39 5\n20 41 3\n",
    )
    .unwrap();
    for fmt in ["official", "auto"] {
        let out_dir = tmp.path().join(format!("hdr_{fmt}"));
        let out = run_bin(&[
            "smudgeplot",
            "--smu",
            s(&headered),
            "-o",
            s(&out_dir),
            "--input-format",
            fmt,
            "--lambda",
            "20",
        ]);
        assert!(
            out.status.success(),
            "fmt {fmt} failed: {}",
            stderr_of(&out)
        );
        let table =
            SmuTable::parse_str(&fs::read_to_string(out_dir.join("pairs.smu")).unwrap()).unwrap();
        assert_eq!(table.len(), 3);
        assert_eq!(table.rows().iter().map(|r| r.freq).sum::<u64>(), 18);
    }
    // Explicit smu3 rejects header row cleanly.
    let smu3_hdr = tmp.path().join("smu3_reject_header");
    let r = run_bin(&[
        "smudgeplot",
        "--smu",
        s(&headered),
        "-o",
        s(&smu3_hdr),
        "--input-format",
        "smu3",
        "--lambda",
        "20",
    ]);
    assert!(!r.status.success());
    assert!(!smu3_hdr.exists());

    // Official two-column raw pairs file reproduces the exact fmlo.smu aggregated table.
    let raw2_dir = tmp.path().join("official_2col");
    let raw2 = run_bin(&[
        "smudgeplot",
        "--smu",
        s(&smu_fixture("fmlo_pairs.tsv")),
        "-o",
        s(&raw2_dir),
        "--input-format",
        "official",
        "--lambda",
        "186.29",
    ]);
    assert!(raw2.status.success(), "{}", stderr_of(&raw2));
    let got_t =
        SmuTable::parse_str(&fs::read_to_string(raw2_dir.join("pairs.smu")).unwrap()).unwrap();
    let exp_t = SmuTable::parse_str(&fs::read_to_string(smu_fixture("fmlo.smu")).unwrap()).unwrap();
    assert_eq!(
        got_t, exp_t,
        "2-column official pairs must aggregate to identical SmuTable"
    );

    // Sorted vs unsorted v2 database -> identical pairs.smu and report lambda/structures.
    use rustkmer::kmer::encoding::encode_kmer_u128;
    let base_pairs = [
        ("AACGA", 20u32),
        ("CACGA", 30u32),
        ("AAGGA", 15u32),
        ("CAGGA", 25u32),
        ("ACGTA", 18u32),
        ("CCGTA", 28u32),
    ];
    let records: Vec<(u128, u32)> = base_pairs
        .iter()
        .map(|(s, c)| (encode_kmer_u128(s).unwrap(), *c))
        .collect();
    let sorted_db = tmp.path().join("sorted.rkdb");
    let unsorted_db = tmp.path().join("unsorted.rkdb");
    let sdb = RKDatabase::from_kmer_pairs(records.clone(), 5, true, true).unwrap();
    sdb.to_file_path(&sorted_db).unwrap();
    // Reverse record order to create an unsorted physical layout with sorted=false header.
    let mut rev_records = records.clone();
    rev_records.reverse();
    let mut uheader = sdb.header.clone();
    uheader.sorted = false;
    {
        let file = std::fs::File::create(&unsorted_db).unwrap();
        let mut writer = std::io::BufWriter::new(file);
        uheader.write_to(&mut writer).unwrap();
        for (kmer, count) in rev_records {
            rustkmer::database::format::KmerEntry { kmer, count }
                .write_to(&mut writer)
                .unwrap();
        }
        std::io::Write::flush(&mut writer).unwrap();
    }

    assert!(
        RKDatabase::from_file_path(&sorted_db)
            .unwrap()
            .header
            .sorted
    );
    assert!(
        !RKDatabase::from_file_path(&unsorted_db)
            .unwrap()
            .header
            .sorted
    );

    let s_dir = tmp.path().join("s_sm");
    let u_dir = tmp.path().join("u_sm");
    for (db, od) in [(&sorted_db, &s_dir), (&unsorted_db, &u_dir)] {
        let r = run_bin(&[
            "smudgeplot",
            "--database",
            s(db),
            "-L",
            "10",
            "-o",
            s(od),
            "--noise-filter",
            "1",
            "--lambda",
            "20",
        ]);
        assert!(
            r.status.success(),
            "smudgeplot --database failed: {}",
            stderr_of(&r)
        );
    }
    assert_eq!(
        fs::read(s_dir.join("pairs.smu")).unwrap(),
        fs::read(u_dir.join("pairs.smu")).unwrap(),
        "sorted and unsorted DBs must yield byte-identical pairs.smu"
    );
    assert!(!fs::read(s_dir.join("pairs.smu")).unwrap().is_empty());
    let sr: Value =
        serde_json::from_str(&fs::read_to_string(s_dir.join("report.json")).unwrap()).unwrap();
    let ur: Value =
        serde_json::from_str(&fs::read_to_string(u_dir.join("report.json")).unwrap()).unwrap();
    assert_eq!(sr["lambda"], ur["lambda"]);
    assert_eq!(sr["fishnet_summary"], ur["fishnet_summary"]);
}

#[test]
fn compact_fallback_stderr_warning_and_strict_engine() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fasta = String::new();
    for i in 0..120u32 {
        let mut seq = String::with_capacity(80);
        let mut x = i
            .wrapping_add(1)
            .wrapping_mul(1103515245)
            .wrapping_add(12345);
        for _ in 0..80 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            seq.push(b"ACGT"[(x >> 30) as usize] as char);
        }
        fasta.push_str(&format!(">r{i}\n{seq}\n"));
    }
    let fa = tmp.path().join("c.fa");
    fs::write(&fa, fasta).unwrap();

    // Default --size at k=31 falls below lsize >= 30 floor -> warning + exact counts preserved.
    let c_db = tmp.path().join("compact_k31.rkdb");
    let r31 = run_bin(&[
        "count",
        "--engine",
        "compact",
        "-k",
        "31",
        "-i",
        s(&fa),
        "-o",
        s(&c_db),
        "-q",
    ]);
    assert!(r31.status.success(), "{}", stderr_of(&r31));
    let e31 = stderr_of(&r31);
    for needle in [
        "WARNING",
        "compact engine fallback",
        "requested engine",
        "actual engine",
        "lsize",
        "min --size",
    ] {
        assert!(e31.contains(needle), "missing '{needle}' in stderr: {e31}");
    }

    let ref_db = tmp.path().join("countengine_k31.rkdb");
    let rref = run_bin(&[
        "count",
        "--format-version",
        "2",
        "--engine",
        "countengine",
        "-k",
        "31",
        "-i",
        s(&fa),
        "-o",
        s(&ref_db),
        "-q",
    ]);
    assert!(rref.status.success(), "{}", stderr_of(&rref));
    let to_map = |p: &Path| {
        let db = RKDatabase::from_file_path(p).unwrap();
        let mut m = BTreeMap::new();
        for e in &db.entries {
            m.insert(e.kmer, e.count);
        }
        m
    };
    assert_eq!(
        to_map(&c_db),
        to_map(&ref_db),
        "fallback counts identical to countengine"
    );

    // k=26 stays on compact core by default (no fallback warning); k=27 warns.
    let k26 = run_bin(&[
        "count",
        "--engine",
        "compact",
        "-k",
        "26",
        "-i",
        s(&fa),
        "-o",
        s(&tmp.path().join("k26.rkdb")),
        "-q",
    ]);
    assert!(k26.status.success());
    assert!(
        !stderr_of(&k26).contains("compact engine fallback"),
        "k=26 should not fall back: {}",
        stderr_of(&k26)
    );
    let k27 = run_bin(&[
        "count",
        "--engine",
        "compact",
        "-k",
        "27",
        "-i",
        s(&fa),
        "-o",
        s(&tmp.path().join("k27.rkdb")),
        "-q",
    ]);
    assert!(k27.status.success());
    assert!(stderr_of(&k27).contains("compact engine fallback"));

    // --strict-engine makes fallback a hard exit-code-4 error and writes NO database.
    let strict_out = tmp.path().join("strict_must_not_exist.rkdb");
    let strict = run_bin(&[
        "count",
        "--engine",
        "compact",
        "--strict-engine",
        "-k",
        "31",
        "-i",
        s(&fa),
        "-o",
        s(&strict_out),
        "-q",
    ]);
    assert_eq!(
        strict.status.code(),
        Some(4),
        "stderr={}",
        stderr_of(&strict)
    );
    assert!(stderr_of(&strict).contains("strict-engine"));
    assert!(
        !strict_out.exists(),
        "strict-engine failure must not create .rkdb"
    );

    // --strict-engine when compact floor IS met succeeds cleanly with no warning.
    let ok_strict_out = tmp.path().join("ok_strict_k10.rkdb");
    let ok_strict = run_bin(&[
        "count",
        "--engine",
        "compact",
        "--strict-engine",
        "-k",
        "10",
        "-i",
        s(&fa),
        "-o",
        s(&ok_strict_out),
        "-q",
    ]);
    assert!(ok_strict.status.success(), "{}", stderr_of(&ok_strict));
    assert!(!stderr_of(&ok_strict).contains("compact engine fallback"));

    // Help text honesty: no `(lower RSS)` claim, documents floor and --strict-engine.
    let help = run_bin(&["count", "--help"]);
    let htxt = String::from_utf8_lossy(&help.stdout);
    assert!(
        !htxt.contains("lower RSS"),
        "count --help must not claim lower RSS"
    );
    assert!(
        htxt.contains("lsize >= 2k-32"),
        "count --help documents compact floor"
    );
    assert!(
        htxt.contains("--strict-engine"),
        "count --help lists --strict-engine"
    );
}

#[test]
fn p2_1_p2_2_k_range_single_merge_args_threads_and_query_dash_l() {
    let tmp = tempfile::tempdir().unwrap();
    let fa = tmp.path().join("s.fa");
    fs::write(&fa, ">a\nACGTACGTACGTACGTACGT\n>b\nACGTACGTAAAACCCCGGGG\n").unwrap();

    let help = run_bin(&["count", "--help"]);
    assert!(String::from_utf8_lossy(&help.stdout).contains("1..=256"));
    let bad_k = run_bin(&[
        "count",
        "-k",
        "257",
        "-i",
        s(&fa),
        "-o",
        s(&tmp.path().join("k257.rkdb")),
    ]);
    assert!(!bad_k.status.success());
    let e = stderr_of(&bad_k);
    assert!(
        e.contains("1..=256"),
        "count -k 257 stderr must state 1..=256: {e}"
    );
    assert!(!e.contains("127"), "count -k 257 must not mention 127: {e}");
    assert!(!tmp.path().join("k257.rkdb").exists());

    // Single MergeArgs definition: clap-parsed struct default batch_size == 100_000.
    let parsed = Args::try_parse_from([
        "rustkmer", "merge", "-i", "a.rkdb", "-i", "b.rkdb", "-o", "m.rkdb",
    ])
    .expect("parse merge args");
    match parsed.command {
        Commands::Merge(m) => {
            assert_eq!(m.batch_size, 100_000);
            assert_eq!(m.input.len(), 2);
            assert_eq!(m.num_threads, 0);
        }
        _ => panic!("expected Commands::Merge variant"),
    }

    // Build two real databases and merge with -i a -i b, -t, --threads and --num-threads alias.
    let db1 = tmp.path().join("m1.rkdb");
    let db2 = tmp.path().join("m2.rkdb");
    assert!(
        run_bin(&["count", "-k", "5", "-i", s(&fa), "-o", s(&db1), "-q"])
            .status
            .success()
    );
    assert!(
        run_bin(&["count", "-k", "5", "-C", "-i", s(&fa), "-o", s(&db2), "-q"])
            .status
            .success()
    );

    // Make db2 same canonical flag as db1 (merge rejects mixed canonical) by using non-canonical both.
    assert!(
        run_bin(&["count", "-k", "5", "-i", s(&fa), "-o", s(&db2), "-q"])
            .status
            .success()
    );
    let d1 = s(&db1).to_owned();
    let d2 = s(&db2).to_owned();
    for (tag, thread_args) in [
        ("a", vec!["-t", "2"]),
        ("b", vec!["--threads", "2"]),
        ("c", vec!["--num-threads", "2"]),
    ] {
        let out_p = tmp.path().join(format!("merged_{tag}.rkdb"));
        let mut args = vec![
            "merge",
            "-i",
            d1.as_str(),
            "-i",
            d2.as_str(),
            "-o",
            s(&out_p),
            "-q",
        ];
        args.extend(thread_args);
        let r = run_bin(&args);
        assert!(
            r.status.success(),
            "merge variant {tag} failed: {}",
            stderr_of(&r)
        );
        assert!(out_p.is_file());
    }
    // `-i a b` two values after one -i still works.
    let out_d = tmp.path().join("merged_d.rkdb");
    let rd = run_bin(&[
        "merge",
        "-i",
        d1.as_str(),
        d2.as_str(),
        "-o",
        s(&out_d),
        "-q",
    ]);
    assert!(rd.status.success(), "{}", stderr_of(&rd));

    // query -L keeps --no-load semantics and prints deprecation warning on stderr only.
    let q_short = run_bin(&["query", d1.as_str(), "ACGTA", "AAAAA", "-L"]);
    let q_long = run_bin(&["query", d1.as_str(), "ACGTA", "AAAAA", "--no-load"]);
    assert!(q_short.status.success(), "{}", stderr_of(&q_short));
    assert_eq!(q_short.stdout, q_long.stdout);
    assert!(
        stderr_of(&q_short).contains("deprecated") && stderr_of(&q_short).contains("--no-load")
    );
}

#[test]
fn histogram_dash_i_direct_matches_database_histogram_exact_bytes() {
    use flate2::write::GzEncoder;
    use flate2::Compression;

    let tmp = tempfile::tempdir().unwrap();
    // FASTA with short sequence and N bases; FASTQ with lowercase and N.
    let fasta = ">s1\nACGTACGTNNNACGTACGTTT\n>s2\nACGTAC\n>s3\nGGGGTTTTACGTACGTACGT\n";
    let fastq = "@q1\nacgtACGTNACGTACGT\n+\nIIIIIIIIIIIIIIIII\n@q2\nTTTTACGTACGTNNACGT\n+\nIIIIIIIIIIIIIIIIII\n";
    let fa_path = tmp.path().join("seq.fa");
    let fq_path = tmp.path().join("seq.fq");
    let gz_path = tmp.path().join("seq.fq.gz");
    fs::write(&fa_path, fasta).unwrap();
    fs::write(&fq_path, fastq).unwrap();
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(fastq.as_bytes()).unwrap();
    fs::write(&gz_path, gz.finish().unwrap()).unwrap();

    for (k, canon) in [(7usize, false), (7, true), (5, false), (31, true)] {
        for (case, files) in [
            ("fq", vec![fq_path.clone()]),
            ("fa_gz", vec![fa_path.clone(), gz_path.clone()]),
            (
                "all3",
                vec![fa_path.clone(), fq_path.clone(), gz_path.clone()],
            ),
        ] {
            let tag = format!("k{k}_c{}_{case}", canon as u8);
            let db = tmp.path().join(format!("{tag}.rkdb"));
            let h_db = tmp.path().join(format!("{tag}_db.hist"));
            let h_direct = tmp.path().join(format!("{tag}_direct.hist"));

            let k_str = k.to_string();
            let mut c_args = vec!["count", "-k", k_str.as_str(), "-i"];
            for f in &files {
                c_args.push(s(f));
            }
            c_args.extend(["-o", s(&db), "-q"]);
            if canon {
                c_args.push("-C");
            }
            let c_out = run_bin(&c_args);
            assert!(
                c_out.status.success(),
                "count failed: {}",
                stderr_of(&c_out)
            );

            let hd = run_bin(&["histogram", "--database", s(&db), "-o", s(&h_db)]);
            assert!(
                hd.status.success(),
                "histogram --database failed: {}",
                stderr_of(&hd)
            );

            let mut hi_args = vec!["histogram", "-i"];
            let file_strs: Vec<&str> = files.iter().map(|p| s(p)).collect();
            hi_args.extend(&file_strs);
            hi_args.extend(["-k", k_str.as_str(), "-o", s(&h_direct)]);
            if canon {
                hi_args.push("-C");
            }
            let hi = run_bin(&hi_args);
            assert!(
                hi.status.success(),
                "histogram -i failed: {}",
                stderr_of(&hi)
            );
            assert_eq!(
                fs::read(&h_db).unwrap(),
                fs::read(&h_direct).unwrap(),
                "direct histogram -i must equal build-db histogram byte-for-byte ({tag})"
            );
        }
    }

    // CLI misuse: mutually exclusive inputs, missing -k, missing input, existing output -> nonzero.
    let db0 = tmp.path().join("k7_c0_fq.rkdb");
    assert!(run_bin(&[
        "histogram",
        "--database",
        s(&db0),
        "-i",
        s(&fq_path),
        "-k",
        "7",
        "-o",
        s(&tmp.path().join("bad1"))
    ])
    .status
    .code()
    .is_some_and(|c| c == 2));
    assert_eq!(
        run_bin(&[
            "histogram",
            "-i",
            s(&fq_path),
            "-o",
            s(&tmp.path().join("bad2"))
        ])
        .status
        .code(),
        Some(2)
    );
    assert_eq!(
        run_bin(&["histogram", "-o", s(&tmp.path().join("bad3"))])
            .status
            .code(),
        Some(2)
    );
    let existing_out = tmp.path().join("k7_c0_fq_db.hist");
    let exist_res = run_bin(&["histogram", "--database", s(&db0), "-o", s(&existing_out)]);
    assert_eq!(
        exist_res.status.code(),
        Some(3),
        "{}",
        stderr_of(&exist_res)
    );
    assert!(stderr_of(&exist_res).contains("already exists"));
}
