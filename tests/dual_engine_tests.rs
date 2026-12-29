//! Dual counting backend parity: `--engine countengine` (default) vs
//! `--engine compact`. Both must produce identical k-mer counts and identical
//! binary database bytes on the same input, and the default (no --engine) must
//! be byte-identical to explicit `--engine countengine`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rustkmer::kmer::encoding::RollingKmerEncoder;

fn mixed_sequence(len: usize, seed: u64) -> Vec<u8> {
    const BASES: [u8; 4] = *b"ACGT";
    let mut state = seed;
    (0..len)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            BASES[((state >> 33) & 3) as usize]
        })
        .collect()
}

fn write_fastq(path: &Path, sequences: &[Vec<u8>]) {
    let mut body = String::new();
    for (idx, sequence) in sequences.iter().enumerate() {
        let sequence = std::str::from_utf8(sequence).expect("fixture is ASCII");
        body.push_str(&format!("@read{idx}\n"));
        body.push_str(sequence);
        body.push_str("\n+\n");
        body.push_str(&"I".repeat(sequence.len()));
        body.push('\n');
    }
    fs::write(path, body).expect("write FASTQ fixture");
}

fn run_count(input: &Path, out: &Path, k: usize, engine: Option<&str>) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rustkmer"));
    cmd.args([
        "count",
        "--format-version",
        "2",
        "-k",
        &k.to_string(),
        "-C",
        "--threads",
        "2",
        "--size",
        "4096",
        "--format",
        "binary",
        "-i",
        input.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    if let Some(engine) = engine {
        cmd.args(["--engine", engine]);
    }
    let output = cmd.output().expect("run rustkmer");
    assert!(
        output.status.success(),
        "rustkmer failed (engine={:?}): {}",
        engine,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn read_text_map(path: &Path) -> BTreeMap<String, u32> {
    fs::read_to_string(path)
        .expect("read text output")
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut parts = line.split('\t');
            let kmer = parts.next().expect("kmer column").to_string();
            let count: u32 = parts.next().expect("count column").parse().expect("u32");
            (kmer, count)
        })
        .collect()
}

#[test]
fn dual_engine_counts_match_reference_and_each_other() {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("reads.fq");
    let sequences = vec![
        mixed_sequence(200, 0x1111),
        mixed_sequence(120, 0x2222),
        b"ACGTACGTACGTACGTACGTACGTACGTACGTACGT".to_vec(),
        b"ACGTACGTACGTNACGTACGTACGTACGTACGTA".to_vec(),
        mixed_sequence(60, 0x3333)
            .iter()
            .map(u8::to_ascii_lowercase)
            .collect(),
        b"ACG".to_vec(),
    ];
    write_fastq(&input, &sequences);

    for k in [10usize, 21, 33] {
        // Reference per-key counts.
        let mut reference: BTreeMap<String, u32> = BTreeMap::new();
        for seq in &sequences {
            if seq.len() < k {
                continue;
            }
            let mut encoder = RollingKmerEncoder::new(k).unwrap();
            for &byte in seq {
                if let Some(code) = encoder.push(byte, true) {
                    let decoded = rustkmer::kmer::encoding::decode_kmer_u128(code, k);
                    *reference.entry(decoded).or_insert(0) += 1;
                }
            }
        }

        // Text outputs: both engines must equal the reference map.
        let mut text_maps = Vec::new();
        for (label, engine) in [("ce", Some("countengine")), ("cp", Some("compact"))] {
            let out = dir.path().join(format!("k{}_{}.txt", k, label));
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_rustkmer"));
            cmd.args([
                "count",
                "--format-version",
                "2",
                "-k",
                &k.to_string(),
                "-C",
                "--threads",
                "2",
                "--size",
                "4096",
                "--format",
                "text",
                "-i",
                input.to_str().unwrap(),
                "-o",
                out.to_str().unwrap(),
                "--engine",
                engine.unwrap(),
            ]);
            let output = cmd.output().expect("run rustkmer text");
            assert!(
                output.status.success(),
                "text count failed (k={}, engine={}): {}",
                k,
                engine.unwrap(),
                String::from_utf8_lossy(&output.stderr)
            );
            text_maps.push(read_text_map(&out));
        }
        assert_eq!(
            text_maps[0], reference,
            "countengine text counts must match reference (k={})",
            k
        );
        assert_eq!(
            text_maps[1], reference,
            "compact text counts must match reference (k={})",
            k
        );

        // Binary outputs: both engines byte-identical; default == explicit countengine.
        let ce = dir.path().join(format!("k{}_ce.rkdb", k));
        let cp = dir.path().join(format!("k{}_cp.rkdb", k));
        let default_out = dir.path().join(format!("k{}_default.rkdb", k));
        run_count(&input, &ce, k, Some("countengine"));
        run_count(&input, &cp, k, Some("compact"));
        run_count(&input, &default_out, k, None);
        assert_eq!(
            fs::read(&ce).unwrap(),
            fs::read(&cp).unwrap(),
            "countengine and compact binary outputs must be byte-identical (k={})",
            k
        );
        assert_eq!(
            fs::read(&ce).unwrap(),
            fs::read(&default_out).unwrap(),
            "default (no --engine) must equal explicit countengine (k={})",
            k
        );
    }
}

#[test]
fn compact_uses_compact_core_for_small_k() {
    // For k=10 the compact floor (lsize >= 2k - 32) is trivially met, so the
    // compact backend must route to the compact table and still agree with the
    // CountEngine on a non-trivial read set.
    let dir = tempfile::tempdir().expect("tempdir");
    let input: PathBuf = dir.path().join("small.fq");
    let sequences: Vec<Vec<u8>> = (0..8)
        .map(|i| mixed_sequence(500, 0xAAAA_0000 + i))
        .collect();
    write_fastq(&input, &sequences);

    let ce = dir.path().join("ce.rkdb");
    let cp = dir.path().join("cp.rkdb");
    run_count(&input, &ce, 10, Some("countengine"));
    run_count(&input, &cp, 10, Some("compact"));
    assert_eq!(fs::read(&ce).unwrap(), fs::read(&cp).unwrap());
}
