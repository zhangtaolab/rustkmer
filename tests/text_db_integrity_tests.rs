//! Phase 15 hard-gate tests: strict text database format, v2 length integrity,
//! empty-database support, and merge failure atomicity.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rustkmer::database::format::{DatabaseHeader, KmerEntry};
use rustkmer::kmer::encoding::encode_kmer_bytes_u128;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run rustkmer")
}

fn write_rkdb(path: &Path, k: u8, canonical: bool, sorted: bool, pairs: &[(&str, u32)]) {
    let mut encoded: Vec<(u128, u32)> = pairs
        .iter()
        .map(|(s, c)| (encode_kmer_bytes_u128(s.as_bytes()).unwrap(), *c))
        .collect();
    if sorted {
        encoded.sort_by_key(|(k, _)| *k);
    }
    let mut f = fs::File::create(path).unwrap();
    let mut header = DatabaseHeader::new(k, encoded.len() as u64, canonical);
    header.sorted = sorted;
    header.write_to(&mut f).unwrap();
    for (key, count) in encoded {
        KmerEntry::new(key, count).write_to(&mut f).unwrap();
    }
}

fn assert_three_consumers_rc4(db: &Path, query_key: &str) {
    let db_s = db.to_str().unwrap();
    let dump = run(&["dump", db_s]);
    assert_eq!(
        dump.status.code(),
        Some(4),
        "dump on {} expected rc=4, got {:?}, stderr={}",
        db.display(),
        dump.status.code(),
        String::from_utf8_lossy(&dump.stderr)
    );
    assert!(
        !String::from_utf8_lossy(&dump.stdout).contains("Successfully dumped"),
        "truncated/corrupt dump must never claim success"
    );

    let stats = run(&["stats", db_s]);
    assert_eq!(
        stats.status.code(),
        Some(4),
        "stats on {} expected rc=4, got {:?}, stderr={}",
        db.display(),
        stats.status.code(),
        String::from_utf8_lossy(&stats.stderr)
    );

    let query = run(&["query", db_s, query_key]);
    assert_eq!(
        query.status.code(),
        Some(4),
        "query on {} expected rc=4, got {:?}, stderr={}",
        db.display(),
        query.status.code(),
        String::from_utf8_lossy(&query.stderr)
    );
}

#[test]
fn tsv_attack_matrix_all_consumers_return_rc4() {
    let dir = tempfile::tempdir().unwrap();

    // 1. Truncated RKDB magic files: exact plan lengths 42, 102, 112 and +/- record cuts.
    let mut full_bytes = Vec::new();
    let mut header = DatabaseHeader::new(5, 4, false);
    header.sorted = true;
    header.write_to(&mut full_bytes).unwrap();
    for (k, c) in [("ACGTA", 3u32), ("CGTTA", 2), ("TTGCA", 1), ("AAAAC", 9)] {
        KmerEntry::new(encode_kmer_bytes_u128(k.as_bytes()).unwrap(), c)
            .write_to(&mut full_bytes)
            .unwrap();
    }
    assert_eq!(full_bytes.len(), 122);
    for len in [4usize, 41, 42, 61, 102, 112, 121, 130] {
        let p = dir.path().join(format!("trunc_{}.rkdb", len));
        if len <= full_bytes.len() {
            fs::write(&p, &full_bytes[..len]).unwrap();
        } else {
            let mut extra = full_bytes.clone();
            extra.extend(vec![0u8; len - full_bytes.len()]);
            fs::write(&p, &extra).unwrap();
        }
        assert_three_consumers_rc4(&p, "ACGTA");
    }

    // 2. Fake / corrupt text files (must all be rc=4 on dump, stats, query).
    let bad_texts: &[(&str, &[u8])] = &[
        ("bare_tsv_no_header", b"ACGTA\t7\nCGTTA\t3\n"),
        ("garbage_text", b"not a database at all\n"),
        (
            "nul_in_header",
            b"# rustkmer-text v1\0 k=5 canonical=0 total=1\nACGTA\t7\n",
        ),
        (
            "nul_in_body",
            b"# rustkmer-text v1 k=5 canonical=0 total=1\nACGTA\t7\0\n",
        ),
        (
            "bad_row_non_acgt",
            b"# rustkmer-text v1 k=5 canonical=0 total=1\nACGNN\t7\n",
        ),
        (
            "bad_row_count_alpha",
            b"# rustkmer-text v1 k=5 canonical=0 total=1\nACGTA\tx7\n",
        ),
        (
            "mixed_k_lengths",
            b"# rustkmer-text v1 k=5 canonical=0 total=2\nACGTA\t7\nCGGT\t3\n",
        ),
        (
            "duplicate_key",
            b"# rustkmer-text v1 k=5 canonical=0 total=2\nACGTA\t7\nACGTA\t3\n",
        ),
        (
            "too_few_rows",
            b"# rustkmer-text v1 k=5 canonical=0 total=2\nACGTA\t7\n",
        ),
        (
            "too_many_rows",
            b"# rustkmer-text v1 k=5 canonical=0 total=1\nACGTA\t7\nCGTTA\t3\n",
        ),
        (
            "no_final_newline",
            b"# rustkmer-text v1 k=5 canonical=0 total=1\nACGTA\t7",
        ),
        (
            "header_only_no_newline",
            b"# rustkmer-text v1 k=5 canonical=0 total=0",
        ),
        (
            "noncanonical_on_canon1",
            b"# rustkmer-text v1 k=5 canonical=1 total=1\nTTGCA\t5\n",
        ),
        (
            "budget_bomb_total",
            b"# rustkmer-text v1 k=5 canonical=0 total=99999999999999\n",
        ),
        (
            "bad_canonical_field",
            b"# rustkmer-text v1 k=5 canonical=true total=1\nACGTA\t7\n",
        ),
        (
            "double_space_header",
            b"# rustkmer-text  v1 k=5 canonical=0 total=1\nACGTA\t7\n",
        ),
    ];
    for (name, bytes) in bad_texts {
        let p = dir.path().join(format!("{}.txt", name));
        fs::write(&p, bytes).unwrap();
        assert_three_consumers_rc4(&p, "ACGTA");
    }
}

#[test]
fn valid_count_text_matches_binary_in_all_consumers() {
    for engine in ["countengine", "compact"] {
        let dir = tempfile::tempdir().unwrap();
        let fa = dir.path().join("in.fa");
        fs::write(&fa, b">s1\nACGTACGTATCGATCGTTGCAACGTA\n>s2\nTTGCACGTAC\n").unwrap();
        let bin_db = dir.path().join("out.rkdb");
        let txt_db = dir.path().join("out.txt");
        for (fmt, out) in [("binary", &bin_db), ("text", &txt_db)] {
            let out = run(&[
                "count",
                "--format-version",
                "2",
                "-k",
                "5",
                "--engine",
                engine,
                "--format",
                fmt,
                "-i",
                fa.to_str().unwrap(),
                "-o",
                out.to_str().unwrap(),
                "--threads",
                "2",
            ]);
            assert!(
                out.status.success(),
                "{} {} failed: {}",
                engine,
                fmt,
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let text = fs::read_to_string(&txt_db).unwrap();
        let mut lines = text.lines();
        let first = lines.next().unwrap();
        assert!(
            first.starts_with("# rustkmer-text v1 k=5 canonical=0 total="),
            "unexpected text header: {}",
            first
        );
        let total: usize = first.rsplit('=').next().unwrap().parse().unwrap();
        assert_eq!(
            lines.clone().count(),
            total,
            "declared total must equal data row count"
        );

        // dump consumer: rc=0 and same (seq, count) set as binary dump.
        let d_bin = run(&["dump", bin_db.to_str().unwrap()]);
        let d_txt = run(&["dump", txt_db.to_str().unwrap()]);
        assert_eq!(
            d_txt.status.code(),
            Some(0),
            "dump text stderr: {}",
            String::from_utf8_lossy(&d_txt.stderr)
        );
        let rows = |o: &Output| {
            let mut v: Vec<String> = String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| l.to_string())
                .collect();
            v.sort();
            v
        };
        assert_eq!(
            rows(&d_txt),
            rows(&d_bin),
            "{} text dump must equal binary dump",
            engine
        );

        // stats consumer: rc=0.
        let s_txt = run(&["stats", txt_db.to_str().unwrap()]);
        assert_eq!(
            s_txt.status.code(),
            Some(0),
            "stats text stderr: {}",
            String::from_utf8_lossy(&s_txt.stderr)
        );

        // query consumer (positional and batch -L): rc=0 and exact counts from binary.
        for key in ["ACGTA", "TTGCA", "AAAAA"] {
            let q_bin = run(&["query", bin_db.to_str().unwrap(), key]);
            let q_txt = run(&["query", txt_db.to_str().unwrap(), key]);
            assert_eq!(q_txt.status.code(), Some(0));
            assert_eq!(
                String::from_utf8_lossy(&q_txt.stdout),
                String::from_utf8_lossy(&q_bin.stdout),
                "{} query mismatch for {}",
                engine,
                key
            );
        }
    }
}

#[test]
fn legal_empty_database_supported_across_readers() {
    let dir = tempfile::tempdir().unwrap();
    let empty_rkdb = dir.path().join("empty.rkdb");
    write_rkdb(&empty_rkdb, 5, false, true, &[]);

    let d = run(&["dump", empty_rkdb.to_str().unwrap()]);
    assert_eq!(d.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&d.stdout).contains("# total_kmers: 0"));

    let q = run(&["query", empty_rkdb.to_str().unwrap(), "ACGTA"]);
    assert_eq!(
        q.status.code(),
        Some(0),
        "query empty stderr: {}",
        String::from_utf8_lossy(&q.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&q.stdout), "ACGTA\t0\n");

    let batch = dir.path().join("batch.txt");
    fs::write(&batch, b"ACGTA\nTTGCA\n").unwrap();
    let qb = run(&[
        "query",
        empty_rkdb.to_str().unwrap(),
        "-b",
        batch.to_str().unwrap(),
        "-L",
    ]);
    assert_eq!(qb.status.code(), Some(0));
    let qb_out = String::from_utf8_lossy(&qb.stdout);
    assert!(
        qb_out.contains("ACGTA\t0\n") && qb_out.contains("TTGCA\t0\n"),
        "qb: {}",
        qb_out
    );

    let s = run(&["stats", empty_rkdb.to_str().unwrap()]);
    assert_eq!(
        s.status.code(),
        Some(0),
        "stats empty stderr: {}",
        String::from_utf8_lossy(&s.stderr)
    );
    assert!(String::from_utf8_lossy(&s.stdout).contains("Min count: 0"));

    let h_out = dir.path().join("empty.hist");
    let h = run(&[
        "histogram",
        "--database",
        empty_rkdb.to_str().unwrap(),
        "--output",
        h_out.to_str().unwrap(),
    ]);
    assert_eq!(
        h.status.code(),
        Some(0),
        "histogram empty stderr: {}",
        String::from_utf8_lossy(&h.stderr)
    );

    let empty_txt = dir.path().join("empty.txt");
    fs::write(&empty_txt, b"# rustkmer-text v1 k=5 canonical=0 total=0\n").unwrap();
    assert_eq!(
        run(&["query", empty_txt.to_str().unwrap(), "ACGTA"])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        run(&["dump", empty_txt.to_str().unwrap()]).status.code(),
        Some(0)
    );
    assert_eq!(
        run(&["stats", empty_txt.to_str().unwrap()]).status.code(),
        Some(0)
    );
}

#[test]
fn merge_overflow_preserves_preexisting_destination_and_cleans_staging() {
    let dir = tempfile::tempdir().unwrap();
    let db1 = dir.path().join("ov1.rkdb");
    let db2 = dir.path().join("ov2.rkdb");
    write_rkdb(&db1, 5, false, true, &[("AACGT", 2_500_000_000)]);
    write_rkdb(&db2, 5, false, true, &[("AACGT", 2_500_000_000)]);

    let out = dir.path().join("existing.rkdb");
    write_rkdb(&out, 5, false, true, &[("TTGCA", 11)]);
    let original = fs::read(&out).unwrap();

    let variants: &[&[&str]] = &[
        &["--merge-mode", "memory"],
        &["--merge-mode", "streaming"],
        &["--use-prefix-cache", "--merge-mode", "memory"],
        &["--use-prefix-cache", "--merge-mode", "streaming"],
    ];
    for extra in variants {
        let mut args = vec![
            "merge",
            "--format-version",
            "2",
            "-i",
            db1.to_str().unwrap(),
            db2.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "--temp-dir",
            dir.path().to_str().unwrap(),
            "--num-threads",
            "2",
        ];
        args.extend_from_slice(extra);
        let r = run(&args);
        assert_eq!(
            r.status.code(),
            Some(5),
            "variant {:?} stderr: {}",
            extra,
            String::from_utf8_lossy(&r.stderr)
        );
        assert_eq!(
            fs::read(&out).unwrap(),
            original,
            "pre-existing .rkdb must remain byte-identical"
        );
        let leftovers: Vec<PathBuf> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".rkdb-merge-")
            })
            .collect();
        assert!(
            leftovers.is_empty(),
            "staging files left behind: {:?}",
            leftovers
        );
    }
}
