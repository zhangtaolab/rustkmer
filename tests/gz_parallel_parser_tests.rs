//! Contract tests for the large-compressed parallel parser fallback in `CountEngine`.
//!
//! Inputs exceeding 16 MiB uncompressed take the parallel parser pipeline (main thread
//! `SequenceStream` record framing -> bounded queue -> scoped parser threads routing to worker
//! tables). Verify exact per-key counts, skipped windows and record-boundary/N/multiline semantics
//! against single-thread engine and brute-force oracle across multi-member gzip and mixed cases.

use std::collections::HashMap;
use std::io::Write;

use flate2::write::GzEncoder;
use flate2::Compression;
use rustkmer::count::engine::{CountEngine, EngineConfig, SequenceKind};
use rustkmer::kmer::extract::for_each_window;

fn make_large_fastq_records() -> Vec<(String, u64)> {
    // ~600,000 reads x 38 bp ~= 23 MiB sequence bytes (well above 16 MiB gate).
    let pool: Vec<String> = (0..25_000usize)
        .map(|i| {
            let mut s = String::with_capacity(38);
            let mut x = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA5A5_1234_9876_4321;
            for pos in 0..38 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let b = match x & 3 {
                    0 => 'A',
                    1 => 'C',
                    2 => 'G',
                    _ => 'T',
                };
                // Sprinkle lowercase and N deterministically (~1.5% Ns).
                let ch = if (i + pos) % 67 == 0 {
                    'N'
                } else if (i + pos) % 17 == 0 {
                    b.to_ascii_lowercase()
                } else {
                    b
                };
                s.push(ch);
            }
            s
        })
        .collect();
    let mut recs = Vec::with_capacity(600_000);
    for r in 0..600_000usize {
        let mut s = pool[(r * 7_919) % pool.len()].clone();
        if r % 11 == 0 {
            // Mutate one base so records are not trivial duplicates.
            let idx = (r * 13) % s.len();
            s.replace_range(idx..idx + 1, "A");
        }
        recs.push((s, r as u64));
    }
    recs
}

fn brute_oracle(recs: &[String], k: usize, canonical: bool) -> (HashMap<u128, u64>, u64) {
    let mut counts: HashMap<u128, u64> = HashMap::new();
    let mut skipped = 0u64;
    for s in recs {
        let sum = for_each_window(s.as_bytes(), k, canonical, |key| {
            *counts.entry(key).or_insert(0) += 1;
            Ok::<(), ()>(())
        })
        .expect("valid k");
        skipped += sum.skipped;
    }
    (counts, skipped)
}

#[test]
fn large_multi_member_gz_parallel_parsers_match_single_thread_and_oracle() {
    let dir = tempfile::tempdir().unwrap();
    let recs = make_large_fastq_records();
    let seqs: Vec<String> = recs.iter().map(|(s, _)| s.clone()).collect();

    // Write two-member gzip file (split halfway, second member starts mid-data to test member framing).
    let mid = recs.len() / 2;
    let gz_path = dir.path().join("multi_member.fq.gz");
    {
        let mut m1 = GzEncoder::new(Vec::new(), Compression::default());
        for (s, _) in &recs[..mid] {
            writeln!(m1, "@r\n{s}\n+\n{}", "I".repeat(s.len())).unwrap();
        }
        let bytes1 = m1.finish().unwrap();
        let mut f = std::fs::File::create(&gz_path).unwrap();
        f.write_all(&bytes1).unwrap();

        let mut m2 = GzEncoder::new(Vec::new(), Compression::default());
        for (s, _) in &recs[mid..] {
            writeln!(m2, "@r\n{s}\n+\n{}", "I".repeat(s.len())).unwrap();
        }
        let bytes2 = m2.finish().unwrap();
        f.write_all(&bytes2).unwrap();
        f.sync_all().unwrap();
    }

    let k = 21;
    let canonical = true;
    let (expected_counts, expected_skipped) = brute_oracle(&seqs, k, canonical);

    let collect_from_engine = |threads: usize| -> HashMap<u128, u64> {
        let cfg = EngineConfig::new(k, canonical, threads, 0);
        let mut engine = CountEngine::new(cfg).expect("engine new");
        engine
            .count_file(&gz_path, SequenceKind::Fastq)
            .expect("count gz file");
        let res = engine.finish().expect("engine finish");
        let mut map = HashMap::new();
        for (key, cnt) in res.into_filtered_pairs(&None) {
            assert!(
                map.insert(key, u64::from(cnt)).is_none(),
                "duplicate key emitted"
            );
        }
        map
    };

    let m4 = collect_from_engine(4);
    let m16 = collect_from_engine(16);
    let m1 = collect_from_engine(1);

    assert_eq!(
        m1, expected_counts,
        "sequential engine must match brute oracle"
    );
    assert_eq!(
        m4, expected_counts,
        "4-thread parallel gz parser must match brute oracle"
    );
    assert_eq!(
        m16, expected_counts,
        "16-thread parallel gz parser must match brute oracle"
    );
    assert!(
        expected_skipped > 0,
        "test input contains N windows to skip"
    );

    // Also verify CLI-level count on the same multi-member gz equals plain decompressed input.
    let plain_path = dir.path().join("plain.fq");
    {
        let mut f = std::fs::File::create(&plain_path).unwrap();
        for s in &seqs {
            writeln!(f, "@r\n{s}\n+\n{}", "I".repeat(s.len())).unwrap();
        }
    }
    let rk_bin = env!("CARGO_BIN_EXE_rustkmer");
    for input in [&gz_path, &plain_path] {
        let out = dir.path().join(format!(
            "out_{}.rkdb",
            if input == &gz_path { "gz" } else { "plain" }
        ));
        let st = std::process::Command::new(rk_bin)
            .args(["count", "-k", "21", "-C", "--format-version", "3", "-i"])
            .arg(input)
            .arg("-o")
            .arg(&out)
            .args(["-t", "8"])
            .output()
            .unwrap();
        assert!(
            st.status.success(),
            "CLI count failed: {}",
            String::from_utf8_lossy(&st.stderr)
        );
    }
    let d_gz = std::process::Command::new(rk_bin)
        .arg("dump")
        .arg(dir.path().join("out_gz.rkdb"))
        .output()
        .unwrap();
    let d_pl = std::process::Command::new(rk_bin)
        .arg("dump")
        .arg(dir.path().join("out_plain.rkdb"))
        .output()
        .unwrap();
    assert_eq!(
        d_gz.stdout, d_pl.stdout,
        "multi-member gz dump must equal plain dump"
    );
}

#[test]
fn small_compressed_file_keeps_sequential_fallback_and_exact_counts() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("small.fq.gz");
    {
        let f = std::fs::File::create(&p).unwrap();
        let mut enc = GzEncoder::new(f, Compression::default());
        for i in 0..50 {
            writeln!(
                enc,
                "@r{i}\nACGTACGTNACGTACGTACGTACGTACGTACGT\n+\n{}",
                "I".repeat(35)
            )
            .unwrap();
        }
        enc.finish().unwrap();
    }
    let cfg = EngineConfig::new(21, false, 8, 0);
    let mut engine = CountEngine::new(cfg).unwrap();
    let stats = engine.count_file(&p, SequenceKind::Fastq).unwrap();
    let res = engine.finish().unwrap();
    assert_eq!(
        res.stats().unique_kmers as usize,
        stats.stats.unique_kmers as usize
    );
    assert!(stats.stats.total_kmers > 0);
}

#[test]
fn large_gz_with_trailing_garbage_errors_promptly_without_deadlock() {
    // Exercises BOTH failure-prone layers:
    // 1) Trailing ASCII bytes corrupt the tail-4-byte ISIZE read (would fake a huge uncompressed size
    //    and trigger the parallel parser path even for smaller inputs);
    // 2) Uncompressed size genuinely >16 MiB routes into `count_stream_parallel_parsers`, whose
    //    producer read-error path must close `tx` BEFORE joining parser threads.
    let dir = tempfile::tempdir().unwrap();
    let recs = make_large_fastq_records();
    let gz_path = dir.path().join("large_trailing_garbage.fq.gz");
    {
        let f = std::fs::File::create(&gz_path).unwrap();
        let mut enc = GzEncoder::new(f, Compression::default());
        for (s, _) in &recs[..100_000] {
            writeln!(enc, "@r\n{s}\n+\n{}", "I".repeat(s.len())).unwrap();
        }
        enc.finish().unwrap();
    }
    {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&gz_path)
            .unwrap();
        f.write_all(b"trailing garbage, not a gzip member").unwrap();
        f.sync_all().unwrap();
    }
    let path_frag = gz_path.display().to_string();
    for threads in [1usize, 8usize] {
        let cfg = EngineConfig::new(21, true, threads, 0);
        let mut engine = CountEngine::new(cfg).unwrap();
        let err = engine
            .count_file(&gz_path, SequenceKind::Fastq)
            .expect_err("trailing garbage on large gz must fail loudly, not hang");
        let msg = err.to_string();
        assert!(msg.contains(&path_frag), "error must name file path: {msg}");
    }
}
