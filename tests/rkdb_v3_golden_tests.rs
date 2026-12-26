//! Frozen `.rkdb` v3 byte-identity golden (plan §6.4 "v3 自有 golden 锁定").
//!
//! Locks the canonical Phase 20d v3 encoding (header, 512-key blocks, block `count_width`,
//! 48B bucket directory with `u128` LE `first_key`, `u32` relative block offsets, and `RKMT`
//! Meta TLV including `TAG_INPUT_DIGESTS` and `TAG_BUILD_PARAMS`) to a committed binary
//! fixture, its hex dump, and its SHA-256 manifest entry.
//!
//! To regenerate ONLY on an intentional format change that bumps `format_version`:
//! `UPDATE_V3_GOLDEN=1 cargo test --test rkdb_v3_golden_tests`

use std::fs;
use std::path::PathBuf;

use rustkmer::database::format_v3::{
    write_v3_sorted_to_file_with_policy, V3FileReader, V3InputDigest, V3Metadata,
};
use rustkmer::io::atomic::OverwritePolicy;
use sha2::{Digest, Sha256};

const GOLDEN_K: u16 = 25;
const GOLDEN_CANONICAL: bool = true;

fn repo_file(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn golden_pairs() -> Vec<(u128, u64)> {
    // key layout: top 14 bits are prefix/bucket id (prefix_bits = min(14, 2*25) = 14),
    // lower 36 bits hold the in-bucket sequence number -> strictly ascending, unique keys
    // grouped into exactly 3 non-empty buckets: bid 10 (550 keys = 512 + 38 -> 2 blocks),
    // bid 5000 (25 keys), bid 16383 (25 keys).
    let mut pairs = Vec::new();
    for idx in 0..550u128 {
        let key = (10u128 << 36) | idx;
        let cnt: u64 = if idx < 512 {
            (idx % 250) as u64 + 1 // 1..=250 -> block 0 has count_width = 1
        } else {
            1_000 + (idx % 50) as u64 // ~1000 -> block 1 has count_width = 2
        };
        pairs.push((key, cnt));
    }
    for idx in 0..25u128 {
        let key = (5_000u128 << 36) | idx;
        pairs.push((key, 70_000 + idx as u64)); // count_width = 4 (u32)
    }
    for idx in 0..25u128 {
        let key = (16_383u128 << 36) | idx;
        pairs.push((key, 5_000_000_000u64 + idx as u64)); // count_width = 8 (u64)
    }
    pairs.sort_by_key(|p| p.0);
    pairs
}

fn golden_metadata() -> V3Metadata {
    let mut meta = V3Metadata::new(GOLDEN_K, GOLDEN_CANONICAL).unwrap();
    // Fixed strings independent of Cargo.toml version and build environment so format bytes
    // stay frozen across version bumps and CI commit SHAs.
    meta.rustkmer_version = "v3-golden".to_string();
    meta.git_commit = "phase20d-golden".to_string();
    meta.producer = "count".to_string();
    meta.min_count = Some(1);
    meta.max_count = Some(5_000_000_025);
    meta.input_digests = vec![
        V3InputDigest {
            size: 5_678,
            sha256: [0x22; 32],
        },
        V3InputDigest {
            size: 1_234,
            sha256: [0x11; 32],
        },
    ];
    meta
}

fn build_golden_bytes(dir: &std::path::Path) -> Vec<u8> {
    let p = dir.join("gen.rkdb");
    let pairs = golden_pairs();
    write_v3_sorted_to_file_with_policy(
        &p,
        GOLDEN_K,
        GOLDEN_CANONICAL,
        golden_metadata(),
        pairs,
        OverwritePolicy::AllowOverwrite,
    )
    .expect("write golden v3");
    fs::read(p).unwrap()
}

fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{:02x}", b);
    }
    s
}

#[test]
fn v3_reference_golden_matches_committed_bytes_hex_and_sha256() {
    let bin_path = repo_file("tests/fixtures/golden_v3_reference.rkdb");
    let hex_path = repo_file("tests/fixtures/golden_v3_reference.hex");
    let sha_path = repo_file("tests/fixtures/golden_v3_reference.sha256");

    let tmp = tempfile::tempdir().unwrap();
    let generated = build_golden_bytes(tmp.path());
    let generated_hex = hex_lower(&generated);
    let generated_sha = format!("{:x}\n", Sha256::digest(&generated));

    if std::env::var_os("UPDATE_V3_GOLDEN").is_some() {
        fs::write(&bin_path, &generated).unwrap();
        fs::write(&hex_path, format!("{generated_hex}\n")).unwrap();
        fs::write(&sha_path, &generated_sha).unwrap();
    }

    let committed_bin = fs::read(&bin_path).expect("committed golden_v3_reference.rkdb must exist");
    assert_eq!(
        committed_bin.len(),
        generated.len(),
        "v3 reference golden byte length changed! If unintentional, revert encoder change; v3 layout may only change with a format_version bump."
    );
    assert_eq!(
        committed_bin, generated,
        "v3 reference golden bytes changed (encoder must stay byte-identical for a fixed format_version)"
    );
    assert_eq!(
        fs::read_to_string(&hex_path).unwrap(),
        format!("{generated_hex}\n"),
        "golden hex fixture mismatch"
    );
    assert_eq!(
        fs::read_to_string(&sha_path).unwrap(),
        generated_sha,
        "golden sha256 manifest mismatch"
    );

    // Cross-check committed golden decodes cleanly and every key/count is exact.
    let reader = V3FileReader::open(&bin_path).expect("committed golden opens via V3FileReader");
    let h = reader.header();
    assert_eq!(h.kmer_size, GOLDEN_K);
    assert!(h.is_canonical());
    assert!(h.is_sorted());
    assert_eq!(h.total_distinct as usize, golden_pairs().len());
    assert_eq!(reader.buckets().len(), 3, "golden has 3 non-empty buckets");
    let mut widths = std::collections::HashSet::new();
    for &w in &reader.all_block_count_widths() {
        widths.insert(w);
    }
    assert_eq!(
        widths,
        [1u8, 2, 4, 8].into_iter().collect(),
        "golden exercises all four block count_widths {{1,2,4,8}}"
    );

    let pairs = golden_pairs();
    for &(k, c) in &pairs {
        assert_eq!(reader.probe(k).unwrap(), Some(c));
    }
    let collected = reader.collect_sorted_pairs().unwrap();
    assert_eq!(collected, pairs);
    // Probe two missing keys on either side of real entries.
    assert_eq!(reader.probe(0).unwrap(), None);
    assert_eq!(reader.probe((16_383u128 << 36) - 1).unwrap(), None);

    // Append one trailing byte -> strict file_size/structure check rejects on open.
    let mut with_junk = committed_bin.clone();
    with_junk.push(0);
    let junk_path = tmp.path().join("junk.rkdb");
    fs::write(&junk_path, &with_junk).unwrap();
    assert!(V3FileReader::open(&junk_path).is_err());
}
