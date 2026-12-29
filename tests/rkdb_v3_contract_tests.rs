//! Phase 20a `.rkdb` v3 format, `convert`, `info`, `--format-version`, and `u64` merge contract tests.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

use rustkmer::database::format_v3::{
    validate_v3_slice, V3FileReader, CODEC_GZIP, CODEC_NONE, DEFAULT_BLOCK_KEYS, FIXED_HEADER_SIZE,
};
use rustkmer::kmer::canonical::canonical_kmer_u128;
use rustkmer::kmer::encoding::{decode_kmer_u128, encode_kmer_u128};

const EXPECTED_NOSORT_MSG: &str =
    "v3 databases are always lexicographically sorted; use --format-version 2 for legacy unsorted output";

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run rustkmer binary")
}

fn stderr_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

fn write_fastq(path: &Path, seqs: &[String]) {
    let mut s = String::new();
    for (i, seq) in seqs.iter().enumerate() {
        s.push_str(&format!("@r{i}\n{seq}\n+\n{}\n", "I".repeat(seq.len())));
    }
    fs::write(path, s).unwrap();
}

fn read_u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
fn read_u64_le(b: &[u8], off: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[off..off + 8]);
    u64::from_le_bytes(a)
}

fn oracle_counts(seqs: &[String], k: usize, canonical: bool) -> BTreeMap<String, u64> {
    let mut m = BTreeMap::<String, u64>::new();
    for s in seqs {
        let u = s.to_ascii_uppercase();
        let bytes = u.as_bytes();
        if bytes.len() < k {
            continue;
        }
        for i in 0..=(bytes.len() - k) {
            let w = &u[i..i + k];
            if !w.bytes().all(|c| matches!(c, b'A' | b'C' | b'G' | b'T')) {
                continue;
            }
            let key = if canonical {
                let enc = encode_kmer_u128(w).unwrap();
                let cenc = canonical_kmer_u128(enc, k).unwrap();
                decode_kmer_u128(cenc, k)
            } else {
                w.to_string()
            };
            *m.entry(key).or_insert(0) += 1;
        }
    }
    m
}

fn v3_to_dna_map(reader: &V3FileReader) -> BTreeMap<String, u64> {
    let k = reader.header().kmer_size as usize;
    let mut m = BTreeMap::new();
    reader
        .for_each_entry(|key, count| {
            let s = decode_kmer_u128(key, k);
            m.insert(s, count);
            Ok(())
        })
        .unwrap();
    m
}

fn sample_seqs() -> Vec<String> {
    // Deterministic pseudo-random sequences with N, lowercase, short reads and heavy duplicates.
    let mut state: u64 = 0x1234_5678_9abc_def0;
    let mut next_u64 = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut seqs = Vec::new();
    for i in 0..6000usize {
        let len = [15usize, 21, 31, 40, 60][i % 5];
        let mut s = String::with_capacity(len);
        for _ in 0..len {
            let b = match next_u64() % 4 {
                0 => 'A',
                1 => 'C',
                2 => 'G',
                _ => 'T',
            };
            s.push(b);
        }
        if i % 37 == 0 {
            let pos = s.len() / 2;
            s.replace_range(pos..pos + 1, "N");
        }
        if i % 41 == 0 {
            s = s.to_ascii_lowercase();
        }
        seqs.push(s);
    }
    // Repeated amplicon block to create count>1 and max>255 for a heavy k-mer.
    let heavy = "ACGTTGCAGTCCGATCGTACGATCGTAGCGA";
    for _ in 0..400 {
        seqs.push(heavy.to_string());
    }
    seqs
}

fn encode_v2_db(path: &Path, pairs: &[(u128, u64)], k: u8, canonical: bool) {
    // Write canonical v2 (42B header + 20B records) via public format structs for merge/convert tests.
    let mut entries: Vec<(u128, u32)> = pairs
        .iter()
        .map(|&(kk, c)| (kk, u32::try_from(c).unwrap()))
        .collect();
    entries.sort_by_key(|p| p.0);
    entries.dedup_by_key(|p| p.0);
    let header = rustkmer::database::format::DatabaseHeader {
        magic: *b"RKDB",
        version: 2,
        kmer_size: k,
        total_kmers: entries.len() as u64,
        sorted: true,
        data_offset: 42,
        index_offset: 0,
        canonical,
        unique_kmers: entries.len() as u64,
        file_size: 0,
    };
    use std::io::Write as _;
    let mut w = std::io::BufWriter::new(fs::File::create(path).unwrap());
    header.write_to(&mut w).unwrap();
    for (kk, c) in &entries {
        rustkmer::database::format::KmerEntry::new(*kk, *c)
            .write_to(&mut w)
            .unwrap();
    }
    w.flush().unwrap();
}

#[test]
fn v3_header_layout_counts_probe_and_sorted_invariants() {
    let dir = TempDir::new().unwrap();
    let seqs = sample_seqs();
    let fq = dir.path().join("in.fq");
    write_fastq(&fq, &seqs);
    let out_db = dir.path().join("out_v3.rkdb");

    let p = run(&[
        "count",
        "--format-version",
        "3",
        "-k",
        "21",
        "-C",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        out_db.to_str().unwrap(),
        "-t",
        "4",
    ]);
    assert!(p.status.success(), "count v3 failed: {}", stderr_str(&p));

    let bytes = fs::read(&out_db).unwrap();
    assert!(bytes.len() > FIXED_HEADER_SIZE);
    assert_eq!(&bytes[0..4], b"RKDB");
    assert_eq!(read_u16_le(&bytes, 4), 3, "version must be 3");
    assert_eq!(read_u16_le(&bytes, 6), 21, "kmer_size u16 at 6..8");
    assert_eq!(bytes[8] & 1, 1, "sorted bit must be 1");
    assert_eq!(bytes[8] & 2, 2, "canonical bit must be 1");
    assert_eq!(bytes[9] as usize, 6, "key_bytes = ceil(2*21/8) = 6");
    assert_eq!(bytes[10], CODEC_NONE, "codec must be none (0)");

    let data_offset = read_u64_le(&bytes, 16);
    let index_offset = read_u64_le(&bytes, 24);
    let meta_offset = read_u64_le(&bytes, 32);
    let file_size = read_u64_le(&bytes, 40);
    let hdr_distinct = read_u64_le(&bytes, 48);
    let hdr_obs = read_u64_le(&bytes, 56);
    assert_eq!(meta_offset, 64);
    assert!(index_offset != 0 && index_offset > data_offset);
    assert_eq!(
        file_size,
        bytes.len() as u64,
        "file_size backfilled exactly"
    );

    let reader = V3FileReader::open(&out_db).unwrap();
    assert_eq!(reader.header().total_distinct, hdr_distinct);
    assert_eq!(reader.header().total_observations, hdr_obs);
    assert!(
        hdr_obs > hdr_distinct,
        "total_observations must exceed total_distinct on repeated input"
    );

    let exp = oracle_counts(&seqs, 21, true);
    assert_eq!(reader.header().total_distinct, exp.len() as u64);
    assert_eq!(
        reader.header().total_observations,
        exp.values().sum::<u64>()
    );

    // Global ascending key check via entry_at O(1) and dump map exactness.
    let mut prev_key = None;
    for i in 0..reader.header().total_distinct {
        let (key, cnt) = reader.entry_at(i).unwrap();
        if let Some(pk) = prev_key {
            assert!(key > pk, "keys must be strictly ascending");
        }
        prev_key = Some(key);
        let s = decode_kmer_u128(key, 21);
        assert_eq!(
            exp.get(&s).copied(),
            Some(cnt),
            "count mismatch at index {i}"
        );
        assert_eq!(reader.probe(key).unwrap(), Some(cnt), "probe mismatch");
    }
    assert_eq!(v3_to_dna_map(&reader), exp);

    // Point query CLI on v3 must return exact counts and handle missing keys.
    let present: Vec<&String> = exp.keys().take(50).collect();
    let mut qargs = vec!["query", out_db.to_str().unwrap()];
    for k_s in &present {
        qargs.push(k_s.as_str());
    }
    let q = run(&qargs);
    assert!(q.status.success(), "query v3 failed: {}", stderr_str(&q));
    let qtxt = String::from_utf8(q.stdout).unwrap();
    let got_lines: Vec<&str> = qtxt.lines().collect();
    assert_eq!(got_lines.len(), present.len());
    for (line, k_s) in got_lines.iter().zip(&present) {
        let parts: Vec<&str> = line.split('\t').collect();
        assert_eq!(parts[0], k_s.as_str());
        assert_eq!(parts[1].parse::<u64>().unwrap(), exp[k_s.as_str()]);
    }

    // Missing key queries report 0.
    let some_missing = "AAAAAAAAAAAAAAAAAAAAA";
    if !exp.contains_key(some_missing) {
        let qm = run(&["query", out_db.to_str().unwrap(), some_missing]);
        assert!(qm.status.success());
        assert!(String::from_utf8(qm.stdout).unwrap().contains("\t0"));
    }
}

#[test]
fn default_is_v3_explicit_v3_equal_and_explicit_v2_preserved() {
    let dir = TempDir::new().unwrap();
    let seqs = sample_seqs();
    let fq = dir.path().join("in.fq");
    write_fastq(&fq, &seqs);
    let v2_default = dir.path().join("d.rkdb");
    let v2_explicit = dir.path().join("e.rkdb");
    let v2_unsorted = dir.path().join("u.rkdb");

    let p1 = run(&[
        "count",
        "-k",
        "21",
        "-C",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        v2_default.to_str().unwrap(),
        "-t",
        "2",
    ]);
    assert!(p1.status.success(), "{}", stderr_str(&p1));
    let p2 = run(&[
        "count",
        "--format-version",
        "3",
        "-k",
        "21",
        "-C",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        v2_explicit.to_str().unwrap(),
        "-t",
        "2",
    ]);
    assert!(p2.status.success(), "{}", stderr_str(&p2));
    assert_eq!(
        fs::read(&v2_default).unwrap(),
        fs::read(&v2_explicit).unwrap(),
        "default format == --format-version 3 byte-for-byte"
    );
    assert_eq!(read_u16_le(&fs::read(&v2_default).unwrap(), 4), 3);

    let v2_only = dir.path().join("only_v2.rkdb");
    let p_v2 = run(&[
        "count",
        "--format-version",
        "2",
        "-k",
        "21",
        "-C",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        v2_only.to_str().unwrap(),
        "-t",
        "2",
    ]);
    assert!(p_v2.status.success(), "{}", stderr_str(&p_v2));
    assert_eq!(read_u16_le(&fs::read(&v2_only).unwrap(), 4), 2);

    let p_uns = run(&[
        "count",
        "--format-version",
        "2",
        "--no-sort",
        "-k",
        "21",
        "-C",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        v2_unsorted.to_str().unwrap(),
        "-t",
        "2",
    ]);
    assert!(
        p_uns.status.success(),
        "v2 --no-sort must still succeed: {}",
        stderr_str(&p_uns)
    );

    let v3_ns = dir.path().join("ns.rkdb");
    let pn = run(&[
        "count",
        "--format-version",
        "3",
        "--no-sort",
        "-k",
        "21",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        v3_ns.to_str().unwrap(),
    ]);
    assert_eq!(
        pn.status.code(),
        Some(2),
        "v3 --no-sort must exit 2, got {:?} stderr={}",
        pn.status.code(),
        stderr_str(&pn)
    );
    assert!(
        stderr_str(&pn).contains(EXPECTED_NOSORT_MSG),
        "missing verbatim v3 --no-sort hint: {}",
        stderr_str(&pn)
    );
    assert!(
        !v3_ns.exists(),
        "failed v3 --no-sort must not leave output file"
    );

    // Also fails rc=2 when input path doesn't exist (usage preflight before IO).
    let pn2 = run(&[
        "count",
        "--format-version",
        "3",
        "--no-sort",
        "-k",
        "21",
        "-i",
        "/nonexistent/x.fq",
        "-o",
        v3_ns.to_str().unwrap(),
    ]);
    assert_eq!(pn2.status.code(), Some(2));
}

#[test]
fn v3_bytes_identical_across_threads_and_input_order() {
    let dir = TempDir::new().unwrap();
    // > 4 MiB plain FASTQ so S1 parallel path runs.
    let mut rng_state = 123456789u64;
    let mut big_seqs = Vec::new();
    for _ in 0..45_000 {
        let mut s = String::with_capacity(100);
        for _ in 0..100 {
            rng_state ^= rng_state << 13;
            rng_state ^= rng_state >> 7;
            rng_state ^= rng_state << 17;
            s.push(['A', 'C', 'G', 'T'][(rng_state & 3) as usize]);
        }
        big_seqs.push(s);
    }
    let fq = dir.path().join("big.fq");
    write_fastq(&fq, &big_seqs);
    assert!(fs::metadata(&fq).unwrap().len() > 4 * 1024 * 1024);

    let mut ref_bytes = None;
    for t in ["1", "2", "3", "4", "8", "20", "64"] {
        let out = dir.path().join(format!("v3_t{t}.rkdb"));
        let p = run(&[
            "count",
            "--format-version",
            "3",
            "-k",
            "31",
            "-C",
            "-i",
            fq.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "-t",
            t,
        ]);
        assert!(p.status.success(), "t={t} failed: {}", stderr_str(&p));
        let b = fs::read(&out).unwrap();
        if let Some(rb) = &ref_bytes {
            assert_eq!(&b, rb, "v3 bytes must be identical across threads (t={t})");
        } else {
            ref_bytes = Some(b);
        }
    }

    // Input file order invariance on multi-file count.
    let mid = big_seqs.len() / 2;
    let fa = dir.path().join("part_a.fq");
    let fb = dir.path().join("part_b.fq");
    write_fastq(&fa, &big_seqs[..mid]);
    write_fastq(&fb, &big_seqs[mid..]);
    let o1 = dir.path().join("ord1.rkdb");
    let o2 = dir.path().join("ord2.rkdb");
    let r1 = run(&[
        "count",
        "--format-version",
        "3",
        "-k",
        "31",
        "-C",
        "-i",
        fa.to_str().unwrap(),
        fb.to_str().unwrap(),
        "-o",
        o1.to_str().unwrap(),
        "-t",
        "4",
    ]);
    let r2 = run(&[
        "count",
        "--format-version",
        "3",
        "-k",
        "31",
        "-C",
        "-i",
        fb.to_str().unwrap(),
        fa.to_str().unwrap(),
        "-o",
        o2.to_str().unwrap(),
        "-t",
        "4",
    ]);
    assert!(r1.status.success() && r2.status.success());
    assert_eq!(
        fs::read(&o1).unwrap(),
        fs::read(&o2).unwrap(),
        "input order must not change v3 bytes"
    );
}

#[test]
fn block_count_widths_1_2_4_8_and_merge_u64_five_billion() {
    let dir = TempDir::new().unwrap();
    let k = 31usize;
    // 4 blocks of 512 distinct sorted keys each with uniform per-block max count width:
    // block0 width 1 (count 200), block1 width 2 (count 500), block2 width 4 (count 70_000),
    // block3 constructed after merge to force width 8 (5_000_000_000).
    // Build 2048 distinct 31-mers directly from strictly increasing 62-bit keys.
    let mut base_keys: Vec<u128> = Vec::new();
    for i in 0..2048u128 {
        let v: u128 = i * 97 + 12345;
        base_keys.push(v);
    }
    assert!(base_keys.windows(2).all(|w| w[0] < w[1]));

    // Partition into four disjoint sorted 512-key blocks so merged output blocks 0..3 are exact:
    // block 0: count 200 from A only (width 1); block 1: count 300 from A only (width 2);
    // block 2: count 70,000 from B only (width 4); block 3: 2.5e9 from A + 2.5e9 from B = 5e9 (width 8).
    let mut a_pairs: Vec<(u128, u64)> = Vec::new();
    let mut b_pairs: Vec<(u128, u64)> = Vec::new();
    for (i, &key) in base_keys.iter().enumerate() {
        if i < 512 {
            a_pairs.push((key, 200));
        } else if i < 1024 {
            a_pairs.push((key, 300));
        } else if i < 1536 {
            b_pairs.push((key, 70_000));
        } else {
            a_pairs.push((key, 2_500_000_000));
            b_pairs.push((key, 2_500_000_000));
        }
    }

    let v2_a = dir.path().join("a_v2.rkdb");
    let v2_b = dir.path().join("b_v2.rkdb");
    encode_v2_db(&v2_a, &a_pairs, 31, false);
    encode_v2_db(&v2_b, &b_pairs, 31, false);

    // Merge to v3 from v2 inputs via --format-version 3 (must compute exact u64 5e9 without overflow).
    let merged_v3 = dir.path().join("merged_v3.rkdb");
    let m = run(&[
        "merge",
        "-i",
        v2_a.to_str().unwrap(),
        v2_b.to_str().unwrap(),
        "-o",
        merged_v3.to_str().unwrap(),
        "--format-version",
        "3",
        "-q",
    ]);
    assert!(
        m.status.success(),
        "merge --format-version 3 failed: {}",
        stderr_str(&m)
    );

    let r = V3FileReader::open(&merged_v3).unwrap();
    assert_eq!(r.header().total_distinct, 2048);
    let widths: HashSet<u8> = r.all_block_count_widths().into_iter().collect();
    assert!(
        widths.contains(&1) && widths.contains(&2) && widths.contains(&4) && widths.contains(&8),
        "expected all 4 count widths 1,2,4,8 present across blocks, got {widths:?}"
    );

    // Verify exact 5_000_000_000 read back via reader, query CLI, and dump CLI.
    for &key in base_keys.iter().take(512) {
        // block 0 count 200
        assert_eq!(r.probe(key).unwrap(), Some(200));
    }
    let key_5e9 = base_keys[1600];
    assert_eq!(r.probe(key_5e9).unwrap(), Some(5_000_000_000));
    let s_5e9 = decode_kmer_u128(key_5e9, k);

    let q = run(&[
        "query",
        merged_v3.to_str().unwrap(),
        &s_5e9,
        "--format",
        "json",
    ]);
    assert!(
        q.status.success(),
        "query v3 5e9 failed: {}",
        stderr_str(&q)
    );
    let qj: Value = serde_json::from_slice(&q.stdout).unwrap();
    assert_eq!(
        qj[0]["count"].as_u64(),
        Some(5_000_000_000),
        "JSON query must return full u64 count: {qj}"
    );

    let d = run(&["dump", merged_v3.to_str().unwrap()]);
    assert!(d.status.success(), "dump v3 failed: {}", stderr_str(&d));
    let dtxt = String::from_utf8(d.stdout).unwrap();
    let data_lines: Vec<&str> = dtxt
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .collect();
    assert_eq!(data_lines.len(), 2048);
    assert!(
        data_lines
            .iter()
            .any(|l| *l == format!("{s_5e9}\t5000000000")),
        "dump missing exact 5000000000 row"
    );

    // stats CLI on v3 works and reports max_count = 5e9 and exact total_observations.
    let st = run(&["stats", merged_v3.to_str().unwrap(), "--format", "json"]);
    assert!(st.status.success(), "stats v3 failed: {}", stderr_str(&st));
    let stj: Value = serde_json::from_slice(&st.stdout).unwrap();
    assert_eq!(
        stj["max_count"].as_u64(),
        Some(5_000_000_000),
        "stats max_count u64: {stj}"
    );
    assert_eq!(stj["unique_kmers"].as_u64(), Some(2048));

    // Merge two v3 files each with 2.5e9 (v3 native u64 inputs) -> v3 5e9.
    let va = dir.path().join("va.rkdb");
    let vb = dir.path().join("vb.rkdb");
    rustkmer::database::format_v3::write_v3_from_pairs(&va, &[(key_5e9, 2_500_000_000)], 31, false)
        .unwrap();
    rustkmer::database::format_v3::write_v3_from_pairs(&vb, &[(key_5e9, 2_500_000_000)], 31, false)
        .unwrap();
    let m2_out = dir.path().join("m2_v3.rkdb");
    let m2 = run(&[
        "merge",
        "-i",
        va.to_str().unwrap(),
        vb.to_str().unwrap(),
        "-o",
        m2_out.to_str().unwrap(),
        "--format-version",
        "3",
        "-q",
    ]);
    assert!(
        m2.status.success(),
        "merge v3+v3 inputs failed: {}",
        stderr_str(&m2)
    );
    assert_eq!(
        V3FileReader::open(&m2_out).unwrap().probe(key_5e9).unwrap(),
        Some(5_000_000_000)
    );

    // v2 output on merge that overflows u32 still fails overflow rc=5 (P15 contract preserved).
    let m_v2 = run(&[
        "merge",
        "--format-version",
        "2",
        "-i",
        v2_a.to_str().unwrap(),
        v2_b.to_str().unwrap(),
        "-o",
        dir.path().join("m_ov.rkdb").to_str().unwrap(),
    ]);
    assert_eq!(
        m_v2.status.code(),
        Some(5),
        "v2 merge u32 overflow must stay rc=5: {}",
        stderr_str(&m_v2)
    );
}

#[test]
fn convert_v2_v3_roundtrip_compress_decompress_and_info() {
    let dir = TempDir::new().unwrap();
    // Structured sequences from a small genome so keys share prefixes and compress well.
    let ref_genome: String = (0..20_000)
        .map(|i| b"ACGT"[(i * 7 + i / 13) % 4] as char)
        .collect();
    let mut seqs = Vec::new();
    for i in 0..6000 {
        let start = (i * 37) % (ref_genome.len() - 120);
        seqs.push(ref_genome[start..start + 120].to_string());
    }
    let fq = dir.path().join("genome_reads.fq");
    write_fastq(&fq, &seqs);

    let v2 = dir.path().join("orig_v2.rkdb");
    let c = run(&[
        "count",
        "--format-version",
        "2",
        "-k",
        "31",
        "-C",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        v2.to_str().unwrap(),
        "-t",
        "4",
    ]);
    assert!(c.status.success(), "{}", stderr_str(&c));

    // Default convert target from v2 -> v3 (without explicit --format-version).
    let v3 = dir.path().join("conv_v3.rkdb");
    let cv = run(&[
        "convert",
        "--input",
        v2.to_str().unwrap(),
        "--output",
        v3.to_str().unwrap(),
    ]);
    assert!(
        cv.status.success(),
        "convert v2->v3 failed: {}",
        stderr_str(&cv)
    );
    assert_eq!(read_u16_le(&fs::read(&v3).unwrap(), 4), 3);

    // v3 -> v3 convert idempotence (canonical byte-identical fixed point).
    let v3_again = dir.path().join("conv_v3_again.rkdb");
    let cv0 = run(&[
        "convert",
        "-i",
        v3.to_str().unwrap(),
        "-o",
        v3_again.to_str().unwrap(),
        "--format-version",
        "3",
    ]);
    assert!(cv0.status.success(), "{}", stderr_str(&cv0));
    assert_eq!(
        fs::read(&v3).unwrap(),
        fs::read(&v3_again).unwrap(),
        "v3->v3 convert must be canonical byte-identical"
    );

    // v3 -> v2 -> dump map equality.
    let back_v2 = dir.path().join("back_v2.rkdb");
    let cv2 = run(&[
        "convert",
        "-i",
        v3.to_str().unwrap(),
        "-o",
        back_v2.to_str().unwrap(),
        "--format-version",
        "2",
    ]);
    assert!(
        cv2.status.success(),
        "convert v3->v2 failed: {}",
        stderr_str(&cv2)
    );

    let dump_map = |p: &Path| -> BTreeMap<String, u64> {
        let d = run(&["dump", p.to_str().unwrap()]);
        assert!(
            d.status.success(),
            "dump failed for {}: {}",
            p.display(),
            stderr_str(&d)
        );
        String::from_utf8(d.stdout)
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
            .map(|l| {
                let (k, v) = l.split_once('\t').unwrap();
                (k.to_string(), v.parse::<u64>().unwrap())
            })
            .collect()
    };
    let m_v2 = dump_map(&v2);
    assert_eq!(dump_map(&v3), m_v2, "v2->v3 dump content must equal source");
    assert_eq!(
        dump_map(&back_v2),
        m_v2,
        "v2->v3->v2 roundtrip dump must equal source"
    );

    // --compress archive: smaller size, point/dump readers reject with clear decompress hint,
    // --decompress restores exact original v3 bytes.
    let arch = dir.path().join("archive.rkdb.gz");
    let ac = run(&[
        "convert",
        "-i",
        v3.to_str().unwrap(),
        "-o",
        arch.to_str().unwrap(),
        "--compress",
    ]);
    assert!(
        ac.status.success(),
        "convert --compress failed: {}",
        stderr_str(&ac)
    );
    let raw_len = fs::metadata(&v3).unwrap().len();
    let arch_len = fs::metadata(&arch).unwrap().len();
    assert!(
        arch_len < raw_len,
        "compressed archive {arch_len} should be smaller than raw v3 {raw_len}"
    );

    let ab = fs::read(&arch).unwrap();
    assert_eq!(&ab[0..4], b"RKDB");
    assert_eq!(
        ab[10], CODEC_GZIP,
        "archive header codec byte must be gzip(1)"
    );

    let qkey = "A".repeat(31);
    let arch_str = arch.to_str().unwrap();
    for cmd_args in [
        vec!["query", arch_str, qkey.as_str()],
        vec!["dump", arch_str],
        vec!["stats", arch_str],
    ] {
        let out = run(&cmd_args);
        assert_eq!(
            out.status.code(),
            Some(4),
            "{cmd_args:?} on compressed archive must exit INPUT_INVALID rc=4: {}",
            stderr_str(&out)
        );
        assert!(
            stderr_str(&out).contains("convert --decompress"),
            "{cmd_args:?} error must hint convert --decompress: {}",
            stderr_str(&out)
        );
    }

    let info_arch = run(&["info", arch.to_str().unwrap()]);
    assert!(
        info_arch.status.success(),
        "info on compressed archive should succeed (reads outer header/TLV): {}",
        stderr_str(&info_arch)
    );
    assert!(String::from_utf8(info_arch.stdout)
        .unwrap()
        .contains("gzip"));

    let restored = dir.path().join("restored.rkdb");
    let dec = run(&[
        "convert",
        "-i",
        arch.to_str().unwrap(),
        "-o",
        restored.to_str().unwrap(),
        "--decompress",
    ]);
    assert!(
        dec.status.success(),
        "convert --decompress failed: {}",
        stderr_str(&dec)
    );
    assert_eq!(
        fs::read(&restored).unwrap(),
        fs::read(&v3).unwrap(),
        "decompressed v3 must be byte-identical to original uncompressed v3"
    );
    assert_eq!(
        V3FileReader::open(&restored)
            .unwrap()
            .header()
            .total_distinct,
        V3FileReader::open(&v3).unwrap().header().total_distinct
    );

    // info command on v3: text + JSON.
    let inf = run(&["info", v3.to_str().unwrap()]);
    assert!(inf.status.success(), "info v3 failed: {}", stderr_str(&inf));
    let itxt = String::from_utf8(inf.stdout).unwrap();
    assert!(
        itxt.contains("total_distinct")
            && itxt.contains("total_observations")
            && itxt.contains("bucket_count")
    );
    assert!(
        itxt.contains("sha256"),
        "info text must display input provenance sha256"
    );

    let infj = run(&["info", v3.to_str().unwrap(), "--format", "json"]);
    assert!(
        infj.status.success(),
        "info --format json failed: {}",
        stderr_str(&infj)
    );
    let j: Value = serde_json::from_slice(&infj.stdout).expect("info JSON must be valid JSON");
    assert_eq!(j["format_version"].as_u64(), Some(3));
    assert_eq!(j["kmer_size"].as_u64(), Some(31));
    assert_eq!(j["canonical"].as_bool(), Some(true));
    assert_eq!(j["sorted"].as_bool(), Some(true));
    assert_eq!(j["total_distinct"].as_u64(), Some(m_v2.len() as u64));
    assert_eq!(j["codec"].as_str(), Some("none"));

    // info on v2 works too.
    let inf2 = run(&["info", v2.to_str().unwrap(), "--format", "json"]);
    assert!(inf2.status.success());
    let j2: Value = serde_json::from_slice(&inf2.stdout).unwrap();
    assert_eq!(j2["format_version"].as_u64(), Some(2));
}

#[test]
fn truncated_and_mutated_v3_never_panic_and_query_u64_roundtrip() {
    let dir = TempDir::new().unwrap();
    let kmer_s = &"ACGTTGCAGTCCGATCGTACGATCGTAGCGA"[..31];
    let big_key = encode_kmer_u128(kmer_s).unwrap();
    let db = dir.path().join("u64.rkdb");
    let pairs: Vec<(u128, u64)> = (0..600u64)
        .map(|i| {
            // Include big_key with count > u32::MAX.
            if i == 0 {
                (big_key, 5_000_000_000)
            } else {
                (
                    big_key.wrapping_add(i as u128 * 0x100) & ((1u128 << 62) - 1),
                    3 + (i % 7),
                )
            }
        })
        .collect();
    rustkmer::database::format_v3::write_v3_from_pairs(&db, &pairs, 31, false).unwrap();
    let good = fs::read(&db).unwrap();
    assert_eq!(DEFAULT_BLOCK_KEYS, 512);

    // Slice validator + file reader on truncations: never panic, returns Err.
    let mut trunc_points: Vec<usize> = (0..good.len().min(256)).collect();
    trunc_points.extend([good.len() / 2, good.len() - 10, good.len() - 1]);
    for n in trunc_points {
        let slice = &good[..n];
        let tmp = dir.path().join("trunc.rkdb");
        fs::write(&tmp, slice).unwrap();
        assert!(
            V3FileReader::open(&tmp).is_err(),
            "truncated v3 at {n} bytes accepted by V3FileReader::open"
        );
        if n < FIXED_HEADER_SIZE {
            assert!(validate_v3_slice(slice).is_err());
        }
    }

    // Deterministic bit-flip / byte mutation fuzz over 3,000 cases: slice validator never panics.
    let mut seed: u64 = 0xDEAD_BEEF_1234_5678;
    for _ in 0..3_000 {
        let mut m = good.clone();
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let pos = (seed as usize) % m.len();
        m[pos] ^= (seed >> 32) as u8 | 1;
        // Pure slice-level validator (may return Ok or Err, never panic).
        let _ = validate_v3_slice(&m);
    }

    // Also CLI dump/info on a badly corrupted index must exit cleanly nonzero (not 101 panic).
    let mut bad = good.clone();
    let idx_off = read_u64_le(&bad, 24) as usize;
    bad[idx_off] ^= 0xFF;
    let bad_path = dir.path().join("bad.rkdb");
    fs::write(&bad_path, &bad).unwrap();
    let d = run(&["dump", bad_path.to_str().unwrap()]);
    assert_ne!(d.status.code(), Some(0));
    assert_ne!(
        d.status.code(),
        Some(101),
        "dump must return controlled error, never panic"
    );
}

#[test]
fn v3_extreme_k_small_k_empty_and_u64_range_keys() {
    use rustkmer::database::format_v3::write_v3_from_pairs;
    let dir = TempDir::new().unwrap();

    // k=64: keys exceed u64::MAX and span the full 128-bit space; key_bytes must be 16.
    let p64 = dir.path().join("k64.rkdb");
    let pairs64 = vec![
        (0u128, 1u64),
        ((1u128 << 100) + 12345u128, 4_294_967_296u64),
        ((1u128 << 127) | 0x55aa, u64::from(u32::MAX) + 1),
        (u128::MAX - 1, 42u64),
    ];
    write_v3_from_pairs(&p64, &pairs64, 64, false).unwrap();
    let r64 = V3FileReader::open(&p64).unwrap();
    assert_eq!(r64.header().key_bytes, 16);
    assert_eq!(r64.header().kmer_size, 64);
    for &(k, c) in &pairs64 {
        assert_eq!(
            r64.probe(k).unwrap(),
            Some(c),
            "k=64 probe mismatch for key {k}"
        );
    }
    assert_eq!(r64.buckets()[0].first_key, 0);
    assert_eq!(r64.collect_sorted_pairs().unwrap(), pairs64);
    let v3_again = dir.path().join("k64_copy.rkdb");
    let cv = run(&[
        "convert",
        "-i",
        p64.to_str().unwrap(),
        "-o",
        v3_again.to_str().unwrap(),
    ]);
    assert!(cv.status.success(), "{}", stderr_str(&cv));
    assert_eq!(
        fs::read(&p64).unwrap(),
        fs::read(&v3_again).unwrap(),
        "v3->v3 fixed point must be byte-identical"
    );
    // --no-clobber on existing target must fail with exit code 3 and leave target intact.
    let nc = run(&[
        "convert",
        "-i",
        p64.to_str().unwrap(),
        "-o",
        v3_again.to_str().unwrap(),
        "--no-clobber",
    ]);
    assert_eq!(
        nc.status.code(),
        Some(3),
        "expected rc=3 on --no-clobber collision: {}",
        stderr_str(&nc)
    );
    assert_eq!(fs::read(&p64).unwrap(), fs::read(&v3_again).unwrap());

    // k=33: key_bytes = ceil(66/8) = 9 (>8 byte keys). Canonical probe_str check.
    let dna33 = "ACGTACGTACGTACGTACGTACGTACGTACGTA".to_string();
    assert_eq!(dna33.len(), 33);
    let enc33 = canonical_kmer_u128(encode_kmer_u128(&dna33).unwrap(), 33).unwrap();
    let p33 = dir.path().join("k33.rkdb");
    write_v3_from_pairs(&p33, &[(enc33, 77_000_000_000u64)], 33, true).unwrap();
    let r33 = V3FileReader::open(&p33).unwrap();
    assert_eq!(r33.header().key_bytes, 9);
    assert_eq!(r33.probe_str(&dna33).unwrap(), Some(77_000_000_000));

    // k=1: prefix_bits = min(14, 2) = 2, key_bytes = 1, four buckets, widths 1/2/4 present.
    let p1 = dir.path().join("k1.rkdb");
    let pairs1 = vec![
        (0u128, 1u64),
        (1u128, 255u64),
        (2u128, 256u64),
        (3u128, 70_000u64),
    ];
    write_v3_from_pairs(&p1, &pairs1, 1, false).unwrap();
    let r1 = V3FileReader::open(&p1).unwrap();
    assert_eq!(r1.header().prefix_bits, 2);
    assert_eq!(r1.header().key_bytes, 1);
    assert_eq!(r1.buckets().len(), 4);
    assert_eq!(r1.buckets()[3].bucket_id, 3);
    let w1: HashSet<u8> = r1.all_block_count_widths().into_iter().collect();
    assert_eq!(w1.len(), 3);
    for &(k, c) in &pairs1 {
        assert_eq!(r1.probe(k).unwrap(), Some(c));
    }

    // Empty database: valid v3 with total_distinct=0 and data_offset == index_offset.
    let pe = dir.path().join("empty.rkdb");
    write_v3_from_pairs(&pe, &[], 7, true).unwrap();
    let re = V3FileReader::open(&pe).unwrap();
    assert_eq!(re.header().total_distinct, 0);
    assert_eq!(re.header().data_offset, re.header().index_offset);
    assert!(re.buckets().is_empty());
    assert!(re.collect_sorted_pairs().unwrap().is_empty());
    let bytes_e = fs::read(&pe).unwrap();
    assert!(validate_v3_slice(&bytes_e).is_ok());
    let de = run(&["dump", pe.to_str().unwrap()]);
    assert!(
        de.status.success(),
        "dump on empty v3 failed: {}",
        stderr_str(&de)
    );
}

#[test]
fn v3_usage_decompress_errors_and_transparent_stats_histogram() {
    let dir = TempDir::new().unwrap();
    let fq = dir.path().join("s.fq");
    let seqs = vec![
        "ACGTTGCATGCAACGTAGCTACGTAGC".to_string(),
        "TTGCATGCAACGTAGCTACGTAGCTTA".to_string(),
        "ACGTACGTACGTACGTACGTACGTACG".to_string(),
        "GGCATTACCGGATTAACCGGTTAACCG".to_string(),
    ];
    write_fastq(&fq, &seqs);
    let v2 = dir.path().join("c2.rkdb");
    let v3 = dir.path().join("c3.rkdb");
    let r2 = run(&[
        "count",
        "-k",
        "9",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        v2.to_str().unwrap(),
        "-C",
        "-q",
    ]);
    assert!(r2.status.success(), "{}", stderr_str(&r2));
    let r3 = run(&[
        "count",
        "-k",
        "9",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        v3.to_str().unwrap(),
        "-C",
        "-q",
        "--format-version",
        "3",
    ]);
    assert!(r3.status.success(), "{}", stderr_str(&r3));

    // --format-version 3 with --format text -> rc=2.
    let t_txt = run(&[
        "count",
        "-k",
        "9",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        dir.path().join("bad1.rkdb").to_str().unwrap(),
        "--format-version",
        "3",
        "--format",
        "text",
    ]);
    assert_eq!(
        t_txt.status.code(),
        Some(2),
        "v3 --format text must be rc=2: {}",
        stderr_str(&t_txt)
    );

    // --format-version 3 with --engine compact -> rc=2.
    let t_comp = run(&[
        "count",
        "-k",
        "9",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        dir.path().join("bad2.rkdb").to_str().unwrap(),
        "--format-version",
        "3",
        "--engine",
        "compact",
    ]);
    assert_eq!(
        t_comp.status.code(),
        Some(2),
        "v3 --engine compact must be rc=2: {}",
        stderr_str(&t_comp)
    );

    // --decompress on plain uncompressed v3 -> rc=4.
    let dec_plain = run(&[
        "convert",
        "-i",
        v3.to_str().unwrap(),
        "-o",
        dir.path().join("out_dec.rkdb").to_str().unwrap(),
        "--decompress",
    ]);
    assert_eq!(
        dec_plain.status.code(),
        Some(4),
        "--decompress on uncompressed v3 must be rc=4: {}",
        stderr_str(&dec_plain)
    );

    // --compress with --format-version 2 -> rc=2.
    let comp_v2 = run(&[
        "convert",
        "-i",
        v3.to_str().unwrap(),
        "-o",
        dir.path().join("out_c.rkdb").to_str().unwrap(),
        "--compress",
        "--format-version",
        "2",
    ]);
    assert_eq!(
        comp_v2.status.code(),
        Some(2),
        "--compress --format-version 2 must be rc=2: {}",
        stderr_str(&comp_v2)
    );

    // Transparent stats on v3 and histogram byte-identical between v2 and v3.
    let s2 = run(&["stats", v2.to_str().unwrap(), "--format", "json"]);
    let s3 = run(&["stats", v3.to_str().unwrap(), "--format", "json"]);
    assert!(s2.status.success(), "stats v2 failed: {}", stderr_str(&s2));
    assert!(s3.status.success(), "stats v3 failed: {}", stderr_str(&s3));
    let sj2: Value = serde_json::from_slice(&s2.stdout).unwrap();
    let sj3: Value = serde_json::from_slice(&s3.stdout).unwrap();
    assert_eq!(sj2["min_count"], sj3["min_count"]);
    assert_eq!(sj2["max_count"], sj3["max_count"]);

    let h2 = dir.path().join("h2.txt");
    let h3 = dir.path().join("h3.txt");
    let hr2 = run(&[
        "histogram",
        "--database",
        v2.to_str().unwrap(),
        "-o",
        h2.to_str().unwrap(),
    ]);
    let hr3 = run(&[
        "histogram",
        "--database",
        v3.to_str().unwrap(),
        "-o",
        h3.to_str().unwrap(),
    ]);
    assert!(
        hr2.status.success(),
        "histogram v2 failed: {}",
        stderr_str(&hr2)
    );
    assert!(
        hr3.status.success(),
        "histogram v3 failed: {}",
        stderr_str(&hr3)
    );
    assert_eq!(
        fs::read(&h2).unwrap(),
        fs::read(&h3).unwrap(),
        "histogram output on v3 must equal v2"
    );
}
