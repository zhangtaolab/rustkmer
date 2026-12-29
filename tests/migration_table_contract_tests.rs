//! Phase 22c A2 migration-table CLI contract assertions.
//!
//! Every parameter difference documented in `docs/migration-from-jellyfish.md`
//! has at least one concrete assertion in this test file (named `rowNN_...` matching
//! the `CLI 测试断言` column in the migration tables). Tests are offline-first and
//! read only committed fixtures (`tests/fixtures/interop/`, `tests/fixtures/input_formats/`),
//! so they run identically on Linux, macOS and Windows CI without external JF/KMC binaries.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn rk() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run(args: &[&str]) -> Output {
    Command::new(rk())
        .args(args)
        .output()
        .expect("failed to spawn rustkmer")
}

fn run_stdin(args: &[&str], data: &[u8]) -> Output {
    let mut child = Command::new(rk())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn rustkmer with stdin");
    child
        .stdin
        .take()
        .expect("stdin piped")
        .write_all(data)
        .expect("write stdin bytes");
    child.wait_with_output().expect("wait_with_output")
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn assert_rc(out: &Output, expected: i32, context: &str) {
    assert_eq!(
        out.status.code(),
        Some(expected),
        "{context}: expected exit code {expected}, got {:?}\nstdout={}\nstderr={}",
        out.status.code(),
        stdout_of(out),
        stderr_of(out)
    );
}

fn interop_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/interop")
        .join(name)
}

fn input_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/input_formats")
        .join(name)
}

fn read_truth_tsv(path: &Path) -> BTreeMap<String, u64> {
    let mut map = BTreeMap::new();
    for line in std::fs::read_to_string(path)
        .expect("read truth tsv")
        .lines()
    {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let key = parts.next().expect("key").to_string();
        let count: u64 = parts.next().expect("count").parse().expect("u64 count");
        map.insert(key, count);
    }
    map
}

fn dump_text_map(db: &Path) -> BTreeMap<String, u64> {
    let out = run(&["dump", db.to_str().unwrap(), "--format", "text"]);
    assert_rc(&out, 0, "dump text");
    let mut map = BTreeMap::new();
    for line in stdout_of(&out).lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let key = parts.next().expect("key").to_string();
        let count: u64 = parts.next().expect("count").parse().expect("count u64");
        assert!(map.insert(key, count).is_none(), "duplicate key in dump");
    }
    map
}

fn synthetic_fastq(dir: &Path, name: &str, n_reads: usize, len: usize, seed: u64) -> PathBuf {
    let mut state = seed.wrapping_add(0x9E3779B97F4A7C15);
    let mut genome = Vec::with_capacity(len * 3 + 4096);
    let bases = b"ACGT";
    for _ in 0..(len * 3 + 4096) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        genome.push(bases[(state & 3) as usize]);
    }
    let path = dir.join(name);
    let mut body = String::new();
    for i in 0..n_reads {
        let start = (i * 37) % 4096;
        let s = std::str::from_utf8(&genome[start..start + len]).unwrap();
        body.push_str(&format!("@r{i}\n{s}\n+\n{}\n", "I".repeat(len)));
    }
    std::fs::write(&path, body).unwrap();
    path
}

// Row 1: JF `-s` (slot preallocation) vs RK `--size` (hint, long-only) vs RK `-s` (`--select`).
#[test]
fn row01_hash_sizing_select_flag_and_size_hint() {
    let dir = tempfile::tempdir().unwrap();
    let fq = synthetic_fastq(dir.path(), "r.fq", 30, 120, 1);
    let db = dir.path().join("out.rkdb");
    let fq_s = fq.to_str().unwrap();
    let db_s = db.to_str().unwrap();

    // Literal JF `-s 10G` is NOT a slot count in rustkmer: `-s` is boolean `--select`.
    let out = run(&["count", "-k", "21", "-i", fq_s, "-s", "10G", "-o", db_s]);
    assert_rc(&out, 2, "count -s 10G must fail with usage error");

    let help = stdout_of(&run(&["count", "--help"]));
    assert!(
        help.contains("-s, --select"),
        "count -s documented as --select"
    );
    assert!(help.contains("--size <SIZE>") && help.contains("capacity hint"));

    // Long-only `--size` hint works; compact floor + `--strict-engine` fails with rc=4 below lsize floor.
    assert_rc(
        &run(&[
            "count", "-k", "21", "-i", fq_s, "--size", "2000000", "-o", db_s,
        ]),
        0,
        "count --size hint",
    );
    let strict = run(&[
        "count",
        "-k",
        "31",
        "-i",
        fq_s,
        "--engine",
        "compact",
        "--strict-engine",
        "--size",
        "100",
        "-o",
        db_s,
    ]);
    assert_rc(&strict, 4, "strict-engine below lsize floor");
}

// Row 2: `count --memory` strict budget (auto-selects external bucket executor), min 4MiB, conflicts.
#[test]
fn row02_hard_memory_budget_minimum_and_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let fq = synthetic_fastq(dir.path(), "r.fq", 300, 120, 7);
    let fq_s = fq.to_str().unwrap();

    let mem_db = dir.path().join("mem.rkdb");
    let full_db = dir.path().join("full.rkdb");
    let mem_s = mem_db.to_str().unwrap();
    let full_s = full_db.to_str().unwrap();

    assert_rc(
        &run(&[
            "count", "-k", "21", "-i", fq_s, "--memory", "1MiB", "-o", mem_s,
        ]),
        2,
        "budget below 4MiB minimum must be rc=2",
    );

    let low = run(&[
        "count", "-k", "21", "-i", fq_s, "--memory", "16MiB", "-o", mem_s,
    ]);
    assert_rc(
        &low,
        0,
        "count --memory 16MiB must run external budget executor",
    );
    assert!(
        stderr_of(&low).contains("Memory budget:"),
        "external budget stderr summary printed"
    );

    assert_rc(
        &run(&["count", "-k", "21", "-i", fq_s, "-o", full_s]),
        0,
        "in-memory count",
    );
    assert_eq!(
        dump_text_map(&mem_db),
        dump_text_map(&full_db),
        "memory budget and in-memory k-mer counts identical"
    );

    assert_rc(
        &run(&[
            "count", "-k", "21", "-i", fq_s, "--memory", "16MiB", "--engine", "compact", "-o",
            mem_s,
        ]),
        2,
        "--memory with --engine compact must be usage error",
    );
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-i",
            fq_s,
            "--memory",
            "16MiB",
            "--no-sort",
            "-o",
            mem_s,
        ]),
        2,
        "--memory with --no-sort must be usage error",
    );
}

// Row 3: `count -k` range 1..=256 (k>64 writes native large-k container), profile cannot prove k from histogram file.
#[test]
fn row03_kmer_length_range_and_no_hist_self_proof() {
    let dir = tempfile::tempdir().unwrap();
    let fq = synthetic_fastq(dir.path(), "r.fq", 20, 120, 11);
    let fq_s = fq.to_str().unwrap();
    let db_s = dir.path().join("k.rkdb").to_str().unwrap().to_string();

    for bad_k in ["257", "0"] {
        let out = run(&["count", "-k", bad_k, "-i", fq_s, "-o", &db_s]);
        assert_rc(&out, 2, "out-of-range -k must be rc=2");
        assert!(
            stderr_of(&out).contains("1..=256"),
            "stderr carries 1..=256 range text"
        );
    }

    let hist = dir.path().join("h.tsv");
    assert_rc(
        &run(&[
            "histogram",
            "-i",
            fq_s,
            "-k",
            "21",
            "-o",
            hist.to_str().unwrap(),
        ]),
        0,
        "make hist",
    );
    let no_k = run(&[
        "profile",
        "-i",
        hist.to_str().unwrap(),
        "-o",
        dir.path().join("prof").to_str().unwrap(),
        "-p",
        "2",
    ]);
    assert_rc(&no_k, 2, "profile without explicit -k must be rc=2");
}

// Row 4: `-L` collision: `count -L` min-count filter vs `query -L` `--no-load`.
#[test]
fn row04_l_option_meaning_by_subcommand() {
    let dir = tempfile::tempdir().unwrap();
    // Build a sequence containing a unique singleton 21-mer (present once) and repeated motif.
    let motif = "ACGTACGTTGCAACGTTGCAG";
    let singleton = "TTTTTTTTTTTTTTTTTTTTT";
    let mut seq = String::new();
    for _ in 0..4 {
        seq.push_str(motif);
    }
    seq.push_str(singleton);
    let fq = dir.path().join("r.fq");
    std::fs::write(&fq, format!("@r\n{seq}\n+\n{}\n", "I".repeat(seq.len()))).unwrap();

    let filtered = dir.path().join("filtered.rkdb");
    let unfiltered = dir.path().join("all.rkdb");
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-i",
            fq.to_str().unwrap(),
            "-L",
            "2",
            "-o",
            filtered.to_str().unwrap(),
        ]),
        0,
        "count -L 2",
    );
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-i",
            fq.to_str().unwrap(),
            "-o",
            unfiltered.to_str().unwrap(),
        ]),
        0,
        "count no filter",
    );
    let fmap = dump_text_map(&filtered);
    let umap = dump_text_map(&unfiltered);
    assert!(
        !fmap.contains_key(singleton),
        "count -L 2 drops count=1 singleton k-mer"
    );
    assert!(
        umap.contains_key(singleton),
        "singleton present without filter"
    );
    assert!(fmap.contains_key(motif), "repeated motif survives -L 2");

    // `query -L` is --no-load, NOT min-count: it still returns the singleton with count=1.
    let q_short = run(&["query", unfiltered.to_str().unwrap(), singleton, "-L"]);
    assert_rc(&q_short, 0, "query -L");
    assert!(stdout_of(&q_short).contains(&format!("{singleton}\t1")));
    assert!(stderr_of(&q_short).to_lowercase().contains("deprecat"));

    let q_long = run(&[
        "query",
        unfiltered.to_str().unwrap(),
        singleton,
        "--no-load",
    ]);
    assert_rc(&q_long, 0, "query --no-load");
    assert_eq!(stdout_of(&q_long), stdout_of(&q_short));
    assert!(!stderr_of(&q_long).to_lowercase().contains("deprecat"));

    assert_rc(
        &run(&["query", unfiltered.to_str().unwrap(), singleton, "-L", "-l"]),
        2,
        "query -L -l conflict",
    );
}

// Row 5: Overwrite / no-clobber matrix per command (verified against real CLI behavior).
#[test]
fn row05_overwrite_and_no_clobber_matrix() {
    let dir = tempfile::tempdir().unwrap();
    let fq = synthetic_fastq(dir.path(), "r.fq", 60, 120, 19);
    let fq_s = fq.to_str().unwrap();
    let db = dir.path().join("db.rkdb");
    let db_s = db.to_str().unwrap();

    // count: overwrites existing file by default (rc=0); `--no-clobber` is NOT a count flag (rc=2).
    assert_rc(
        &run(&["count", "-k", "21", "-i", fq_s, "-o", db_s]),
        0,
        "count first",
    );
    assert_rc(
        &run(&["count", "-k", "21", "-i", fq_s, "-o", db_s]),
        0,
        "count second overwrites",
    );
    assert_rc(
        &run(&["count", "-k", "21", "-i", fq_s, "-o", db_s, "--no-clobber"]),
        2,
        "count --no-clobber unsupported",
    );

    // query: overwrites `-o` file by default.
    let qfile = dir.path().join("q.tsv");
    assert_rc(
        &run(&[
            "query",
            db_s,
            motif_key(&db).as_str(),
            "-o",
            qfile.to_str().unwrap(),
        ]),
        0,
        "query first",
    );
    assert_rc(
        &run(&[
            "query",
            db_s,
            motif_key(&db).as_str(),
            "-o",
            qfile.to_str().unwrap(),
        ]),
        0,
        "query second overwrites",
    );

    // convert: overwrites by default; `--no-clobber` returns rc=3 on existing target.
    let c_out = dir.path().join("c.rkdb");
    assert_rc(
        &run(&["convert", "-i", db_s, "-o", c_out.to_str().unwrap()]),
        0,
        "convert first",
    );
    assert_rc(
        &run(&["convert", "-i", db_s, "-o", c_out.to_str().unwrap()]),
        0,
        "convert second overwrites",
    );
    assert_rc(
        &run(&[
            "convert",
            "-i",
            db_s,
            "-o",
            c_out.to_str().unwrap(),
            "--no-clobber",
        ]),
        3,
        "convert --no-clobber on existing output is rc=3",
    );

    // histogram: no-clobber by default (rc=3, file untouched) and NO `--overwrite` flag (rc=2).
    let hfile = dir.path().join("h.tsv");
    assert_rc(
        &run(&[
            "histogram",
            "-i",
            fq_s,
            "-k",
            "21",
            "-o",
            hfile.to_str().unwrap(),
        ]),
        0,
        "histogram first",
    );
    let before = std::fs::read(&hfile).unwrap();
    let h_second = run(&[
        "histogram",
        "-i",
        fq_s,
        "-k",
        "21",
        "-o",
        hfile.to_str().unwrap(),
    ]);
    assert_rc(
        &h_second,
        3,
        "histogram second without overwrite must be rc=3",
    );
    assert!(stderr_of(&h_second).contains("OUTPUT_EXISTS"));
    assert_eq!(
        std::fs::read(&hfile).unwrap(),
        before,
        "rc=3 leaves pre-existing file untouched"
    );
    assert_rc(
        &run(&[
            "histogram",
            "-i",
            fq_s,
            "-k",
            "21",
            "-o",
            hfile.to_str().unwrap(),
            "--overwrite",
        ]),
        2,
        "histogram --overwrite is not a flag (rc=2)",
    );

    // fastq-stats: rc=3 default, rc=0 with --overwrite.
    let st = dir.path().join("st.json");
    assert_rc(
        &run(&[
            "fastq-stats",
            "-i",
            fq_s,
            "-k",
            "21",
            "-o",
            st.to_str().unwrap(),
        ]),
        0,
        "fastq-stats first",
    );
    assert_rc(
        &run(&[
            "fastq-stats",
            "-i",
            fq_s,
            "-k",
            "21",
            "-o",
            st.to_str().unwrap(),
        ]),
        3,
        "fastq-stats second rc=3",
    );
    assert_rc(
        &run(&[
            "fastq-stats",
            "-i",
            fq_s,
            "-k",
            "21",
            "-o",
            st.to_str().unwrap(),
            "--overwrite",
        ]),
        0,
        "fastq-stats --overwrite rc=0",
    );

    // profile report directory: non-empty without --overwrite -> rc=3 (pre-flight, preserves content).
    let pdir = dir.path().join("pdir");
    std::fs::create_dir_all(&pdir).unwrap();
    std::fs::write(pdir.join("keep.txt"), b"keep").unwrap();
    assert_rc(
        &run(&[
            "profile",
            "-i",
            hfile.to_str().unwrap(),
            "-o",
            pdir.to_str().unwrap(),
            "-k",
            "21",
            "-p",
            "2",
        ]),
        3,
        "profile non-empty dir without --overwrite is rc=3",
    );
    assert!(
        pdir.join("keep.txt").exists(),
        "existing dir content preserved on rc=3"
    );
}

fn motif_key(db: &Path) -> String {
    dump_text_map(db).into_keys().next().expect("non-empty db")
}

// Row 6: `--db-format` value set and subcommand scope; positional vs `--database` rules.
#[test]
fn row06_db_format_values_and_scope() {
    for cmd in ["convert", "query", "histogram", "stats", "dump", "info"] {
        let help = stdout_of(&run(&[cmd, "--help"]));
        assert!(
            help.contains("--db-format"),
            "{cmd} --help must list --db-format"
        );
        for v in ["auto", "rkdb", "jf", "kmc"] {
            assert!(help.contains(v), "{cmd} --db-format help lists {v}");
        }
    }
    assert!(
        !stdout_of(&run(&["count", "--help"])).contains("--db-format"),
        "count is sequence-only, no --db-format"
    );

    let dir = tempfile::tempdir().unwrap();
    let rkdb = dir.path().join("d.rkdb");
    let fq = synthetic_fastq(dir.path(), "r.fq", 20, 120, 23);
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-i",
            fq.to_str().unwrap(),
            "-o",
            rkdb.to_str().unwrap(),
        ]),
        0,
        "make db",
    );

    // `histogram` requires --database (positional DB is usage error); `info`/`stats`/`dump` take positional DB.
    assert_rc(
        &run(&[
            "histogram",
            rkdb.to_str().unwrap(),
            "-o",
            dir.path().join("h1").to_str().unwrap(),
        ]),
        2,
        "histogram positional DB rejected",
    );
    assert_rc(
        &run(&[
            "histogram",
            "--database",
            rkdb.to_str().unwrap(),
            "-o",
            dir.path().join("h2").to_str().unwrap(),
        ]),
        0,
        "histogram --database works",
    );
    assert_rc(
        &run(&["info", rkdb.to_str().unwrap(), "--db-format", "auto"]),
        0,
        "info positional + db-format",
    );
    assert_rc(
        &run(&["stats", rkdb.to_str().unwrap(), "--db-format", "auto"]),
        0,
        "stats positional + db-format",
    );
}

// Row 7: `.jf` bidirectional conversion and direct read with `--db-format`.
#[test]
fn row07_jf_roundtrip_and_direct_read() {
    let dir = tempfile::tempdir().unwrap();
    let jf = interop_fixture("jf_k21_c.jf");
    let truth = read_truth_tsv(&interop_fixture("jf_k21_c.truth.tsv"));

    // .jf -> .rkdb
    let rk1 = dir.path().join("from_jf.rkdb");
    assert_rc(
        &run(&[
            "convert",
            "-i",
            jf.to_str().unwrap(),
            "-o",
            rk1.to_str().unwrap(),
            "--db-format",
            "auto",
        ]),
        0,
        "convert .jf -> .rkdb",
    );
    assert_eq!(
        dump_text_map(&rk1),
        truth,
        ".jf -> .rkdb keys and counts exact"
    );

    // .rkdb -> .jf (via --output-format jf AND via auto .jf extension)
    let jf2 = dir.path().join("back_explicit.jf");
    assert_rc(
        &run(&[
            "convert",
            "-i",
            rk1.to_str().unwrap(),
            "-o",
            jf2.to_str().unwrap(),
            "--output-format",
            "jf",
        ]),
        0,
        "convert .rkdb -> .jf --output-format jf",
    );
    let jf3 = dir.path().join("back_auto.jf");
    assert_rc(
        &run(&[
            "convert",
            "-i",
            rk1.to_str().unwrap(),
            "-o",
            jf3.to_str().unwrap(),
        ]),
        0,
        "convert -o *.jf auto extension",
    );

    // Round-trip .jf -> .rkdb again from RK-written .jf must be 100% identical.
    let rk_rt = dir.path().join("roundtrip.rkdb");
    assert_rc(
        &run(&[
            "convert",
            "-i",
            jf2.to_str().unwrap(),
            "-o",
            rk_rt.to_str().unwrap(),
        ]),
        0,
        ".jf roundtrip to .rkdb",
    );
    assert_eq!(
        dump_text_map(&rk_rt),
        truth,
        "rkdb -> .jf -> rkdb round-trip 100% exact"
    );

    // Direct query / histogram / info on .jf without converting to .rkdb first.
    let (sample_key, sample_count) = truth.iter().next().expect("non-empty truth");
    let q = run(&[
        "query",
        jf2.to_str().unwrap(),
        sample_key,
        "--db-format",
        "jf",
    ]);
    assert_rc(&q, 0, "query .jf directly");
    assert!(stdout_of(&q).contains(&format!("{sample_key}\t{sample_count}")));

    let h_jf = dir.path().join("from_jf.hist");
    assert_rc(
        &run(&[
            "histogram",
            "--database",
            jf2.to_str().unwrap(),
            "--db-format",
            "auto",
            "-o",
            h_jf.to_str().unwrap(),
        ]),
        0,
        "histogram --database on .jf",
    );
    assert_rc(
        &run(&["info", jf2.to_str().unwrap(), "--db-format", "auto"]),
        0,
        "info on .jf",
    );

    // KMC output is NOT offered by --output-format (rc=2), matching help and migration doc.
    assert_rc(
        &run(&[
            "convert",
            "-i",
            rk1.to_str().unwrap(),
            "-o",
            dir.path().join("x.kmc").to_str().unwrap(),
            "--output-format",
            "kmc",
        ]),
        2,
        "--output-format kmc is not supported",
    );
}

// Row 8: KMC `.kmc_pre/.kmc_suf` reading and conversion to `.rkdb` (canonical, -b, KMC1).
#[test]
fn row08_kmc_read_and_convert() {
    let dir = tempfile::tempdir().unwrap();
    for prefix in ["kmc_k21_c", "kmc_k21_b", "kmc_k21_kmc1"] {
        let pre = interop_fixture(&format!("{prefix}.kmc_pre"));
        let kmc_prefix = interop_fixture(prefix);
        let truth = read_truth_tsv(&interop_fixture(&format!("{prefix}.truth.tsv")));

        let out_auto = dir.path().join(format!("{prefix}_auto.rkdb"));
        assert_rc(
            &run(&[
                "convert",
                "-i",
                kmc_prefix.to_str().unwrap(),
                "-o",
                out_auto.to_str().unwrap(),
                "--db-format",
                "auto",
            ]),
            0,
            "convert KMC prefix --db-format auto",
        );
        assert_eq!(
            dump_text_map(&out_auto),
            truth,
            "KMC keys/counts match truth for {prefix}"
        );

        let out_explicit = dir.path().join(format!("{prefix}_kmc.rkdb"));
        assert_rc(
            &run(&[
                "convert",
                "-i",
                pre.to_str().unwrap(),
                "-o",
                out_explicit.to_str().unwrap(),
                "--db-format",
                "kmc",
            ]),
            0,
            "convert .kmc_pre explicit --db-format kmc",
        );
        assert_eq!(
            dump_text_map(&out_explicit),
            truth,
            ".kmc_pre explicit conversion exact for {prefix}"
        );
    }
}

// Row 9: magic-byte sniffing (gzip/bz2/xz/zst) overrides extension; sequence kind sniffed from content.
#[test]
fn row09_magic_sniffing_and_zst_and_disguised_extensions() {
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(input_fixture("manifest.json")).expect("manifest"),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();

    let ref_db = dir.path().join("ref.rkdb");
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-C",
            "-i",
            input_fixture("plain.fq").to_str().unwrap(),
            "-o",
            ref_db.to_str().unwrap(),
        ]),
        0,
        "reference plain.fq count",
    );
    let ref_map = dump_text_map(&ref_db);

    for item in manifest["valid_equivalent_inputs"].as_array().unwrap() {
        let name = item["file"].as_str().unwrap();
        let p = input_fixture(name);
        let out_db = dir.path().join(format!("{name}.rkdb"));
        assert_rc(
            &run(&[
                "count",
                "-k",
                "21",
                "-C",
                "-i",
                p.to_str().unwrap(),
                "-o",
                out_db.to_str().unwrap(),
            ]),
            0,
            &format!("count {name}"),
        );
        assert_eq!(
            dump_text_map(&out_db),
            ref_map,
            "magic/content sniffed container {name} identical k-mer counts"
        );
    }

    for item in manifest["invalid_inputs"].as_array().unwrap() {
        let name = item["file"].as_str().unwrap();
        let bad = input_fixture(name);
        let out_db = dir.path().join(format!("bad_{name}.rkdb"));
        let r = run(&[
            "count",
            "-k",
            "21",
            "-i",
            bad.to_str().unwrap(),
            "-o",
            out_db.to_str().unwrap(),
        ]);
        assert_ne!(
            r.status.code(),
            Some(0),
            "corrupt {name} must fail non-zero"
        );
        assert!(
            !out_db.exists(),
            "corrupt {name} must not leave partial output DB"
        );
    }
}

// Row 10: comma lists, `@list`, `--file-list`, stdin `-` (v3 byte identity; conflicts and error codes).
#[test]
fn row10_list_comma_and_stdin_input_contract() {
    let dir = tempfile::tempdir().unwrap();
    let plain = input_fixture("plain.fq");
    let raw = std::fs::read(&plain).unwrap();
    let lines: Vec<&str> = std::str::from_utf8(&raw).unwrap().lines().collect();
    let half = (lines.len() / 8) * 4; // split on 4-line record boundary
    let p1 = dir.path().join("part1.fq");
    let p2 = dir.path().join("part2.fq");
    std::fs::write(&p1, format!("{}\n", lines[..half].join("\n"))).unwrap();
    std::fs::write(&p2, format!("{}\n", lines[half..].join("\n"))).unwrap();

    let comma_db = dir.path().join("comma.rkdb");
    let two_i_db = dir.path().join("twoi.rkdb");
    let comma_spec = format!("{},{}", p1.display(), p2.display());
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-C",
            "-i",
            &comma_spec,
            "-o",
            comma_db.to_str().unwrap(),
            "--format-version",
            "3",
        ]),
        0,
        "comma -i",
    );
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-C",
            "-i",
            p1.to_str().unwrap(),
            "-i",
            p2.to_str().unwrap(),
            "-o",
            two_i_db.to_str().unwrap(),
            "--format-version",
            "3",
        ]),
        0,
        "two -i",
    );

    // Also include single-file @list and --file-list cases and byte identity against two -i (same content digests).
    let list_file = dir.path().join("list.txt");
    std::fs::write(&list_file, "# comment\n\npart1.fq\npart2.fq\n").unwrap();
    let at_db = dir.path().join("at.rkdb");
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-C",
            "-i",
            &format!("@{}", list_file.display()),
            "-o",
            at_db.to_str().unwrap(),
            "--format-version",
            "3",
        ]),
        0,
        "@list",
    );

    let flag_db = dir.path().join("flag.rkdb");
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-C",
            "--file-list",
            list_file.to_str().unwrap(),
            "-o",
            flag_db.to_str().unwrap(),
            "--format-version",
            "3",
        ]),
        0,
        "--file-list",
    );

    let bytes_two = std::fs::read(&two_i_db).unwrap();
    assert_eq!(
        std::fs::read(&comma_db).unwrap(),
        bytes_two,
        "comma -i byte-identical v3"
    );
    assert_eq!(
        std::fs::read(&at_db).unwrap(),
        bytes_two,
        "@list relative paths byte-identical v3"
    );
    assert_eq!(
        std::fs::read(&flag_db).unwrap(),
        bytes_two,
        "--file-list byte-identical v3"
    );

    // stdin `-` carrying exact file F bytes yields v3 byte-identical to `-i F`.
    let stdin_db = dir.path().join("stdin.rkdb");
    let file_db = dir.path().join("file.rkdb");
    let out_stdin = run_stdin(
        &[
            "count",
            "-k",
            "21",
            "-C",
            "-i",
            "-",
            "-o",
            stdin_db.to_str().unwrap(),
            "--format-version",
            "3",
        ],
        &raw,
    );
    assert_rc(&out_stdin, 0, "count stdin -");
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-C",
            "-i",
            plain.to_str().unwrap(),
            "-o",
            file_db.to_str().unwrap(),
            "--format-version",
            "3",
        ]),
        0,
        "count file",
    );
    assert_eq!(
        std::fs::read(&stdin_db).unwrap(),
        std::fs::read(&file_db).unwrap(),
        "stdin v3 byte-identical to file"
    );

    // Two `-` tokens -> rc=2; missing @list -> rc=4; `-d` + `--file-list` -> rc=2.
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-i",
            "-",
            "-i",
            "-",
            "-o",
            dir.path().join("never.rkdb").to_str().unwrap(),
        ]),
        2,
        "two stdin tokens rc=2",
    );
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-i",
            "@/nonexistent_dir_xyz/no_list.txt",
            "-o",
            dir.path().join("never2.rkdb").to_str().unwrap(),
        ]),
        4,
        "missing @list rc=4",
    );
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-d",
            dir.path().to_str().unwrap(),
            "--file-list",
            list_file.to_str().unwrap(),
            "-o",
            dir.path().join("never3.rkdb").to_str().unwrap(),
        ]),
        2,
        "-d + --file-list rc=2",
    );

    // histogram -i and fastq-stats -i also accept .zst and --file-list.
    let h = dir.path().join("hz.hist");
    assert_rc(
        &run(&[
            "histogram",
            "-i",
            input_fixture("multi.zst").to_str().unwrap(),
            "-k",
            "21",
            "-o",
            h.to_str().unwrap(),
        ]),
        0,
        "histogram on .zst",
    );
    let fq_list = dir.path().join("fq_list.txt");
    std::fs::write(
        &fq_list,
        format!("{}\n", input_fixture("multi.zst").display()),
    )
    .unwrap();
    let fqstat = dir.path().join("fqs.json");
    assert_rc(
        &run(&[
            "fastq-stats",
            "-k",
            "21",
            "--file-list",
            fq_list.to_str().unwrap(),
            "-o",
            fqstat.to_str().unwrap(),
        ]),
        0,
        "fastq-stats --file-list with zst",
    );
}

// Row 11: `query --per-read` columns, window rules, formats, and flags.
#[test]
fn row11_query_per_read_contract() {
    let dir = tempfile::tempdir().unwrap();
    // Host sequence with repeated distinct 21-mers; query DB from it.
    let host_seq = "ACGTTGCAAACGTTGCACCGATCGTACGATCGTTCGGAACCTTAAGGCTTAACCGGTTAGCGATCGGATCCGATCGATCGTAGCTAGCTACGTAGCTA";
    let hf = dir.path().join("host.fa");
    std::fs::write(&hf, format!(">h1\n{host_seq}\n")).unwrap();
    let db = dir.path().join("host.rkdb");
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-i",
            hf.to_str().unwrap(),
            "-o",
            db.to_str().unwrap(),
        ]),
        0,
        "host count",
    );

    // r_all: all valid windows from host -> matched_fraction == 1.0
    // r_none: windows not in DB (homopolymer) -> matched_windows == 0
    // r_n: contains N -> windows overlapping N skipped
    // r_short: shorter than k=21 -> total_valid_windows == 0, fractions 0.0
    let r_all = &host_seq[0..40];
    let r_none = "GGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGG";
    let r_n = format!("{}N{}", &host_seq[0..20], &host_seq[21..41]);
    let r_short = "ACGT";
    let reads_fa = dir.path().join("queries.fa");
    std::fs::write(
        &reads_fa,
        format!(">r_all\n{r_all}\n>r_none\n{r_none}\n>r_n\n{r_n}\n>r_short\n{r_short}\n"),
    )
    .unwrap();

    let tsv_out = run(&[
        "query",
        db.to_str().unwrap(),
        "--per-read",
        "-s",
        reads_fa.to_str().unwrap(),
        "-f",
        "tsv",
    ]);
    assert_rc(&tsv_out, 0, "query --per-read tsv");
    let text = stdout_of(&tsv_out);
    let mut lines = text.lines();
    assert_eq!(
        lines.next().unwrap_or(""),
        "read_id\ttotal_valid_windows\tmatched_windows\tmatched_fraction\tmean_count",
        "exact TSV header contract"
    );
    let rows: Vec<Vec<&str>> = lines.map(|l| l.split('\t').collect()).collect();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0][0], "r_all");
    let total_all: u64 = rows[0][1].parse().unwrap();
    assert_eq!(
        rows[0][2].parse::<u64>().unwrap(),
        total_all,
        "host-derived read matches 100%"
    );
    assert_eq!(rows[0][3].parse::<f64>().unwrap(), 1.0);

    assert_eq!(rows[1][0], "r_none");
    assert_eq!(
        rows[1][2].parse::<u64>().unwrap(),
        0,
        "non-host homopolymer read has 0 matched windows"
    );

    assert_eq!(rows[2][0], "r_n");
    // r_n length = 41 -> windows 21 total, only window index 0 (positions 0..20, excludes N at 20) avoids N? pos 0 covers 0..20 inclusive of index 20 (N) -> pos 0 covers 0..20 (21 bases: indices 0..=20 includes N!). Only windows with start >= 20 are N-free? index 20 is N, windows starting at 20: 20..40 -> 1 window; wait verify by python-independent counting below:
    // Exact rule: a window starting at s covers s..s+21 (inclusive of index s+20). N is at index 20. It is N-free iff s+20 < 20 (impossible) or s > 20. For len 41, s ranges 0..=20, so s > 20 yields 0 windows unless len > 41.
    assert_eq!(
        rows[2][1].parse::<u64>().unwrap(),
        0,
        "41bp read with N at index 20 has 0 N-free 21bp windows"
    );
    assert_eq!(rows[2][3].parse::<f64>().unwrap(), 0.0);

    assert_eq!(rows[3][0], "r_short");
    assert_eq!(rows[3][1].parse::<u64>().unwrap(), 0);
    assert_eq!(rows[3][3].parse::<f64>().unwrap(), 0.0);
    assert_eq!(rows[3][4].parse::<f64>().unwrap(), 0.0);

    // JSON output is valid JSON array of records with same keys.
    let json_out = run(&[
        "query",
        db.to_str().unwrap(),
        "--per-read",
        "-s",
        reads_fa.to_str().unwrap(),
        "-f",
        "json",
    ]);
    assert_rc(&json_out, 0, "query --per-read json");
    let v: serde_json::Value =
        serde_json::from_str(&stdout_of(&json_out)).expect("valid JSON per-read output");
    assert!(v.is_array() && v.as_array().unwrap().len() == 4);

    // -f plain is rejected with rc=2; --file-list without --per-read is rc=4; --per-read-min-count applies.
    assert_rc(
        &run(&[
            "query",
            db.to_str().unwrap(),
            "--per-read",
            "-s",
            reads_fa.to_str().unwrap(),
            "-f",
            "plain",
        ]),
        2,
        "--per-read -f plain is rc=2",
    );
    assert_rc(
        &run(&[
            "query",
            db.to_str().unwrap(),
            "--file-list",
            reads_fa.to_str().unwrap(),
        ]),
        4,
        "query --file-list without --per-read is rc=4",
    );
    let min2 = run(&[
        "query",
        db.to_str().unwrap(),
        "--per-read",
        "--per-read-min-count",
        "2",
        "-s",
        reads_fa.to_str().unwrap(),
    ]);
    assert_rc(&min2, 0, "--per-read-min-count accepted");
}

// Row 12: `dump` formats (`text` default with `#` header, `fasta` non-lossless export).
#[test]
fn row12_dump_text_and_fasta_non_lossless() {
    let dir = tempfile::tempdir().unwrap();
    let fq = synthetic_fastq(dir.path(), "r.fq", 40, 120, 31);
    let db = dir.path().join("d.rkdb");
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-i",
            fq.to_str().unwrap(),
            "-o",
            db.to_str().unwrap(),
        ]),
        0,
        "count",
    );

    let default_out = stdout_of(&run(&["dump", db.to_str().unwrap()]));
    assert!(
        default_out.lines().next().unwrap_or("").starts_with("# "),
        "dump text starts with # header"
    );
    let tmap = dump_text_map(&db);
    assert_eq!(
        tmap.len(),
        default_out
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
            .count()
    );

    let fasta = stdout_of(&run(&["dump", db.to_str().unwrap(), "-f", "fasta"]));
    let flines: Vec<&str> = fasta.lines().collect();
    assert_eq!(
        flines.len() % 2,
        0,
        "FASTA export has paired >count and sequence lines"
    );
    let mut fkeys = HashSet::new();
    for pair in flines.chunks(2) {
        let cnt = pair[0]
            .trim_start_matches('>')
            .parse::<u64>()
            .expect(">count header");
        assert!(
            cnt >= 1,
            "FASTA header count >= 1 (saturated/nonzero export)"
        );
        assert_eq!(pair[1].len(), 21, "k-mer sequence length is k");
        fkeys.insert(pair[1].to_string());
    }
    assert_eq!(
        fkeys.len(),
        tmap.len(),
        "FASTA export emits every distinct k-mer sequence once"
    );

    let help = stdout_of(&run(&["dump", "--help"]));
    assert!(
        help.to_lowercase().contains("not lossless"),
        "dump help explicitly states FASTA is not lossless"
    );
    assert_rc(
        &run(&["dump", db.to_str().unwrap(), "--format", "json"]),
        2,
        "dump --format only allows text|fasta",
    );
}

// Row 13: histogram two-column rk-jf format and reversed-column guard with `profile`.
#[test]
fn row13_histogram_format_and_column_order_guard() {
    let dir = tempfile::tempdir().unwrap();
    let fq = synthetic_fastq(dir.path(), "r.fq", 200, 120, 41);
    let hist = dir.path().join("h.tsv");
    assert_rc(
        &run(&[
            "histogram",
            "-i",
            fq.to_str().unwrap(),
            "-k",
            "21",
            "-o",
            hist.to_str().unwrap(),
        ]),
        0,
        "histogram -i direct FASTQ",
    );

    let mut covs: Vec<u64> = Vec::new();
    let mut sum_freq = 0u64;
    let mut meryl_rows = String::new();
    for line in std::fs::read_to_string(&hist).unwrap().lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(parts.len(), 2, "rk-jf histogram has exactly 2 columns");
        let cov: u64 = parts[0].parse().unwrap();
        let freq: u64 = parts[1].parse().unwrap();
        covs.push(cov);
        sum_freq += freq;
        meryl_rows.push_str(&format!("{freq}\t{cov}\n"));
    }
    let db = dir.path().join("h.rkdb");
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-i",
            fq.to_str().unwrap(),
            "-o",
            db.to_str().unwrap(),
        ]),
        0,
        "count for distinct check",
    );
    assert_eq!(
        sum_freq,
        dump_text_map(&db).len() as u64,
        "histogram frequencies sum to distinct k-mer count"
    );

    // Feed transposed (meryl-style) columns as default rk-jf: non-monotonic first column must be rc=4.
    let meryl = dir.path().join("meryl_style.hist");
    std::fs::write(&meryl, meryl_rows).unwrap();
    let p = run(&[
        "profile",
        "-i",
        meryl.to_str().unwrap(),
        "-o",
        dir.path().join("prof").to_str().unwrap(),
        "-k",
        "21",
        "-p",
        "2",
    ]);
    assert_rc(
        &p,
        4,
        "reversed histogram columns passed as rk-jf must return rc=4",
    );
    assert!(stderr_of(&p).contains("INPUT_INVALID"));
}

// Row 14: Documented exit-code table (0, 2, 3, 4, and Unix broken-pipe 141).
#[test]
fn row14_exit_code_table_core_codes() {
    let dir = tempfile::tempdir().unwrap();
    let fq = synthetic_fastq(dir.path(), "r.fq", 50, 120, 53);
    let fq_s = fq.to_str().unwrap();
    let db = dir.path().join("d.rkdb");
    let db_s = db.to_str().unwrap();

    assert_rc(
        &run(&["count", "-k", "21", "-i", fq_s, "-o", db_s]),
        0,
        "rc 0 success",
    );
    assert_rc(
        &run(&["count", "-k", "257", "-i", fq_s, "-o", db_s]),
        2,
        "rc 2 usage error",
    );
    let hist = dir.path().join("h.tsv");
    assert_rc(
        &run(&[
            "histogram",
            "-i",
            fq_s,
            "-k",
            "21",
            "-o",
            hist.to_str().unwrap(),
        ]),
        0,
        "hist create",
    );
    assert_rc(
        &run(&[
            "histogram",
            "-i",
            fq_s,
            "-k",
            "21",
            "-o",
            hist.to_str().unwrap(),
        ]),
        3,
        "rc 3 OUTPUT_EXISTS",
    );
    assert_rc(
        &run(&[
            "count",
            "-k",
            "21",
            "-i",
            dir.path().join("does_not_exist.fq").to_str().unwrap(),
            "-o",
            dir.path().join("none.rkdb").to_str().unwrap(),
        ]),
        4,
        "rc 4 INPUT_INVALID for missing input file",
    );

    #[cfg(unix)]
    {
        // Broken pipe must be deterministic (never a small-DB pipe-buffer race):
        // build a large >1 MB dump output and use `head -n 0` (closes read end immediately without reading).
        let big_fa = dir.path().join("big.fa");
        let mut fa_body = String::from(">s\n");
        for mut v in 0..50_000u64 {
            let mut s = String::with_capacity(22);
            for _ in 0..21 {
                s.push(['A', 'C', 'G', 'T'][(v & 3) as usize]);
                v >>= 2;
            }
            fa_body.push_str(&format!(">s{v}\n{s}\n"));
        }
        std::fs::write(&big_fa, fa_body).unwrap();
        let big_db = dir.path().join("big.rkdb");
        assert_rc(
            &run(&[
                "count",
                "-k",
                "21",
                "-i",
                big_fa.to_str().unwrap(),
                "-o",
                big_db.to_str().unwrap(),
            ]),
            0,
            "count big.fa for broken pipe test",
        );
        let script = format!(
            "'{}' dump '{}' | head -n 0 >/dev/null; exit \"${{PIPESTATUS[0]}}\"",
            rk(),
            big_db.to_str().unwrap()
        );
        let out = Command::new("bash")
            .args(["-c", &script])
            .output()
            .expect("bash pipeline");
        assert_eq!(
            out.status.code(),
            Some(141),
            "broken pipe must yield exit code 141 (stderr={:?})",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
