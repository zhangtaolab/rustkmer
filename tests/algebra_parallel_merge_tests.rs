//! Equivalence tests for parallel interval-merged large mmap inputs vs sequential reference.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustkmer::algebra::{
    evaluate_with_loader, execute_to_path, ExecConfig, Expr, NaryOp, OutputConfig,
};
use rustkmer::database::format::RKDatabase;
use rustkmer::database::format_v3::{write_v3_sorted_to_file, V3Metadata};
use rustkmer::database::pairs_io::read_db_pairs_u64;
use rustkmer::io::atomic::OverwritePolicy;
use tempfile::TempDir;

fn gen_sorted_unique(n: usize, lo_mod: u64, seed: u64) -> Vec<u128> {
    // Deterministic strided hash spacing over [0, 2^44) with perturbations (strictly ascending).
    let mut v: Vec<u128> = (0..n)
        .map(|i| {
            let base = (i as u64)
                .wrapping_mul(0x9e3779b97f4a7c15u64)
                .rotate_left((lo_mod % 61) as u32);
            // Use high-entropy spacing then sort + dedup.
            u128::from(base & ((1u64 << 46) - 1)) * 512 + u128::from((i as u64 ^ seed) & 255)
        })
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

fn write_v3(path: &Path, pairs: &[(u128, u64)], k: u16) {
    let meta = V3Metadata::new(k, true).unwrap();
    write_v3_sorted_to_file(path, k, true, meta, pairs.iter().copied()).unwrap();
}

fn write_v2(path: &Path, pairs: &[(u128, u64)], k: u8) {
    let rk = RKDatabase::from_kmer_pairs(
        pairs.iter().map(|&(key, c)| (key, c as u32)).collect(),
        k,
        true,
        true,
    )
    .unwrap();
    rk.to_file_path(path).unwrap();
}

#[test]
fn large_mmap_parallel_merge_matches_sequential_reference_v2_and_v3() {
    let dir = TempDir::new().unwrap();
    let d = dir.path();
    let k = 31u16;

    // 3 overlapping libraries of ~1.5M keys each (~4.5M total mmap records -> parallel path active).
    let n = 1_500_000usize;
    let raw1 = gen_sorted_unique(n, 3, 11);
    let raw2 = gen_sorted_unique(n, 5, 11);
    let raw3 = gen_sorted_unique(n, 7, 11);

    let make_pairs = |keys: &[u128], offset: u64| -> Vec<(u128, u64)> {
        keys.iter()
            .enumerate()
            .map(|(i, &key)| (key, ((i as u64 + offset) % 40) + 1))
            .collect()
    };
    let p1 = make_pairs(&raw1, 0);
    let p2 = make_pairs(&raw2, 3);
    let p3 = make_pairs(&raw3, 7);

    let paths: Vec<PathBuf> = vec![d.join("p1.rkdb"), d.join("p2.v2.rkdb"), d.join("p3.rkdb")];
    write_v3(&paths[0], &p1, k);
    write_v2(&paths[1], &p2, k as u8);
    write_v3(&paths[2], &p3, k);

    let total_mmap_recs = p1.len() + p2.len() + p3.len();
    assert!(
        total_mmap_recs >= 4_000_000,
        "fixture must exceed 4M mmap records so parallel path is exercised"
    );

    let store = [
        (paths[0].clone(), (k, true, p1.clone())),
        (paths[1].clone(), (k, true, p2.clone())),
        (paths[2].clone(), (k, true, p3.clone())),
    ];
    let loader_store = Arc::new(store);

    for op in [
        NaryOp::Sum,
        NaryOp::IntersectMin,
        NaryOp::Difference,
        NaryOp::UnionMin,
    ] {
        let expr = Expr::nary(op, paths.iter().map(|p| Expr::Db(p.clone())).collect());
        for fmt in [2u16, 3u16] {
            // Reference: sequential single-thread MergeStream over loader (Vec leaf sources -> sequential).
            let (ref_pairs, _) = evaluate_with_loader(&expr, |p| {
                Ok(loader_store
                    .iter()
                    .find(|(lp, _)| lp == p)
                    .map(|(_, v)| v.clone()))
            })
            .unwrap();

            let out = d.join(format!("out_{op:?}_{fmt}.rkdb"));
            let out2 = d.join(format!("out_{op:?}_{fmt}_repeat.rkdb"));
            let out_cfg = OutputConfig {
                format_version: Some(fmt),
                overwrite: OverwritePolicy::AllowOverwrite,
            };
            execute_to_path(&expr, &out, &ExecConfig::default(), &out_cfg, "merge").unwrap();
            execute_to_path(&expr, &out2, &ExecConfig::default(), &out_cfg, "merge").unwrap();

            let mut disk_pairs = read_db_pairs_u64(&out).unwrap();
            disk_pairs.sort_unstable_by_key(|x| x.0);
            assert_eq!(
                disk_pairs, ref_pairs,
                "parallel vs sequential pairs mismatch for {op:?} v{fmt}"
            );
            // Determinism: repeated parallel runs produce identical output files (producer identical).
            assert_eq!(
                fs::read(&out).unwrap(),
                fs::read(&out2).unwrap(),
                "parallel output file bytes must be deterministic across runs ({op:?} v{fmt})"
            );
        }
    }
}

#[test]
fn large_mmap_parallel_overflow_preserves_destination_atomically() {
    let dir = TempDir::new().unwrap();
    let d = dir.path();
    let k = 31u16;
    // `a` has 4.1M normal keys; `b` has only this single key with count u64::MAX-5 so its own
    // `total_observations` fits u64, while merging a+b overflows u64 at `overflow_key`.
    let overflow_key: u128 = 1_234_567u128 * 997 + 1;
    let mut a: Vec<(u128, u64)> = (0..4_100_000u128).map(|i| (i * 997 + 1, 10u64)).collect();
    a.sort_unstable_by_key(|x| x.0);
    let b = vec![(overflow_key, u64::MAX - 5)];
    let pa = d.join("a.rkdb");
    let pb = d.join("b.rkdb");
    write_v3(&pa, &a, k);
    write_v3(&pb, &b, k);
    assert!(a.len() + b.len() >= 4_000_000);

    let expr = Expr::nary(NaryOp::Sum, vec![Expr::Db(pa), Expr::Db(pb)]);
    let out = d.join("preexisting.rkdb");
    fs::write(&out, b"DO_NOT_TOUCH").unwrap();
    let err = execute_to_path(
        &expr,
        &out,
        &ExecConfig::default(),
        &OutputConfig {
            format_version: Some(3),
            overwrite: OverwritePolicy::AllowOverwrite,
        },
        "merge",
    )
    .expect_err("expected u64 overflow");
    assert_eq!(err.exit_code(), Some(5), "overflow must be rc=5, got {err}");
    assert_eq!(fs::read(&out).unwrap(), b"DO_NOT_TOUCH");
}
