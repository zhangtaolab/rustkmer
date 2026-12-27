//! Extra integration coverage for the run-based external `--engine bucket` pipeline:
//! compressed-input fallback, v2 output, wide k>32 fallback, high-count width-4 blocks with
//! `-L`/`-U` filters, and multi-file input permutations under tiny budgets.

use flate2::write::GzEncoder;
use flate2::Compression;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

fn rk_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rustkmer"))
}

struct XorShift(u64);
impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn base(&mut self) -> u8 {
        b"ACGT"[(self.next() % 4) as usize]
    }
}

fn write_fastq(path: &Path, reads: &[Vec<u8>]) {
    let f = std::fs::File::create(path).unwrap();
    let mut w = std::io::BufWriter::new(f);
    for (i, s) in reads.iter().enumerate() {
        writeln!(
            w,
            "@r{i}\n{}\n+\n{}",
            String::from_utf8_lossy(s),
            "I".repeat(s.len())
        )
        .unwrap();
    }
    w.flush().unwrap();
}

fn run_count_ok(args: &[&str]) {
    let out = Command::new(rk_bin()).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "rustkmer {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn assert_files_equal(a: &Path, b: &Path, ctx: &str) {
    let ba = std::fs::read(a).unwrap();
    let bb = std::fs::read(b).unwrap();
    assert_eq!(
        ba,
        bb,
        "{ctx}: files differ in bytes ({} vs {})",
        ba.len(),
        bb.len()
    );
}

#[test]
fn bucket_v3_gz_fallback_and_v2_match_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = XorShift(0xABCD_1234);
    let mut reads = Vec::with_capacity(40_000);
    for _ in 0..40_000 {
        reads.push((0..70).map(|_| rng.base()).collect());
    }
    let fq = dir.path().join("in.fq");
    write_fastq(&fq, &reads);
    let gz = dir.path().join("in.fq.gz");
    {
        let f = std::fs::File::create(&gz).unwrap();
        let mut enc = GzEncoder::new(f, Compression::default());
        enc.write_all(&std::fs::read(&fq).unwrap()).unwrap();
        enc.finish().unwrap();
    }

    let ref_v3 = dir.path().join("ref_v3.rkdb");
    run_count_ok(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        gz.to_str().unwrap(),
        "-o",
        ref_v3.to_str().unwrap(),
        "--format-version",
        "3",
        "-t",
        "4",
    ]);
    for mem in ["6MiB", "32MiB", "4GiB"] {
        let ext = dir.path().join(format!("ext_gz_{mem}.rkdb"));
        run_count_ok(&[
            "count",
            "-k",
            "21",
            "-C",
            "-i",
            gz.to_str().unwrap(),
            "-o",
            ext.to_str().unwrap(),
            "--format-version",
            "3",
            "--engine",
            "bucket",
            "--memory",
            mem,
            "-t",
            "4",
        ]);
        assert_files_equal(&ext, &ref_v3, &format!("gz external vs countengine {mem}"));
    }

    let ref_v2 = dir.path().join("ref_v2.rkdb");
    run_count_ok(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        ref_v2.to_str().unwrap(),
        "-t",
        "4",
    ]);
    let ext_v2 = dir.path().join("ext_v2.rkdb");
    run_count_ok(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        ext_v2.to_str().unwrap(),
        "--engine",
        "bucket",
        "--memory",
        "8MiB",
        "-t",
        "4",
    ]);
    assert_files_equal(&ext_v2, &ref_v2, "external v2 vs in-memory v2");
}

#[test]
fn bucket_v3_wide_k_and_filtered_high_counts_exact() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = XorShift(0x5555_7777);
    let mut reads = Vec::new();
    // High-count core motif repeated 70,000 times to force count_width=4 blocks (>65535).
    let motif: Vec<u8> = (0..90).map(|i| b"ACGTACGT"[i % 8]).collect();
    for _ in 0..70_000 {
        reads.push(motif.clone());
    }
    for _ in 0..40_000 {
        reads.push((0..90).map(|_| rng.base()).collect());
    }
    let fq = dir.path().join("high.fq");
    write_fastq(&fq, &reads);

    for k in [21usize, 33] {
        let ref_v3 = dir.path().join(format!("ref_k{k}.rkdb"));
        run_count_ok(&[
            "count",
            "-k",
            &k.to_string(),
            "-C",
            "-i",
            fq.to_str().unwrap(),
            "-o",
            ref_v3.to_str().unwrap(),
            "--format-version",
            "3",
            "-t",
            "4",
        ]);
        let ext = dir.path().join(format!("ext_k{k}.rkdb"));
        run_count_ok(&[
            "count",
            "-k",
            &k.to_string(),
            "-C",
            "-i",
            fq.to_str().unwrap(),
            "-o",
            ext.to_str().unwrap(),
            "--format-version",
            "3",
            "--engine",
            "bucket",
            "--memory",
            "8MiB",
            "-t",
            "4",
        ]);
        assert_files_equal(&ext, &ref_v3, &format!("high-count/wide-k k={k}"));

        let ref_f = dir.path().join(format!("ref_f_k{k}.rkdb"));
        run_count_ok(&[
            "count",
            "-k",
            &k.to_string(),
            "-C",
            "-L",
            "2",
            "-U",
            "10",
            "-i",
            fq.to_str().unwrap(),
            "-o",
            ref_f.to_str().unwrap(),
            "--format-version",
            "3",
            "-t",
            "4",
        ]);
        let ext_f = dir.path().join(format!("ext_f_k{k}.rkdb"));
        run_count_ok(&[
            "count",
            "-k",
            &k.to_string(),
            "-C",
            "-L",
            "2",
            "-U",
            "10",
            "-i",
            fq.to_str().unwrap(),
            "-o",
            ext_f.to_str().unwrap(),
            "--format-version",
            "3",
            "--engine",
            "bucket",
            "--memory",
            "8MiB",
            "-t",
            "4",
        ]);
        assert_files_equal(&ext_f, &ref_f, &format!("filtered high-count k={k}"));
    }
}

#[test]
fn bucket_v3_multi_file_permutation_and_tiny_budgets_identical() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = XorShift(0x9999_1111);
    let mut paths = Vec::new();
    for part in 0..3 {
        let mut reads: Vec<Vec<u8>> = Vec::with_capacity(25_000);
        for _ in 0..25_000 {
            reads.push((0..48).map(|_| rng.base()).collect());
        }
        let p = dir.path().join(format!("part{part}.fa"));
        let mut s = String::new();
        for (i, r) in reads.iter().enumerate() {
            s.push_str(&format!(">p{part}_{i}\n{}\n", String::from_utf8_lossy(r)));
        }
        std::fs::write(&p, s).unwrap();
        paths.push(p);
    }

    let ref_v3 = dir.path().join("ref_all.rkdb");
    run_count_ok(&[
        "count",
        "-k",
        "17",
        "-C",
        "-i",
        paths[0].to_str().unwrap(),
        "-i",
        paths[1].to_str().unwrap(),
        "-i",
        paths[2].to_str().unwrap(),
        "-o",
        ref_v3.to_str().unwrap(),
        "--format-version",
        "3",
        "-t",
        "4",
    ]);

    for (order, mem) in [([2usize, 0, 1], "4MiB"), ([1usize, 2, 0], "5MiB")] {
        let out = dir.path().join(format!("perm_{}_{mem}.rkdb", order[0]));
        run_count_ok(&[
            "count",
            "-k",
            "17",
            "-C",
            "-i",
            paths[order[0]].to_str().unwrap(),
            "-i",
            paths[order[1]].to_str().unwrap(),
            "-i",
            paths[order[2]].to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "--format-version",
            "3",
            "--engine",
            "bucket",
            "--memory",
            mem,
            "-t",
            "3",
        ]);
        assert_files_equal(&out, &ref_v3, &format!("permutation {order:?} {mem}"));
    }
}
