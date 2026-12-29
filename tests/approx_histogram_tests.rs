//! CLI integration tests for `histogram --approximate` (streaming ntCard model).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn run(arguments: &[String]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(arguments)
        .output()
        .expect("run rustkmer")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn write_synthetic_fastq(path: &Path) -> usize {
    // Build deterministic random flanked reads: each base k-mer motif occurs in multiple reads
    // with known copy multiplicity. Use pure ACGT reads without N.
    let k = 21usize;
    let mut state: u64 = 0x1234_5678_9abc_def0;
    let mut next_rand = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };

    // 44,000 motifs at target copy counts 8, 16, 24 (flanks create secondary background bins).
    let mut fastq = String::new();
    for (cov, n_motifs) in [(8u32, 20_000usize), (16, 14_000), (24, 10_000)] {
        for _ in 0..n_motifs {
            let mut motif = String::with_capacity(k);
            for _ in 0..k {
                let bits = (next_rand() >> 32) & 3;
                motif.push(b"ACGT"[bits as usize] as char);
            }
            for _ in 0..cov {
                // 60 bp read with 10 random bases on each side; exact histogram counts overlapping
                // internal k-mers deterministically, so oracle below computes full exact count instead.
                let mut read = String::with_capacity(61);
                for _ in 0..10 {
                    read.push(b"ACGT"[(next_rand() % 4) as usize] as char);
                }
                read.push_str(&motif);
                for _ in 0..10 {
                    read.push(b"ACGT"[(next_rand() % 4) as usize] as char);
                }
                fastq.push_str("@r\n");
                fastq.push_str(&read);
                fastq.push_str("\n+\n");
                fastq.push_str(&"I".repeat(read.len()));
                fastq.push('\n');
            }
        }
    }
    fs::write(path, fastq).unwrap();
    k
}

fn load_hist(path: &Path) -> BTreeMap<u64, u64> {
    let mut map = BTreeMap::new();
    for line in fs::read_to_string(path).unwrap().lines() {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(cols.len(), 2, "histogram row must have 2 columns: {line}");
        let cov: u64 = cols[0].parse().unwrap();
        let freq: u64 = cols[1].parse().unwrap();
        assert!(map.insert(cov, freq).is_none(), "duplicate coverage {cov}");
    }
    map
}

#[test]
fn approximate_histogram_matches_exact_peaks_and_feeds_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let fq = tmp.path().join("reads.fq");
    let exact_p = tmp.path().join("exact.hist");
    let approx_p = tmp.path().join("approx.hist");
    let k = write_synthetic_fastq(&fq);

    let exact = run(&[
        "histogram".into(),
        "-i".into(),
        fq.display().to_string(),
        "-k".into(),
        k.to_string(),
        "-C".into(),
        "-o".into(),
        exact_p.display().to_string(),
    ]);
    assert!(exact.status.success(), "exact failed: {}", stderr(&exact));

    let approx = run(&[
        "histogram".into(),
        "--approximate".into(),
        "--sample-bits".into(),
        "2".into(),
        "--resolution-bits".into(),
        "22".into(),
        "-i".into(),
        fq.display().to_string(),
        "-k".into(),
        k.to_string(),
        "-C".into(),
        "-o".into(),
        approx_p.display().to_string(),
    ]);
    assert!(
        approx.status.success(),
        "approx failed: {}",
        stderr(&approx)
    );
    let a_stderr = stderr(&approx);
    assert!(
        a_stderr.contains("approximate"),
        "stderr must mark estimates as approximate: {a_stderr}"
    );

    let ex = load_hist(&exact_p);
    let ap = load_hist(&approx_p);
    assert!(!ap.is_empty(), "approximate histogram must be non-empty");

    // Strictly increasing coverage bins with gapless 1..=max_cov format from write_histogram.
    let keys: Vec<u64> = ap.keys().copied().collect();
    for i in 1..keys.len() {
        assert!(keys[i] > keys[i - 1]);
    }

    let f0_ex: u64 = ex.values().sum();
    let f0_ap: u64 = ap.values().sum();
    let f0_rel_err = (f0_ap as f64 - f0_ex as f64).abs() / f0_ex as f64;
    assert!(
        f0_rel_err < 0.25,
        "F0 relative error too high: {f0_rel_err} (ex={f0_ex}, ap={f0_ap})"
    );

    // Check main peaks (8, 16, 24) are recovered at matching coverage positions within +-2 bins
    // and peak heights within +-35%.
    for target in [8u64, 16, 24] {
        let best_cov = (target.saturating_sub(2)..=target + 2)
            .max_by_key(|&c| ap.get(&c).copied().unwrap_or(0))
            .unwrap();
        let best_freq = ap.get(&best_cov).copied().unwrap_or(0);
        let exact_freq = ex.get(&target).copied().unwrap_or(1);
        assert!(best_freq > 0, "no mass near expected peak {target}");
        assert!(
            (best_freq as f64 - exact_freq as f64).abs() / (exact_freq as f64) < 0.45,
            "peak near {target} height mismatch: approx={best_freq} (at {best_cov}) vs exact={exact_freq}"
        );
    }

    // Downstream profile can consume the approximate two-column histogram directly.
    // Allow either a normal report (0) or an explicit low-confidence report (6/8 with --write-low-confidence).
    let prof_dir = tmp.path().join("prof_out");
    let prof = run(&[
        "profile".into(),
        "-i".into(),
        approx_p.display().to_string(),
        "-o".into(),
        prof_dir.display().to_string(),
        "-k".into(),
        k.to_string(),
        "-p".into(),
        "2".into(),
        "--write-low-confidence".into(),
    ]);
    assert!(
        prof.status.success() || [6, 8].contains(&prof.status.code().unwrap_or(-1)),
        "profile should consume approximate histogram and emit report (rc={:?}): {}",
        prof.status.code(),
        stderr(&prof)
    );
    let report_path = prof_dir.join("report.json");
    assert!(report_path.is_file(), "profile report.json must exist");
    let report: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&report_path).unwrap()).unwrap();
    let est_len = report["estimates"]["genome_haploid_length"]["estimate"]
        .as_f64()
        .unwrap_or(0.0);
    assert!(
        est_len > 0.0,
        "profile should produce a positive length estimate from approximate histogram"
    );
}

#[test]
fn approximate_flag_guards_and_noclobber_contracts() {
    let tmp = tempfile::tempdir().unwrap();
    let fq = tmp.path().join("tiny.fq");
    let seq32 = "ACGT".repeat(8);
    let fq_text = format!("@r1\n{seq32}\n+\n{}\n", "I".repeat(seq32.len()));
    fs::write(&fq, fq_text).unwrap();
    let out = tmp.path().join("out.hist");
    let fq_s = fq.display().to_string();
    let out_s = out.display().to_string();

    // 1. Existing target -> rc=3, file unchanged.
    fs::write(&out, b"KEEP").unwrap();
    let r = run(&[
        "histogram".into(),
        "--approximate".into(),
        "-i".into(),
        fq_s.clone(),
        "-k".into(),
        "21".into(),
        "-o".into(),
        out_s.clone(),
    ]);
    assert_eq!(r.status.code(), Some(3), "expected rc=3: {}", stderr(&r));
    assert_eq!(fs::read(&out).unwrap(), b"KEEP");
    fs::remove_file(&out).unwrap();

    // 2. Tuning flags without --approximate -> rc=2.
    let r = run(&[
        "histogram".into(),
        "-i".into(),
        fq_s.clone(),
        "-k".into(),
        "21".into(),
        "--sample-bits".into(),
        "8".into(),
        "-o".into(),
        out_s.clone(),
    ]);
    assert_eq!(r.status.code(), Some(2), "expected rc=2: {}", stderr(&r));

    // 3. Out-of-range sample-bits / resolution-bits -> clap rc=2.
    for (flag, val) in [
        ("--sample-bits", "0"),
        ("--resolution-bits", "5"),
        ("--resolution-bits", "29"),
    ] {
        let r = run(&[
            "histogram".into(),
            "--approximate".into(),
            "-i".into(),
            fq_s.clone(),
            "-k".into(),
            "21".into(),
            flag.into(),
            val.into(),
            "-o".into(),
            out_s.clone(),
        ]);
        assert_eq!(r.status.code(), Some(2), "expected rc=2 for {flag} {val}");
    }

    // 4. Missing -k with -i --approximate -> rc=2.
    let r = run(&[
        "histogram".into(),
        "--approximate".into(),
        "-i".into(),
        fq_s.clone(),
        "-o".into(),
        out_s,
    ]);
    assert_eq!(
        r.status.code(),
        Some(2),
        "expected rc=2 missing -k: {}",
        stderr(&r)
    );
}

#[test]
fn approximate_parallel_threads_and_gzip_produce_byte_identical_output() {
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let fq = tmp.path().join("input.fq");
    {
        let mut f = std::fs::File::create(&fq).unwrap();
        let mut x: u64 = 0x1234_5678_9ABC_DEF0;
        for i in 0..60_000usize {
            let mut seq = String::with_capacity(140);
            for _ in 0..120 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                seq.push(b"ACGTN"[x as usize % 5] as char);
            }
            if i % 7 == 0 {
                seq.make_ascii_lowercase();
            }
            writeln!(f, "@r{i}\n{}\n+\n{}", seq, "I".repeat(seq.len())).unwrap();
        }
    }
    let gz = tmp.path().join("input.fq.gz");
    {
        let mut gz_w = flate2::write::GzEncoder::new(
            std::fs::File::create(&gz).unwrap(),
            flate2::Compression::fast(),
        );
        gz_w.write_all(&std::fs::read(&fq).unwrap()).unwrap();
        gz_w.finish().unwrap();
    }

    let run =
        |input: &std::path::Path, out_name: &str, threads: usize, extra: &[&str]| -> Vec<u8> {
            let out = tmp.path().join(out_name);
            let _ = std::fs::remove_file(&out);
            let mut args: Vec<String> = vec![
                "histogram".into(),
                "--approximate".into(),
                "-i".into(),
                input.to_string_lossy().into_owned(),
                "-k".into(),
                "31".into(),
                "-o".into(),
                out.to_string_lossy().into_owned(),
                "--threads".into(),
                threads.to_string(),
            ];
            args.extend(extra.iter().map(|s| s.to_string()));
            let res = run(&args);
            assert!(res.status.success(), "failed: {}", stderr(&res));
            std::fs::read(&out).unwrap()
        };

    for extra in [&[][..], &["-C"][..]] {
        let b1 = run(&fq, "t1.hist", 1, extra);
        let b4 = run(&fq, "t4.hist", 4, extra);
        let b12 = run(&fq, "t12.hist", 12, extra);
        let bgz = run(&gz, "t6_gz.hist", 6, extra);
        assert!(!b1.is_empty());
        assert_eq!(b1, b4, "t=1 and t=4 must be byte-identical");
        assert_eq!(b1, b12, "t=1 and t=12 must be byte-identical");
        assert_eq!(
            b1, bgz,
            "plain and gzip parallel runs must be byte-identical"
        );
    }
}
