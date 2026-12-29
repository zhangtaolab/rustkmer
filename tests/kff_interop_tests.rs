//! Offline KFF v1 interoperability contract tests (KMC 3.2.4 `.kff` fixtures + RK KFF writer).
//!
//! Fixtures under `tests/fixtures/interop/` were produced by real KMC 3.2.4 (`-okff`), and their
//! truth TSVs by `kmc_tools transform <file.kff> dump`. These tests run on CI without KMC installed;
//! when `kmc_tools` is present locally, an extra cross-check validates RK-written `.kff` with KMC's
//! own reader.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rustkmer::database::jf_format::read_jf_pairs;
use rustkmer::database::kff_format::{
    is_kff_magic, read_kff_header, read_kff_pairs, write_kff_file,
};
use rustkmer::database::kmc_format::read_kmc_pairs;
use rustkmer::database::pairs_io::read_db_pairs_u64;
use rustkmer::database::reader::DatabaseReader;
use rustkmer::database::text_reader::{
    detect_database_file_kind, resolve_db_kind, DatabaseFileKind, DbFormatArg,
};
use rustkmer::database::UnifiedQueryReader;
use rustkmer::io::atomic::OverwritePolicy;
use rustkmer::kmer::canonical::canonical_kmer_u128;
use rustkmer::kmer::encoding::{decode_kmer_u128, encode_kmer_bytes_u128};
use serde_json::Value;

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/interop")
}

fn fx(name: &str) -> PathBuf {
    fixture_dir().join(name)
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(args)
        .output()
        .expect("failed to spawn rustkmer binary")
}

fn assert_ok(out: &Output, ctx: &str) {
    assert!(
        out.status.success(),
        "{ctx} failed with status {:?}:\nstdout={}\nstderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn read_truth(file: &str) -> Vec<(String, u64)> {
    let s = std::fs::read_to_string(fx(file)).unwrap();
    let mut v: Vec<(String, u64)> = s
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let (a, b) = l.split_once('\t').expect("truth line TAB separated");
            (a.to_string(), b.parse::<u64>().unwrap())
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn to_str_map(pairs: &[(u128, u64)], k: usize) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = pairs
        .iter()
        .map(|&(key, c)| (decode_kmer_u128(key, k), c))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn parse_pairs_lines(text: &str) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let mut it = l.split_whitespace();
            let a = it.next().unwrap().to_string();
            let b = it.next().unwrap().parse::<u64>().unwrap();
            (a, b)
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn read_histogram_tsv(path: &Path) -> BTreeMap<u64, u64> {
    let s = std::fs::read_to_string(path).unwrap();
    let mut m = BTreeMap::new();
    for l in s.lines() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let mut it = l.split_whitespace();
        let cov: u64 = it.next().unwrap().parse().unwrap();
        let freq: u64 = it.next().unwrap().parse().unwrap();
        if freq > 0 {
            m.insert(cov, freq);
        }
    }
    m
}

fn expected_histogram(truth: &[(String, u64)]) -> BTreeMap<u64, u64> {
    let mut m = BTreeMap::new();
    for &(_, c) in truth {
        *m.entry(c).or_insert(0) += 1;
    }
    m
}

#[test]
fn kff_magic_sniff_and_format_resolution() {
    assert!(is_kff_magic(b"KFF\x01\x00\x1b\x01\x01"));
    assert!(!is_kff_magic(b"KMCP"));
    assert!(!is_kff_magic(b"RKDB"));
    assert!(!is_kff_magic(b"KF"));

    let p = fx("kff_k21_c.kff");
    assert_eq!(
        detect_database_file_kind(&p).unwrap(),
        DatabaseFileKind::Kff
    );
    assert_eq!(
        resolve_db_kind(&p, DbFormatArg::Auto).unwrap(),
        DatabaseFileKind::Kff
    );
    assert_eq!(
        resolve_db_kind(&p, DbFormatArg::Kff).unwrap(),
        DatabaseFileKind::Kff
    );
    for bad_hint in [DbFormatArg::Kmc, DbFormatArg::Jf, DbFormatArg::Rkdb] {
        let err = resolve_db_kind(&p, bad_hint).unwrap_err();
        assert_eq!(err.exit_code(), Some(4));
    }

    // Renamed non-KFF file with .kff extension must not be misdetected by extension alone.
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("fake.kff");
    std::fs::write(&fake, b"not a kff database at all\n").unwrap();
    assert!(detect_database_file_kind(&fake).is_err());
}

#[test]
fn kff_fixtures_read_exact_truth_and_cross_format_equality() {
    let cases = [
        ("kff_k21_c.kff", 21usize, true, 4u64),
        ("kff_k31_nc.kff", 31usize, false, 4u64),
        ("kff_k21_c_cw1.kff", 21usize, true, 1u64),
    ];
    for (fname, k, canonical, cw) in cases {
        let path = fx(fname);
        let hdr = read_kff_header(&path).unwrap();
        assert_eq!(hdr.k as usize, k);
        assert_eq!(hdr.canonical, canonical);
        assert_eq!(hdr.counter_size, cw);
        assert_eq!(hdr.encoding, 0x1b);

        let (hdr2, pairs) = read_kff_pairs(&path).unwrap();
        assert_eq!(hdr2, hdr);
        let truth = read_truth(&fname.replace(".kff", ".truth.tsv"));
        assert_eq!(to_str_map(&pairs, k), truth, "truth mismatch for {fname}");
        assert_eq!(hdr.total_kmers, pairs.len() as u64);
        assert!(
            pairs.windows(2).all(|w| w[0].0 < w[1].0),
            "keys not strictly ascending"
        );
        assert_eq!(
            read_db_pairs_u64(&path).unwrap(),
            pairs,
            "pairs_io read mismatch"
        );

        if canonical {
            for &(key, _) in &pairs {
                assert_eq!(canonical_kmer_u128(key, k).unwrap(), key);
            }
        }

        // Readers and UnifiedQueryReader backends match expected lookups.
        let dr = DatabaseReader::open(&path, true).unwrap();
        assert_eq!(dr.header().kmer_size as usize, k);
        assert_eq!(dr.header().canonical, canonical);
        let mut qr = UnifiedQueryReader::open(path.to_str().unwrap(), true).unwrap();
        let mut uqr = UnifiedQueryReader::open(path.to_str().unwrap(), true).unwrap();
        for (s, c) in truth.iter().step_by(97) {
            assert_eq!(
                dr.query_kmer(s).unwrap(),
                Some(*c),
                "DatabaseReader query {s}"
            );
            assert_eq!(
                qr.query_kmer(s).unwrap(),
                Some(*c),
                "UnifiedQueryReader query {s}"
            );
            let lookup = if canonical {
                decode_kmer_u128(
                    canonical_kmer_u128(encode_kmer_bytes_u128(s.as_bytes()).unwrap(), k).unwrap(),
                    k,
                )
            } else {
                s.clone()
            };
            assert_eq!(uqr.query_kmer(&lookup).unwrap(), Some(*c));
        }
    }

    // Cross-format equivalence: KMC KFF and KMC .kmc pair files from the same input agree exactly.
    let (_, kff_pairs) = read_kff_pairs(&fx("kff_k21_c.kff")).unwrap();
    let (_, kmc_pairs) = read_kmc_pairs(&fx("kmc_k21_c.kmc_pre")).unwrap();
    let (_, jf_pairs) = read_jf_pairs(&fx("jf_k21_c.jf")).unwrap();
    assert_eq!(kff_pairs, kmc_pairs);
    assert_eq!(kff_pairs, jf_pairs);

    // Non-canonical KFF stores forward-strand keys (not canonicalized) with exact counts.
    let (_, nc_pairs) = read_kff_pairs(&fx("kff_k31_nc.kff")).unwrap();
    let nc_map: HashMap<String, u64> = to_str_map(&nc_pairs, 31).into_iter().collect();
    let mut saw_forward_ne_rc = false;
    for (s, c) in &nc_map {
        let enc = encode_kmer_bytes_u128(s.as_bytes()).unwrap();
        let found = nc_pairs.binary_search_by_key(&enc, |p| p.0).unwrap();
        assert_eq!(nc_pairs[found].1, *c);
        let rc = canonical_kmer_u128(enc, 31).unwrap();
        if decode_kmer_u128(rc, 31) != *s {
            saw_forward_ne_rc = true;
        }
    }
    assert!(saw_forward_ne_rc);
}

#[test]
fn kff_cli_query_histogram_info_stats_dump_and_mismatch() {
    for (fname, flag_k, flag_c) in [
        ("kff_k21_c.kff", 21usize, true),
        ("kff_k31_nc.kff", 31usize, false),
    ] {
        let path = fx(fname);
        let qpath = path.to_str().unwrap();
        let truth = read_truth(&fname.replace(".kff", ".truth.tsv"));
        let tmap: HashMap<&str, u64> = truth.iter().map(|(s, c)| (s.as_str(), *c)).collect();

        // Sample present keys + guaranteed-absent keys (k-mer of homopolymer unlikely present, verify in map).
        let mut queries: Vec<String> = truth.iter().step_by(101).map(|(s, _)| s.clone()).collect();
        let mut expected: Vec<u64> = queries.iter().map(|s| tmap[s.as_str()]).collect();
        for ch in ['A', 'C', 'G', 'T'] {
            let s = String::from_iter(std::iter::repeat_n(ch, flag_k));
            if !tmap.contains_key(s.as_str()) {
                queries.push(s);
                expected.push(0);
            }
        }

        let mut qargs: Vec<&str> = vec!["query", qpath, "--db-format", "kff"];
        for q in &queries {
            qargs.push(q);
        }
        let out = run_cli(&qargs);
        assert_ok(&out, "query kff");
        let got: Vec<u64> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .map(|l| l.split_whitespace().last().unwrap().parse::<u64>().unwrap())
            .collect();
        assert_eq!(got, expected, "query counts mismatch for {fname}");

        // Explicit format mismatch contract: --db-format kmc / jf on .kff fails rc=4 like jf/kmc mismatch.
        let sample_key = queries[0].as_str();
        for bad in ["kmc", "jf", "rkdb"] {
            let bad_out = run_cli(&["query", qpath, sample_key, "--db-format", bad]);
            assert_eq!(
                bad_out.status.code(),
                Some(4),
                "query --db-format {bad} on .kff must return rc=4"
            );
        }
        for kmc_jf in [fx("kmc_k21_c.kmc_pre"), fx("jf_k21_c.jf")] {
            let bad_out = run_cli(&[
                "query",
                kmc_jf.to_str().unwrap(),
                sample_key,
                "--db-format",
                "kff",
            ]);
            assert_eq!(bad_out.status.code(), Some(4));
        }

        let dir = tempfile::tempdir().unwrap();
        let hist_path = dir.path().join("hist.tsv");
        assert_ok(
            &run_cli(&[
                "histogram",
                "--database",
                qpath,
                "-o",
                hist_path.to_str().unwrap(),
            ]),
            "histogram kff",
        );
        assert_eq!(read_histogram_tsv(&hist_path), expected_histogram(&truth));

        let info_out = run_cli(&["info", qpath, "--json"]);
        assert_ok(&info_out, "info kff");
        let iv: Value = serde_json::from_slice(&info_out.stdout).unwrap();
        assert_eq!(iv["kmer_size"].as_u64().unwrap(), flag_k as u64);
        assert_eq!(iv["canonical"].as_bool().unwrap(), flag_c);
        assert_eq!(iv["total_distinct"].as_u64().unwrap(), truth.len() as u64);
        assert_eq!(iv["container_format"].as_str().unwrap(), "kff");
        assert_eq!(
            run_cli(&["info", qpath, "--db-format", "kmc"])
                .status
                .code(),
            Some(4)
        );

        let dump_path = dir.path().join("dump.txt");
        assert_ok(
            &run_cli(&["dump", qpath, "-o", dump_path.to_str().unwrap()]),
            "dump kff",
        );
        assert_eq!(
            parse_pairs_lines(&std::fs::read_to_string(&dump_path).unwrap()),
            truth
        );

        let stats_path = dir.path().join("stats.json");
        assert_ok(
            &run_cli(&[
                "stats",
                qpath,
                "-f",
                "json",
                "-o",
                stats_path.to_str().unwrap(),
            ]),
            "stats kff",
        );
        let sv: Value =
            serde_json::from_str(&std::fs::read_to_string(&stats_path).unwrap()).unwrap();
        assert_eq!(sv["unique_kmers"].as_u64().unwrap(), truth.len() as u64);
        assert_eq!(sv["kmer_size"].as_u64().unwrap(), flag_k as u64);
        assert_eq!(sv["canonical"].as_bool().unwrap(), flag_c);
    }
}

#[test]
fn kff_convert_flows_and_no_clobber_and_usage_errors() {
    let path = fx("kff_k21_c.kff");
    let pstr = path.to_str().unwrap();
    let truth = read_truth("kff_k21_c.truth.tsv");
    let expected_pairs: Vec<(u128, u64)> = {
        let mut v: Vec<(u128, u64)> = truth
            .iter()
            .map(|(s, c)| (encode_kmer_bytes_u128(s.as_bytes()).unwrap(), *c))
            .collect();
        v.sort_unstable_by_key(|p| p.0);
        v
    };

    let dir = tempfile::tempdir().unwrap();
    let out_rk3 = dir.path().join("out_v3.rkdb");
    let out_rk2 = dir.path().join("out_v2.rkdb");
    let out_jf = dir.path().join("out.jf");
    assert_ok(
        &run_cli(&["convert", "-i", pstr, "-o", out_rk3.to_str().unwrap()]),
        "kff->rkdb v3",
    );
    assert_ok(
        &run_cli(&[
            "convert",
            "-i",
            pstr,
            "-o",
            out_rk2.to_str().unwrap(),
            "--format-version",
            "2",
        ]),
        "kff->rkdb v2",
    );
    assert_ok(
        &run_cli(&["convert", "-i", pstr, "-o", out_jf.to_str().unwrap()]),
        "kff->jf",
    );
    assert_eq!(read_db_pairs_u64(&out_rk3).unwrap(), expected_pairs);
    assert_eq!(read_db_pairs_u64(&out_rk2).unwrap(), expected_pairs);
    assert_eq!(read_jf_pairs(&out_jf).unwrap().1, expected_pairs);

    // .rkdb -> .kff via auto extension, and --output-format kff on non-.kff filename.
    let kff_auto = dir.path().join("from_rk.kff");
    let kff_flag = dir.path().join("from_rk_container.dat");
    assert_ok(
        &run_cli(&[
            "convert",
            "-i",
            out_rk3.to_str().unwrap(),
            "-o",
            kff_auto.to_str().unwrap(),
        ]),
        "rkdb->kff auto extension",
    );
    assert_ok(
        &run_cli(&[
            "convert",
            "-i",
            out_jf.to_str().unwrap(),
            "-o",
            kff_flag.to_str().unwrap(),
            "--output-format",
            "kff",
        ]),
        "jf->kff --output-format kff",
    );
    for kp in [&kff_auto, &kff_flag] {
        assert_eq!(
            detect_database_file_kind(kp).unwrap(),
            DatabaseFileKind::Kff
        );
        assert_eq!(read_kff_pairs(kp).unwrap().1, expected_pairs);
        let bytes = std::fs::read(kp).unwrap();
        assert_eq!(&bytes[bytes.len() - 3..], b"KFF", "trailing KFF signature");
    }

    // .kff -> .kff self convert round-trip (100% key/count fidelity).
    let self_kff = dir.path().join("self.kff");
    assert_ok(
        &run_cli(&[
            "convert",
            "-i",
            path.to_str().unwrap(),
            "-o",
            self_kff.to_str().unwrap(),
            "--output-format",
            "kff",
        ]),
        "kff->kff convert",
    );
    assert_eq!(read_kff_pairs(&self_kff).unwrap().1, expected_pairs);

    // KMC .kmc pair -> .kff -> .rkdb round-trip.
    let from_kmc_kff = dir.path().join("from_kmc.kff");
    assert_ok(
        &run_cli(&[
            "convert",
            "-i",
            fx("kmc_k21_c.kmc_pre").to_str().unwrap(),
            "-o",
            from_kmc_kff.to_str().unwrap(),
        ]),
        "kmc->kff convert",
    );
    assert_eq!(read_kff_pairs(&from_kmc_kff).unwrap().1, expected_pairs);

    // Non-canonical .kff -> .kff round-trip preserves forward orientation.
    let nc_in = fx("kff_k31_nc.kff");
    let nc_out = dir.path().join("nc_copy.kff");
    assert_ok(
        &run_cli(&[
            "convert",
            "-i",
            nc_in.to_str().unwrap(),
            "-o",
            nc_out.to_str().unwrap(),
        ]),
        "non-canonical kff->kff",
    );
    assert_eq!(
        read_kff_pairs(&nc_out).unwrap().1,
        read_kff_pairs(&nc_in).unwrap().1
    );
    let (_, nc_hdr_pairs) = read_kff_pairs(&nc_out).unwrap();
    assert!(!nc_hdr_pairs.is_empty());

    // --no-clobber -> rc=3 and existing output untouched.
    let before = std::fs::read(&kff_auto).unwrap();
    let nc = run_cli(&[
        "convert",
        "-i",
        out_rk3.to_str().unwrap(),
        "-o",
        kff_auto.to_str().unwrap(),
        "--no-clobber",
    ]);
    assert_eq!(nc.status.code(), Some(3));
    assert_eq!(std::fs::read(&kff_auto).unwrap(), before);

    // Usage errors (rc=2) for invalid flag combinations and unknown output-format.
    for extra in [
        &["--compress"][..],
        &["--decompress"][..],
        &["--format-version", "3"][..],
        &["--compress-blocks"][..],
    ] {
        let x_path = dir.path().join("x.kff");
        let mut args = vec![
            "convert",
            "-i",
            pstr,
            "-o",
            x_path.to_str().unwrap(),
            "--output-format",
            "kff",
        ];
        args.extend_from_slice(extra);
        assert_eq!(
            run_cli(&args).status.code(),
            Some(2),
            "expected rc=2 for {extra:?}"
        );
    }
    assert_eq!(
        run_cli(&[
            "convert",
            "-i",
            pstr,
            "-o",
            dir.path().join("y.out").to_str().unwrap(),
            "--output-format",
            "not_a_format",
        ])
        .status
        .code(),
        Some(2)
    );

    // Explicit --output-format rkdb overrides .kff extension.
    let rk_named_kff = dir.path().join("actually_rkdb.kff");
    assert_ok(
        &run_cli(&[
            "convert",
            "-i",
            pstr,
            "-o",
            rk_named_kff.to_str().unwrap(),
            "--output-format",
            "rkdb",
        ]),
        "explicit rkdb overrides .kff extension",
    );
    assert_ne!(
        detect_database_file_kind(&rk_named_kff).unwrap(),
        DatabaseFileKind::Kff
    );
}

#[test]
fn kff_writer_roundtrip_edge_cases() {
    let dir = tempfile::tempdir().unwrap();

    // Empty set round-trip.
    let empty_p = dir.path().join("empty.kff");
    write_kff_file(&empty_p, 21, true, &[], OverwritePolicy::AllowOverwrite).unwrap();
    let (eh, ep) = read_kff_pairs(&empty_p).unwrap();
    assert_eq!(eh.k, 21);
    assert_eq!(eh.counter_size, 4);
    assert!(ep.is_empty());

    // Duplicate keys, unsorted input, zero counts, and u64 counts > u32::MAX (8-byte counter).
    let k: u16 = 64;
    let s1 = b"ACGTTGCAACGTTGCAACGTTGCAACGTTGCAACGTTGCAACGTTGCAACGTTGCAACGTTGCA";
    assert_eq!(s1.len(), 64);
    let k1 = encode_kmer_bytes_u128(s1).unwrap();
    let k2 = k1 ^ 0x5; // small key variation within 2*k bits
    let input = vec![
        (k2, 10u64),
        (k1, 5_000_000_001u64),
        (k2, 7u64),
        (k1, 0u64),
        (u128::MAX, 1u64), // tests full 128-bit top bits for k=64
    ];
    let big_p = dir.path().join("big64.kff");
    write_kff_file(&big_p, k, false, &input, OverwritePolicy::AllowOverwrite).unwrap();
    let (bh, bp) = read_kff_pairs(&big_p).unwrap();
    assert_eq!(bh.counter_size, 8);
    let mut expected_big = vec![(k1, 5_000_000_001u64), (k2, 17u64), (u128::MAX, 1u64)];
    expected_big.sort_unstable_by_key(|p| p.0);
    assert_eq!(bp, expected_big);

    // Canonical=true canonicalizes non-canonical forward input keys and merges duplicates.
    let seq_a = b"ACGTTGCAACGTTGCAACGT"; // k=20
    let k_enc_a = encode_kmer_bytes_u128(seq_a).unwrap();
    let canon_a = canonical_kmer_u128(k_enc_a, 20).unwrap();
    let canon_p = dir.path().join("canonize.kff");
    write_kff_file(
        &canon_p,
        20,
        true,
        &[(k_enc_a, 3), (k_enc_a, 4)],
        OverwritePolicy::AllowOverwrite,
    )
    .unwrap();
    let (ch, cp) = read_kff_pairs(&canon_p).unwrap();
    assert!(ch.canonical);
    assert_eq!(cp, vec![(canon_a, 7)]);

    // NoClobber via library API -> error with exit_code 3.
    let nc_err = write_kff_file(&canon_p, 20, true, &cp, OverwritePolicy::NoClobber).unwrap_err();
    assert_eq!(nc_err.exit_code(), Some(3));

    // k out of range rejected cleanly.
    assert!(write_kff_file(
        &dir.path().join("k0.kff"),
        0,
        true,
        &[],
        OverwritePolicy::AllowOverwrite
    )
    .is_err());
    assert!(write_kff_file(
        &dir.path().join("k65.kff"),
        65,
        true,
        &[],
        OverwritePolicy::AllowOverwrite
    )
    .is_err());
}

fn pack_seq_bases(seq: &[u8], enc_byte: u8) -> Vec<u8> {
    let codes = [
        enc_byte >> 6,
        (enc_byte >> 4) & 3,
        (enc_byte >> 2) & 3,
        enc_byte & 3,
    ];
    let bits = 2 * seq.len();
    let nbytes = bits.div_ceil(8);
    let mut out = vec![0u8; nbytes];
    for (i, &ch) in seq.iter().enumerate() {
        let base_idx = match ch {
            b'A' => 0,
            b'C' => 1,
            b'G' => 2,
            b'T' => 3,
            _ => panic!("bad test base"),
        };
        let code = codes[base_idx];
        let lsb_bit = bits - 2 * (i + 1);
        for b in 0..2 {
            if (code >> b) & 1 != 0 {
                let bit_pos = lsb_bit + b;
                let byte_idx = nbytes - 1 - (bit_pos >> 3);
                let bit_off = bit_pos & 7;
                out[byte_idx] |= 1 << bit_off;
            }
        }
    }
    out
}

fn push_v_sec(out: &mut Vec<u8>, vars: &[(&[u8], u64)]) {
    out.push(b'v');
    out.extend_from_slice(&(vars.len() as u64).to_be_bytes());
    for &(name, val) in vars {
        out.extend_from_slice(name);
        out.push(0);
        out.extend_from_slice(&val.to_be_bytes());
    }
}

#[test]
fn kff_multi_kmer_blocks_and_custom_encoding_decode() {
    // Case A: k=3, max=4 (1-byte n per block), data_size=2, multi-kmer overlapping blocks.
    let mut file = Vec::new();
    file.extend_from_slice(b"KFF\x01\x00\x1b\x01\x00"); // C=0 (non-canonical)
    file.extend_from_slice(&0u32.to_be_bytes()); // free_size=0

    let v_start = file.len() as u64;
    push_v_sec(
        &mut file,
        &[(b"k", 3), (b"max", 4), (b"data_size", 2), (b"ordered", 1)],
    );
    let r_start = file.len() as u64;
    file.push(b'r');
    file.extend_from_slice(&2u64.to_be_bytes()); // 2 blocks

    // Block 1: 4 kmers from "ACGTTG" -> ACG, CGT, GTT, TTG with counts 1, 300, 7, 65535.
    file.push(4u8);
    file.extend_from_slice(&pack_seq_bases(b"ACGTTG", 0x1b));
    for c in [1u16, 300, 7, 65535] {
        file.extend_from_slice(&c.to_be_bytes());
    }
    // Block 2: 2 kmers from "GGCA" -> GGC, GCA with counts 258, 42.
    file.push(2u8);
    file.extend_from_slice(&pack_seq_bases(b"GGCA", 0x1b));
    for c in [258u16, 42] {
        file.extend_from_slice(&c.to_be_bytes());
    }

    let pos_i = file.len() as u64;
    let index_end = pos_i + 35;
    file.push(b'i');
    file.extend_from_slice(&2u64.to_be_bytes());
    file.push(b'v');
    file.extend_from_slice(&(v_start as i64 - index_end as i64).to_be_bytes());
    file.push(b'r');
    file.extend_from_slice(&(r_start as i64 - index_end as i64).to_be_bytes());
    file.extend_from_slice(&0i64.to_be_bytes());
    push_v_sec(
        &mut file,
        &[
            (b"first_index", pos_i),
            (b"min_count", 1),
            (b"max_count", 65535),
            (b"counter_size", 2),
            (b"footer_size", 0),
        ],
    );
    file.extend_from_slice(b"KFF");

    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("multi_block.kff");
    std::fs::write(&p, &file).unwrap();

    let (hdr, pairs) = read_kff_pairs(&p).unwrap();
    assert_eq!(hdr.k, 3);
    assert!(!hdr.canonical);
    let mut expected = vec![
        (encode_kmer_bytes_u128(b"ACG").unwrap(), 1u64),
        (encode_kmer_bytes_u128(b"CGT").unwrap(), 300u64),
        (encode_kmer_bytes_u128(b"GTT").unwrap(), 7u64),
        (encode_kmer_bytes_u128(b"TTG").unwrap(), 65535u64),
        (encode_kmer_bytes_u128(b"GGC").unwrap(), 258u64),
        (encode_kmer_bytes_u128(b"GCA").unwrap(), 42u64),
    ];
    expected.sort_unstable_by_key(|x| x.0);
    assert_eq!(pairs, expected);

    // Case B: custom encoding byte 0x2d -> A=0, C=2, G=3, T=1 (2-bit codes permuted), max=1, data_size=1.
    let mut f2 = Vec::new();
    f2.extend_from_slice(b"KFF\x01\x00\x2d\x01\x01");
    f2.extend_from_slice(&0u32.to_be_bytes());
    push_v_sec(
        &mut f2,
        &[(b"k", 2), (b"max", 1), (b"data_size", 1), (b"ordered", 1)],
    );
    let r2_start = f2.len() as u64;
    f2.push(b'r');
    f2.extend_from_slice(&2u64.to_be_bytes());
    // Kmer "GC" count 42, then kmer "CT" count 99 (sorted by file encoding value).
    for (s, c) in [(b"GC".as_slice(), 42u8), (b"CT".as_slice(), 99u8)] {
        f2.extend_from_slice(&pack_seq_bases(s, 0x2d));
        f2.push(c);
    }
    let pos_i2 = f2.len() as u64;
    let idx_end2 = pos_i2 + 35;
    f2.push(b'i');
    f2.extend_from_slice(&2u64.to_be_bytes());
    f2.push(b'v');
    f2.extend_from_slice(&(12i64 - idx_end2 as i64).to_be_bytes());
    f2.push(b'r');
    f2.extend_from_slice(&(r2_start as i64 - idx_end2 as i64).to_be_bytes());
    f2.extend_from_slice(&0i64.to_be_bytes());
    push_v_sec(&mut f2, &[(b"footer_size", 0)]);
    f2.extend_from_slice(b"KFF");

    let p2 = dir.path().join("custom_enc.kff");
    std::fs::write(&p2, &f2).unwrap();
    let (_, pairs2) = read_kff_pairs(&p2).unwrap();
    let mut exp2 = vec![
        (encode_kmer_bytes_u128(b"GC").unwrap(), 42u64),
        (encode_kmer_bytes_u128(b"CT").unwrap(), 99u64),
    ];
    exp2.sort_unstable_by_key(|x| x.0);
    assert_eq!(pairs2, exp2);

    // Corrupt trailing marker or truncated body rejected cleanly with error (no panic).
    let mut bad_tail = f2.clone();
    let n = bad_tail.len();
    bad_tail[n - 1] = b'X';
    std::fs::write(&p2, &bad_tail).unwrap();
    assert!(read_kff_pairs(&p2).is_err());

    std::fs::write(&p2, &f2[..f2.len() - 25]).unwrap();
    assert!(read_kff_pairs(&p2).is_err());
}

#[test]
fn optional_kmc_tools_cross_validation_when_available() {
    // Locate kmc_tools on PATH or standard conda location; skip cleanly when absent (CI).
    let candidate = [
        "kmc_tools".to_string(),
        "/home/forrest/miniconda3/pkgs/kmc-3.2.4-hba0d0ff_6/bin/kmc_tools".to_string(),
    ];
    let mut found: Option<&str> = None;
    for c in &candidate {
        let ok = if c.contains('/') {
            Path::new(c).is_file()
        } else {
            Command::new(c)
                .arg("-h")
                .output()
                .map(|o| o.status.success() || !o.stdout.is_empty() || !o.stderr.is_empty())
                .unwrap_or(false)
        };
        if ok {
            found = Some(c.as_str());
            break;
        }
    }
    let Some(ktools) = found else {
        return;
    };

    let dir = tempfile::tempdir().unwrap();
    for (src, canonical) in [("kff_k21_c.kff", true), ("kff_k31_nc.kff", false)] {
        let out_kff = dir.path().join(format!("rk_{src}"));
        assert_ok(
            &run_cli(&[
                "convert",
                "-i",
                fx(src).to_str().unwrap(),
                "-o",
                out_kff.to_str().unwrap(),
                "--output-format",
                "kff",
            ]),
            "convert to rk kff for kmc_tools check",
        );
        let dump_txt = dir.path().join(format!("{src}.kmc.dump"));
        let info_out = Command::new(ktools)
            .args(["info", out_kff.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            info_out.status.success(),
            "kmc_tools info failed on RK KFF: {}",
            String::from_utf8_lossy(&info_out.stderr)
        );
        let tr = Command::new(ktools)
            .args([
                "transform",
                out_kff.to_str().unwrap(),
                "dump",
                dump_txt.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            tr.status.success(),
            "kmc_tools transform dump failed on RK KFF: {}",
            String::from_utf8_lossy(&tr.stderr)
        );
        let mut kmc_dumped: Vec<(String, u64)> = std::fs::read_to_string(&dump_txt)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let (a, b) = l.split_once('\t').unwrap();
                (a.to_string(), b.parse::<u64>().unwrap())
            })
            .collect();
        kmc_dumped.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            kmc_dumped,
            read_truth(&src.replace(".kff", ".truth.tsv")),
            "kmc_tools dump of RK-written KFF ({canonical}) must equal KMC original truth"
        );
    }
}
