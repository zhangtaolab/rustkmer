//! Phase 18 PR 18.2 lineage-audit three-layer content verification tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn rk(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(args)
        .output()
        .expect("run rustkmer")
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn read_json(p: &Path) -> Value {
    serde_json::from_slice(&fs::read(p).unwrap()).expect("valid JSON")
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Build FASTQ from a deterministic pool of fixed-length sequences (identical
/// read count & length distribution, so read/base/window totals match A vs B).
fn write_pool_fastq(path: &Path, pool: &[String], n_reads: usize) {
    let mut out = String::new();
    for i in 0..n_reads {
        let seq = &pool[(i * 7 + i / 13) % pool.len()];
        out.push_str(&format!("@r{i}\n{seq}\n+\n{}\n", "I".repeat(seq.len())));
    }
    fs::write(path, out).unwrap();
}

fn make_pool(seed: u64, n_seqs: usize, len: usize) -> Vec<String> {
    let mut state = seed;
    let mut out = Vec::with_capacity(n_seqs);
    for _ in 0..n_seqs {
        let mut s = String::with_capacity(len);
        for _ in 0..len {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            s.push(b"ACGT"[(state >> 62) as usize] as char);
        }
        out.push(s);
    }
    out
}

fn build_stats_db_hist(
    root: &Path,
    tag: &str,
    fastq: &Path,
    k: usize,
    canonical: bool,
) -> (PathBuf, PathBuf, PathBuf) {
    let stats = root.join(format!("{tag}_stats.json"));
    let db = root.join(format!("{tag}.rkdb"));
    let hist = root.join(format!("{tag}.hist"));
    let k_str = k.to_string();
    let fs_args = vec![
        "fastq-stats",
        "-k",
        k_str.as_str(),
        "-i",
        s(fastq),
        "-o",
        s(&stats),
    ];
    let r1 = rk(&fs_args);
    assert!(r1.status.success(), "fastq-stats failed: {}", stderr(&r1));

    let mut c_args = vec![
        "count",
        "-k",
        k_str.as_str(),
        "-i",
        s(fastq),
        "-o",
        s(&db),
        "-q",
    ];
    if canonical {
        c_args.push("-C");
    }
    let c = rk(&c_args);
    assert!(c.status.success(), "count failed: {}", stderr(&c));

    let h = rk(&["histogram", "--database", s(&db), "-o", s(&hist)]);
    assert!(h.status.success(), "histogram failed: {}", stderr(&h));
    (stats, db, hist)
}

#[test]
fn cross_sample_swap_fails_rc4_while_true_lineage_passes_both_canonical_modes() {
    let tmp = tempfile::tempdir().unwrap();
    let pool_a = make_pool(1111, 400, 100);
    let pool_b = make_pool(9999, 400, 100);
    let fa = tmp.path().join("A.fq");
    let fb = tmp.path().join("B.fq");
    write_pool_fastq(&fa, &pool_a, 4_000);
    write_pool_fastq(&fb, &pool_b, 4_000);

    for canonical in [true, false] {
        let tag = if canonical { "canon" } else { "raw" };
        let (sa, db_a, ha) =
            build_stats_db_hist(tmp.path(), &format!("{tag}_A"), &fa, 15, canonical);
        let (sb, db_b, hb) =
            build_stats_db_hist(tmp.path(), &format!("{tag}_B"), &fb, 15, canonical);

        // Identical read count, bases and valid k-mer window totals -> legacy budget layer blind.
        let sa_j = read_json(&sa);
        let sb_j = read_json(&sb);
        assert_eq!(sa_j["totals"]["reads"], sb_j["totals"]["reads"]);
        assert_eq!(sa_j["totals"]["bases"], sb_j["totals"]["bases"]);
        assert_eq!(
            sa_j["totals"]["valid_kmer_windows"],
            sb_j["totals"]["valid_kmer_windows"]
        );

        // Positive controls: true lineage passes for canonical and non-canonical DBs.
        for (label, st, db, hist) in [("A_true", &sa, &db_a, &ha), ("B_true", &sb, &db_b, &hb)] {
            let out_p = tmp.path().join(format!("{tag}_{label}_audit.json"));
            let o = rk(&[
                "lineage-audit",
                "--fastq-stats",
                s(st),
                "--database",
                s(db),
                "--histogram",
                s(hist),
                "-o",
                s(&out_p),
                "--expected-reads",
                "4000",
            ]);
            assert!(
                o.status.success(),
                "positive {label} canonical={canonical} failed: {}",
                stderr(&o)
            );
            let r = read_json(&out_p);
            assert_eq!(r["status"], "pass");
            assert_eq!(r["content_identity"]["performed"], true);
            assert_eq!(r["checks"]["content_sample_identity_matches"], true);
            assert_eq!(r["content_identity"]["count_exact_fraction"], 1.0);
            assert!(r["content_identity"]["filtered_low_count"].is_u64());
            assert!(r["content_identity"]["hit_lower_95"].as_f64().unwrap() >= 0.90);
        }

        // Cross-sample swaps: totals and histogram vector all internally consistent
        // between B DB and B histogram, and FASTQ A totals match — content catches it.
        for (label, st, db, hist) in [("A_in_B", &sa, &db_b, &hb), ("B_in_A", &sb, &db_a, &ha)] {
            let out_p = tmp.path().join(format!("{tag}_{label}_swap.json"));
            let o = rk(&[
                "lineage-audit",
                "--fastq-stats",
                s(st),
                "--database",
                s(db),
                "--histogram",
                s(hist),
                "-o",
                s(&out_p),
                "--expected-reads",
                "4000",
            ]);
            assert_eq!(
                o.status.code(),
                Some(4),
                "cross-sample {label} canonical={canonical} must exit 4: {}",
                stderr(&o)
            );
            assert!(o.stdout.is_empty());
            let r = read_json(&out_p);
            assert_eq!(r["status"], "fail");
            assert_eq!(r["checks"]["content_sample_identity_matches"], false);
            assert_eq!(r["checks"]["histogram_frequency_vector_matches"], true);
            assert!(r["content_identity"]["hit_lower_95"].as_f64().unwrap() < 0.90);
            assert!(r["content_identity"]["indistinguishability_boundary"]
                .as_str()
                .unwrap()
                .contains("SAME genome"));
        }
    }
}

#[test]
fn fastq_stats_sha256_determinism_and_10k_kmv_cap_end_to_end_exact() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fastq = String::new();
    let pool = make_pool(424242, 16_000, 60);
    for (i, seq) in pool.iter().enumerate() {
        for rep in 0..3 {
            fastq.push_str(&format!(
                "@k{i}_{rep}\n{seq}\n+\n{}\n",
                "I".repeat(seq.len())
            ));
        }
    }
    let fq = tmp.path().join("large_distinct.fq");
    fs::write(&fq, fastq).unwrap();

    let s1 = tmp.path().join("s1.json");
    let s2 = tmp.path().join("s2.json");
    for out in [&s1, &s2] {
        let o = rk(&["fastq-stats", "-k", "15", "-i", s(&fq), "-o", s(out)]);
        assert!(o.status.success(), "{}", stderr(&o));
    }
    assert_eq!(
        fs::read(&s1).unwrap(),
        fs::read(&s2).unwrap(),
        "byte-identical across runs"
    );
    let j = read_json(&s1);
    assert_eq!(
        j["input_file_sha256"],
        rustkmer::report::sha256_file(&fq).unwrap()
    );
    assert_eq!(
        j["per_file"][0]["input_file_sha256"],
        rustkmer::report::sha256_file(&fq).unwrap()
    );
    assert_eq!(
        j["sample_key_counts"].as_object().unwrap().len(),
        10_000,
        "KMV sample cap must be exactly 10,000 when >10k distinct canonical keys"
    );

    // End-to-end content check against DB built from same input passes with KMV cap full.
    let db = tmp.path().join("big.rkdb");
    let hist = tmp.path().join("big.hist");
    let audit = tmp.path().join("big_audit.json");
    assert!(rk(&["count", "-k", "15", "-i", s(&fq), "-o", s(&db), "-q"])
        .status
        .success());
    assert!(rk(&["histogram", "--database", s(&db), "-o", s(&hist)])
        .status
        .success());
    let a = rk(&[
        "lineage-audit",
        "--fastq-stats",
        s(&s1),
        "--database",
        s(&db),
        "--histogram",
        s(&hist),
        "-o",
        s(&audit),
    ]);
    assert!(
        a.status.success(),
        "large KMV exact-count audit failed: {}",
        stderr(&a)
    );
    assert!(
        read_json(&audit)["content_identity"]["eligible_keys"]
            .as_u64()
            .unwrap()
            >= 100
    );
}

#[test]
fn min_count_filter_mode_and_overwrite_semantics() {
    let tmp = tempfile::tempdir().unwrap();
    // High-copy pool (counts >> 3) PLUS many singleton sequences (count 1) so -L 3 truly filters.
    let pool = make_pool(777, 300, 100);
    let mut records = Vec::new();
    for i in 0..3_000usize {
        records.push(pool[(i * 7 + i / 13) % pool.len()].clone());
    }
    records.extend(make_pool(888, 50_000, 100));
    let fq = tmp.path().join("mc.fq");
    {
        let mut text = String::new();
        for (i, seq) in records.iter().enumerate() {
            text.push_str(&format!("@r{i}\n{seq}\n+\n{}\n", "I".repeat(seq.len())));
        }
        fs::write(&fq, text).unwrap();
    }

    let stats = tmp.path().join("mc_stats.json");
    assert!(
        rk(&["fastq-stats", "-k", "15", "-i", s(&fq), "-o", s(&stats)])
            .status
            .success()
    );
    let db = tmp.path().join("mc_L3.rkdb");
    let hist = tmp.path().join("mc_L3.hist");
    assert!(rk(&[
        "count",
        "-k",
        "15",
        "-L",
        "3",
        "-i",
        s(&fq),
        "-o",
        s(&db),
        "-q"
    ])
    .status
    .success());
    assert!(rk(&["histogram", "--database", s(&db), "-o", s(&hist)])
        .status
        .success());

    // Without allow flag: raw FASTQ windows != filtered DB observations -> fails.
    let a_no = tmp.path().join("mc_no.json");
    let r_no = rk(&[
        "lineage-audit",
        "--fastq-stats",
        s(&stats),
        "--database",
        s(&db),
        "--histogram",
        s(&hist),
        "-o",
        s(&a_no),
    ]);
    assert!(!r_no.status.success());
    assert_eq!(
        read_json(&a_no)["checks"]["fastq_valid_windows_match_database_observations"],
        false
    );

    // With --allow-min-count-filter: filtered口径 audit passes and low-count keys counted as filtered_low_count.
    let a_yes = tmp.path().join("mc_yes.json");
    let r_yes = rk(&[
        "lineage-audit",
        "--fastq-stats",
        s(&stats),
        "--database",
        s(&db),
        "--histogram",
        s(&hist),
        "-o",
        s(&a_yes),
        "--allow-min-count-filter",
    ]);
    assert!(
        r_yes.status.success(),
        "filtered audit failed: {}",
        stderr(&r_yes)
    );
    let jy = read_json(&a_yes);
    assert_eq!(jy["status"], "pass");
    assert!(
        jy["content_identity"]["count_threshold_t"]
            .as_u64()
            .unwrap()
            >= 3
    );
    assert_eq!(
        jy["content_identity"]["allow_min_count_filter_applied"],
        true
    );

    // Existing report without --overwrite rejected rc=3 and file untouched; --overwrite replaces.
    let first_bytes = fs::read(&a_yes).unwrap();
    let blocked = rk(&[
        "lineage-audit",
        "--fastq-stats",
        s(&stats),
        "--database",
        s(&db),
        "--histogram",
        s(&hist),
        "-o",
        s(&a_yes),
        "--allow-min-count-filter",
    ]);
    assert_eq!(blocked.status.code(), Some(3));
    assert!(stderr(&blocked).contains("already exists"));
    assert_eq!(fs::read(&a_yes).unwrap(), first_bytes);

    let replaced = rk(&[
        "lineage-audit",
        "--fastq-stats",
        s(&stats),
        "--database",
        s(&db),
        "--histogram",
        s(&hist),
        "-o",
        s(&a_yes),
        "--allow-min-count-filter",
        "--overwrite",
        "--expected-reads",
        "53000",
    ]);
    assert!(replaced.status.success(), "{}", stderr(&replaced));
    assert_eq!(read_json(&a_yes)["expected"]["reads"], 53000);
}
