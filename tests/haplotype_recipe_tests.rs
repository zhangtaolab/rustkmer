//! Truth test for the meryl-haplotype algebra recipe (docs/guides/haplotype-kmers.md):
//! `difference(intersect(child, parent1), parent2)` must equal `(child ∩ parent1) \ parent2`.
//! Parseability alone is insufficient — the wrong operator (`subtract`) also parses.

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

fn window_strings(seqs: &[&str], k: usize) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for s in seqs {
        for w in s.as_bytes().windows(k) {
            set.insert(String::from_utf8(w.to_vec()).unwrap());
        }
    }
    set
}

fn dump_keys(db: &Path) -> BTreeSet<String> {
    let out = run(&["dump", db.to_str().unwrap(), "--format", "text"]);
    assert!(
        out.status.success(),
        "dump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split('\t').next().unwrap().to_string())
        .collect()
}

const CHILD: &str = "ACGTACGTACGTAAAAACCCCCGGGGGTTTTTACGATCGTAGCTAGCTG";
const PARENT1: &str = "ACGTACGTACGTGGGGGCCCCCTTTTTAAAAATGCATGCATTTGGCAA";
const PARENT2: &str = "TTTTTCCCCCGGGGGAAAAACGTACGTAAAAACGCGTACGTGCAATGC";

#[test]
fn haplotype_difference_recipe_matches_ground_truth() {
    let dir = tempfile::tempdir().unwrap();
    let child = build_db(dir.path(), "child", &[CHILD]);
    let parent1 = build_db(dir.path(), "parent1", &[PARENT1]);
    let parent2 = build_db(dir.path(), "parent2", &[PARENT2]);
    let hap = dir.path().join("hapmers.rkdb");

    let expr = format!(
        "difference(intersect({}, {}), {})",
        child.to_str().unwrap(),
        parent1.to_str().unwrap(),
        parent2.to_str().unwrap()
    );
    let out = run(&["algebra", &expr, "-o", hap.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "algebra failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let got = dump_keys(&hap);
    let cw = window_strings(&[CHILD], 5);
    let p1 = window_strings(&[PARENT1], 5);
    let p2 = window_strings(&[PARENT2], 5);
    let expected: BTreeSet<String> = cw
        .intersection(&p1)
        .filter(|k| !p2.contains(*k))
        .cloned()
        .collect();
    assert!(
        !expected.is_empty(),
        "fixture must yield a non-empty hap-mer set"
    );
    assert_eq!(
        got, expected,
        "difference(intersect(child,parent1),parent2) must equal (child∩parent1)\\parent2"
    );
}

#[test]
fn haplotype_recipe_is_order_sensitive_to_first_parent() {
    let dir = tempfile::tempdir().unwrap();
    let child = build_db(dir.path(), "child", &[CHILD]);
    let parent1 = build_db(dir.path(), "parent1", &[PARENT1]);
    let parent2 = build_db(dir.path(), "parent2", &[PARENT2]);
    let hap = dir.path().join("hap2.rkdb");
    // Symmetric recipe: parent2-specific haplotype.
    let expr = format!(
        "difference(intersect({}, {}), {})",
        child.to_str().unwrap(),
        parent2.to_str().unwrap(),
        parent1.to_str().unwrap()
    );
    let out = run(&["algebra", &expr, "-o", hap.to_str().unwrap()]);
    assert!(out.status.success());
    let got = dump_keys(&hap);
    let cw = window_strings(&[CHILD], 5);
    let p1 = window_strings(&[PARENT1], 5);
    let p2 = window_strings(&[PARENT2], 5);
    let expected: BTreeSet<String> = cw
        .intersection(&p2)
        .filter(|k| !p1.contains(*k))
        .cloned()
        .collect();
    assert_eq!(got, expected);
}
