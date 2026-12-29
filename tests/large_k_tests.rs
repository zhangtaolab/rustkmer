//! End-to-end tests for native large-k (`k > 64`, up to 256) support.
//!
//! Self-contained and CI-safe: no KMC/JF binaries, no external fixture paths.
//! Ground-truth summary constants and top-count spot checks below were computed
//! independently and cross-verified 100% (key-for-key and count-for-count) against
//! KMC 3.2.4 (`kmc -k<K> -fq` canonical and `-b` non-canonical) and Jellyfish 2.3.1
//! (`jellyfish count -m <K> [-C]`). Every case is additionally checked in full
//! against a naive string-based Rust reference counter in this file.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rustkmer::database::text_reader::{detect_database_file_kind, DatabaseFileKind, DbFormatArg};
use rustkmer::database::UnifiedQueryReader;
use rustkmer::kmer::encoding::encode_kmer_bytes_u128;
use rustkmer::largek::{BigKmer, LargeKReader, LARGEK_MAGIC};
use std::str::FromStr;

const RK: &str = env!("CARGO_BIN_EXE_rustkmer");

/// KMC 3.2.4 and Jellyfish 2.3.1 verified `(k, canonical, distinct, total_obs, max_count)`.
const KMC_JF_TRUTH: [(usize, bool, usize, u64, u64); 10] = [
    (65, true, 1830, 17329, 12),
    (65, false, 1830, 17329, 12),
    (67, true, 1818, 17163, 12),
    (67, false, 1818, 17163, 12),
    (100, true, 1620, 14459, 12),
    (100, false, 1620, 14459, 12),
    (128, true, 1452, 12315, 12),
    (128, false, 1452, 12315, 12),
    (256, true, 660, 3650, 12),
    (256, false, 660, 3650, 12),
];

// Top-count (count = 12) keys from KMC/JF canonical dumps for spot checks.
const SPOT_K65_CAN: (&str, u64) = (
    "AAAAAGTACGCGGAAAACTTGGGGGGGTGAAGTTGCCCAGCACAGCGGACTCGAATCCTGCACGC",
    12,
);
const SPOT_K256_CAN: (&str, u64) = (
    "AATACCTGAGGGGGAGAATAGAATGTTTACGTATCATACACCAAGCTGCCAAGGCGATCACTGCTGACCTCAGCCCTAAAGTTTCCGTATGAACGAGTCAGATCGGAACCTAGAAATTTCCTACCCACTTCTCGCCGATGCTCGTAATGCTATCTGGTGAGTTTTGCTGTGGTGGTACGACAGTGCAAGATAGGAGGTCAGCTGTCGATGTATTGCTTTAAGCGCCGACCATTCTGTCGACAGTATCTCTGCGTCT",
    12,
);

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

fn rand_dna(rng: &mut SplitMix64, n: usize) -> String {
    let alpha = b"ACGT";
    (0..n)
        .map(|_| alpha[(rng.next() % 4) as usize] as char)
        .collect()
}

fn naive_rc(s: &str) -> String {
    s.bytes()
        .rev()
        .map(|b| match b {
            b'A' => 'T',
            b'C' => 'G',
            b'G' => 'C',
            b'T' => 'A',
            other => panic!("non-ACGT in naive_rc: {}", other),
        })
        .collect()
}

/// Deterministic 72-read FASTQ fixture (lengths 260..=360, N runs, lowercase ACGT, `n`).
/// Matches the Python generator whose outputs were verified against KMC and JF.
fn fixture_reads() -> Vec<String> {
    let mut rng = SplitMix64(0xC0FFEE123456789);
    let templates: Vec<String> = (0..6).map(|_| rand_dna(&mut rng, 400)).collect();
    let mut reads = Vec::with_capacity(72);
    for i in 0..72usize {
        let base_t = templates[i % 6].clone();
        let t = if i % 2 == 1 {
            naive_rc(&base_t)
        } else {
            base_t.clone()
        };
        let off = (rng.next() % 40) as usize;
        let length = 260 + (rng.next() % 101) as usize;
        let mut s: String = t.chars().skip(off).take(length).collect();
        if i % 4 == 0 {
            let nlen = (rng.next() % 5) as usize + 1;
            let pos = 50 + (rng.next() % 100) as usize;
            let mut rebuilt = String::with_capacity(s.len());
            rebuilt.push_str(&s[..pos]);
            rebuilt.extend(std::iter::repeat_n('N', nlen));
            rebuilt.push_str(&s[pos + nlen..]);
            s = rebuilt;
        }
        if i % 6 == 0 {
            let lower = s[20..60].to_ascii_lowercase();
            s = format!("{}{}{}", &s[..20], lower, &s[60..]);
        }
        if i % 9 == 3 {
            let pos = 30 + (rng.next() % 150) as usize;
            let mut b = s.into_bytes();
            b[pos] = b'n';
            s = String::from_utf8(b).unwrap();
        }
        if i % 3 == 0 {
            s = base_t[..length].to_string();
        }
        reads.push(s);
    }
    reads
}

fn write_fastq(path: &Path, reads: &[String], start_id: usize) {
    let mut f = std::fs::File::create(path).unwrap();
    for (j, s) in reads.iter().enumerate() {
        writeln!(
            f,
            "@read{}\n{}\n+\n{}",
            start_id + j,
            s,
            "I".repeat(s.len())
        )
        .unwrap();
    }
}

fn write_gz_fastq(path: &Path, plain_path: &Path) {
    let raw = std::fs::read(plain_path).unwrap();
    let f = std::fs::File::create(path).unwrap();
    let mut enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
    enc.write_all(&raw).unwrap();
    enc.finish().unwrap();
}

fn run_rk(args: &[&str]) -> Output {
    Command::new(RK)
        .args(args)
        .output()
        .expect("failed to run rustkmer binary")
}

fn assert_rc(out: &Output, expected: i32, ctx: &str) {
    assert_eq!(
        out.status.code(),
        Some(expected),
        "{ctx}: expected rc={expected}, got {:?}\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn dump_db_pairs(db: &Path) -> Vec<(String, u64)> {
    let s = db.to_str().unwrap();
    let out = run_rk(&["dump", s]);
    assert_rc(&out, 0, "dump large-k");
    let text = String::from_utf8(out.stdout).unwrap();
    let mut rows: Vec<(String, u64)> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = line.split_once('\t').unwrap();
        rows.push((k.to_string(), v.parse().unwrap()));
    }
    for w in rows.windows(2) {
        assert!(w[0].0 < w[1].0, "dump rows must be strictly ascending");
    }
    rows
}

fn rows_to_map(rows: &[(String, u64)]) -> BTreeMap<String, u64> {
    rows.iter().cloned().collect()
}

fn naive_count_reads(reads: &[String], k: usize, canonical: bool) -> BTreeMap<String, u64> {
    let mut map: HashMap<String, u64> = HashMap::new();
    for s in reads {
        let up = s.to_ascii_uppercase();
        let bytes = up.as_bytes();
        if bytes.len() < k {
            continue;
        }
        for i in 0..=(bytes.len() - k) {
            let w = &bytes[i..i + k];
            if !w.iter().all(|b| matches!(b, b'A' | b'C' | b'G' | b'T')) {
                continue;
            }
            let key = std::str::from_utf8(w).unwrap().to_string();
            let key = if canonical {
                let rc = naive_rc(&key);
                if rc < key {
                    rc
                } else {
                    key
                }
            } else {
                key
            };
            *map.entry(key).or_insert(0) += 1;
        }
    }
    map.into_iter().collect()
}

fn setup_fixture(dir: &Path) -> (PathBuf, PathBuf, PathBuf, Vec<String>) {
    let reads = fixture_reads();
    let f1 = dir.join("part1.fq");
    let f2 = dir.join("part2.fq");
    write_fastq(&f1, &reads[..36], 0);
    write_fastq(&f2, &reads[36..], 36);
    let g1 = dir.join("part1.fq.gz");
    write_gz_fastq(&g1, &f1);
    (f1, f2, g1, reads)
}

#[test]
fn public_bigkmer_encoding_and_compact_bytes() {
    let s = "ACGTN";
    assert!(
        BigKmer::from_str(s).is_err(),
        "N must be rejected in strict from_str"
    );
    for len in [1usize, 7, 31, 32, 33, 63, 64] {
        let dna: String = (0..len)
            .map(|i| ['A', 'C', 'G', 'T'][(i * 5 + 1) % 4])
            .collect();
        let bk = BigKmer::from_dna(&dna).unwrap();
        let u = encode_kmer_bytes_u128(dna.as_bytes()).unwrap();
        let bk_lo = u128::from(bk.0[0]) | (u128::from(bk.0[1]) << 64);
        assert_eq!(bk_lo, u);
        let kb = (2 * len).div_ceil(8);
        let packed = bk.to_be_bytes_compact(kb);
        assert_eq!(BigKmer::from_be_bytes_compact(&packed, len), bk);
    }
    // Compact BE byte lexicographic order matches BigKmer numeric order.
    let a = BigKmer::from_dna(&("A".repeat(65))).unwrap();
    let b = BigKmer::from_dna(&format!("{}C{}", "A".repeat(64), "")).unwrap();
    let c = BigKmer::from_dna(&("T".repeat(65))).unwrap();
    assert!(a < b && b < c);
    let pa = a.to_be_bytes_compact(17);
    let pb = b.to_be_bytes_compact(17);
    let pc = c.to_be_bytes_compact(17);
    assert!(pa < pb && pb < pc);
}

#[test]
fn count_matches_kmc_jf_truth_and_reference_across_k() {
    let tmp_dir = tempfile::tempdir().unwrap();
    let dir = tmp_dir.path();
    let (f1, f2, _g1, reads) = setup_fixture(dir);
    let f1s = f1.to_str().unwrap();
    let f2s = f2.to_str().unwrap();

    for (k, canonical, exp_distinct, exp_total, exp_max) in KMC_JF_TRUTH {
        let out_db = dir.join(format!("db_k{k}_{}.rkdb", u8::from(canonical)));
        let out_s = out_db.to_str().unwrap();
        let ks = k.to_string();
        let mut args = vec![
            "count",
            "-k",
            ks.as_str(),
            "-i",
            f1s,
            "-i",
            f2s,
            "-o",
            out_s,
            "-t",
            "2",
        ];
        if canonical {
            args.push("-C");
        }
        let out = run_rk(&args);
        assert_rc(&out, 0, &format!("count k={k} canonical={canonical}"));

        assert_eq!(
            detect_database_file_kind(&out_db).unwrap(),
            DatabaseFileKind::LargeK,
            "large-k file must sniff as LargeK, never v2/v3"
        );
        let expected_cw: u64 = if exp_max <= u64::from(u8::MAX) {
            1
        } else if exp_max <= u64::from(u16::MAX) {
            2
        } else if exp_max <= u64::from(u32::MAX) {
            4
        } else {
            8
        };
        assert_eq!(
            std::fs::read(&out_db).unwrap().len() as u64,
            24 + exp_distinct as u64 * ((2 * k as u64).div_ceil(8) + expected_cw)
        );

        let rows = dump_db_pairs(&out_db);
        let map = rows_to_map(&rows);
        let reference = naive_count_reads(&reads, k, canonical);
        assert_eq!(
            map, reference,
            "reference mismatch k={k} canonical={canonical}"
        );
        assert_eq!(
            map.len(),
            exp_distinct,
            "KMC/JF distinct k={k} can={canonical}"
        );
        assert_eq!(map.values().sum::<u64>(), exp_total, "KMC/JF total k={k}");
        assert_eq!(
            map.values().max().copied().unwrap(),
            exp_max,
            "KMC/JF max k={k}"
        );

        let reader = LargeKReader::open(&out_db).unwrap();
        assert_eq!(reader.k(), k);
        assert_eq!(reader.canonical(), canonical);
        assert_eq!(reader.count_bytes() as u64, expected_cw);
        assert_eq!(reader.record_count() as usize, exp_distinct);

        if k == 65 && canonical {
            assert_eq!(map.get(SPOT_K65_CAN.0), Some(&SPOT_K65_CAN.1));
        }
        if k == 256 && canonical {
            assert_eq!(map.get(SPOT_K256_CAN.0), Some(&SPOT_K256_CAN.1));
        }
    }
}

#[test]
fn gzip_multithread_determinism_and_merge_sum() {
    let tmp_dir = tempfile::tempdir().unwrap();
    let dir = tmp_dir.path();
    let (f1, f2, g1, _reads) = setup_fixture(dir);
    let f1s = f1.to_str().unwrap();
    let f2s = f2.to_str().unwrap();
    let g1s = g1.to_str().unwrap();

    let db_plain_t1 = dir.join("p1_t1.rkdb");
    let db_gz_t4 = dir.join("p1_gz_t4.rkdb");
    for (inp, db, t) in [(f1s, &db_plain_t1, "1"), (g1s, &db_gz_t4, "4")] {
        assert_rc(
            &run_rk(&[
                "count",
                "-k",
                "65",
                "-C",
                "-i",
                inp,
                "-o",
                db.to_str().unwrap(),
                "-t",
                t,
            ]),
            0,
            "count plain/gz",
        );
    }
    assert_eq!(
        std::fs::read(&db_plain_t1).unwrap(),
        std::fs::read(&db_gz_t4).unwrap(),
        "plain vs gzip and t=1 vs t=4 must produce byte-identical sorted DBs"
    );

    // @list input expansion
    let list_file = dir.join("inputs.list");
    std::fs::write(&list_file, format!("{}\n{}\n", f1s, f2s)).unwrap();
    let at_arg = format!("@{}", list_file.display());
    let db_at = dir.join("at_list.rkdb");
    assert_rc(
        &run_rk(&[
            "count",
            "-k",
            "100",
            "-C",
            "-i",
            &at_arg,
            "-o",
            db_at.to_str().unwrap(),
        ]),
        0,
        "count @list",
    );

    // Merge two halves equals direct count on union.
    let h1 = dir.join("half1.rkdb");
    let h2 = dir.join("half2.rkdb");
    let merged = dir.join("merged.rkdb");
    let union_db = dir.join("union.rkdb");
    assert_rc(
        &run_rk(&[
            "count",
            "-k",
            "100",
            "-C",
            "-i",
            f1s,
            "-o",
            h1.to_str().unwrap(),
        ]),
        0,
        "half1",
    );
    assert_rc(
        &run_rk(&[
            "count",
            "-k",
            "100",
            "-C",
            "-i",
            f2s,
            "-o",
            h2.to_str().unwrap(),
        ]),
        0,
        "half2",
    );
    assert_rc(
        &run_rk(&[
            "merge",
            "-i",
            h1.to_str().unwrap(),
            h2.to_str().unwrap(),
            "-o",
            merged.to_str().unwrap(),
        ]),
        0,
        "merge two large-k halves",
    );
    assert_rc(
        &run_rk(&[
            "count",
            "-k",
            "100",
            "-C",
            "-i",
            f1s,
            "-i",
            f2s,
            "-o",
            union_db.to_str().unwrap(),
        ]),
        0,
        "direct union count",
    );
    assert_eq!(dump_db_pairs(&merged), dump_db_pairs(&union_db));
    assert_eq!(dump_db_pairs(&db_at), dump_db_pairs(&merged));

    // merge --no-clobber refuses existing destination with rc=3.
    let nc = run_rk(&[
        "merge",
        "-i",
        h1.to_str().unwrap(),
        "-i",
        h2.to_str().unwrap(),
        "-o",
        merged.to_str().unwrap(),
        "--no-clobber",
    ]);
    assert_rc(&nc, 3, "merge --no-clobber on existing file");

    // Mixed large-k and k<=64 RKDB merge must fail with rc=2.
    let small_db = dir.join("small_k31.rkdb");
    assert_rc(
        &run_rk(&[
            "count",
            "-k",
            "31",
            "-i",
            f1s,
            "-o",
            small_db.to_str().unwrap(),
        ]),
        0,
        "small count",
    );
    let mixed_out = dir.join("mixed.rkdb");
    assert_rc(
        &run_rk(&[
            "merge",
            "-i",
            h1.to_str().unwrap(),
            "-i",
            small_db.to_str().unwrap(),
            "-o",
            mixed_out.to_str().unwrap(),
        ]),
        2,
        "mixed large-k/u128 merge",
    );
    assert!(!mixed_out.exists());

    // Incompatible k among large-k inputs rejected cleanly.
    let other_k = dir.join("k65_half.rkdb");
    assert_rc(
        &run_rk(&[
            "count",
            "-k",
            "65",
            "-i",
            f1s,
            "-o",
            other_k.to_str().unwrap(),
        ]),
        0,
        "other k count",
    );
    assert!(!run_rk(&[
        "merge",
        "-i",
        h1.to_str().unwrap(),
        "-i",
        other_k.to_str().unwrap(),
        "-o",
        dir.join("incompat.rkdb").to_str().unwrap(),
    ])
    .status
    .success());
}

#[test]
fn query_positional_batch_sequence_and_db_format() {
    let tmp_dir = tempfile::tempdir().unwrap();
    let dir = tmp_dir.path();
    let (f1, _f2, _g1, reads) = setup_fixture(dir);

    for (k, canonical) in [(65usize, true), (100, false), (256, true)] {
        let db = dir.join(format!("q_k{k}_{u8}.rkdb", u8 = u8::from(canonical)));
        let ks = k.to_string();
        let mut cargs = vec![
            "count",
            "-k",
            ks.as_str(),
            "-i",
            f1.to_str().unwrap(),
            "-o",
            db.to_str().unwrap(),
            "-t",
            "2",
        ];
        if canonical {
            cargs.push("-C");
        }
        assert_rc(&run_rk(&cargs), 0, "count for query");

        let map = rows_to_map(&dump_db_pairs(&db));
        let canon_key = |s: &str| {
            if canonical {
                s.to_string().min(naive_rc(s))
            } else {
                s.to_string()
            }
        };
        let mut present_keys: Vec<String> = map.keys().take(12).cloned().collect();
        // Lowercase positional key is accepted and printed uppercase.
        let first_upper = present_keys[0].clone();
        let first_lower = present_keys.remove(0).to_ascii_lowercase();

        // Construct missing keys guaranteed absent from map.
        let mut missing: Vec<String> = Vec::new();
        let mut nonce = 0usize;
        while missing.len() < 3 {
            let mut b = vec![b'A'; k];
            let mut x = nonce;
            for slot in b.iter_mut().take(16) {
                *slot = b"ACGT"[x % 4];
                x /= 4;
            }
            nonce += 1;
            let cand = String::from_utf8(b).unwrap();
            if !map.contains_key(&canon_key(&cand)) && !missing.contains(&cand) {
                missing.push(cand);
            }
        }

        // Positional query: present + missing -> aligned line counts and 0 for missing.
        let mut tokens: Vec<String> = present_keys.clone();
        tokens.insert(0, first_lower.clone());
        tokens.extend(missing.iter().cloned());
        let token_refs: Vec<&str> = tokens.iter().map(String::as_str).collect();
        let mut qargs = vec!["query", db.to_str().unwrap()];
        qargs.extend(token_refs.iter().copied());
        let qout = run_rk(&qargs);
        assert_rc(&qout, 0, "positional query");
        let qlines: Vec<String> = String::from_utf8(qout.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(
            qlines.len(),
            tokens.len(),
            "aligned line count for positional query"
        );
        for (tok, line) in tokens.iter().zip(&qlines) {
            let key = canon_key(&tok.to_ascii_uppercase());
            if let Some(&expected_cnt) = map.get(&key) {
                let upper = tok.to_ascii_uppercase();
                assert_eq!(line, &format!("{}\t{}", upper, expected_cnt));
            } else {
                assert!(line.ends_with("\t0"), "missing key must print 0: {line}");
            }
        }
        // Lowercase key must print uppercase key.
        assert!(qlines[0].starts_with(&format!("{}\t", first_upper)));

        // Batch query with invalid tokens (N and wrong length): default zero policy emits raw + 0.
        let mut batch_tokens: Vec<String> = present_keys[..8].to_vec();
        batch_tokens.extend(missing.iter().take(2).cloned());
        batch_tokens.push("N".repeat(k));
        batch_tokens.push("ACGT".to_string());
        let batch_path = dir.join(format!("batch_{k}.txt"));
        std::fs::write(&batch_path, batch_tokens.join("\n") + "\n").unwrap();
        let bout = run_rk(&[
            "query",
            db.to_str().unwrap(),
            "-b",
            batch_path.to_str().unwrap(),
        ]);
        assert_rc(&bout, 0, "batch query");
        let blines: Vec<&str> = std::str::from_utf8(&bout.stdout).unwrap().lines().collect();
        assert_eq!(blines.len(), batch_tokens.len(), "batch aligned line count");
        for (i, line) in blines.iter().enumerate() {
            let expected = map.get(&batch_tokens[i]).copied().unwrap_or(0);
            assert_eq!(
                *line,
                format!("{}\t{}", batch_tokens[i].to_ascii_uppercase(), expected)
            );
        }
        assert!(String::from_utf8_lossy(&bout.stderr).contains("invalid_keys=2"));

        // Library UnifiedQueryReader check.
        let mut uqr =
            UnifiedQueryReader::open_with_format(db.to_str().unwrap(), false, DbFormatArg::Auto)
                .unwrap();
        assert_eq!(uqr.kmer_size_usize(), k);
        assert_eq!(uqr.query_kmer(&missing[0]).unwrap(), None);

        // --db-format rkdb accepts native large-k container; --db-format jf rejects it.
        assert_rc(
            &run_rk(&[
                "query",
                db.to_str().unwrap(),
                "--db-format",
                "rkdb",
                &present_keys[0],
            ]),
            0,
            "query --db-format rkdb on large-k",
        );
        let jf_hint = run_rk(&[
            "query",
            db.to_str().unwrap(),
            "--db-format",
            "jf",
            &present_keys[0],
        ]);
        assert!(!jf_hint.status.success());
        assert_ne!(jf_hint.status.code(), Some(101), "must not panic");

        if k == 65 {
            // Sequence mode `-s` over a FASTA file.
            let fa = dir.join("query.fa");
            std::fs::write(&fa, format!(">q1\n{}\n", reads[0])).unwrap();
            let sout = run_rk(&["query", db.to_str().unwrap(), "-s", fa.to_str().unwrap()]);
            assert_rc(&sout, 0, "query -s");
            let out_text = String::from_utf8(sout.stdout).unwrap();
            let mut got_sum: u64 = 0;
            for line in out_text.lines() {
                let (_key, cnt) = line.split_once('\t').unwrap();
                got_sum += cnt.parse::<u64>().unwrap();
            }
            // Sum over emitted windows is sum of per-window query counts.
            let expected_sum: u64 = naive_windows(&reads[0], 65)
                .into_iter()
                .map(|w| {
                    let key = if canonical {
                        let rc = naive_rc(&w);
                        w.min(rc)
                    } else {
                        w
                    };
                    map.get(&key).copied().unwrap_or(0)
                })
                .sum();
            assert_eq!(got_sum, expected_sum);
        }
    }
}

fn naive_windows(s: &str, k: usize) -> Vec<String> {
    let up = s.to_ascii_uppercase();
    let b = up.as_bytes();
    let mut out = Vec::new();
    if b.len() < k {
        return out;
    }
    for i in 0..=(b.len() - k) {
        let w = &b[i..i + k];
        if w.iter().all(|c| matches!(c, b'A' | b'C' | b'G' | b'T')) {
            out.push(String::from_utf8(w.to_vec()).unwrap());
        }
    }
    out
}

#[test]
fn histogram_info_dump_and_approximate_f1() {
    let tmp_dir = tempfile::tempdir().unwrap();
    let dir = tmp_dir.path();
    let (f1, f2, _g1, _reads) = setup_fixture(dir);
    let db = dir.join("k100_can.rkdb");
    assert_rc(
        &run_rk(&[
            "count",
            "-k",
            "100",
            "-C",
            "-i",
            f1.to_str().unwrap(),
            "-i",
            f2.to_str().unwrap(),
            "-o",
            db.to_str().unwrap(),
        ]),
        0,
        "count k=100",
    );

    // info (json + text) including k=256 u8 overflow regression coverage
    let info_json = run_rk(&["info", db.to_str().unwrap(), "--json"]);
    assert_rc(&info_json, 0, "info --json");
    let v: serde_json::Value = serde_json::from_slice(&info_json.stdout).unwrap();
    assert_eq!(v["kmer_size"], 100);
    assert_eq!(v["canonical"], true);
    assert_eq!(v["total_distinct"], 1620);
    assert_eq!(v["file_size"], std::fs::metadata(&db).unwrap().len());
    assert_eq!(v["container_format"], "RKDBK1");
    let info_txt = run_rk(&["info", db.to_str().unwrap()]);
    assert_rc(&info_txt, 0, "info text");
    let info_str = String::from_utf8(info_txt.stdout).unwrap();
    assert!(info_str.contains("kmer_size: 100"));
    assert!(info_str.contains("total_distinct: 1620"));

    let db256 = dir.join("k256_can.rkdb");
    assert_rc(
        &run_rk(&[
            "count",
            "-k",
            "256",
            "-C",
            "-i",
            f1.to_str().unwrap(),
            "-o",
            db256.to_str().unwrap(),
        ]),
        0,
        "count k256",
    );
    let info256 = run_rk(&["info", db256.to_str().unwrap(), "--json"]);
    assert_rc(&info256, 0, "info 256 json");
    let v256: serde_json::Value = serde_json::from_slice(&info256.stdout).unwrap();
    assert_eq!(v256["kmer_size"], 256);
    // Query on k=256 DB ensures kmer_size_usize works where u8 would wrap to 0.
    let first256 = dump_db_pairs(&db256)[0].0.clone();
    let q256 = run_rk(&["query", db256.to_str().unwrap(), &first256, "N"]);
    assert_rc(&q256, 0, "query k256 with invalid key");
    let qlines: Vec<&str> = std::str::from_utf8(&q256.stdout).unwrap().lines().collect();
    assert_eq!(qlines.len(), 2);

    // Exact histogram from database matches reference histogram of counts.
    let map = rows_to_map(&dump_db_pairs(&db));
    let mut expected_freq: BTreeMap<u64, u64> = BTreeMap::new();
    for &c in map.values() {
        *expected_freq.entry(c).or_insert(0) += 1;
    }
    let max_cov = *expected_freq.keys().next_back().unwrap();
    let h_db = dir.join("hist_db.tsv");
    assert_rc(
        &run_rk(&[
            "histogram",
            "--database",
            db.to_str().unwrap(),
            "-o",
            h_db.to_str().unwrap(),
        ]),
        0,
        "histogram --database",
    );
    let mut got_freq: BTreeMap<u64, u64> = BTreeMap::new();
    for line in std::fs::read_to_string(&h_db).unwrap().lines() {
        if line.trim().is_empty() {
            continue;
        }
        let (a, b) = line.split_once('\t').unwrap();
        got_freq.insert(a.parse().unwrap(), b.parse().unwrap());
    }
    for cov in 1..=max_cov {
        assert_eq!(
            got_freq.get(&cov).copied().unwrap_or(0),
            expected_freq.get(&cov).copied().unwrap_or(0),
            "bin {cov}"
        );
    }

    // Exact direct streaming histogram for k>64
    let h_direct = dir.join("hist_direct.tsv");
    assert_rc(
        &run_rk(&[
            "histogram",
            "-i",
            f1.to_str().unwrap(),
            f2.to_str().unwrap(),
            "-k",
            "100",
            "-C",
            "-o",
            h_direct.to_str().unwrap(),
        ]),
        0,
        "histogram direct k>64",
    );
    let direct_map: BTreeMap<u64, u64> = std::fs::read_to_string(&h_direct)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let (a, b) = l.split_once('\t').unwrap();
            (a.parse().unwrap(), b.parse().unwrap())
        })
        .collect();
    assert_eq!(got_freq, direct_map);

    // Approximate histogram for k=100 on an amplified synthetic dataset: F1 vs exact >= 0.95
    // (exact histogram is also verified equal to JF exact histogram in local cross-checks).
    let base_reads = fixture_reads();
    let mut big_reads = Vec::new();
    let mut seed: u64 = 0xABCDEF0123456789;
    for i in 0..2400usize {
        let mut r = base_reads[i % base_reads.len()].clone().into_bytes();
        for _ in 0..6 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let pos = (seed >> 32) as usize % r.len();
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            r[pos] = b"ACGT"[(seed >> 62) as usize];
        }
        big_reads.push(String::from_utf8(r).unwrap());
    }
    let big_fq = dir.join("big_reads.fq");
    write_fastq(&big_fq, &big_reads, 0);
    let big_counts = naive_count_reads(&big_reads, 100, true);
    let mut exact_freq: BTreeMap<u64, u64> = BTreeMap::new();
    for &c in big_counts.values() {
        *exact_freq.entry(c).or_insert(0) += 1;
    }
    let exact_total: u64 = exact_freq.values().sum();

    let approx_out_t2 = dir.join("approx_t2.tsv");
    assert_rc(
        &run_rk(&[
            "histogram",
            "--approximate",
            "-i",
            big_fq.to_str().unwrap(),
            "-k",
            "100",
            "-C",
            "--sample-bits",
            "2",
            "--resolution-bits",
            "16",
            "--max-coverage",
            "500",
            "-t",
            "2",
            "-o",
            approx_out_t2.to_str().unwrap(),
        ]),
        0,
        "approx histogram t=2",
    );
    let approx_out_t1 = dir.join("approx_t1.tsv");
    assert_rc(
        &run_rk(&[
            "histogram",
            "--approximate",
            "-i",
            big_fq.to_str().unwrap(),
            "-k",
            "100",
            "-C",
            "--sample-bits",
            "2",
            "--resolution-bits",
            "16",
            "--max-coverage",
            "500",
            "-t",
            "1",
            "-o",
            approx_out_t1.to_str().unwrap(),
        ]),
        0,
        "approx histogram t=1",
    );
    assert_eq!(
        std::fs::read(&approx_out_t2).unwrap(),
        std::fs::read(&approx_out_t1).unwrap(),
        "approximate histogram must be identical across thread counts"
    );

    let est_freq: BTreeMap<u64, u64> = std::fs::read_to_string(&approx_out_t2)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let (a, b) = l.split_once('\t').unwrap();
            (a.parse().unwrap(), b.parse().unwrap())
        })
        .collect();
    let mut inter: u64 = 0;
    let mut sum_est: u64 = 0;
    for (&cov, &f) in &est_freq {
        inter += f.min(exact_freq.get(&cov).copied().unwrap_or(0));
        sum_est += f;
    }
    let f1 = 2.0 * inter as f64 / (sum_est as f64 + exact_total as f64);
    assert!(
        f1 >= 0.95,
        "approximate histogram soft F1 {f1} below 0.95 (within 5% of exact/JF histogram)"
    );
}

#[test]
fn error_exit_codes_and_unsupported_subcommands() {
    let tmp_dir = tempfile::tempdir().unwrap();
    let dir = tmp_dir.path();
    let (f1, _f2, _g1, _reads) = setup_fixture(dir);
    let f1s = f1.to_str().unwrap();

    // k > 256 and k = 0 rejected with rc=2.
    for bad_k in ["257", "0"] {
        let out = run_rk(&[
            "count",
            "-k",
            bad_k,
            "-i",
            f1s,
            "-o",
            dir.join("bad.rkdb").to_str().unwrap(),
        ]);
        assert_rc(&out, 2, "k out of range rc=2");
        assert!(String::from_utf8_lossy(&out.stderr).contains("1..=256"));
    }

    let db65 = dir.join("k65.rkdb");
    // Unsupported flag combinations with k > 64 return rc=2 usage errors.
    let bad_flag_cases: Vec<Vec<&str>> = vec![
        vec!["-o", "-"],
        vec!["--engine", "compact", "-o", "x.rkdb"],
        vec!["--format-version", "2", "-o", "x.rkdb"],
        vec!["--compress-blocks", "-o", "x.rkdb"],
        vec!["--format", "text", "-o", "x.rkdb"],
        vec!["--no-sort", "-o", "x.rkdb"],
    ];
    for extra in bad_flag_cases {
        let mut args = vec!["count", "-k", "65", "-i", f1s];
        args.extend(extra);
        let out = run_rk(&args);
        assert_rc(&out, 2, "k>64 incompatible option must be rc=2");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("large-k")
                || String::from_utf8_lossy(&out.stderr).contains("k>64")
                || String::from_utf8_lossy(&out.stderr).contains("k <= 64"),
            "helpful large-k message expected: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_rc(
        &run_rk(&[
            "count",
            "-k",
            "65",
            "-C",
            "-i",
            f1s,
            "-o",
            db65.to_str().unwrap(),
        ]),
        0,
        "valid count -C k=65",
    );

    // Missing input file -> rc=4 and no output created.
    let missing_out = dir.join("should_not_exist.rkdb");
    let miss = run_rk(&[
        "count",
        "-k",
        "65",
        "-i",
        "/nonexistent_largek_input_xyz.fq",
        "-o",
        missing_out.to_str().unwrap(),
    ]);
    assert_rc(&miss, 4, "missing input must be rc=4");
    assert!(!missing_out.exists());

    // Unsupported subcommands fail cleanly (non-zero, no panic).
    let unsupported: Vec<Vec<String>> = vec![
        vec![
            "fuzzy-query".into(),
            db65.to_string_lossy().into_owned(),
            "AAAA".into(),
        ],
        vec![
            "algebra".into(),
            format!("sum({}, {})", db65.display(), db65.display()),
            "-o".into(),
            dir.join("alg.rkdb").to_string_lossy().into_owned(),
        ],
        vec!["stats".into(), db65.to_string_lossy().into_owned()],
        vec![
            "convert".into(),
            "--input".into(),
            db65.to_string_lossy().into_owned(),
            "--output".into(),
            dir.join("conv.rkdb").to_string_lossy().into_owned(),
        ],
    ];
    for uargs in unsupported {
        let refs: Vec<&str> = uargs.iter().map(String::as_str).collect();
        let out = run_rk(&refs);
        assert!(!out.status.success(), "expected non-zero for {uargs:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !stderr.contains("panicked"),
            "must not panic for {uargs:?}: {stderr}"
        );
    }
    assert!(!dir.join("alg.rkdb").exists());
    assert!(!dir.join("conv.rkdb").exists());

    // Truncated large-k file rejected with INPUT_INVALID (rc=4) and no partial dump output.
    let trunc = dir.join("trunc.rkdb");
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&LARGEK_MAGIC);
    bytes.extend_from_slice(&65u16.to_le_bytes());
    bytes.push(1); // canonical
    bytes.push(1); // flags
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&10u64.to_le_bytes()); // claims 10 records, body empty
    std::fs::write(&trunc, &bytes).unwrap();
    assert_eq!(
        detect_database_file_kind(&trunc).unwrap(),
        DatabaseFileKind::LargeK
    );
    let tinfo = run_rk(&["info", trunc.to_str().unwrap()]);
    assert_rc(&tinfo, 4, "truncated large-k info rc=4");
    let t_dump_target = dir.join("trunc_dump.txt");
    let tdump = run_rk(&[
        "dump",
        trunc.to_str().unwrap(),
        "-o",
        t_dump_target.to_str().unwrap(),
    ]);
    assert_rc(&tdump, 4, "truncated large-k dump rc=4");
    assert!(
        !t_dump_target.exists(),
        "corrupt input must not create dump output"
    );

    // Normal k<=64 database kind detection is untouched.
    let normal_db = dir.join("normal21.rkdb");
    assert_rc(
        &run_rk(&[
            "count",
            "-k",
            "21",
            "-i",
            f1s,
            "-o",
            normal_db.to_str().unwrap(),
        ]),
        0,
        "count k21",
    );
    assert_eq!(
        detect_database_file_kind(&normal_db).unwrap(),
        DatabaseFileKind::BinaryV3
    );
}
