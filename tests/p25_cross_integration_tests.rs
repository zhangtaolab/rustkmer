//! Cross-slice integration tests for Phase 25 merged features:
//! - binned v3 fast path vs BAM/SAM streaming readers,
//! - BAM input with large-k (`k > 64`) counting verified against KMC `-fbam` ground truth,
//! - KFF containers used as `filter-reads` reference databases alongside RKDB,
//! - container sniffing boundaries between LargeK, KFF, and RKDB.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sha2::{Digest, Sha256};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("failed to spawn rustkmer binary")
}

fn run_env(args: &[&str], key: &str, val: &str) -> Output {
    Command::new(bin())
        .args(args)
        .env(key, val)
        .output()
        .expect("failed to spawn rustkmer binary")
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/interop")
        .join(name)
}

fn s(p: &Path) -> &str {
    p.to_str().expect("non-utf8 path")
}

fn parse_dump_tsv(text: &str) -> Vec<(String, u64)> {
    let mut pairs: Vec<(String, u64)> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let mut it = l.split_whitespace();
            let k = it.next().expect("kmer column").to_string();
            let c: u64 = it
                .next()
                .expect("count column")
                .parse()
                .expect("numeric count");
            (k, c)
        })
        .collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    pairs
}

#[test]
fn bam_and_sam_identical_with_and_without_binned_fast_path() {
    let tmp = tempfile::tempdir().unwrap();
    for (fname, expected_total, expected_distinct) in [
        ("sample_reads.bam", 77_608u64, 77_148usize),
        ("sample_reads.sam", 77_608u64, 77_148usize),
    ] {
        let input = fixture(fname);
        let out_default = tmp.path().join(format!("{fname}.default.rkdb"));
        let out_nobinned = tmp.path().join(format!("{fname}.nobinned.rkdb"));

        let r1 = run(&[
            "count",
            "-i",
            s(&input),
            "-k",
            "21",
            "-C",
            "-t",
            "4",
            "-o",
            s(&out_default),
            "-q",
        ]);
        assert!(
            r1.status.success(),
            "{fname} default failed: {:?}",
            r1.stderr
        );

        let r2 = run_env(
            &[
                "count",
                "-i",
                s(&input),
                "-k",
                "21",
                "-C",
                "-t",
                "4",
                "-o",
                s(&out_nobinned),
                "-q",
            ],
            "RUSTKMER_DISABLE_BINNED_V3",
            "1",
        );
        assert!(
            r2.status.success(),
            "{fname} non-binned failed: {:?}",
            r2.stderr
        );
        assert_eq!(
            fs::read(&out_default).unwrap(),
            fs::read(&out_nobinned).unwrap(),
            "{fname} output must be identical with and without binned fast path"
        );

        let dump = run(&["dump", s(&out_default)]);
        assert!(dump.status.success(), "dump failed: {:?}", dump.stderr);
        let pairs = parse_dump_tsv(&String::from_utf8(dump.stdout).unwrap());
        assert_eq!(pairs.len(), expected_distinct, "{fname} distinct mismatch");
        assert_eq!(
            pairs.iter().map(|(_, c)| *c).sum::<u64>(),
            expected_total,
            "{fname} total observations mismatch"
        );
    }
}

#[test]
fn bam_input_large_k_k100_matches_kmc_fbam_ground_truth() {
    let tmp = tempfile::tempdir().unwrap();
    let input = fixture("sample_reads.bam");
    let out = tmp.path().join("bigk_bam.rkdb");

    // Run with default settings (binned enabled for k<=64 FASTQ; k>64 must cleanly use large-k path).
    let r = run(&[
        "count",
        "-i",
        s(&input),
        "-k",
        "100",
        "-C",
        "-t",
        "4",
        "-o",
        s(&out),
        "-q",
    ]);
    assert!(
        r.status.success(),
        "large-k BAM count failed: {}",
        String::from_utf8_lossy(&r.stderr)
    );

    let dump = run(&["dump", s(&out)]);
    assert!(dump.status.success(), "dump failed: {:?}", dump.stderr);
    let text = String::from_utf8(dump.stdout).unwrap();
    let pairs = parse_dump_tsv(&text);
    assert_eq!(pairs.len(), 11_644, "distinct k=100 keys from KMC -fbam");
    assert_eq!(
        pairs.iter().map(|(_, c)| *c).sum::<u64>(),
        12_025,
        "total windows"
    );
    assert_eq!(
        pairs.iter().map(|(_, c)| *c).max().unwrap(),
        21,
        "max coverage"
    );
    for (k, _) in &pairs {
        assert_eq!(k.len(), 100, "key length must be 100");
    }

    // Cryptographic exact match against KMC 3.2.4 `-k100 -fbam -ci1 -cs4294967295 -C` dump
    // sorted as `kmer\tcount\n` lines (verified locally: distinct=11644 total=12025).
    let mut joined = String::new();
    for (k, c) in &pairs {
        joined.push_str(&format!("{}\t{}\n", k, c));
    }
    let digest = format!("{:x}", Sha256::digest(joined.as_bytes()));
    assert_eq!(
        digest, "77d69718e735e0943c90f56e1d1b70ac0d29be9fbe6f69388ef05a35b44b7809",
        "large-k counts from BAM must match KMC -fbam key-for-key and count-for-count"
    );

    // Point query on the large-k DB built from BAM: top key must return 21, absent key returns 0.
    let top_k = pairs.iter().max_by_key(|(_, c)| *c).unwrap().0.clone();
    let q = run(&["query", s(&out), &top_k, "A".repeat(100).as_str()]);
    assert!(q.status.success(), "query failed: {:?}", q.stderr);
    let vals: Vec<u64> = String::from_utf8(q.stdout)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let mut it = l.split_whitespace();
            let _key = it.next();
            it.next()
                .unwrap_or(l.trim())
                .parse::<u64>()
                .unwrap_or_else(|_| l.trim().parse().expect("count value"))
        })
        .collect();
    assert_eq!(
        vals.len(),
        2,
        "expected 2 query result rows, got: {:?}",
        vals
    );
    assert_eq!(vals[0], 21);
    assert_eq!(vals[1], 0);
}

#[test]
fn kff_reference_database_in_filter_reads_matches_rkdb_reference() {
    let tmp = tempfile::tempdir().unwrap();
    // Build reference .rkdb (v3) from filter_ref.fa (k=7 non-canonical).
    let ref_fa = fixture("filter_ref.fa");
    let ref_rkdb = tmp.path().join("ref.rkdb");
    let ref_kff = tmp.path().join("ref.kff");

    let rc = run(&[
        "count",
        "-i",
        s(&ref_fa),
        "-k",
        "7",
        "--format-version",
        "3",
        "-o",
        s(&ref_rkdb),
        "-q",
    ]);
    assert!(rc.status.success(), "ref count failed: {:?}", rc.stderr);

    let cv = run(&[
        "convert",
        "-i",
        s(&ref_rkdb),
        "--output-format",
        "kff",
        "-o",
        s(&ref_kff),
    ]);
    assert!(
        cv.status.success(),
        "convert rkdb->kff failed: {:?}",
        cv.stderr
    );

    let reads = fixture("filter_reads.fq");
    for extra in [vec![], vec!["--trim"]] {
        let out_rk = tmp.path().join(if extra.is_empty() {
            "drop_rk.fq"
        } else {
            "trim_rk.fq"
        });
        let out_kff = tmp.path().join(if extra.is_empty() {
            "drop_kff.fq"
        } else {
            "trim_kff.fq"
        });

        let mut a = vec![
            "filter-reads",
            "-d",
            s(&ref_rkdb),
            "-k",
            "7",
            "--no-canonical",
            "--min-kmers",
            "1",
            "-i",
            s(&reads),
            "-o",
            s(&out_rk),
        ];
        let mut b = vec![
            "filter-reads",
            "-d",
            s(&ref_kff),
            "--db-format",
            "kff",
            "-k",
            "7",
            "--no-canonical",
            "--min-kmers",
            "1",
            "-i",
            s(&reads),
            "-o",
            s(&out_kff),
        ];
        a.extend_from_slice(&extra);
        b.extend_from_slice(&extra);

        let ra = run(&a);
        let rb = run(&b);
        assert!(
            ra.status.success(),
            "filter-reads rkdb failed: {:?}",
            ra.stderr
        );
        assert!(
            rb.status.success(),
            "filter-reads kff failed: {:?}",
            rb.stderr
        );
        assert_eq!(
            fs::read(&out_rk).unwrap(),
            fs::read(&out_kff).unwrap(),
            "filter-reads output must be byte-identical with RKDB vs KFF reference databases (mode {:?})",
            extra
        );
    }
}

#[test]
fn container_formats_reject_wrong_db_format_and_largek_ref_in_filter_reads() {
    let tmp = tempfile::tempdir().unwrap();
    // Large-k database k=100 from synthetic sequence
    let fa = tmp.path().join("seq.fa");
    fs::write(
        &fa,
        format!(">r1\n{}\n", "ACGTTGCANNTCGGATCCGGGAAATTTCCCGGG".repeat(20)),
    )
    .unwrap();
    let bigk = tmp.path().join("bigk.rkdb");
    let rc = run(&["count", "-i", s(&fa), "-k", "100", "-o", s(&bigk), "-q"]);
    assert!(rc.status.success(), "bigk count failed: {:?}", rc.stderr);

    // --db-format kff on large-k container must fail cleanly (non-zero, no panic)
    let q_bad = run(&["query", "--db-format", "kff", s(&bigk), &"A".repeat(100)]);
    assert!(
        !q_bad.status.success(),
        "wrong --db-format kff on large-k must fail"
    );

    // KFF container must work with --db-format kff
    let ref_fa = fixture("filter_ref.fa");
    let ref_kff = tmp.path().join("k.rff.kff");
    let rk = run(&[
        "convert",
        "-i",
        s(&ref_fa),
        "--output-format",
        "kff",
        "-k",
        "7",
        "-o",
        s(&ref_kff),
    ]);
    if rk.status.success() {
        let q_ok = run(&["query", "--db-format", "kff", s(&ref_kff), "ACGTACG"]);
        assert!(
            q_ok.status.success(),
            "query on KFF must succeed: {:?}",
            q_ok.stderr
        );
    } else {
        // If convert of text requires .jf/.rkdb input or explicit flags, KFF tests above already cover KFF query.
        let ref_rkdb = tmp.path().join("r.rkdb");
        assert!(run(&[
            "count",
            "-i",
            s(&ref_fa),
            "-k",
            "7",
            "-o",
            s(&ref_rkdb),
            "-q"
        ])
        .status
        .success());
        assert!(run(&[
            "convert",
            "-i",
            s(&ref_rkdb),
            "--output-format",
            "kff",
            "-o",
            s(&ref_kff)
        ])
        .status
        .success());
        let q_ok = run(&["query", "--db-format", "kff", s(&ref_kff), "ACGTACG"]);
        assert!(
            q_ok.status.success(),
            "query on KFF must succeed: {:?}",
            q_ok.stderr
        );
    }

    // Large-k reference DB in filter-reads must fail cleanly without panic (exit code non-zero).
    let reads = fixture("filter_reads.fq");
    let out = tmp.path().join("filtered_out.fq");
    let fr = run(&[
        "filter-reads",
        "-d",
        s(&bigk),
        "-i",
        s(&reads),
        "-o",
        s(&out),
    ]);
    assert!(
        !fr.status.success(),
        "filter-reads with large-k ref DB must reject cleanly"
    );
    let stderr = String::from_utf8_lossy(&fr.stderr);
    assert!(
        !stderr.contains("panicked"),
        "filter-reads must fail gracefully, not panic: {stderr}"
    );
}
