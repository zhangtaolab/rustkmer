//! Self-contained integration tests for non-destructive `count --preset` (P26-3).

use std::collections::BTreeMap;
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

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// FASTQ with:
/// - 300 reads of `AAAAA` (exact count 300 > 255; canonical self),
/// - 1 read `ACGTA` and 1 read `TACGT` (mutual reverse complements, non-palindromic),
/// - 1 read `GGCCC` (singleton that stays singleton under canonical).
fn make_fastq(dir: &Path) -> PathBuf {
    let p = dir.join("reads.fq");
    let mut content = String::new();
    for i in 0..300 {
        content.push_str(&format!("@high{i}\nAAAAA\n+\nIIIII\n"));
    }
    content.push_str("@rc1\nACGTA\n+\nIIIII\n");
    content.push_str("@rc2\nTACGT\n+\nIIIII\n");
    content.push_str("@single\nGGCCC\n+\nIIIII\n");
    fs::write(&p, content).unwrap();
    p
}

fn count_to(dir: &Path, name: &str, extra: &[&str]) -> (PathBuf, Output) {
    let fq = make_fastq(dir);
    let out_path = dir.join(format!("{name}.rkdb"));
    let mut args = vec!["count", "-k", "5", "-i", s(&fq), "-o", s(&out_path), "-q"];
    args.extend_from_slice(extra);
    let out = run(&args);
    (out_path, out)
}

fn read_map(p: &Path) -> BTreeMap<String, u64> {
    let out = run(&["dump", s(p), "-f", "text"]);
    assert!(
        out.status.success(),
        "dump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let (k, c) = l.split_once('\t').expect("kmer<TAB>count line");
            (k.to_string(), c.parse::<u64>().unwrap())
        })
        .collect()
}

#[test]
fn no_preset_is_byte_and_stderr_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let (default_db, default_out) = count_to(dir.path(), "default", &[]);
    assert!(
        default_out.status.success(),
        "{}",
        String::from_utf8_lossy(&default_out.stderr)
    );
    assert!(
        !String::from_utf8_lossy(&default_out.stderr).contains("Preset '"),
        "default count must not print preset banner"
    );

    // Reference run into another path; compare content maps and also verify
    // that omitting min-count keeps singletons (min-count not implicitly 2).
    let (explicit_db, explicit_out) = count_to(dir.path(), "explicit_min1_default", &[]);
    assert!(explicit_out.status.success());
    assert_eq!(
        fs::read(&default_db).unwrap(),
        fs::read(&explicit_db).unwrap()
    );
    let m = read_map(&default_db);
    assert_eq!(m.get("GGCCC"), Some(&1), "singleton kept without preset");
}

#[test]
fn preset_kmc_exact_300_canonical_min2_and_byte_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (kmc_db, kmc_out) = count_to(dir.path(), "kmc", &["--preset", "kmc"]);
    assert!(
        kmc_out.status.success(),
        "{}",
        String::from_utf8_lossy(&kmc_out.stderr)
    );
    assert!(String::from_utf8_lossy(&kmc_out.stderr).contains("Preset 'kmc'"));

    let (ref_db, ref_out) = count_to(dir.path(), "ref_kmc", &["-C", "--min-count", "2"]);
    assert!(ref_out.status.success());

    let m = read_map(&kmc_db);
    assert_eq!(
        m.get("AAAAA"),
        Some(&300),
        "exact u64 count, no -cs255 saturation"
    );
    assert_eq!(
        m.get("ACGTA"),
        Some(&2),
        "canonical pair ACGTA+TACGT merged"
    );
    assert!(!m.contains_key("TACGT"));
    assert!(
        !m.contains_key("GGCCC"),
        "singleton filtered by min-count=2"
    );

    assert_eq!(m, read_map(&ref_db));
    assert_eq!(
        fs::read(&kmc_db).unwrap(),
        fs::read(&ref_db).unwrap(),
        "--preset kmc database must be byte-identical to count -C --min-count 2"
    );
}

#[test]
fn preset_kmc_explicit_flags_win() {
    let dir = tempfile::tempdir().unwrap();
    let (m1_db, o1) = count_to(
        dir.path(),
        "kmc_m1",
        &["--preset", "kmc", "--min-count", "1"],
    );
    assert!(o1.status.success());
    let (ref1_db, r1) = count_to(dir.path(), "ref_c_m1", &["-C", "--min-count", "1"]);
    assert!(r1.status.success());
    assert_eq!(read_map(&m1_db), read_map(&ref1_db));
    assert_eq!(read_map(&m1_db).get("GGCCC"), Some(&1));

    let (nc_db, nco) = count_to(
        dir.path(),
        "kmc_m1_nocanon",
        &["--preset", "kmc", "--min-count", "1"],
    );
    assert!(nco.status.success());
    // canonical stays enabled by preset unless explicitly disabled? There is no
    // --no-canonical flag; preset kmc sets canonical=true even when --min-count 1 is explicit.
    assert!(read_map(&nc_db).contains_key("ACGTA"));

    let (m5_db, o5) = count_to(
        dir.path(),
        "kmc_m5",
        &["--preset", "kmc", "--min-count", "5"],
    );
    assert!(o5.status.success());
    let (ref5_db, r5) = count_to(dir.path(), "ref_c_m5", &["-C", "--min-count", "5"]);
    assert!(r5.status.success());
    assert_eq!(read_map(&m5_db), read_map(&ref5_db));
    assert_eq!(read_map(&m5_db).len(), 1, "only AAAAA (300) >= 5");
}

#[test]
fn preset_jf_native_defaults_and_canonical_flag() {
    let dir = tempfile::tempdir().unwrap();
    let (jf_db, jf_out) = count_to(dir.path(), "jf", &["--preset", "jf"]);
    assert!(
        jf_out.status.success(),
        "{}",
        String::from_utf8_lossy(&jf_out.stderr)
    );
    assert!(String::from_utf8_lossy(&jf_out.stderr).contains("Preset 'jf'"));

    let (ref_db, ref_out) = count_to(dir.path(), "jf_ref", &[]);
    assert!(ref_out.status.success());
    let m = read_map(&jf_db);
    assert_eq!(m.get("ACGTA"), Some(&1), "non-canonical ACGTA separate");
    assert_eq!(m.get("TACGT"), Some(&1), "non-canonical TACGT separate");
    assert_eq!(m.get("GGCCC"), Some(&1), "singleton kept");
    assert_eq!(m, read_map(&ref_db));
    // min_count=Some(1) is recorded in v3 metadata vs None in default run, so
    // byte-identity holds against explicit `--min-count 1` without -C.
    let (jf_min1_db, jf_min1_out) = count_to(dir.path(), "jf_min1_ref", &["--min-count", "1"]);
    assert!(jf_min1_out.status.success());
    assert_eq!(fs::read(&jf_db).unwrap(), fs::read(&jf_min1_db).unwrap());

    let (jfc_db, jfc_out) = count_to(dir.path(), "jf_c", &["--preset", "jf", "-C"]);
    assert!(jfc_out.status.success());
    let (refc_db, refc_out) = count_to(dir.path(), "jf_c_ref", &["-C", "--min-count", "1"]);
    assert!(refc_out.status.success());
    let mjc = read_map(&jfc_db);
    assert_eq!(mjc.get("ACGTA"), Some(&2));
    assert_eq!(mjc.get("GGCCC"), Some(&1));
    assert_eq!(mjc, read_map(&refc_db));
}

#[test]
fn invalid_preset_and_non_count_rejected_with_rc2() {
    let dir = tempfile::tempdir().unwrap();
    let (_, bad) = count_to(dir.path(), "bad", &["--preset", "foo"]);
    assert_eq!(bad.status.code(), Some(2), "--preset foo must exit 2");

    let out = run(&["query", "nonexistent.rkdb", "--preset", "kmc"]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "query --preset must exit 2 (clap unknown arg)"
    );
}

#[test]
fn preset_kmc_compress_blocks_and_compact_engine() {
    let dir = tempfile::tempdir().unwrap();
    let (cb_db, cb_out) = count_to(
        dir.path(),
        "kmc_cb",
        &["--preset", "kmc", "--compress-blocks"],
    );
    assert!(
        cb_out.status.success(),
        "{}",
        String::from_utf8_lossy(&cb_out.stderr)
    );
    let batch = dir.path().join("batch.txt");
    fs::write(&batch, "AAAAA\nACGTA\nTACGT\nGGCCC\n").unwrap();
    let q = run(&["query", s(&cb_db), "-b", s(&batch), "-f", "tsv"]);
    assert!(q.status.success(), "{}", String::from_utf8_lossy(&q.stderr));
    let qtext = String::from_utf8_lossy(&q.stdout).into_owned();
    assert!(qtext.contains("AAAAA\t300"), "query AAAAA=300 in {qtext:?}");
    assert!(qtext.contains("ACGTA\t2"), "query ACGTA=2 in {qtext:?}");
    assert!(
        qtext.contains("TACGT\t2"),
        "canonical query TACGT resolves to 2 in {qtext:?}"
    );
    assert!(
        qtext.contains("GGCCC\t0"),
        "singleton GGCCC filtered (0) in {qtext:?}"
    );

    let (compact_db, compact_out) = count_to(
        dir.path(),
        "kmc_compact",
        &[
            "--preset", "kmc", "--engine", "compact", "--size", "1000000",
        ],
    );
    assert!(
        compact_out.status.success(),
        "{}",
        String::from_utf8_lossy(&compact_out.stderr)
    );
    let mc = read_map(&compact_db);
    assert_eq!(mc.get("AAAAA"), Some(&300));
    assert_eq!(mc.get("ACGTA"), Some(&2));
    assert!(
        !mc.contains_key("GGCCC"),
        "min-count=2 threshold applied on compact engine"
    );
}
