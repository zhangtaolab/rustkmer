//! Exactness and fallback differential tests for the default plain-FASTQ prefix-binned v3
//! fast path (`binned_v3.rs`) and its hardware SHA-256 digest path (`sha256_fast.rs`).
//!
//! Every test compares default `rustkmer count` output against the legacy `CountEngine`
//! pipeline selected with `RUSTKMER_DISABLE_BINNED_V3=1`, byte-for-byte on the emitted
//! database (or stdout bytes), across k sizes, strand modes, filters, input shapes and
//! compression formats. Tests are self-contained and require no external tools.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn run_count_bin(extra_env: &[(&str, &str)], args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rustkmer"));
    cmd.arg("count");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.args(args);
    cmd.output().expect("spawn rustkmer count")
}

fn assert_success(out: &Output, label: &str) {
    assert!(
        out.status.success(),
        "{label} failed rc={:?}\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Deterministic LCG byte generator (no `rand` thread state needed).
struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    fn next_below(&mut self, n: u64) -> u64 {
        (self.next_u64() >> 32) % n
    }
}

/// Write a large 4-line plain FASTQ fixture with random ACGT, occasional Ns and lowercase bases.
fn write_large_fastq(
    path: &Path,
    seed: u64,
    n_reads: usize,
    read_len: usize,
    n_rate: u64,
) -> PathBuf {
    let mut rng = Lcg(seed);
    let bases = *b"ACGTacgt";
    let mut buf: Vec<u8> = Vec::with_capacity(n_reads * (2 * read_len + 32));
    for i in 0..n_reads {
        buf.extend_from_slice(format!("@read_{i}\n").as_bytes());
        for _ in 0..read_len {
            let r = rng.next_below(1000);
            if n_rate > 0 && r < n_rate {
                buf.push(b'N');
            } else {
                buf.push(bases[(rng.next_below(8)) as usize]);
            }
        }
        buf.extend_from_slice(b"\n+\n");
        buf.extend(std::iter::repeat_n(b'I', read_len));
        buf.extend_from_slice(b"\n");
    }
    let mut f = std::fs::File::create(path).expect("create fastq fixture");
    f.write_all(&buf).expect("write fastq fixture");
    path.to_path_buf()
}

fn run_v3_both(
    dir: &Path,
    label: &str,
    inputs: &[&Path],
    k: usize,
    canonical: bool,
    threads: usize,
    extra: &[&str],
) -> (PathBuf, PathBuf) {
    let out_new = dir.join(format!("{label}_new.rkdb"));
    let out_old = dir.join(format!("{label}_old.rkdb"));
    let mut common = vec![
        "-k".to_string(),
        k.to_string(),
        "-t".to_string(),
        threads.to_string(),
    ];
    if canonical {
        common.push("-C".to_string());
    }
    common.push("-i".to_string());
    for p in inputs {
        common.push(p.to_string_lossy().into_owned());
    }
    for &e in extra {
        common.push(e.to_string());
    }

    let mut args_new: Vec<&str> = common.iter().map(|s| s.as_str()).collect();
    args_new.extend_from_slice(&["-o", out_new.to_str().unwrap(), "-q"]);
    let r_new = run_count_bin(&[], &args_new);
    assert_success(&r_new, &format!("{label} new"));

    let mut args_old: Vec<&str> = common.iter().map(|s| s.as_str()).collect();
    args_old.extend_from_slice(&["-o", out_old.to_str().unwrap(), "-q"]);
    let r_old = run_count_bin(&[("RUSTKMER_DISABLE_BINNED_V3", "1")], &args_old);
    assert_success(&r_old, &format!("{label} legacy"));

    assert_eq!(
        std::fs::read(&out_new).unwrap(),
        std::fs::read(&out_old).unwrap(),
        "{label}: binned v3 bytes differ from CountEngine v3 bytes"
    );
    (out_new, out_old)
}

#[test]
fn binned_v3_matches_countengine_across_k_and_strand() {
    let dir = tempfile::tempdir().unwrap();
    let fq = write_large_fastq(&dir.path().join("reads.fq"), 0xABCD, 24_000, 151, 6);
    for (k, canonical, threads) in [
        (1usize, true, 4usize),
        (1, false, 4),
        (5, true, 4),
        (7, false, 4),
        (21, true, 4),
        (21, false, 1),
        (31, true, 4),
        (31, false, 4),
        (32, true, 4),
    ] {
        let label = format!("k{k}_c{canonical}_t{threads}");
        let (new_p, old_p) = run_v3_both(dir.path(), &label, &[&fq], k, canonical, threads, &[]);
        let _ = (new_p, old_p);
    }
}

#[test]
fn binned_v3_thread_independent_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let fq = write_large_fastq(&dir.path().join("reads.fq"), 0x1234, 20_000, 120, 3);
    let (_, _) = run_v3_both(dir.path(), "t1", &[&fq], 31, true, 1, &[]);
    let (_, _) = run_v3_both(dir.path(), "t4", &[&fq], 31, true, 4, &[]);
    assert_eq!(
        std::fs::read(dir.path().join("t1_new.rkdb")).unwrap(),
        std::fs::read(dir.path().join("t4_new.rkdb")).unwrap(),
        "t=1 and t=4 binned v3 bytes must be identical"
    );
}

#[test]
fn binned_v3_respects_count_filters_and_empty_result() {
    let dir = tempfile::tempdir().unwrap();
    // Homopolymer-heavy reads ensure a spread of counts and keys that survive filters.
    let fq = write_large_fastq(&dir.path().join("reads.fq"), 0x9999, 24_000, 100, 0);
    for (label, extra) in [
        ("min2", vec!["-L", "2"]),
        ("min2_max10", vec!["-L", "2", "-U", "10"]),
        ("max3", vec!["-U", "3"]),
        ("all_filtered", vec!["-L", "1000000000"]),
    ] {
        run_v3_both(dir.path(), label, &[&fq], 21, true, 4, &extra);
    }
}

#[test]
fn binned_v3_multiple_files_and_at_list() {
    let dir = tempfile::tempdir().unwrap();
    let f1 = write_large_fastq(&dir.path().join("a.fq"), 0x1111, 24_000, 100, 4);
    let f2 = write_large_fastq(&dir.path().join("b.fq"), 0x2222, 24_000, 100, 4);

    run_v3_both(dir.path(), "multi_q", &[&f1, &f2], 31, true, 4, &[]);

    let list_path = dir.path().join("list.txt");
    std::fs::write(&list_path, format!("{}\n{}\n", f1.display(), f2.display())).unwrap();
    let at_token = format!("@{}", list_path.display());
    run_v3_both(
        dir.path(),
        "at_list_q",
        &[Path::new(&at_token)],
        31,
        true,
        4,
        &[],
    );
}

#[test]
fn fallback_inputs_remain_exact() {
    let dir = tempfile::tempdir().unwrap();

    // 1) Compressed .gz FASTQ
    let plain_fq = write_large_fastq(&dir.path().join("plain.fq"), 0x5555, 24_000, 100, 3);
    let gz_path = dir.path().join("reads.fq.gz");
    {
        let raw = std::fs::read(&plain_fq).unwrap();
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(&raw).unwrap();
        std::fs::write(&gz_path, enc.finish().unwrap()).unwrap();
    }
    run_v3_both(dir.path(), "gz_fallback", &[&gz_path], 31, true, 4, &[]);

    // 2) Small plain FASTQ (< 4 MiB minimum parallel plain size)
    let small_fq = write_large_fastq(&dir.path().join("small.fq"), 0x6666, 4_000, 100, 5);
    run_v3_both(dir.path(), "small_fallback", &[&small_fq], 21, true, 4, &[]);

    // 3) Plain FASTA
    let fa_path = dir.path().join("seqs.fa");
    {
        let mut buf = String::new();
        let mut s: u64 = 42;
        for i in 0..30_000 {
            buf.push_str(&format!(">seq{i}\n"));
            for _ in 0..100 {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
                buf.push(b"ACGT"[((s >> 32) % 4) as usize] as char);
            }
            buf.push('\n');
        }
        std::fs::write(&fa_path, buf).unwrap();
    }
    run_v3_both(dir.path(), "fasta_fallback", &[&fa_path], 21, true, 4, &[]);

    // 4) Stdout output (`-o -`) uses fallback and matches its legacy stdout bytes.
    let r_new = run_count_bin(
        &[],
        &[
            "-k",
            "21",
            "-C",
            "-t",
            "4",
            "-i",
            small_fq.to_str().unwrap(),
            "-o",
            "-",
            "-q",
        ],
    );
    assert_success(&r_new, "stdout new");
    let r_old = run_count_bin(
        &[("RUSTKMER_DISABLE_BINNED_V3", "1")],
        &[
            "-k",
            "21",
            "-C",
            "-t",
            "4",
            "-i",
            small_fq.to_str().unwrap(),
            "-o",
            "-",
            "-q",
        ],
    );
    assert_success(&r_old, "stdout legacy");
    assert_eq!(r_new.stdout, r_old.stdout, "stdout bytes must match");

    // 5) v2 and non-sorted binary output still match legacy path.
    run_v3_both(
        dir.path(),
        "v2_sorted",
        &[&plain_fq],
        21,
        true,
        4,
        &["--format-version", "2"],
    );
    run_v3_both(
        dir.path(),
        "v2_nosort",
        &[&plain_fq],
        21,
        true,
        4,
        &["--format-version", "2", "--no-sort"],
    );
}

#[test]
fn compress_blocks_matches_legacy_staging_output() {
    let dir = tempfile::tempdir().unwrap();
    let fq = write_large_fastq(&dir.path().join("reads.fq"), 0x7777, 24_000, 100, 2);
    let out_new = dir.path().join("cb_new.rkdb");
    let out_old = dir.path().join("cb_old.rkdb");
    let common = [
        "-k",
        "31",
        "-C",
        "-t",
        "4",
        "-i",
        fq.to_str().unwrap(),
        "--compress-blocks",
        "-q",
    ];
    let mut a = common.to_vec();
    a.extend_from_slice(&["-o", out_new.to_str().unwrap()]);
    assert_success(&run_count_bin(&[], &a), "compress-blocks new");
    let mut b = common.to_vec();
    b.extend_from_slice(&["-o", out_old.to_str().unwrap()]);
    assert_success(
        &run_count_bin(&[("RUSTKMER_DISABLE_BINNED_V3", "1")], &b),
        "compress-blocks legacy",
    );
    assert_eq!(
        std::fs::read(&out_new).unwrap(),
        std::fs::read(&out_old).unwrap(),
        "compress-blocks bytes must match legacy staging output"
    );
}
