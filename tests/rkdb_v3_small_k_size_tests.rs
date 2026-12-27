//! Contract tests for small-k v3 bucket granularity (`prefix_bits_for_k`) and `k=8` file size gate.
//!
//! v3 byte layout (64B fixed header, 48B bucket directory entries, 512-key blocks, block headers)
//! is unchanged; `prefix_bits` is a header field derived solely from `k` via `prefix_bits_for_k`
//! so that tiny k values do not spread a few thousand keys across 16,384 48-byte directory entries.

use rustkmer::database::format_v3::{prefix_bits_for_k, V3FileReader};
use std::path::{Path, PathBuf};
use std::process::Command;

fn rk_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rustkmer"))
}

fn write_canonical_k8_universe_fasta(path: &Path) {
    use std::io::Write;
    let f = std::fs::File::create(path).unwrap();
    let mut w = std::io::BufWriter::new(f);
    // Write all 65,536 possible 8-mers as separate FASTA records; canonical counting merges each
    // pair with its reverse complement into the 32,896 distinct canonical 8-mers.
    let bases = b"ACGT";
    let mut buf = [0u8; 8];
    for rec_id in 0u32..(1u32 << 16) {
        let mut idx = rec_id;
        for slot in buf.iter_mut().rev() {
            *slot = bases[(idx & 3) as usize];
            idx >>= 2;
        }
        writeln!(w, ">r{rec_id}\n{}", std::str::from_utf8(&buf).unwrap()).unwrap();
    }
    w.flush().unwrap();
}

#[test]
fn prefix_bits_formula_keeps_small_and_large_k_sane() {
    assert_eq!(
        prefix_bits_for_k(1).unwrap(),
        2,
        "k=1 keeps 2 prefix bits (4 intervals)"
    );
    assert_eq!(
        prefix_bits_for_k(8).unwrap(),
        8,
        "k=8 must not create 16,384 buckets for ~33K keys"
    );
    assert_eq!(
        prefix_bits_for_k(14).unwrap(),
        14,
        "k>=14 keeps frozen prefix_bits=14"
    );
    assert_eq!(
        prefix_bits_for_k(25).unwrap(),
        14,
        "golden fixture k=25 unchanged"
    );
    assert_eq!(prefix_bits_for_k(31).unwrap(), 14, "k=31 unchanged");
    assert_eq!(prefix_bits_for_k(64).unwrap(), 14, "k=64 unchanged");
    for k in 1u16..=64 {
        let p = prefix_bits_for_k(k).unwrap();
        assert!(
            u32::from(p) <= 2 * u32::from(k),
            "prefix_bits must not exceed 2*k for k={k}"
        );
        assert!(u32::from(p) <= 14, "prefix_bits never exceeds 14");
    }
}

#[test]
fn k8_v3_b_per_key_beats_jf_bound_and_matches_external_engine_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let fa = dir.path().join("k8_universe.fa");
    write_canonical_k8_universe_fasta(&fa);

    let inmem = dir.path().join("k8_inmem.rkdb");
    let ext = dir.path().join("k8_ext.rkdb");

    let r_in = Command::new(rk_bin())
        .args([
            "count",
            "-k",
            "8",
            "-C",
            "-i",
            fa.to_str().unwrap(),
            "-o",
            inmem.to_str().unwrap(),
            "--format-version",
            "3",
            "-t",
            "4",
        ])
        .output()
        .unwrap();
    assert!(
        r_in.status.success(),
        "in-memory k=8 count failed: {}",
        String::from_utf8_lossy(&r_in.stderr)
    );

    let r_ext = Command::new(rk_bin())
        .args([
            "count",
            "-k",
            "8",
            "-C",
            "-i",
            fa.to_str().unwrap(),
            "-o",
            ext.to_str().unwrap(),
            "--format-version",
            "3",
            "--engine",
            "bucket",
            "--memory",
            "16MiB",
            "-t",
            "4",
        ])
        .output()
        .unwrap();
    assert!(
        r_ext.status.success(),
        "external k=8 count failed: {}",
        String::from_utf8_lossy(&r_ext.stderr)
    );

    let in_bytes = std::fs::read(&inmem).unwrap();
    let ext_bytes = std::fs::read(&ext).unwrap();
    assert_eq!(
        in_bytes, ext_bytes,
        "k=8 in-memory and external v3 outputs must be byte-identical"
    );

    let reader = V3FileReader::open(&inmem).unwrap();
    let h = reader.header();
    assert_eq!(h.kmer_size, 8);
    assert_eq!(h.prefix_bits, 8);
    assert_eq!(
        h.total_distinct, 32_896,
        "all canonical 8-mers present exactly once as distinct keys"
    );

    let b_per_key = in_bytes.len() as f64 / h.total_distinct as f64;
    assert!(
        b_per_key <= 5.5,
        "k=8 B/key {b_per_key:.3} must be well below JF reference bound 6.015 (size={} bytes, distinct={})",
        in_bytes.len(),
        h.total_distinct
    );
}
