//! Integration tests for `overlap` (TSV ground truth, selection modes, views, exit codes).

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

fn distinct_keys(seqs: &[&str]) -> BTreeSet<u128> {
    let k = 5;
    let mut raw: std::collections::HashMap<u128, u64> = std::collections::HashMap::new();
    for s in seqs {
        for w in s.as_bytes().windows(k) {
            *raw.entry(encode_window(w)).or_insert(0) += 1;
        }
    }
    // CLI default is non-canonical; ground truth matches raw distinct keys.
    raw.keys().copied().collect()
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
const SEQ_D: &str = "GGGGGTTTTTACGTACGTAAAAACCCCCGGGGGTTTTTACGTACGTCCCC";

/// Exclusive count: keys present in exactly `members` (intersection of member sets
/// minus union of non-member sets).
fn exclusive_count(sets: &[BTreeSet<u128>], members: &[usize]) -> u64 {
    let inter: BTreeSet<u128> = members
        .iter()
        .map(|&i| sets[i].clone())
        .reduce(|a, b| a.intersection(&b).copied().collect())
        .unwrap_or_default();
    let others: BTreeSet<u128> = (0..sets.len())
        .filter(|i| !members.contains(i))
        .flat_map(|i| sets[i].iter().copied())
        .collect();
    inter.difference(&others).count() as u64
}

fn three_dbs(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    (
        build_db(dir, "A", &[SEQ_A]),
        build_db(dir, "B", &[SEQ_B]),
        build_db(dir, "C", &[SEQ_C]),
    )
}

/// Parse overlap TSV rows: (combination, degree, count, fraction).
fn parse_overlap_tsv(text: &str) -> Vec<(String, usize, u64, f64)> {
    let mut lines = text.lines();
    assert_eq!(
        lines.next().unwrap(),
        "combination\tdegree\tcount\tfraction"
    );
    lines
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            assert_eq!(c.len(), 4);
            (
                c[0].to_string(),
                c[1].parse().unwrap(),
                c[2].parse().unwrap(),
                c[3].parse().unwrap(),
            )
        })
        .collect()
}

#[test]
fn overlap_tsv_matches_ground_truth() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = three_dbs(dir.path());
    let out = run(&[
        "overlap",
        "-i",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
        "--labels",
        "A,B,C",
        "--max-degree",
        "3",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let rows = parse_overlap_tsv(&text);
    assert!(!rows.is_empty());

    let sets = vec![
        distinct_keys(&[SEQ_A]),
        distinct_keys(&[SEQ_B]),
        distinct_keys(&[SEQ_C]),
    ];
    let union: BTreeSet<u128> = sets.iter().flat_map(|s| s.iter().copied()).collect();
    let labels = ["A", "B", "C"];
    for (comb, degree, count, fraction) in &rows {
        let members: Vec<usize> = comb
            .split(',')
            .map(|m| labels.iter().position(|&l| l == m).unwrap())
            .collect();
        assert_eq!(members.len(), *degree);
        assert_eq!(
            *count,
            exclusive_count(&sets, &members),
            "combination {comb}"
        );
        let expected_frac = *count as f64 / union.len() as f64;
        assert!(
            (fraction - expected_frac).abs() < 1e-6,
            "fraction for {comb}"
        );
    }
}

#[test]
fn overlap_explicit_combinations_labels_and_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = three_dbs(dir.path());
    let (a_s, b_s, c_s) = (
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
    );
    let sets = vec![
        distinct_keys(&[SEQ_A]),
        distinct_keys(&[SEQ_B]),
        distinct_keys(&[SEQ_C]),
    ];

    let out = run(&[
        "overlap",
        "-i",
        a_s,
        b_s,
        c_s,
        "--labels",
        "A,B,C",
        "--combinations",
        "A,B;A,C",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows = parse_overlap_tsv(&String::from_utf8(out.stdout).unwrap());
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, "A,B");
    assert_eq!(rows[0].2, exclusive_count(&sets, &[0, 1]));
    assert_eq!(rows[1].0, "A,C");
    assert_eq!(rows[1].2, exclusive_count(&sets, &[0, 2]));

    // index range form
    let out = run(&[
        "overlap",
        "-i",
        a_s,
        b_s,
        c_s,
        "--labels",
        "A,B,C",
        "--combinations",
        "0-1;2",
    ]);
    assert!(out.status.success());
    let rows = parse_overlap_tsv(&String::from_utf8(out.stdout).unwrap());
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, "A,B");
    assert_eq!(rows[1].0, "C");
    assert_eq!(rows[1].2, exclusive_count(&sets, &[2]));
}

#[test]
fn overlap_degree_cap_and_too_few_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, _) = three_dbs(dir.path());
    let (a_s, b_s) = (a.to_str().unwrap(), b.to_str().unwrap());
    assert_eq!(
        run(&["overlap", "-i", a_s, b_s, "--max-degree", "7"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        run(&["overlap", "-i", a_s, b_s, "--max-degree", "0"])
            .status
            .code(),
        Some(2)
    );
    let out = run(&["overlap", "-i", a_s]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("overlap requires at least 2 input databases"));
}

#[test]
fn overlap_top_k_truncates() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = three_dbs(dir.path());
    let out = run(&[
        "overlap",
        "-i",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
        "--labels",
        "A,B,C",
        "--top-k",
        "2",
    ]);
    assert!(out.status.success());
    let rows = parse_overlap_tsv(&String::from_utf8(out.stdout).unwrap());
    assert!(rows.len() <= 2);
}

#[test]
fn overlap_views_venn_and_upset() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = three_dbs(dir.path());
    let (a_s, b_s, c_s) = (
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
    );
    let venn = dir.path().join("venn.svg");
    let out = run(&[
        "overlap",
        "-i",
        a_s,
        b_s,
        c_s,
        "--labels",
        "A,B,C",
        "--view",
        "venn",
        "--view-out",
        venn.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let svg = fs::read_to_string(&venn).unwrap();
    assert!(svg.contains("</svg>") && svg.contains("venn-circles"));

    let upset = dir.path().join("upset.svg");
    let out = run(&[
        "overlap",
        "-i",
        a_s,
        b_s,
        c_s,
        "--labels",
        "A,B,C",
        "--view",
        "upset",
        "--view-out",
        upset.to_str().unwrap(),
    ]);
    assert!(out.status.success());
    let svg = fs::read_to_string(&upset).unwrap();
    assert!(svg.contains("</svg>") && svg.contains("upset-bars"));
}

#[test]
fn overlap_view_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = three_dbs(dir.path());
    let d = build_db(dir.path(), "D", &[SEQ_D]);
    let (a_s, b_s, c_s, d_s) = (
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
        d.to_str().unwrap(),
    );
    // venn with N=4 -> rc 2
    let vo = dir.path().join("v.svg");
    let out = run(&[
        "overlap",
        "-i",
        a_s,
        b_s,
        c_s,
        d_s,
        "--view",
        "venn",
        "--view-out",
        vo.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2));
    // view-out without view -> rc 2
    let out = run(&[
        "overlap",
        "-i",
        a_s,
        b_s,
        "--view-out",
        vo.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2));
    // -o == --view-out -> rc 2
    let same = dir.path().join("same.svg");
    let out = run(&[
        "overlap",
        "-i",
        a_s,
        b_s,
        "-o",
        same.to_str().unwrap(),
        "--view",
        "upset",
        "--view-out",
        same.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn overlap_existing_output_and_json_and_progress() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, _) = three_dbs(dir.path());
    let (a_s, b_s) = (a.to_str().unwrap(), b.to_str().unwrap());
    let out_path = dir.path().join("ov.tsv");
    fs::write(&out_path, b"KEEP_ME").unwrap();
    let out = run(&["overlap", "-i", a_s, b_s, "-o", out_path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(fs::read(&out_path).unwrap(), b"KEEP_ME");

    let out = run(&["overlap", "-i", a_s, b_s, "--json"]);
    assert!(out.status.success());
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(!val["combinations"].as_array().unwrap().is_empty());

    let out = run(&["overlap", "-i", a_s, b_s, "--progress"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("progress:"));
}
