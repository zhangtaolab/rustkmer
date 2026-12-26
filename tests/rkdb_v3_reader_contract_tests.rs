//! Phase 20b contract tests: unified `DatabaseReader` over v2/v3, single `probe_sorted_slice`
//! point-lookup path with mmap/pread/preload supplying slices, O(1) block-offset indexing (zero
//! linear block-header scans), streaming prefix interval scans, u64 losslessness, and transparent
//! v3 support in PyO3 `PyDatabase` and CLI `prefix-query` / `fuzzy-query` / `smudgeplot` / `lineage-audit`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rustkmer::database::format_v3::{write_v3_from_pairs, V3FileReader};
use rustkmer::database::pattern::PatternAst;
use rustkmer::database::reader::{
    probe_sorted_slice, DatabaseReader, KeyByteOrder, ReaderLoadMode,
};
use rustkmer::fuzzy::FuzzyQuery;
use rustkmer::kmer::canonical::canonical_kmer_u128;
use rustkmer::kmer::encoding::{decode_kmer_u128, encode_kmer_u128, reverse_complement_u128};
use serde_json::Value;
use tempfile::TempDir;

fn rk(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(args)
        .output()
        .expect("run rustkmer")
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn enc(s: &str) -> u128 {
    encode_kmer_u128(s).unwrap()
}

fn write_fastq(path: &Path, seqs: &[String]) {
    let mut buf = String::new();
    for (i, seq) in seqs.iter().enumerate() {
        buf.push_str(&format!(
            "@read{}\n{}\n+\n{}\n",
            i,
            seq,
            "I".repeat(seq.len())
        ));
    }
    fs::write(path, buf).unwrap();
}

const ALL_MODES: [ReaderLoadMode; 4] = [
    ReaderLoadMode::Preload,
    ReaderLoadMode::MemoryMapped,
    ReaderLoadMode::Lazy,
    ReaderLoadMode::Pread,
];

#[test]
fn probe_sorted_slice_fixed_stride_binary_search_on_supplied_bytes() {
    // Synthetic fixed-stride records: 9B key + 3B payload = 12B stride, big-endian keys.
    // 9-byte keys span up to 2^72 - 1 (e.g. 1<<65 exceeds u64 range while fitting 9 bytes).
    let keys: Vec<u128> = vec![3, 17, 17 + 100, 65536, 1u128 << 40, 1u128 << 65];
    let mut bytes = Vec::new();
    for (i, &k) in keys.iter().enumerate() {
        bytes.extend_from_slice(&k.to_be_bytes()[7..16]);
        bytes.extend_from_slice(&(i as u32).to_le_bytes()[..3]);
    }
    for (i, &k) in keys.iter().enumerate() {
        assert_eq!(
            probe_sorted_slice(&bytes, 12, 9, KeyByteOrder::BigEndian, k),
            Some(i * 12)
        );
    }
    for missing in [
        0u128,
        4,
        16,
        18,
        1000,
        (1u128 << 40) - 1,
        (1u128 << 65) - 1,
        u128::MAX,
    ] {
        if !keys.contains(&missing) {
            assert_eq!(
                probe_sorted_slice(&bytes, 12, 9, KeyByteOrder::BigEndian, missing),
                None
            );
        }
    }

    // Little-endian v2-style 20B records (16B key + 4B count).
    let v2_keys: Vec<u128> = (0..1000u128).map(|i| i * 7 + 5).collect();
    let mut v2_bytes = Vec::new();
    for &k in &v2_keys {
        v2_bytes.extend_from_slice(&k.to_le_bytes());
        v2_bytes.extend_from_slice(&42u32.to_le_bytes());
    }
    for (i, &k) in v2_keys.iter().enumerate() {
        assert_eq!(
            probe_sorted_slice(&v2_bytes, 20, 16, KeyByteOrder::LittleEndian, k),
            Some(i * 20)
        );
    }

    // Full 16-byte keys (stride 20) hold u128::MAX exactly.
    let wide_keys: Vec<u128> = vec![0, (1u128 << 100) + 7, u128::MAX - 1, u128::MAX];
    let mut wide_bytes = Vec::new();
    for &k in &wide_keys {
        wide_bytes.extend_from_slice(&k.to_be_bytes());
        wide_bytes.extend_from_slice(&1u32.to_le_bytes());
    }
    for (i, &k) in wide_keys.iter().enumerate() {
        assert_eq!(
            probe_sorted_slice(&wide_bytes, 20, 16, KeyByteOrder::BigEndian, k),
            Some(i * 20)
        );
    }

    // Arbitrary / truncated slices must never panic.
    for cut in 0..bytes.len() {
        let _ = probe_sorted_slice(&bytes[..cut], 12, 9, KeyByteOrder::BigEndian, 17);
    }
    assert_eq!(
        probe_sorted_slice(&bytes, 0, 9, KeyByteOrder::BigEndian, 17),
        None
    );
    assert_eq!(
        probe_sorted_slice(&bytes, 8, 9, KeyByteOrder::BigEndian, 17),
        None
    );
}

#[test]
fn database_reader_v3_all_modes_u64_exact_parity_prefix_pattern_fuzzy_dump() {
    let dir = TempDir::new().unwrap();
    for &canonical in &[false, true] {
        // Build a realistic v3 via count --format-version 3 on a FASTQ with repeats and special multiplicities.
        let k = 11usize;
        let mut rng = 0x9e3779b97f4a7c15u64;
        let mut next_u64 = || {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            rng
        };
        let mut pool = Vec::new();
        for _ in 0..1200 {
            let mut s = String::with_capacity(k);
            for _ in 0..k {
                s.push(b"ACGT"[(next_u64() >> 62) as usize] as char);
            }
            pool.push(s);
        }
        // Embed deliberate repeated motifs so prefixes/patterns have rich matches.
        for _ in 0..300 {
            pool.push("ACGTTACGTAC".to_string());
            pool.push("ACGAAACGTAC".to_string());
            pool.push("ACGTTTGTAAA".to_string());
        }
        let mut fastq_seqs = Vec::new();
        for (i, p) in pool.iter().enumerate() {
            let reps = (i % 5) + 1;
            for _ in 0..reps {
                fastq_seqs.push(p.clone());
            }
        }
        let fq = dir.path().join(format!("c{canonical}.fq"));
        write_fastq(&fq, &fastq_seqs);
        let v3 = dir.path().join(format!("c{canonical}.v3.rkdb"));
        let k_str = k.to_string();
        let mut cargs = vec![
            "count",
            "-k",
            k_str.as_str(),
            "-i",
            s(&fq),
            "-o",
            s(&v3),
            "--format-version",
            "3",
            "-q",
        ];
        if canonical {
            cargs.push("-C");
        }
        let co = rk(&cargs);
        assert!(co.status.success(), "count v3 failed: {}", stderr(&co));

        let vr = V3FileReader::open(&v3).unwrap();
        let expected: Vec<(u128, u64)> = vr.collect_sorted_pairs().unwrap();
        assert_eq!(expected.len(), vr.header().total_distinct as usize);

        let mut baseline: Option<Vec<(String, u64)>> = None;
        for mode in ALL_MODES {
            let r = DatabaseReader::open_with_mode(&v3, mode).unwrap();
            assert_eq!(r.header().version, 3);
            assert_eq!(r.header().kmer_size, k as u8);
            assert!(r.header().sorted);
            assert_eq!(r.header().canonical, canonical);
            assert_eq!(r.header().total_kmers, expected.len() as u64);
            assert_eq!(r.file_size(), fs::metadata(&v3).unwrap().len());
            assert_eq!(r.is_preloaded(), mode == ReaderLoadMode::Preload);

            // Point queries via DNA strings (upper/lower, canonical revcomp) and encoded keys.
            for &(key, cnt) in expected.iter().step_by(3).chain(expected.iter().take(50)) {
                let dna = decode_kmer_u128(key, k);
                assert_eq!(r.query_kmer(&dna).unwrap(), Some(cnt), "mode {mode:?}");
                assert_eq!(r.query_kmer(&dna.to_lowercase()).unwrap(), Some(cnt));
                assert_eq!(r.query_encoded(key).unwrap(), Some(cnt), "mode {mode:?}");
                if canonical {
                    let rc_key = reverse_complement_u128(key, k);
                    let rc_dna = decode_kmer_u128(rc_key, k);
                    assert_eq!(r.query_kmer(&rc_dna).unwrap(), Some(cnt), "rc on canonical");
                }
            }
            for absent in ["AAAAAAAAAAA", "TTTTTTTTTTT", "CCCCCCCCCCC"] {
                let enc_abs = enc(absent);
                let canonical_absent = if canonical {
                    canonical_kmer_u128(enc_abs, k).unwrap() != enc_abs
                        && expected
                            .iter()
                            .any(|p| p.0 == canonical_kmer_u128(enc_abs, k).unwrap())
                } else {
                    expected.iter().any(|p| p.0 == enc_abs)
                };
                if !canonical_absent {
                    assert_eq!(r.query_kmer(absent).unwrap(), None);
                }
            }
            assert!(r.query_kmer("ACGT").is_err(), "wrong length must error");
            assert!(r.query_kmer("ACGTNNNNNNN").is_err(), "N must error");

            // entry_at and streaming range
            for idx in [
                0u64,
                1,
                expected.len() as u64 / 2,
                expected.len() as u64 - 1,
            ] {
                let e = r.entry_at(idx).unwrap();
                assert_eq!((e.kmer, e.count), expected[idx as usize]);
            }
            assert!(r.entry_at(expected.len() as u64).is_err());

            let mut streamed = Vec::new();
            r.for_each_entry(|k_val, c| {
                streamed.push((k_val, c));
                Ok(())
            })
            .unwrap();
            assert_eq!(streamed, expected);

            // dump_pairs with offset/limit and full
            let full_dump = r.dump_pairs(None, 0).unwrap();
            assert_eq!(full_dump.len(), expected.len());
            assert!(full_dump
                .iter()
                .all(|(dna, _)| dna.len() == k && dna.chars().all(|ch| "ACGT".contains(ch))));
            let sub = r.dump_pairs(Some(17), 5).unwrap();
            assert_eq!(sub, full_dump[5..5 + 17].to_vec());
            if let Some(prev) = &baseline {
                assert_eq!(
                    &full_dump, prev,
                    "LoadMode dump must match across all modes"
                );
            } else {
                baseline = Some(full_dump.clone());
            }

            // Prefix queries and streaming prefix scan equal brute-force oracle, no full materialization.
            for pfx in ["ACG", "ACGT", "TT", "A", "ACGTTAC"] {
                let res = r.query_prefix(pfx).unwrap();
                let oracle: Vec<(String, u64)> = expected
                    .iter()
                    .map(|&(k_val, c)| (decode_kmer_u128(k_val, k), c))
                    .filter(|(dna, _)| dna.starts_with(pfx))
                    .collect();
                assert_eq!(res.matches, oracle, "mode {mode:?} prefix {pfx}");
                assert_eq!(res.end_index - res.start_index, res.block_size);

                let mut streamed_pfx = Vec::new();
                let n_streamed = r
                    .query_prefix_stream(pfx, |dna, c| {
                        streamed_pfx.push((dna, c));
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(n_streamed as usize, oracle.len());
                assert_eq!(streamed_pfx, oracle);
            }

            // Wildcard / hybrid pattern queries equal PatternAst brute-force predicate.
            for pat in ["AC{N2}ACGTAC", "ACGT{N4}AC", "A{N10}"] {
                let ast = PatternAst::compile(pat).unwrap();
                if ast.len() == k {
                    let oracle: Vec<(String, u64)> = expected
                        .iter()
                        .filter_map(|&(k_val, c)| {
                            let dna = decode_kmer_u128(k_val, k);
                            if ast.matches(&dna) {
                                Some((dna, c))
                            } else {
                                None
                            }
                        })
                        .collect();
                    let got = r.query_pattern(pat).unwrap();
                    assert_eq!(got, oracle, "mode {mode:?} pattern {pat}");
                }
            }

            // Fuzzy query via unified kernel equals batched oracle using expected map.
            let fq = FuzzyQuery::with_params("ACGTTACGTAC", k, 2, Some(200_000), false, 37);
            let got_fuzzy = r.fuzzy_query(&fq).unwrap();
            let map: std::collections::HashMap<String, u64> = expected
                .iter()
                .map(|&(k_val, c)| (decode_kmer_u128(k_val, k), c))
                .collect();
            let expected_fuzzy = rustkmer::fuzzy::query::execute_fuzzy_with_lookup(
                &fq,
                canonical,
                Some(expected.len() as u64),
                fq.batch_size,
                |chunk| {
                    chunk
                        .iter()
                        .map(|s| {
                            let u = s.to_ascii_uppercase();
                            if canonical {
                                let e = canonical_kmer_u128(enc(&u), k).unwrap();
                                expected
                                    .binary_search_by_key(&e, |p| p.0)
                                    .ok()
                                    .map(|i| expected[i].1)
                            } else {
                                map.get(&u).copied()
                            }
                        })
                        .collect()
                },
            )
            .unwrap();
            assert_eq!(
                got_fuzzy.individual_matches.len(),
                expected_fuzzy.individual_matches.len()
            );
            assert_eq!(got_fuzzy.total_matches, expected_fuzzy.total_matches);
            assert_eq!(got_fuzzy.total_count, expected_fuzzy.total_count);
        }
    }
}

#[test]
fn v3_probe_uses_o1_block_offsets_not_linear_block_header_scans() {
    let dir = TempDir::new().unwrap();
    let k: u16 = 16; // prefix_bits = 14 -> each bucket spans 2^18 keys
    let prefix_base: u128 = 7u128 << 18; // all keys below fall into bucket_id == 7
    let mut pairs = Vec::new();
    for i in 0..20_000u128 {
        let key = prefix_base + i * 3; // strided keys with gaps inside the same bucket
        let c = match i % 4 {
            0 => 7u64,
            1 => 65_000u64,
            2 => 700_000u64,
            _ => 5_000_000_000u64,
        };
        pairs.push((key, c));
    }
    let v3 = dir.path().join("dense_bucket.rkdb");
    write_v3_from_pairs(&v3, &pairs, k, false).unwrap();

    let vr = V3FileReader::open(&v3).unwrap();
    assert_eq!(
        vr.buckets().len(),
        1,
        "all 20k keys must land in one bucket"
    );
    let bc = vr.buckets()[0].block_count;
    assert!(bc >= 30, "expected many blocks in one bucket, got {bc}");

    let mut queries = Vec::new();
    for i in 0..2_000u128 {
        if i % 2 == 0 {
            queries.push(prefix_base + (i * 3 / 2) * 3);
        } else {
            queries.push(prefix_base + i * 2 + 1); // gap keys (odd numbers not in i*3 keys)
        }
    }
    queries.sort_unstable();
    let mut expected_answers = Vec::with_capacity(queries.len());
    {
        // DatabaseReader mmap non-preload
        let r = DatabaseReader::open_with_mode(&v3, ReaderLoadMode::MemoryMapped).unwrap();
        for &q in &queries {
            expected_answers.push(r.query_encoded(q).unwrap());
        }
        r.reset_index_stats();
        for &q in &queries {
            let got = r.query_encoded(q).unwrap();
            let exp = {
                let ek = q;
                let map_key = prefix_base + ((ek - prefix_base) / 3) * 3;
                if (ek - prefix_base) % 3 == 0 && map_key < prefix_base + 20_000 * 3 {
                    let idx = (map_key - prefix_base) / 3;
                    let cnt = match idx % 4 {
                        0 => 7u64,
                        1 => 65_000u64,
                        2 => 700_000u64,
                        _ => 5_000_000_000u64,
                    };
                    Some(cnt)
                } else {
                    None
                }
            };
            assert_eq!(got, exp, "Mmap probe mismatch on {q}");
        }
        let st = r.index_stats();
        assert_eq!(st.probe_calls, queries.len() as u64);
        assert_eq!(st.sequential_block_scans, 0);
        assert_eq!(
            st.probe_sorted_slice_calls,
            queries.len() as u64,
            "every point lookup must run through probe_sorted_slice"
        );
        assert!(
            st.block_header_reads <= queries.len() as u64,
            "linear block header scan detected: {} header reads for {} probes across {bc} blocks",
            st.block_header_reads,
            queries.len()
        );
        // 40 blocks -> binary search over first_key needs <= ceil(log2(40)) + 1 = 7 offset reads.
        assert!(
            st.block_offset_lookups <= queries.len() as u64 * 8,
            "block offset lookups too high: {} for {} probes ({bc} blocks)",
            st.block_offset_lookups,
            queries.len()
        );
    }

    // Direct V3FileReader and Preload/Pread modes produce identical answers.
    for mode in [
        ReaderLoadMode::Preload,
        ReaderLoadMode::Pread,
        ReaderLoadMode::Lazy,
    ] {
        let r = DatabaseReader::open_with_mode(&v3, mode).unwrap();
        for (i, &q) in queries.iter().enumerate() {
            assert_eq!(
                r.query_encoded(q).unwrap(),
                expected_answers[i],
                "mode {mode:?}"
            );
        }
        r.reset_index_stats();
        for &q in &queries {
            let _ = r.query_encoded(q).unwrap();
        }
        let st = r.index_stats();
        assert_eq!(
            st.probe_sorted_slice_calls,
            queries.len() as u64,
            "mode {mode:?} must use probe_sorted_slice"
        );
        assert!(
            st.block_header_reads <= queries.len() as u64,
            "mode {mode:?} scanned block headers"
        );
    }

    vr.reset_index_stats();
    for &q in &queries {
        let _ = vr.probe(q).unwrap();
    }
    let vst = vr.index_stats();
    assert!(vst.block_header_reads <= queries.len() as u64);
    assert!(vst.block_offset_lookups <= queries.len() as u64 * 8);
}

#[test]
fn v3_mmap_and_pread_supply_slices_to_same_probe_sorted_slice() {
    let dir = TempDir::new().unwrap();
    let mut pairs = Vec::new();
    for i in 0..5_000u128 {
        pairs.push((i * 11 + 3, (i % 300) as u64 + 1));
    }
    let v3 = dir.path().join("mmap_pread.rkdb");
    write_v3_from_pairs(&v3, &pairs, 19, false).unwrap();

    // Simulate a pread supplier: read file bytes into an owned buffer and hand slices of the
    // first block's records directly to probe_sorted_slice.
    let file_bytes = fs::read(&v3).unwrap();
    let vr = V3FileReader::open(&v3).unwrap();
    let (block_abs, cw, rec_cnt) = vr.block_header_at(0, 0).unwrap();
    let kb = usize::from(vr.header().key_bytes);
    let stride = kb + usize::from(cw);
    let rec_slice = &file_bytes[block_abs + 8..block_abs + 8 + usize::from(rec_cnt) * stride];
    let r = DatabaseReader::open(&v3, false).unwrap();
    for r_idx in 0..usize::from(rec_cnt) {
        let pos = r_idx * stride;
        let mut full = [0u8; 16];
        full[16 - kb..].copy_from_slice(&rec_slice[pos..pos + kb]);
        let key = u128::from_be_bytes(full);
        let found_off =
            probe_sorted_slice(rec_slice, stride, kb, KeyByteOrder::BigEndian, key).unwrap();
        assert_eq!(
            found_off, pos,
            "probe_sorted_slice must find exact record byte offset"
        );
        assert_eq!(
            r.query_encoded(key).unwrap(),
            Some(u64::try_from(r_idx % 300).unwrap() + 1)
        );
    }
}

#[test]
fn reader_rejects_v3_archive_and_corrupt_v3_cleanly() {
    let dir = TempDir::new().unwrap();
    let p = dir.path().join("plain.rkdb");
    write_v3_from_pairs(
        &p,
        &[(enc("ACGTACGTAC"), 12), (enc("ACGTACGTAA"), 4_294_967_296)],
        10,
        false,
    )
    .unwrap();
    let arch = dir.path().join("archive.rkdb.gz");
    let c = rk(&["convert", "-i", s(&p), "-o", s(&arch), "--compress"]);
    assert!(c.status.success(), "compress failed: {}", stderr(&c));

    for mode in ALL_MODES {
        let err = DatabaseReader::open_with_mode(&arch, mode).unwrap_err();
        assert_eq!(err.exit_code(), Some(4), "mode {mode:?}");
        assert!(
            err.to_string().contains("convert --decompress"),
            "msg: {err}"
        );
    }

    // CLI fuzzy/prefix on v3 archive must also fail cleanly rc=4 with hint, never panic (101).
    let f = rk(&["fuzzy-query", s(&arch), "ACGTACGTAC", "-m", "1"]);
    assert_eq!(
        f.status.code(),
        Some(4),
        "fuzzy archive stderr: {}",
        stderr(&f)
    );
    assert!(stderr(&f).contains("convert --decompress"));
    let pr = rk(&["prefix-query", s(&arch), "-x", "AC", "-f", "json"]);
    assert_eq!(
        pr.status.code(),
        Some(4),
        "prefix archive stderr: {}",
        stderr(&pr)
    );
    assert!(stderr(&pr).contains("convert --decompress"));

    // Byte-level corruption in v3 block count to 0 must fail closed (not silently look absent).
    let mut bytes = fs::read(&p).unwrap();
    let vr = V3FileReader::open(&p).unwrap();
    let (babs, cw, _) = vr.block_header_at(0, 0).unwrap();
    let kb = usize::from(vr.header().key_bytes);
    for j in 0..usize::from(cw) {
        bytes[babs + 8 + kb + j] = 0;
    }
    let bad = dir.path().join("bad_count0.rkdb");
    fs::write(&bad, &bytes).unwrap();
    let r = DatabaseReader::open(&bad, false).unwrap();
    assert!(
        r.query_kmer("ACGTACGTAA").is_err() || r.query_kmer("ACGTACGTAC").is_err(),
        "count=0 corruption must surface as error on read"
    );
    assert!(r.dump_pairs(None, 0).is_err());
}

#[test]
fn merge_u64_all_compatibility_modes_read_lossless_via_database_reader() {
    let dir = TempDir::new().unwrap();
    let mut a_pairs = Vec::new();
    let mut b_pairs = Vec::new();
    for i in 0..20u128 {
        a_pairs.push((i * 10 + 1, 2_500_000_000u64));
        b_pairs.push((i * 10 + 1, 2_500_000_000u64));
    }
    let a = dir.path().join("a.rkdb");
    let b = dir.path().join("b.rkdb");
    write_v3_from_pairs(&a, &a_pairs, 9, false).unwrap();
    write_v3_from_pairs(&b, &b_pairs, 9, false).unwrap();

    let configs: Vec<Vec<&str>> = vec![
        vec![],
        vec!["--merge-mode", "memory"],
        vec!["--merge-mode", "streaming"],
        vec!["--use-prefix-cache"],
    ];
    for (idx, extra) in configs.iter().enumerate() {
        let out = dir.path().join(format!("merged_{idx}.rkdb"));
        let mut args = vec![
            "merge",
            "-i",
            s(&a),
            "-i",
            s(&b),
            "-o",
            s(&out),
            "--format-version",
            "3",
            "--quiet",
        ];
        args.extend(extra.iter().copied());
        let m = rk(&args);
        assert!(m.status.success(), "merge {extra:?} failed: {}", stderr(&m));
        for mode in ALL_MODES {
            let r = DatabaseReader::open_with_mode(&out, mode).unwrap();
            for i in 0..20u128 {
                assert_eq!(
                    r.query_encoded(i * 10 + 1).unwrap(),
                    Some(5_000_000_000u64),
                    "merge {extra:?} mode {mode:?}"
                );
            }
            let dump = r.dump_pairs(None, 0).unwrap();
            assert_eq!(dump.len(), 20);
            assert_eq!(dump[0].1, 5_000_000_000u64);
        }
    }
}

#[test]
fn cli_prefix_and_fuzzy_on_v3_match_v2_results_and_u64_counts() {
    let dir = TempDir::new().unwrap();
    let mut seqs = Vec::new();
    let mut rng = 12345u64;
    for _ in 0..800 {
        let mut s = String::new();
        for _ in 0..8 {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            s.push(b"ACGT"[(rng >> 62) as usize] as char);
        }
        seqs.push(s.clone());
        seqs.push(s);
    }
    for extra in [
        "ACGTAACG", "ACGTTACG", "ACGATACG", "TTTTAAAA", "TTTTAAAC", "GGGGCCCC",
    ] {
        seqs.push(extra.to_string());
        seqs.push(extra.to_string());
    }
    let fq = dir.path().join("q8.fq");
    write_fastq(&fq, &seqs);

    for canonical in [false, true] {
        let v2 = dir.path().join(format!("p2_{canonical}.rkdb"));
        let v3 = dir.path().join(format!("p3_{canonical}.rkdb"));
        let mut a2 = vec!["count", "-k", "8", "-i", s(&fq), "-o", s(&v2), "-q"];
        let mut a3 = vec![
            "count",
            "-k",
            "8",
            "-i",
            s(&fq),
            "-o",
            s(&v3),
            "--format-version",
            "3",
            "-q",
        ];
        if canonical {
            a2.push("-C");
            a3.push("-C");
        }
        assert!(rk(&a2).status.success());
        assert!(rk(&a3).status.success());

        for (flag, pat, extra_flags) in [
            ("-x", "AC", vec![]),
            ("-p", "ACGTAACG", vec![]),
            ("-p", "AC{N4}AC", vec!["--hybrid"]),
            ("-p", "ACGT{N4}", vec!["--hybrid"]),
            ("-p", "AA{N4}TT", vec!["--hybrid"]),
            ("-p", "A{N7}", vec!["--hybrid"]),
        ] {
            let mut c2 = vec!["prefix-query", s(&v2), flag, pat, "-f", "json", "-q"];
            c2.extend(extra_flags.iter().copied());
            let mut c3 = vec!["prefix-query", s(&v3), flag, pat, "-f", "json", "-q"];
            c3.extend(extra_flags.iter().copied());
            let o2 = rk(&c2);
            let o3 = rk(&c3);
            assert!(o2.status.success(), "v2 prefix failed: {}", stderr(&o2));
            assert!(
                o3.status.success(),
                "v3 prefix {pat} failed: {}",
                stderr(&o3)
            );
            let j2: Value = serde_json::from_slice(&o2.stdout).unwrap();
            let j3: Value = serde_json::from_slice(&o3.stdout).unwrap();
            let m2 = j2["results"]["matches"].clone();
            let m3 = j3["results"]["matches"].clone();
            let as_map = |v: &Value| -> BTreeMap<String, u64> {
                v.as_array()
                    .unwrap()
                    .iter()
                    .map(|row| {
                        (
                            row["kmer"].as_str().unwrap().to_string(),
                            row["count"].as_u64().unwrap(),
                        )
                    })
                    .collect()
            };
            assert_eq!(
                as_map(&m2),
                as_map(&m3),
                "prefix matches mismatch for {pat} canonical={canonical}: v2={m2} v3={m3}"
            );
            assert_eq!(
                j2["results"]["total_matches"],
                j3["results"]["total_matches"]
            );
        }

        for (q, m) in [
            ("ACGTAACG", "0"),
            ("ACGTAACG", "1"),
            ("TTTTAAAA", "2"),
            ("ACGTNNCG", "1"),
        ] {
            let o2 = rk(&["fuzzy-query", s(&v2), q, "-m", m, "-f", "json", "-q"]);
            let o3 = rk(&["fuzzy-query", s(&v3), q, "-m", m, "-f", "json", "-q"]);
            assert!(o2.status.success(), "v2 fuzzy failed: {}", stderr(&o2));
            assert!(o3.status.success(), "v3 fuzzy failed: {}", stderr(&o3));
            let j2: Value = serde_json::from_slice(&o2.stdout).unwrap();
            let j3: Value = serde_json::from_slice(&o3.stdout).unwrap();
            let to_map = |j: &Value| -> BTreeMap<String, u64> {
                j["individual_matches"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| {
                        (
                            r["sequence"].as_str().unwrap().to_string(),
                            r["count"].as_u64().unwrap(),
                        )
                    })
                    .collect()
            };
            assert_eq!(
                to_map(&j2),
                to_map(&j3),
                "fuzzy mismatch q={q} m={m} canonical={canonical}"
            );
            assert_eq!(j2["total_matches"], j3["total_matches"]);
            assert_eq!(j2["total_count"], j3["total_count"]);
            for row in j3["individual_matches"].as_array().unwrap() {
                assert!(
                    row["hamming_distance"].is_u64(),
                    "hamming_distance must be integer"
                );
            }
        }

        // fuzzy-query-batch on v3 matches v2 (success paths).
        let qfile = dir.path().join(format!("batch_{canonical}.txt"));
        fs::write(&qfile, "ACGTAACG\nTTTTAAAA\nACGTAACG\n").unwrap();
        let b3 = dir.path().join(format!("b3_{canonical}.json"));
        let o3 = rk(&[
            "fuzzy-query-batch",
            s(&v3),
            "-s",
            s(&qfile),
            "--default-mutations",
            "1",
            "-f",
            "json",
            "-o",
            s(&b3),
            "-q",
        ]);
        assert!(
            o3.status.success(),
            "v3 fuzzy batch failed: {}",
            stderr(&o3)
        );
        let jb: Value = serde_json::from_slice(&fs::read(&b3).unwrap()).unwrap();
        assert_eq!(jb["batch_metadata"]["failed_queries"], 0);
        assert_eq!(jb["batch_metadata"]["total_queries"], 3);
    }

    // Test u64 fuzzy/prefix counts (> u32::MAX) are NOT truncated on v3 CLI.
    let big_pairs = vec![
        (enc("ACGTAACG"), 5_000_000_000u64),
        (enc("ACGTAACA"), 4_500_000_000u64),
    ];
    let big_v3 = dir.path().join("big_counts.rkdb");
    write_v3_from_pairs(&big_v3, &big_pairs, 8, false).unwrap();
    let bf = rk(&[
        "fuzzy-query",
        s(&big_v3),
        "ACGTAACG",
        "-m",
        "1",
        "-f",
        "json",
        "-q",
    ]);
    assert!(bf.status.success(), "big fuzzy failed: {}", stderr(&bf));
    let bfj: Value = serde_json::from_slice(&bf.stdout).unwrap();
    assert_eq!(bfj["total_count"].as_u64().unwrap(), 9_500_000_000u64);

    let bp = rk(&["prefix-query", s(&big_v3), "-x", "ACGT", "-f", "json", "-q"]);
    assert!(bp.status.success(), "big prefix failed: {}", stderr(&bp));
    let bpj: Value = serde_json::from_slice(&bp.stdout).unwrap();
    let mut sum = 0u64;
    for row in bpj["results"]["matches"].as_array().unwrap() {
        sum += row["count"].as_u64().unwrap();
    }
    assert_eq!(
        sum, 9_500_000_000u64,
        "prefix-query must not truncate u64 counts"
    );
}

#[test]
fn smudgeplot_and_lineage_audit_transparently_read_v3() {
    let dir = TempDir::new().unwrap();
    // Lineage audit: two distinct pools with identical read count & length (cross-sample swap test).
    let make_pool = |seed: u64| -> Vec<String> {
        let mut st = seed;
        let mut out = Vec::new();
        for _ in 0..400 {
            let mut s = String::new();
            for _ in 0..30 {
                st = st
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                s.push(b"ACGT"[(st >> 62) as usize] as char);
            }
            out.push(s);
        }
        out
    };
    for canonical in [true, false] {
        let pa = make_pool(1111);
        let pb = make_pool(9999);
        let mut fa_seqs = Vec::new();
        let mut fb_seqs = Vec::new();
        for i in 0..4_000 {
            fa_seqs.push(pa[(i * 7 + i / 13) % pa.len()].clone());
            fb_seqs.push(pb[(i * 7 + i / 13) % pb.len()].clone());
        }
        let fa = dir.path().join(format!("fa_{canonical}.fq"));
        let fb = dir.path().join(format!("fb_{canonical}.fq"));
        write_fastq(&fa, &fa_seqs);
        write_fastq(&fb, &fb_seqs);

        let build = |tag: &str, fq: &Path| -> (PathBuf, PathBuf, PathBuf) {
            let st = dir.path().join(format!("{tag}_{canonical}_stats.json"));
            let db = dir.path().join(format!("{tag}_{canonical}_v3.rkdb"));
            let hist = dir.path().join(format!("{tag}_{canonical}_hist.txt"));
            let k = "15";
            assert!(rk(&["fastq-stats", "-k", k, "-i", s(fq), "-o", s(&st)])
                .status
                .success());
            let mut ca = vec![
                "count",
                "-k",
                k,
                "-i",
                s(fq),
                "-o",
                s(&db),
                "--format-version",
                "3",
                "-q",
            ];
            if canonical {
                ca.push("-C");
            }
            assert!(rk(&ca).status.success());
            let h = rk(&["histogram", "--database", s(&db), "-o", s(&hist)]);
            assert!(h.status.success(), "histogram on v3 failed: {}", stderr(&h));
            (st, db, hist)
        };
        let (sa, da, ha) = build("A", &fa);
        let (sb, db, hb) = build("B", &fb);

        for (tag, st, d, h) in [("A_true", &sa, &da, &ha), ("B_true", &sb, &db, &hb)] {
            let out_p = dir.path().join(format!("{tag}_{canonical}_audit.json"));
            let o = rk(&[
                "lineage-audit",
                "--fastq-stats",
                s(st),
                "--database",
                s(d),
                "--histogram",
                s(h),
                "-o",
                s(&out_p),
                "--expected-reads",
                "4000",
            ]);
            assert!(
                o.status.success(),
                "v3 lineage {tag} canonical={canonical} failed: {}",
                stderr(&o)
            );
            let j: Value = serde_json::from_slice(&fs::read(&out_p).unwrap()).unwrap();
            assert_eq!(j["status"], "pass");
            assert_eq!(j["content_identity"]["performed"], true);
            assert_eq!(j["content_identity"]["count_exact_fraction"], 1.0);
        }
        // Cross-sample swap on v3 must fail rc=4 (content audit via DatabaseReader).
        let out_sw = dir.path().join(format!("swap_{canonical}.json"));
        let o_sw = rk(&[
            "lineage-audit",
            "--fastq-stats",
            s(&sa),
            "--database",
            s(&db),
            "--histogram",
            s(&hb),
            "-o",
            s(&out_sw),
        ]);
        assert_eq!(
            o_sw.status.code(),
            Some(4),
            "v3 cross-sample swap must fail rc=4: {}",
            stderr(&o_sw)
        );
    }

    // Smudgeplot on v3 produces identical tables to v2 on identical k-mer counts.
    // Construct SNP-pair families: stems of length 20 pairwise Hamming distance >= 4,
    // each with exactly two ending variants ('A' and 'C') at diploid-like coverages so
    // pair degree == 1 and the SMU pair table is non-empty.
    let hamming =
        |a: &str, b: &str| -> usize { a.chars().zip(b.chars()).filter(|(x, y)| x != y).count() };
    let mut stems: Vec<String> = Vec::new();
    let mut st = 7777u64;
    while stems.len() < 80 {
        let mut s_val = String::new();
        for _ in 0..20 {
            st = st
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            s_val.push(b"ACGT"[(st >> 62) as usize] as char);
        }
        if stems.iter().all(|prev| hamming(prev, &s_val) >= 4) {
            stems.push(s_val);
        }
    }
    let mut sseqs = Vec::new();
    let cover_pairs = [(20u32, 40u32), (30, 60), (15, 45), (25, 50)];
    for (i, stem) in stems.iter().enumerate() {
        let (ca, cb) = cover_pairs[i % cover_pairs.len()];
        let s_a = format!("{stem}A");
        let s_c = format!("{stem}C");
        for _ in 0..ca {
            sseqs.push(s_a.clone());
        }
        for _ in 0..cb {
            sseqs.push(s_c.clone());
        }
    }
    let sfq = dir.path().join("smu.fq");
    write_fastq(&sfq, &sseqs);
    let sv2 = dir.path().join("smu2.rkdb");
    let sv3 = dir.path().join("smu3.rkdb");
    assert!(
        rk(&["count", "-k", "21", "-i", s(&sfq), "-o", s(&sv2), "-q"])
            .status
            .success()
    );
    assert!(rk(&[
        "count",
        "-k",
        "21",
        "-i",
        s(&sfq),
        "-o",
        s(&sv3),
        "-q",
        "--format-version",
        "3"
    ])
    .status
    .success());
    let odir2 = dir.path().join("smu_out2");
    let odir3 = dir.path().join("smu_out3");
    let r2 = rk(&[
        "smudgeplot",
        "--database",
        s(&sv2),
        "-o",
        s(&odir2),
        "-L",
        "1",
    ]);
    let r3 = rk(&[
        "smudgeplot",
        "--database",
        s(&sv3),
        "-o",
        s(&odir3),
        "-L",
        "1",
    ]);
    assert!(r2.status.success(), "v2 smudgeplot failed: {}", stderr(&r2));
    assert!(r3.status.success(), "v3 smudgeplot failed: {}", stderr(&r3));
    for fname in ["smudge_report.tsv", "local_peaks.tsv"] {
        assert_eq!(
            fs::read(odir2.join(fname)).unwrap(),
            fs::read(odir3.join(fname)).unwrap(),
            "smudgeplot {fname} on v3 must equal v2"
        );
    }
}

#[test]
fn v3_prefix_stream_short_circuits_and_fuzzy_exit_codes() {
    let dir = TempDir::new().unwrap();
    // 50,000 keys sharing prefix "AAAA" -> range has tens of thousands of keys.
    let mut pairs = Vec::new();
    for i in 0..50_000u128 {
        let k = (1u128 << 20) + i; // high bits 00 -> encoded starts with A's; filter by real DNA prefix below
        pairs.push((k, 1u64));
    }
    let v3 = dir.path().join("stream.rkdb");
    write_v3_from_pairs(&v3, &pairs, 16, false).unwrap();

    for mode in ALL_MODES {
        let r = DatabaseReader::open_with_mode(&v3, mode).unwrap();
        let mut seen = 0usize;
        let err = r
            .query_prefix_stream("AA", |_dna, _c| {
                seen += 1;
                if seen == 7 {
                    return Err(rustkmer::error::ProcessingError::invalid_input(
                        "STOP_AFTER_7",
                    ));
                }
                Ok(())
            })
            .unwrap_err();
        assert_eq!(err.to_string(), "STOP_AFTER_7", "mode {mode:?}");
        assert_eq!(
            seen, 7,
            "stream visitor must stop immediately at 7th item (not materialize full range) for mode {mode:?}"
        );

        let mut full_cnt = 0usize;
        let n = r
            .query_prefix_stream("AA", |dna, _c| {
                assert!(dna.starts_with("AA"));
                full_cnt += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(n as usize, full_cnt);
        assert_eq!(full_cnt, r.query_prefix("AA").unwrap().matches.len());
    }

    // Fuzzy exit-code contract on v3: wrong query length rc=4; batch partial failure rc=7, fail-fast rc=4.
    let fq = dir.path().join("fz.fq");
    write_fastq(&fq, &["ACGTAACGTAC".to_string(), "TTGCATGCATG".to_string()]);
    let fdb = dir.path().join("fz.rkdb");
    assert!(rk(&[
        "count",
        "-k",
        "11",
        "-i",
        s(&fq),
        "-o",
        s(&fdb),
        "--format-version",
        "3",
        "-q"
    ])
    .status
    .success());

    let bad_len = rk(&["fuzzy-query", s(&fdb), "ACGT", "-m", "1", "-f", "json"]);
    assert_eq!(
        bad_len.status.code(),
        Some(4),
        "wrong length fuzzy on v3 must be rc=4: {}",
        stderr(&bad_len)
    );

    let qf = dir.path().join("mixed_queries.txt");
    fs::write(&qf, "ACGTAACGTAC\nSHORT\n").unwrap();
    let out_partial = dir.path().join("partial.json");
    let bp = rk(&[
        "fuzzy-query-batch",
        s(&fdb),
        "-s",
        s(&qf),
        "--default-mutations",
        "1",
        "-f",
        "json",
        "-o",
        s(&out_partial),
        "-q",
    ]);
    assert_eq!(
        bp.status.code(),
        Some(7),
        "partial batch failure without --allow-partial must be rc=7: {}",
        stderr(&bp)
    );
    assert!(
        out_partial.exists(),
        "rc=7 must still atomically write full JSON report"
    );
    let jp: Value = serde_json::from_slice(&fs::read(&out_partial).unwrap()).unwrap();
    assert_eq!(jp["batch_metadata"]["failed_queries"], 1);

    let out_ff = dir.path().join("failfast.json");
    let bff = rk(&[
        "fuzzy-query-batch",
        s(&fdb),
        "-s",
        s(&qf),
        "--default-mutations",
        "1",
        "-f",
        "json",
        "-o",
        s(&out_ff),
        "--fail-fast",
        "-q",
    ]);
    assert_eq!(
        bff.status.code(),
        Some(4),
        "batch --fail-fast must exit rc=4: {}",
        stderr(&bff)
    );

    let out_allow = dir.path().join("allow.json");
    let ba = rk(&[
        "fuzzy-query-batch",
        s(&fdb),
        "-s",
        s(&qf),
        "--default-mutations",
        "1",
        "-f",
        "json",
        "-o",
        s(&out_allow),
        "--allow-partial",
        "-q",
    ]);
    assert_eq!(
        ba.status.code(),
        Some(0),
        "--allow-partial must exit 0: {}",
        stderr(&ba)
    );
}
