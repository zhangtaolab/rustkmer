//! Contract tests for queryable per-block compressed v3 (`codec = CODEC_ZLIB_BLOCKS`).

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use rustkmer::database::format_v3::{
    transcode_v3_to_zlib_blocks_file, write_v3_sorted_to_file,
    write_v3_zlib_blocks_to_file_with_policy, V3FileReader, V3Metadata, CODEC_ZLIB_BLOCKS,
};
use rustkmer::database::reader::{DatabaseReader, ReaderLoadMode};
use rustkmer::io::atomic::OverwritePolicy;

fn make_pairs(k: usize, n: usize) -> Vec<(u128, u64)> {
    let bits = (2 * k).min(120);
    let mask = if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    };
    let mut set = std::collections::BTreeSet::new();
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    while set.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let key = ((x as u128) << 32 | (x.wrapping_mul(6364136223846793005) >> 32) as u128) & mask;
        if (key >> (2 * k).min(128).saturating_sub(1)).count_ones() <= 128 {
            set.insert(key);
        }
    }
    set.into_iter()
        .enumerate()
        .map(|(i, key)| {
            // Predominantly realistic small WGS counts (1..200) so count_width=1 dominates,
            // with explicit boundary keys exercising cw=2/4/8.
            let c = if i < 4 {
                [1u64, 65_000, 5_000_000, 5_000_000_000][i]
            } else {
                (i % 200 + 1) as u64
            };
            (key, c)
        })
        .collect()
}

fn verify_reader_modes(path: &Path, expected: &[(u128, u64)], k: u16) {
    let expect_map: HashMap<u128, u64> = expected.iter().copied().collect();
    let mut all_modes = Vec::new();

    for mode in [
        ReaderLoadMode::Preload,
        ReaderLoadMode::MemoryMapped,
        ReaderLoadMode::Lazy,
        ReaderLoadMode::Pread,
    ] {
        let r = DatabaseReader::open_with_mode(path, mode).expect("open reader");
        assert_eq!(r.header().kmer_size, k as u8);

        // Entry-at exact match for all entries when small, or dense sample when larger.
        let total = expected.len() as u64;
        let step = if total <= 20_000 {
            1
        } else {
            (total / 10_000).max(1)
        };
        for idx in (0..total).step_by(step as usize) {
            let e = r.entry_at(idx).unwrap();
            assert_eq!(
                (e.kmer, e.count),
                expected[idx as usize],
                "entry_at mismatch at {idx}"
            );
        }

        // Point queries for all sampled keys (both hits and misses).
        for &(key, count) in expected.iter().step_by(step as usize) {
            assert_eq!(
                r.query_encoded(key).unwrap(),
                Some(count),
                "query_encoded mismatch for {key}"
            );
        }
        for miss in [0u128, 2u128, 12345u128, (1u128 << (2 * k).min(127)) - 3] {
            let got = r.query_encoded(miss).unwrap();
            assert_eq!(got, expect_map.get(&miss).copied(), "miss probe mismatch");
        }

        // Full iteration equality.
        let mut iter_pairs = Vec::new();
        r.for_each_entry(|k, c| {
            iter_pairs.push((k, c));
            Ok(())
        })
        .unwrap();
        assert_eq!(iter_pairs.len(), expected.len());
        for (a, b) in iter_pairs.iter().zip(expected.iter()) {
            assert_eq!(a, b, "for_each_entry mismatch");
        }
        all_modes.push(iter_pairs);
    }

    for m in &all_modes[1..] {
        assert_eq!(
            m, &all_modes[0],
            "all load modes must return identical ordered records"
        );
    }
}

#[test]
fn compressed_blocks_roundtrip_multibucket_and_all_reader_modes() {
    let tmp = tempfile::tempdir().unwrap();
    for &k in &[1usize, 21, 31, 55, 64] {
        let n = if k == 1 { 4 } else { 5_500 };
        let pairs = make_pairs(k, n);
        let plain_p = tmp.path().join(format!("plain_k{k}.rkdb"));
        let comp_p = tmp.path().join(format!("comp_k{k}.rkdb"));

        let meta = V3Metadata::new(k as u16, false).unwrap();
        write_v3_sorted_to_file(&plain_p, k as u16, false, meta.clone(), pairs.clone()).unwrap();
        write_v3_zlib_blocks_to_file_with_policy(
            &comp_p,
            k as u16,
            false,
            meta,
            pairs.clone(),
            OverwritePolicy::AllowOverwrite,
        )
        .unwrap();

        let vr = V3FileReader::open(&comp_p).expect("V3FileReader open compressed v3 directly");
        assert_eq!(vr.header().codec, CODEC_ZLIB_BLOCKS);
        assert_eq!(vr.header().total_distinct, pairs.len() as u64);
        assert_eq!(vr.metadata().compress_param, "block-delta-zlib");

        // Online point probe without full decompression.
        for &(key, count) in &pairs {
            assert_eq!(vr.probe(key).unwrap(), Some(count));
        }
        verify_reader_modes(&comp_p, &pairs, k as u16);

        // Transcoding an existing plain file produces a working queryable compressed file.
        let trans_p = tmp.path().join(format!("trans_k{k}.rkdb"));
        transcode_v3_to_zlib_blocks_file(&plain_p, &trans_p, OverwritePolicy::AllowOverwrite)
            .unwrap();
        let vr_t = V3FileReader::open(&trans_p).unwrap();
        assert_eq!(vr_t.header().codec, CODEC_ZLIB_BLOCKS);
        assert_eq!(vr_t.collect_sorted_pairs().unwrap(), pairs);
        assert!(fs::metadata(&comp_p).unwrap().len() > 0);
    }
}

#[test]
fn compressed_blocks_shrink_realistic_wgs_and_support_online_point_queries() {
    use rustkmer::database::format::RKDatabase;
    use std::time::Instant;

    let tmp = tempfile::tempdir().unwrap();
    let k = 31usize;
    // Generate realistic simulated shotgun sequencing reads (120 loci x varying copy coverage)
    // and count canonical k-mers: adjacent k-mers share long DNA prefixes (real compressibility).
    let mut state: u64 = 0xC0FF_EE12_3456_7890;
    let mut next_u64 = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut counts_map: std::collections::HashMap<u128, u64> = std::collections::HashMap::new();
    for _locus in 0..300 {
        let mut seq = Vec::with_capacity(1_500);
        for _ in 0..1_500 {
            seq.push(b"ACGT"[(next_u64() % 4) as usize]);
        }
        let copies = 10 + (next_u64() % 45);
        for _ in 0..copies {
            let mut read = seq.clone();
            // One substitution error per read on average (realistic error spectrum).
            let pos = (next_u64() as usize) % read.len();
            read[pos] = b"ACGT"[(next_u64() % 4) as usize];
            for off in 0..(read.len() - k + 1) {
                let mut key = 0u128;
                for j in 0..k {
                    let code = match read[off + j] {
                        b'A' => 0u128,
                        b'C' => 1u128,
                        b'G' => 2u128,
                        _ => 3u128,
                    };
                    key = (key << 2) | code;
                }
                let mut rc = 0u128;
                let mut mk = key;
                for _ in 0..k {
                    rc = (rc << 2) | (3 - (mk & 3));
                    mk >>= 2;
                }
                *counts_map.entry(key.min(rc)).or_insert(0) += 1;
            }
        }
    }
    let mut pairs: Vec<(u128, u64)> = counts_map.into_iter().collect();
    pairs.sort_unstable_by_key(|&(k, _)| k);

    let v2_p = tmp.path().join("v2.rkdb");
    let plain_p = tmp.path().join("plain_v3.rkdb");
    let comp_p = tmp.path().join("comp_v3.rkdb");

    let v2_u32: Vec<(u128, u32)> = pairs.iter().map(|&(k, c)| (k, c as u32)).collect();
    RKDatabase::from_sorted_kmer_pairs(v2_u32, k as u8, false)
        .unwrap()
        .to_file_path(&v2_p)
        .unwrap();
    write_v3_sorted_to_file(
        &plain_p,
        k as u16,
        false,
        V3Metadata::new(k as u16, false).unwrap(),
        pairs.clone(),
    )
    .unwrap();
    write_v3_zlib_blocks_to_file_with_policy(
        &comp_p,
        k as u16,
        false,
        V3Metadata::new(k as u16, false).unwrap(),
        pairs.clone(),
        OverwritePolicy::AllowOverwrite,
    )
    .unwrap();

    let l_v2 = fs::metadata(&v2_p).unwrap().len();
    let l_plain = fs::metadata(&plain_p).unwrap().len();
    let l_comp = fs::metadata(&comp_p).unwrap().len();
    eprintln!(
        "SIZE_COMPARISON distinct={} v2_bytes={} ({} B/key) plain_v3_bytes={} ({} B/key) comp_v3_bytes={} ({:.3} B/key) comp_vs_plain={:.3}",
        pairs.len(),
        l_v2,
        l_v2 as f64 / pairs.len() as f64,
        l_plain,
        l_plain as f64 / pairs.len() as f64,
        l_comp,
        l_comp as f64 / pairs.len() as f64,
        l_comp as f64 / l_plain as f64
    );
    assert!(
        l_comp < l_plain && l_comp < l_v2,
        "compressed v3 should be smaller than both plain v3 ({l_plain}) and v2 ({l_v2}), got {l_comp}"
    );

    let vr_comp = V3FileReader::open(&comp_p).unwrap();
    let t0 = Instant::now();
    for &(key, cnt) in &pairs {
        assert_eq!(vr_comp.probe(key).unwrap(), Some(cnt));
    }
    let comp_probe_ms = t0.elapsed().as_millis();
    eprintln!("COMP_COMPRESSED_ALL_120K_PROBE_OK ms={comp_probe_ms}");

    // Online point queries through DatabaseReader (MemoryMapped) match 100%.
    let r = DatabaseReader::open_with_mode(&comp_p, ReaderLoadMode::MemoryMapped).unwrap();
    let t1 = Instant::now();
    for &(key, cnt) in &pairs {
        assert_eq!(r.query_encoded(key).unwrap(), Some(cnt));
    }
    let dm_probe_ms = t1.elapsed().as_millis();
    eprintln!("COMP_DBREADER_MMAP_ALL_120K_QUERY_OK ms={dm_probe_ms}");
}

#[test]
fn compressed_blocks_empty_database_and_deterministic_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let e1 = tmp.path().join("e1.rkdb");
    let e2 = tmp.path().join("e2.rkdb");
    let meta = V3Metadata::new(21, true).unwrap();
    write_v3_zlib_blocks_to_file_with_policy(
        &e1,
        21,
        true,
        meta.clone(),
        std::iter::empty(),
        OverwritePolicy::AllowOverwrite,
    )
    .unwrap();
    write_v3_zlib_blocks_to_file_with_policy(
        &e2,
        21,
        true,
        meta,
        std::iter::empty(),
        OverwritePolicy::AllowOverwrite,
    )
    .unwrap();
    let vr = V3FileReader::open(&e1).unwrap();
    assert_eq!(vr.header().total_distinct, 0);
    assert_eq!(vr.probe(12345).unwrap(), None);
    assert_eq!(fs::read(&e1).unwrap(), fs::read(&e2).unwrap());

    // Deterministic non-empty byte output across two writes.
    let pairs = make_pairs(31, 2_000);
    let a = tmp.path().join("a.rkdb");
    let b = tmp.path().join("b.rkdb");
    for p in [&a, &b] {
        write_v3_zlib_blocks_to_file_with_policy(
            p,
            31,
            false,
            V3Metadata::new(31, false).unwrap(),
            pairs.clone(),
            OverwritePolicy::AllowOverwrite,
        )
        .unwrap();
    }
    assert_eq!(fs::read(&a).unwrap(), fs::read(&b).unwrap());
}

#[test]
fn compressed_blocks_corruption_or_truncation_fails_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let pairs = make_pairs(31, 1_500);
    let p = tmp.path().join("good.rkdb");
    write_v3_zlib_blocks_to_file_with_policy(
        &p,
        31,
        false,
        V3Metadata::new(31, false).unwrap(),
        pairs.clone(),
        OverwritePolicy::AllowOverwrite,
    )
    .unwrap();
    let bytes = fs::read(&p).unwrap();

    // Truncation must fail cleanly.
    let trunc_p = tmp.path().join("trunc.rkdb");
    fs::write(&trunc_p, &bytes[..bytes.len() - 17]).unwrap();
    assert!(V3FileReader::open(&trunc_p).is_err());

    // Corrupt an early compressed block's body bytes (flip bits inside compressed stream) -> point query must error, not panic.
    let bad_p = tmp.path().join("badstream.rkdb");
    let mut bad = bytes.clone();
    let data_off = u64::from_le_bytes(bad[16..24].try_into().unwrap()) as usize;
    let target = data_off + 40;
    bad[target] ^= 0xFF;
    bad[target + 3] ^= 0x7F;
    fs::write(&bad_p, &bad).unwrap();
    if let Ok(vr) = V3FileReader::open(&bad_p) {
        // Either structure check caught it at open, or decompressing the touched block errors cleanly.
        let mut any_error = false;
        for &(_, _) in &pairs[..200] {
            // Probe keys whose bucket contains the first block.
            if vr.probe(pairs[0].0).is_err() {
                any_error = true;
                break;
            }
        }
        // Probe first bucket's keys (they map to first block which we corrupted).
        let first_hit_error = pairs[..512].iter().any(|&(k, _)| vr.probe(k).is_err());
        assert!(
            any_error || first_hit_error,
            "corrupted compressed block must surface an error on probe"
        );
    }
}

#[test]
fn parallel_transcode_is_deterministic_and_byte_identical_across_thread_pools() {
    let tmp = tempfile::tempdir().unwrap();
    let n = 300_000usize;
    let pairs = make_pairs(31, n);
    let plain_path = tmp.path().join("plain.rkdb");
    write_v3_sorted_to_file(
        &plain_path,
        31,
        true,
        V3Metadata::new(31, true).unwrap(),
        pairs.clone(),
    )
    .unwrap();

    let out1 = tmp.path().join("cb_threads_1.rkdb");
    let out4 = tmp.path().join("cb_threads_4.rkdb");
    let out16 = tmp.path().join("cb_threads_16.rkdb");

    for (threads, out) in [(1usize, &out1), (4, &out4), (16, &out16)] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                transcode_v3_to_zlib_blocks_file(&plain_path, out, OverwritePolicy::AllowOverwrite)
                    .unwrap();
            });
    }

    let b1 = fs::read(&out1).unwrap();
    assert_eq!(
        b1,
        fs::read(&out4).unwrap(),
        "1-thread vs 4-thread bytes differ"
    );
    assert_eq!(
        b1,
        fs::read(&out16).unwrap(),
        "1-thread vs 16-thread bytes differ"
    );

    let vr = V3FileReader::open(&out1).unwrap();
    assert_eq!(vr.header().codec, CODEC_ZLIB_BLOCKS);
    let mut got = Vec::with_capacity(pairs.len());
    vr.for_each_entry(|k, c| {
        got.push((k, c));
        Ok(())
    })
    .unwrap();
    assert_eq!(
        got, pairs,
        "parallel transcoded entries must match input pairs"
    );
}
