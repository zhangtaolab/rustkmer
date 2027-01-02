//! Integration tests for `collect` and `pan-matrix --collect` / `--heatmap`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run rustkmer")
}

fn revcomp_key(mut key: u128, k: usize) -> u128 {
    let mut rc = 0u128;
    for _ in 0..k {
        let base = key & 0b11;
        let comp = 3 - base;
        rc = (rc << 2) | comp;
        key >>= 2;
    }
    rc
}

fn encode_window(w: &[u8]) -> u128 {
    let mut key = 0u128;
    for &b in w {
        let v: u128 = match b {
            b'A' => 0,
            b'C' => 1,
            b'G' => 2,
            b'T' => 3,
            _ => panic!("unexpected base"),
        };
        key = (key << 2) | v;
    }
    key
}

/// Distinct retained canonical keys for a set of sequences at k=5, min_count=1.
fn distinct_keys(seqs: &[&str], canonical: bool) -> BTreeSet<u128> {
    let k = 5;
    let mut raw: std::collections::HashMap<u128, u64> = std::collections::HashMap::new();
    for s in seqs {
        for w in s.as_bytes().windows(k) {
            *raw.entry(encode_window(w)).or_insert(0) += 1;
        }
    }
    let mut out = BTreeSet::new();
    for (key, count) in raw {
        if count < 1 {
            continue;
        }
        out.insert(if canonical {
            key.min(revcomp_key(key, k))
        } else {
            key
        });
    }
    out
}

fn build_db(dir: &Path, name: &str, seqs: &[&str]) -> PathBuf {
    let fasta_path = dir.join(format!("{name}.fa"));
    let mut fasta = String::new();
    for (i, s) in seqs.iter().enumerate() {
        fasta.push_str(&format!(">seq{i}\n{s}\n"));
    }
    fs::write(&fasta_path, fasta).unwrap();
    let db_path = dir.join(format!("{name}.rkdb"));
    let out = run(&[
        "count",
        "-k",
        "5",
        "-i",
        fasta_path.to_str().unwrap(),
        "-o",
        db_path.to_str().unwrap(),
        "--format-version",
        "3",
    ]);
    assert!(
        out.status.success(),
        "count failed for {name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    db_path
}

const SEQ_A: &str = "ACGTACGTACGTAAAAACCCCCGGGGGTTTTTACGATCGTAGCTAGCTG";
const SEQ_B: &str = "ACGTACGTACGTGGGGGCCCCCTTTTTAAAAATGCATGCATTTGGCAA";
const SEQ_C: &str = "TTTTTCCCCCGGGGGAAAAACGTACGTAAAAACGCGTACGTGCAATGC";

/// Parse collect TSV (no header rows assumed present); returns (samples_added, union, low, high).
fn parse_collect_tsv(text: &str) -> Vec<(u64, u64, u64, u64)> {
    let mut lines = text.lines();
    let header = lines.next().expect("header");
    let cols = header.split('\t').count();
    assert!(
        cols == 2 || cols == 4,
        "unexpected collect header: {header}"
    );
    lines
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            assert_eq!(c.len(), cols);
            let sa = c[0].parse().unwrap();
            let u = c[1].parse().unwrap();
            let (lo, hi) = if cols == 4 {
                (c[2].parse().unwrap(), c[3].parse().unwrap())
            } else {
                (u, u)
            };
            (sa, u, lo, hi)
        })
        .collect()
}

fn three_dbs(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    (
        build_db(dir, "A", &[SEQ_A]),
        build_db(dir, "B", &[SEQ_B]),
        build_db(dir, "C", &[SEQ_C]),
    )
}

#[test]
fn collect_curve_matches_ground_truth() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = three_dbs(dir.path());
    let out = run(&[
        "collect",
        "-i",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("samples_added\tunion_kmers\n"));
    let pts = parse_collect_tsv(&text);
    assert_eq!(pts.len(), 3);

    let ka = distinct_keys(&[SEQ_A], false);
    let kb = distinct_keys(&[SEQ_B], false);
    let kc = distinct_keys(&[SEQ_C], false);
    let u1 = ka.len() as u64;
    let u2 = ka.union(&kb).count() as u64;
    let u3 = ka
        .union(&kb)
        .copied()
        .collect::<BTreeSet<_>>()
        .union(&kc)
        .count() as u64;
    assert_eq!(pts[0], (1, u1, u1, u1));
    assert_eq!(pts[1], (2, u2, u2, u2));
    assert_eq!(pts[2], (3, u3, u3, u3));
}

#[test]
fn collect_single_sample() {
    let dir = tempfile::tempdir().unwrap();
    let a = build_db(dir.path(), "A", &[SEQ_A]);
    let out = run(&["collect", "-i", a.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pts = parse_collect_tsv(&String::from_utf8(out.stdout).unwrap());
    assert_eq!(pts.len(), 1);
    assert_eq!(pts[0].0, 1);
    assert_eq!(pts[0].1, distinct_keys(&[SEQ_A], false).len() as u64);
}

#[test]
fn collect_seed_envelope_reproducible_and_brackets() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = three_dbs(dir.path());
    let args = [
        "collect",
        "-i",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
        "--seed",
        "42",
        "--permutations",
        "60",
    ];
    let out1 = run(&args);
    let out2 = run(&args);
    assert!(out1.status.success());
    assert_eq!(
        out1.stdout, out2.stdout,
        "seeded envelope must be reproducible"
    );
    let text = String::from_utf8(out1.stdout).unwrap();
    assert!(text.starts_with("samples_added\tunion_kmers\tenv_low\tenv_high\n"));
    for (_, u, lo, hi) in parse_collect_tsv(&text) {
        assert!(lo <= u && u <= hi && lo <= hi);
    }
}

#[test]
fn collect_permutations_cap_and_no_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let a = build_db(dir.path(), "A", &[SEQ_A]);
    let a_s = a.to_str().unwrap();
    let out = run(&[
        "collect",
        "-i",
        a_s,
        "--seed",
        "1",
        "--permutations",
        "1001",
    ]);
    assert_eq!(out.status.code(), Some(2));
    let out = run(&["collect", "-i", a_s, "--seed", "1", "--permutations", "0"]);
    assert_eq!(out.status.code(), Some(2));
    let out = run(&["collect"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("collect requires at least 1 input databases"));
}

#[test]
fn collect_existing_output_refused() {
    let dir = tempfile::tempdir().unwrap();
    let a = build_db(dir.path(), "A", &[SEQ_A]);
    let out_path = dir.path().join("curve.tsv");
    fs::write(&out_path, b"KEEP_ME").unwrap();
    let out = run(&[
        "collect",
        "-i",
        a.to_str().unwrap(),
        "-o",
        out_path.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(fs::read(&out_path).unwrap(), b"KEEP_ME");
    let out = run(&[
        "collect",
        "-i",
        a.to_str().unwrap(),
        "-o",
        out_path.to_str().unwrap(),
        "--overwrite",
    ]);
    assert!(out.status.success());
    assert_ne!(fs::read(&out_path).unwrap(), b"KEEP_ME");
}

#[test]
fn collect_json_output() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, _) = three_dbs(dir.path());
    let out = run(&[
        "collect",
        "-i",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        "--json",
    ]);
    assert!(out.status.success());
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(val["envelope"], false);
    assert_eq!(val["curve"].as_array().unwrap().len(), 2);
}

#[test]
fn pan_matrix_collect_parity_and_skips_matrix() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = three_dbs(dir.path());
    let (a_s, b_s, c_s) = (
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
    );
    let standalone = run(&["collect", "-i", a_s, b_s, c_s]);
    let via_flag = run(&["pan-matrix", "-i", a_s, b_s, c_s, "--collect"]);
    assert!(standalone.status.success());
    assert!(
        via_flag.status.success(),
        "{}",
        String::from_utf8_lossy(&via_flag.stderr)
    );
    assert_eq!(
        standalone.stdout, via_flag.stdout,
        "collect parity must be byte-identical"
    );
    let text = String::from_utf8(via_flag.stdout).unwrap();
    assert!(text.starts_with("samples_added\tunion_kmers\n"));
    assert!(
        !text.starts_with("sample\t"),
        "--collect must not emit a matrix"
    );
}

#[test]
fn pan_matrix_collect_seed_parity() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = three_dbs(dir.path());
    let (a_s, b_s, c_s) = (
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
    );
    let standalone = run(&[
        "collect",
        "-i",
        a_s,
        b_s,
        c_s,
        "--seed",
        "7",
        "--permutations",
        "40",
    ]);
    let via_flag = run(&[
        "pan-matrix",
        "-i",
        a_s,
        b_s,
        c_s,
        "--collect",
        "--seed",
        "7",
        "--permutations",
        "40",
    ]);
    assert!(standalone.status.success() && via_flag.status.success());
    assert_eq!(standalone.stdout, via_flag.stdout);
}

#[test]
fn pan_matrix_heatmap_default_and_explicit_path() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = three_dbs(dir.path());
    let (a_s, b_s, c_s) = (
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
    );
    let mat = dir.path().join("matrix.tsv");
    let out = run(&[
        "pan-matrix",
        "-i",
        a_s,
        b_s,
        c_s,
        "-o",
        mat.to_str().unwrap(),
        "--heatmap",
        "--metric",
        "jaccard",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let hm = dir.path().join("matrix.heatmap.svg");
    assert!(hm.exists(), "default heatmap path matrix.heatmap.svg");
    let svg = fs::read_to_string(&hm).unwrap();
    assert!(svg.starts_with("<?xml") && svg.contains("</svg>"));
    assert!(svg.contains("heatmap-cells") && svg.contains("linear [0,1]"));

    let custom = dir.path().join("custom.svg");
    let out = run(&[
        "pan-matrix",
        "-i",
        a_s,
        b_s,
        c_s,
        "--heatmap",
        custom.to_str().unwrap(),
    ]);
    assert!(out.status.success());
    assert!(custom.exists());
}

#[test]
fn pan_matrix_heatmap_stdout_requires_path_and_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, _) = three_dbs(dir.path());
    let (a_s, b_s) = (a.to_str().unwrap(), b.to_str().unwrap());
    // stdout matrix + bare --heatmap -> rc 2
    let out = run(&["pan-matrix", "-i", a_s, b_s, "--heatmap"]);
    assert_eq!(out.status.code(), Some(2));

    // existing heatmap target -> rc 3, untouched
    let hm = dir.path().join("existing.svg");
    fs::write(&hm, b"KEEP_ME").unwrap();
    let out = run(&[
        "pan-matrix",
        "-i",
        a_s,
        b_s,
        "--heatmap",
        hm.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(fs::read(&hm).unwrap(), b"KEEP_ME");
}

#[test]
fn pan_matrix_collect_heatmap_conflict_and_seed_requires_collect() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, _) = three_dbs(dir.path());
    let (a_s, b_s) = (a.to_str().unwrap(), b.to_str().unwrap());
    let out = run(&["pan-matrix", "-i", a_s, b_s, "--collect", "--heatmap"]);
    assert_eq!(out.status.code(), Some(2));
    let out = run(&["pan-matrix", "-i", a_s, b_s, "--seed", "3"]);
    assert_eq!(out.status.code(), Some(2));
}
