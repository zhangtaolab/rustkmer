//! Phase 21c convergence tests: default `merge` runs on the unified `Op::Sum`
//! streaming executor with byte-identical v2 output to pre-Phase-21 reference sums,
//! while retaining explicit compatibility contracts.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use rustkmer::database::format::RKDatabase;
use rustkmer::database::format_v3::{write_v3_sorted_to_file, V3Metadata};
use rustkmer::database::pairs_io::read_db_pairs_u64;
use rustkmer::database::text_reader::{detect_database_file_kind, DatabaseFileKind};
use rustkmer::database::MergeConfig;
use tempfile::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("launch rustkmer")
}

fn s(p: &Path) -> &str {
    p.to_str().expect("utf-8 temp path")
}

fn write_v2(path: &Path, k: u8, canonical: bool, pairs: &[(u128, u32)]) {
    RKDatabase::from_kmer_pairs(pairs.to_vec(), k, canonical, true)
        .unwrap()
        .to_file_path(path)
        .unwrap();
}

fn write_v3(path: &Path, k: u16, canonical: bool, pairs: &[(u128, u64)]) {
    let meta = V3Metadata::new(k, canonical).unwrap();
    let mut sorted = pairs.to_vec();
    sorted.sort_by_key(|p| p.0);
    write_v3_sorted_to_file(path, k, canonical, meta, sorted).unwrap();
}

fn ref_sorted_u64(pairs_lists: &[Vec<(u128, u32)>]) -> Vec<(u128, u64)> {
    let mut m: BTreeMap<u128, u64> = BTreeMap::new();
    for list in pairs_lists {
        for &(k, c) in list {
            if c >= 1 {
                *m.entry(k).or_insert(0) += u64::from(c);
            }
        }
    }
    m.into_iter().collect()
}

#[test]
fn default_merge_v2_matches_pre_phase21_reference_bytes_and_modes() {
    let tmp = TempDir::new().unwrap();
    // Two overlapping v2 databases including homopolymer key 0.
    let a_pairs = vec![
        (0u128, 3u32),
        (0x1234, 17u32),
        (0xABCD, u32::MAX - 5),
        (0xFFFF, 7u32),
    ];
    let b_pairs = vec![
        (0u128, 4u32),
        (0x1234, 9u32),
        (0x9ABC, 12u32),
        (0xFFFE, 1u32),
    ];
    let pa = tmp.path().join("a.rkdb");
    let pb = tmp.path().join("b.rkdb");
    write_v2(&pa, 15, true, &a_pairs);
    write_v2(&pb, 15, true, &b_pairs);

    // Reference produced by the library's pre-21 merge path and canonical writer.
    let ref_cfg = MergeConfig {
        temp_dir: tmp.path().join("ref_tmp"),
        ..Default::default()
    };
    fs::create_dir_all(&ref_cfg.temp_dir).unwrap();
    let ref_db = RKDatabase::merge_databases(&[pa.clone(), pb.clone()], &ref_cfg).unwrap();
    let ref_path = tmp.path().join("ref_bytes.rkdb");
    ref_db.to_file_path(&ref_path).unwrap();
    let ref_bytes = fs::read(&ref_path).unwrap();
    let expected_pairs = ref_sorted_u64(&[a_pairs.clone(), b_pairs.clone()]);

    for extra in [
        vec![],
        vec!["--merge-mode", "auto"],
        vec!["--merge-mode", "memory"],
        vec!["--merge-mode", "streaming"],
    ] {
        let out = tmp.path().join(format!("out_{}.rkdb", extra.len()));
        let mut argv = vec![
            "merge",
            "--format-version",
            "2",
            "-i",
            s(&pa),
            s(&pb),
            "-o",
            s(&out),
            "-q",
        ];
        for e in &extra {
            argv.push(e);
        }
        let out_status = Command::new(bin()).args(&argv).output().unwrap();
        assert!(
            out_status.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out_status.stderr)
        );
        assert_eq!(
            detect_database_file_kind(&out).unwrap(),
            DatabaseFileKind::Binary,
            "explicit --format-version 2 merge must produce v2"
        );
        assert_eq!(
            fs::read(&out).unwrap(),
            ref_bytes,
            "default merge v2 bytes must match pre-Phase-21 reference bytes (variant {:?})",
            extra
        );
        assert_eq!(read_db_pairs_u64(&out).unwrap(), expected_pairs);
    }

    // merge --op sum produces identical keys and counts (use --format-version 2 to match format).
    let out_op = tmp.path().join("out_op_sum.rkdb");
    assert!(Command::new(bin())
        .args(["merge", "--op", "sum", "-i"])
        .arg(&pa)
        .arg(&pb)
        .arg("-o")
        .arg(&out_op)
        .args(["--format-version", "2", "-q"])
        .status()
        .unwrap()
        .success());
    assert_eq!(read_db_pairs_u64(&out_op).unwrap(), expected_pairs);
}

#[test]
fn default_merge_v3_u64_exact_and_deterministic_across_modes() {
    let tmp = TempDir::new().unwrap();
    // Build v2 inputs with 2.5e9 impossible in v2 -> use v3 inputs with 2.5e9 each plus a v2 input.
    let va = tmp.path().join("va.rkdb");
    let vb = tmp.path().join("vb.rkdb");
    write_v3(&va, 31, true, &[(7, 2_500_000_000), (99, 5), (0, 2)]);
    write_v3(
        &vb,
        31,
        true,
        &[(7, 2_500_000_000), (100, 5_000_000_000), (0, 3)],
    );
    let v2c = tmp.path().join("v2c.rkdb");
    write_v2(&v2c, 31, true, &[(7, 1), (101, 4)]);

    let mut expected: Vec<(u128, u64)> = vec![
        (0, 5),
        (7, 5_000_000_001),
        (99, 5),
        (100, 5_000_000_000),
        (101, 4),
    ];
    expected.sort_by_key(|p| p.0);

    let mut baseline_bytes: Option<Vec<u8>> = None;
    for (idx, mode) in ["auto", "memory", "streaming"].iter().enumerate() {
        let out = tmp.path().join(format!("m3_{idx}.rkdb"));
        let r = run(&[
            "merge",
            "-i",
            s(&va),
            s(&vb),
            s(&v2c),
            "-o",
            s(&out),
            "--format-version",
            "3",
            "--merge-mode",
            mode,
            "-q",
        ]);
        assert!(
            r.status.success(),
            "mode {mode} failed: {}",
            String::from_utf8_lossy(&r.stderr)
        );
        assert_eq!(
            detect_database_file_kind(&out).unwrap(),
            DatabaseFileKind::BinaryV3
        );
        assert_eq!(read_db_pairs_u64(&out).unwrap(), expected);
        let bytes = fs::read(&out).unwrap();
        if let Some(ref base) = baseline_bytes {
            assert_eq!(
                &bytes, base,
                "default merge v3 bytes differ across --merge-mode variants"
            );
        } else {
            baseline_bytes = Some(bytes);
        }
    }

    // Default (v3) merge handles 5e9 exactly with rc=0; explicit --format-version 2 keeps u32 overflow rc=5 atomically.
    let out_default_u64 = tmp.path().join("default_u64.rkdb");
    let r_def = run(&[
        "merge",
        "-i",
        s(&va),
        s(&vb),
        "-o",
        s(&out_default_u64),
        "-q",
    ]);
    assert_eq!(
        r_def.status.code(),
        Some(0),
        "default v3 merge must handle u64 counts without overflow: {}",
        String::from_utf8_lossy(&r_def.stderr)
    );
    let def_pairs = read_db_pairs_u64(&out_default_u64).unwrap();
    assert!(
        def_pairs
            .iter()
            .any(|&(k, c)| k == 100 && c == 5_000_000_000),
        "merged v3 pairs must contain (100, 5e9), got {:?}",
        &def_pairs[..def_pairs.len().min(10)]
    );

    let out_v2_ov = tmp.path().join("default_ov.rkdb");
    let r_ov = run(&[
        "merge",
        "--format-version",
        "2",
        "-i",
        s(&va),
        s(&vb),
        "-o",
        s(&out_v2_ov),
        "-q",
    ]);
    assert_eq!(r_ov.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&r_ov.stderr).contains("OVERFLOW"));
    assert!(!out_v2_ov.exists());

    // Exact v2 u32 max boundary merge still succeeds.
    let u1 = tmp.path().join("u1.rkdb");
    let u2 = tmp.path().join("u2.rkdb");
    write_v2(&u1, 7, true, &[(1, u32::MAX - 3)]);
    write_v2(&u2, 7, true, &[(1, 3)]);
    assert!(Command::new(bin())
        .args(["merge", "-i"])
        .arg(&u1)
        .arg(&u2)
        .arg("-o")
        .arg(tmp.path().join("u_ok.rkdb"))
        .arg("-q")
        .status()
        .unwrap()
        .success());
}

#[test]
fn default_merge_guards_errors_atomicity_and_check_compatibility() {
    let tmp = TempDir::new().unwrap();
    let can = tmp.path().join("can.rkdb");
    let can2 = tmp.path().join("can2.rkdb");
    let nc = tmp.path().join("nc.rkdb");
    write_v2(&can, 5, true, &[(1, 10), (2, 7)]);
    write_v2(&can2, 5, true, &[(1, 5), (3, 3)]);
    write_v2(&nc, 5, false, &[(1, 3), (4, 2)]);

    // Mixed canonical on default merge must be rejected with 'canonical' in stderr and no output.
    let out_mc = tmp.path().join("mc.rkdb");
    let r_mc = run(&["merge", "-i", s(&can), s(&nc), "-o", s(&out_mc), "-q"]);
    assert!(!r_mc.status.success());
    assert!(String::from_utf8_lossy(&r_mc.stderr)
        .to_ascii_lowercase()
        .contains("canonical"));
    assert!(!out_mc.exists());

    // Same guard on v3 inputs.
    let v_can = tmp.path().join("vcan.rkdb");
    let v_nc = tmp.path().join("vnc.rkdb");
    write_v3(&v_can, 5, true, &[(1, 10), (2, 7)]);
    write_v3(&v_nc, 5, false, &[(1, 3), (4, 2)]);
    let out_vmc = tmp.path().join("vmc.rkdb");
    let r_vmc = run(&["merge", "-i", s(&v_can), s(&v_nc), "-o", s(&out_vmc), "-q"]);
    assert_eq!(r_vmc.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&r_vmc.stderr)
        .to_ascii_lowercase()
        .contains("canonical"));
    assert!(!out_vmc.exists());

    // Explicit --use-prefix-cache on v2 inputs with mixed canonical still canonicalizes & sums (POS_MERGE contract).
    let out_pc = tmp.path().join("pc_mixed.rkdb");
    let r_pc = run(&[
        "merge",
        "-i",
        s(&can),
        s(&nc),
        "-o",
        s(&out_pc),
        "--use-prefix-cache",
        "--format-version",
        "2",
        "-q",
    ]);
    assert!(
        r_pc.status.success(),
        "prefix cache mixed canonical failed: {}",
        String::from_utf8_lossy(&r_pc.stderr)
    );
    assert_eq!(
        detect_database_file_kind(&out_pc).unwrap(),
        DatabaseFileKind::Binary
    );
    assert_eq!(
        read_db_pairs_u64(&out_pc).unwrap(),
        vec![(1u128, 13u64), (2u128, 7u64), (4u128, 2u64)]
    );

    // k mismatch stderr still carries recovery suggestions.
    let k9 = tmp.path().join("k9.rkdb");
    write_v3(&k9, 9, true, &[(1, 2)]);
    let r_k = run(&["merge", "-i", s(&v_can), s(&k9), "-o", s(&out_mc), "-q"]);
    assert!(!r_k.status.success());
    let err_k = String::from_utf8_lossy(&r_k.stderr);
    assert!(
        err_k.contains("has k-mer size") && err_k.contains("Recovery suggestions"),
        "stderr: {err_k}"
    );
    assert!(!out_mc.exists());

    // --check-compatibility succeeds without writing output file on both v2 and v3.
    for pair in [(&can, &can2), (&v_can, &v_can)] {
        let out_ck = tmp.path().join("check_only.rkdb");
        let r_ck = run(&[
            "merge",
            "-i",
            s(pair.0),
            s(pair.1),
            "-o",
            s(&out_ck),
            "--check-compatibility",
            "-q",
        ]);
        assert!(
            r_ck.status.success(),
            "--check-compatibility failed: {}",
            String::from_utf8_lossy(&r_ck.stderr)
        );
        assert!(
            !out_ck.exists(),
            "--check-compatibility must not write output"
        );
    }

    // --max-memory invalid string still fails loudly.
    let r_mem = run(&[
        "merge",
        "-i",
        s(&can),
        s(&can2),
        "-o",
        s(&out_mc),
        "--max-memory",
        "bogus",
        "-q",
    ]);
    assert!(!r_mem.status.success());
    assert!(String::from_utf8_lossy(&r_mem.stderr).contains("Invalid memory limit"));
    assert!(!out_mc.exists());

    // u64 overflow (u64::MAX + 1) on v3 output returns rc=5 and keeps pre-existing file unchanged.
    let umax_a = tmp.path().join("umax_a.rkdb");
    let umax_b = tmp.path().join("umax_b.rkdb");
    write_v3(&umax_a, 7, true, &[(5, u64::MAX)]);
    write_v3(&umax_b, 7, true, &[(5, 1)]);
    fs::write(&out_mc, b"UNTOUCHED").unwrap();
    let r_uov = run(&[
        "merge",
        "-i",
        s(&umax_a),
        s(&umax_b),
        "-o",
        s(&out_mc),
        "--format-version",
        "3",
        "-q",
    ]);
    assert_eq!(r_uov.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&r_uov.stderr).contains("OVERFLOW"));
    assert_eq!(fs::read(&out_mc).unwrap(), b"UNTOUCHED");
}
