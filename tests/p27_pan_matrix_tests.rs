//! Integration tests for `pan-matrix` (alias `shared-matrix`).

use std::collections::{BTreeSet, HashMap};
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
            _ => panic!("unexpected base in test sequence"),
        };
        key = (key << 2) | v;
    }
    key
}

/// Ground-truth retained (key -> count) map from sequence strings, filtered on raw counts
/// before canonicalization (matching pan-matrix stream processing).
fn ground_truth_map(
    seqs: &[&str],
    k: usize,
    min_count: u64,
    canonical: bool,
) -> HashMap<u128, u128> {
    let mut raw: HashMap<u128, u64> = HashMap::new();
    for s in seqs {
        for w in s.as_bytes().windows(k) {
            *raw.entry(encode_window(w)).or_insert(0) += 1;
        }
    }
    let mut out: HashMap<u128, u128> = HashMap::new();
    for (key, count) in raw {
        if count < min_count {
            continue;
        }
        let kkey = if canonical {
            key.min(revcomp_key(key, k))
        } else {
            key
        };
        *out.entry(kkey).or_insert(0) += u128::from(count);
    }
    out
}

fn key_set(map: &HashMap<u128, u128>) -> BTreeSet<u128> {
    map.keys().copied().collect()
}

fn intersection_size(a: &BTreeSet<u128>, b: &BTreeSet<u128>) -> u64 {
    a.intersection(b).count() as u64
}

fn build_db(dir: &Path, name: &str, seqs: &[&str], format_version: u16) -> PathBuf {
    let fasta_path = dir.join(format!("{name}.fa"));
    let mut fasta = String::new();
    for (i, s) in seqs.iter().enumerate() {
        fasta.push_str(&format!(">seq{i}\n{s}\n"));
    }
    fs::write(&fasta_path, fasta).unwrap();
    let db_path = dir.join(format!("{name}.rkdb"));
    let ver = format_version.to_string();
    let args = [
        "count",
        "-k",
        "5",
        "-i",
        fasta_path.to_str().unwrap(),
        "-o",
        db_path.to_str().unwrap(),
        "--format-version",
        ver.as_str(),
    ];
    let out = run(&args);
    assert!(
        out.status.success(),
        "count failed for {name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    db_path
}

fn write_db_at(db_path: &Path, seqs: &[&str], format_version: u16) {
    let fasta_path = db_path.with_extension("fa");
    let mut fasta = String::new();
    for (i, s) in seqs.iter().enumerate() {
        fasta.push_str(&format!(">seq{i}\n{s}\n"));
    }
    fs::write(&fasta_path, fasta).unwrap();
    let ver = format_version.to_string();
    let out = run(&[
        "count",
        "-k",
        "5",
        "-i",
        fasta_path.to_str().unwrap(),
        "-o",
        db_path.to_str().unwrap(),
        "--format-version",
        ver.as_str(),
    ]);
    assert!(
        out.status.success(),
        "count failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

const SEQ_A: &str = "ACGTACGTACGTAAAAACCCCCGGGGGTTTTTACGATCGTAGCTAGCTG";
const SEQ_B: &str = "ACGTACGTACGTGGGGGCCCCCTTTTTAAAAATGCATGCATTTGGCAA";
const SEQ_C: &str = "TTTTTCCCCCGGGGGAAAAACGTACGTAAAAACGCGTACGTGCAATGC";

fn parse_labeled_tsv(text: &str, n: usize) -> (Vec<String>, Vec<Vec<f64>>, Vec<Vec<u64>>) {
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), n + 1, "unexpected line count in TSV:\n{text}");
    let header: Vec<&str> = lines[0].split('\t').collect();
    assert_eq!(header[0], "sample");
    assert_eq!(header.len(), n + 1);
    let labels: Vec<String> = header[1..].iter().map(|s| s.to_string()).collect();
    let mut floats = vec![vec![0.0f64; n]; n];
    let mut ints = vec![vec![0u64; n]; n];
    for (i, line) in lines[1..].iter().enumerate() {
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), n + 1, "row {i} col count mismatch");
        assert_eq!(cols[0], labels[i], "row label mismatch");
        for j in 0..n {
            floats[i][j] = cols[j + 1].parse::<f64>().unwrap();
            ints[i][j] = cols[j + 1].parse::<u64>().unwrap_or(u64::MAX);
        }
    }
    (labels, floats, ints)
}

#[test]
fn shared_matrix_mixed_v2_v3_and_metrics_match_ground_truth() {
    let dir = tempfile::tempdir().unwrap();
    let a_seqs = [SEQ_A, "GGGGCCCCAAAATTTTACGT"];
    let b_seqs = [SEQ_B];
    let c_seqs = [SEQ_C, "ACGATCGTAGCTAGCTGACGATCGT"];
    // Mixed v3 (default), v2, v3 databases.
    let a_db = dir.path().join("sampleA.rkdb");
    let b_db = dir.path().join("sampleB.rkdb");
    let c_db = dir.path().join("sampleC.rkdb");
    write_db_at(&a_db, &a_seqs, 3);
    write_db_at(&b_db, &b_seqs, 2);
    write_db_at(&c_db, &c_seqs, 3);

    let k = 5usize;
    let maps = [
        ground_truth_map(&a_seqs, k, 1, false),
        ground_truth_map(&b_seqs, k, 1, false),
        ground_truth_map(&c_seqs, k, 1, false),
    ];
    let sets: Vec<BTreeSet<u128>> = maps.iter().map(key_set).collect();

    let paths = [
        a_db.to_str().unwrap(),
        b_db.to_str().unwrap(),
        c_db.to_str().unwrap(),
    ];

    // 1. Default stdout TSV shared with default file-stem labels.
    let out = run(&["pan-matrix", "-i", paths[0], paths[1], paths[2]]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    let (labels, _, ints) = parse_labeled_tsv(&stdout, 3);
    assert_eq!(labels, vec!["sampleA", "sampleB", "sampleC"]);
    for i in 0..3 {
        assert_eq!(ints[i][i], sets[i].len() as u64, "diagonal n_i mismatch");
        for j in 0..3 {
            assert_eq!(ints[i][j], ints[j][i], "shared matrix must be symmetric");
            let expected = intersection_size(&sets[i], &sets[j]);
            assert_eq!(ints[i][j], expected, "shared[{i}][{j}] mismatch");
        }
    }
    assert!(stdout.lines().all(|l| !l.ends_with('\t')));

    // 2. Float metrics with explicit labels.
    for metric in ["jaccard", "weighted-jaccard", "containment"] {
        let out_file = dir.path().join(format!("{metric}.tsv"));
        let out = run(&[
            "pan-matrix",
            "-i",
            paths[0],
            paths[1],
            paths[2],
            "--metric",
            metric,
            "--labels",
            "sA,sB,sC",
            "--output",
            out_file.to_str().unwrap(),
        ]);
        assert!(
            out.status.success(),
            "{metric} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = fs::read_to_string(&out_file).unwrap();
        let (labels, floats, _) = parse_labeled_tsv(&text, 3);
        assert_eq!(labels, vec!["sA", "sB", "sC"]);
        for i in 0..3 {
            assert!((floats[i][i] - 1.0).abs() < 1e-12, "diagonal for {metric}");
            for j in 0..3 {
                let actual_val: f64 = if metric == "weighted-jaccard" {
                    let mut sum_min = 0u128;
                    for (key, wb) in &maps[j] {
                        if let Some(wa) = maps[i].get(key) {
                            sum_min += (*wa).min(*wb);
                        }
                    }
                    let mut sum_max = 0u128;
                    let all_keys: BTreeSet<u128> =
                        maps[i].keys().chain(maps[j].keys()).copied().collect();
                    for key in &all_keys {
                        let wa = maps[i].get(key).copied().unwrap_or(0);
                        let wb = maps[j].get(key).copied().unwrap_or(0);
                        sum_max += wa.max(wb);
                    }
                    if sum_max == 0 {
                        1.0
                    } else {
                        sum_min as f64 / sum_max as f64
                    }
                } else {
                    let inter_cnt = intersection_size(&sets[i], &sets[j]);
                    match metric {
                        "jaccard" => {
                            let union = sets[i].len() + sets[j].len() - inter_cnt as usize;
                            inter_cnt as f64 / union as f64
                        }
                        "containment" => {
                            if i == j {
                                1.0
                            } else {
                                inter_cnt as f64 / sets[i].len() as f64
                            }
                        }
                        _ => unreachable!(),
                    }
                };
                assert!(
                    (floats[i][j] - actual_val).abs() < 1e-5,
                    "{metric}[{i}][{j}] expected {actual_val} got {}",
                    floats[i][j]
                );
            }
        }
    }

    // 3. Canonical -C shared matrix on mixed v2/v3 inputs with --db-format auto.
    let out = run(&[
        "shared-matrix",
        "-i",
        paths[0],
        paths[1],
        paths[2],
        "-C",
        "--metric",
        "shared",
        "--no-header",
    ]);
    assert!(
        out.status.success(),
        "canonical shared failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3);
    let cmap: Vec<HashMap<u128, u128>> = [&a_seqs[..], &b_seqs[..], &c_seqs[..]]
        .iter()
        .map(|seqs| ground_truth_map(seqs, k, 1, true))
        .collect();
    let csets: Vec<BTreeSet<u128>> = cmap.iter().map(key_set).collect();
    for i in 0..3 {
        let cols: Vec<&str> = lines[i].split('\t').collect();
        assert_eq!(cols.len(), 3, "--no-header must emit bare NxN cells");
        for (j, col) in cols.iter().enumerate() {
            let v: u64 = col.parse().unwrap();
            assert_eq!(v, intersection_size(&csets[i], &csets[j]));
        }
    }
}

#[test]
fn min_count_filters_singletons_and_file_list_works() {
    let dir = tempfile::tempdir().unwrap();
    // Homopolymer/tandem sequences with clear singleton vs repeated k-mers.
    let a_seqs = ["ACGTACGTACAAAAAGGGGGTTTTT"];
    let b_seqs = ["ACGTACGTACCCCCGGGGGAAAAA"];
    let c_seqs = ["TGCATGCATGCAAAAATTTTTCCCC"];
    let a_db = dir.path().join("a.rkdb");
    let b_db = dir.path().join("b.rkdb");
    let c_db = dir.path().join("c.rkdb");
    write_db_at(&a_db, &a_seqs, 3);
    write_db_at(&b_db, &b_seqs, 2);
    write_db_at(&c_db, &c_seqs, 3);

    let list_path = dir.path().join("dbs.txt");
    fs::write(
        &list_path,
        "# comment line\n\na.rkdb\n   \nb.rkdb\n  # indented comment\nc.rkdb\n",
    )
    .unwrap();

    let list_str = list_path.to_str().unwrap();
    let out_list = run(&[
        "pan-matrix",
        "--file-list",
        list_str,
        "--min-count",
        "2",
        "--metric",
        "shared",
    ]);
    assert!(
        out_list.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_list.stderr)
    );
    let text = String::from_utf8(out_list.stdout).unwrap();
    let (labels, _, ints) = parse_labeled_tsv(&text, 3);
    assert_eq!(labels, vec!["a", "b", "c"]);

    let seq_arrays = [&a_seqs[..], &b_seqs[..], &c_seqs[..]];
    let sets: Vec<BTreeSet<u128>> = seq_arrays
        .iter()
        .map(|seqs| key_set(&ground_truth_map(seqs, 5, 2, false)))
        .collect();
    for i in 0..3 {
        assert_eq!(ints[i][i], sets[i].len() as u64);
        for j in 0..3 {
            assert_eq!(ints[i][j], intersection_size(&sets[i], &sets[j]));
        }
    }

    // Compare with equivalent -i invocation output.
    let out_i = run(&[
        "pan-matrix",
        "-i",
        a_db.to_str().unwrap(),
        b_db.to_str().unwrap(),
        c_db.to_str().unwrap(),
        "--min-count",
        "2",
        "--metric",
        "shared",
    ]);
    assert_eq!(out_i.stdout.as_slice(), text.as_bytes());
}

#[test]
fn json_clustering_and_tree_output_consistent() {
    let dir = tempfile::tempdir().unwrap();
    let dbs = [
        build_db(dir.path(), "c1", &[SEQ_A], 3),
        build_db(dir.path(), "c2", &[SEQ_B], 3),
        build_db(dir.path(), "c3", &[SEQ_C], 2),
    ];
    let p: Vec<&str> = dbs.iter().map(|p| p.to_str().unwrap()).collect();
    let tree_path = dir.path().join("tree.nwk");
    let json_out_path = dir.path().join("mat.json");

    let out = run(&[
        "pan-matrix",
        "-i",
        p[0],
        p[1],
        p[2],
        "--format",
        "json",
        "--cluster",
        "--linkage",
        "average",
        "--tree-output",
        tree_path.to_str().unwrap(),
        "-o",
        json_out_path.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&json_out_path).unwrap()).unwrap();
    assert_eq!(val["metric"], "shared");
    assert_eq!(val["min_count"], 1);
    assert_eq!(val["canonical"], false);
    assert_eq!(val["labels"].as_array().unwrap().len(), 3);
    let rows = val["matrix"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for r in rows {
        assert_eq!(r.as_array().unwrap().len(), 3);
        assert!(r.as_array().unwrap()[0].is_u64());
    }
    let cl = &val["clustering"];
    assert_eq!(cl["linkage"], "average");
    assert!(cl["distance"].is_string());
    let newick = cl["newick"].as_str().unwrap();
    assert!(newick.ends_with(';'), "newick must end with ';': {newick}");
    let merges = cl["merges"].as_array().unwrap();
    assert_eq!(merges.len(), 2);
    assert_eq!(merges[0]["step"], 0);
    assert_eq!(merges[1]["step"], 1);
    assert_eq!(merges[1]["size"], 3);

    let tree_file_content = fs::read_to_string(&tree_path).unwrap();
    assert_eq!(newick, tree_file_content.trim());

    // Basic Newick parenthesis balance + leaf label presence.
    let mut depth = 0i32;
    for ch in newick.chars() {
        if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
        }
        assert!(depth >= 0);
    }
    assert_eq!(depth, 0);
    for lbl in ["c1", "c2", "c3"] {
        assert!(newick.contains(lbl), "label {lbl} missing in {newick}");
    }

    // TSV with --cluster writes ONLY matrix to stdout, Newick to tree_output.
    let tree2 = dir.path().join("tree2.nwk");
    let out_tsv = run(&[
        "pan-matrix",
        "-i",
        p[0],
        p[1],
        p[2],
        "--cluster",
        "--linkage",
        "complete",
        "--tree-output",
        tree2.to_str().unwrap(),
    ]);
    assert!(out_tsv.status.success());
    let tsv_text = String::from_utf8(out_tsv.stdout).unwrap();
    assert_eq!(tsv_text.lines().count(), 4);
    assert!(!tsv_text.contains('('));
    let stderr = String::from_utf8_lossy(&out_tsv.stderr);
    assert!(stderr.contains("info: clustered 3 samples with linkage=complete"));
    let t2 = fs::read_to_string(&tree2).unwrap();
    assert!(t2.trim().ends_with(';'));
}

#[test]
fn default_label_collisions_disambiguated() {
    let dir = tempfile::tempdir().unwrap();
    let sub1 = dir.path().join("run1");
    let sub2 = dir.path().join("run2");
    fs::create_dir_all(&sub1).unwrap();
    fs::create_dir_all(&sub2).unwrap();
    let p1 = sub1.join("sample.rkdb");
    let p2 = sub2.join("sample.rkdb");
    let p3 = dir.path().join("sample_2.rkdb");
    write_db_at(&p1, &[SEQ_A], 3);
    write_db_at(&p2, &[SEQ_B], 3);
    write_db_at(&p3, &[SEQ_C], 3);

    let out = run(&[
        "pan-matrix",
        "-i",
        p1.to_str().unwrap(),
        p2.to_str().unwrap(),
        p3.to_str().unwrap(),
    ]);
    assert!(out.status.success());
    let (labels, _, _) = parse_labeled_tsv(&String::from_utf8(out.stdout).unwrap(), 3);
    assert_eq!(labels.len(), 3);
    // All unique and deterministically disambiguated.
    let unique: BTreeSet<&String> = labels.iter().collect();
    assert_eq!(unique.len(), 3);
    assert_eq!(labels[0], "sample");
    assert_eq!(labels[1], "sample_2");
}

#[test]
fn exit_codes_for_usage_overwrite_and_missing_db() {
    let dir = tempfile::tempdir().unwrap();
    let a = write_db_helper(dir.path(), "A", SEQ_A);
    let b = write_db_helper(dir.path(), "B", SEQ_B);
    let c = write_db_helper(dir.path(), "C", SEQ_C);
    let (a_s, b_s, c_s) = (
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
    );

    // Fewer than 2 inputs.
    let out = run(&["pan-matrix", "-i", a_s]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("pan-matrix requires at least 2 input databases"));

    // No inputs at all.
    let out = run(&["pan-matrix"]);
    assert_eq!(out.status.code(), Some(2));

    // --no-header with json.
    let out = run(&[
        "pan-matrix",
        "-i",
        a_s,
        b_s,
        "--format",
        "json",
        "--no-header",
    ]);
    assert_eq!(out.status.code(), Some(2));

    // Mismatched label count, duplicate labels, empty labels.
    for labels in ["only_one_label_for_two", "x,y,z", "x,x", "x,"] {
        let out = run(&["pan-matrix", "-i", a_s, b_s, "--labels", labels]);
        assert_eq!(
            out.status.code(),
            Some(2),
            "--labels {labels:?} should fail rc=2: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // min-count 0 -> rc=2.
    let out = run(&["pan-matrix", "-i", a_s, b_s, "--min-count", "0"]);
    assert_eq!(out.status.code(), Some(2));

    // Missing DB -> rc=4 (also when paired with a valid DB, or missing alone in 2-input call).
    let missing = dir.path().join("does_not_exist.rkdb");
    let out = run(&["pan-matrix", "-i", a_s, missing.to_str().unwrap()]);
    assert_eq!(
        out.status.code(),
        Some(4),
        "missing DB stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Existing -o without --overwrite -> rc=3 and file unchanged.
    let existing_out = dir.path().join("existing.tsv");
    fs::write(&existing_out, b"KEEP_ME").unwrap();
    let out = run(&[
        "pan-matrix",
        "-i",
        a_s,
        b_s,
        "-o",
        existing_out.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(fs::read(&existing_out).unwrap(), b"KEEP_ME");

    // Existing --tree-output -> fail-fast rc=3 BEFORE writing a fresh matrix -o file.
    let existing_tree = dir.path().join("existing.nwk");
    fs::write(&existing_tree, b"OLD_TREE").unwrap();
    let fresh_matrix = dir.path().join("fresh.tsv");
    let out = run(&[
        "pan-matrix",
        "-i",
        a_s,
        b_s,
        "-o",
        fresh_matrix.to_str().unwrap(),
        "--tree-output",
        existing_tree.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(3));
    assert!(
        !fresh_matrix.exists(),
        "matrix file must not be written on fail-fast tree collision"
    );
    assert_eq!(fs::read(&existing_tree).unwrap(), b"OLD_TREE");

    // With --overwrite both succeed and are replaced.
    let out = run(&[
        "pan-matrix",
        "-i",
        a_s,
        b_s,
        c_s,
        "-o",
        existing_out.to_str().unwrap(),
        "--overwrite",
        "--tree-output",
        existing_tree.to_str().unwrap(),
    ]);
    assert!(out.status.success());
    assert_ne!(fs::read(&existing_out).unwrap(), b"KEEP_ME");
    assert!(String::from_utf8(fs::read(&existing_tree).unwrap())
        .unwrap()
        .trim()
        .ends_with(';'));
}

fn write_db_helper(dir: &Path, name: &str, seq: &str) -> PathBuf {
    build_db(dir, name, &[seq], 3)
}
