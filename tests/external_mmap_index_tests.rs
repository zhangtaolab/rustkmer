//! Contract and correctness tests for mmap random-access on external `.jf` and `.kmc` containers.

use std::collections::HashMap;
use std::path::Path;

use rustkmer::database::query::UnifiedQueryReader;
use rustkmer::database::text_reader::DbFormatArg;

fn kmer_string_from_u128(mut key: u128, k: usize) -> String {
    let mut s = vec![b'A'; k];
    for pos in (0..k).rev() {
        s[pos] = b"ACGT"[(key & 3) as usize];
        key >>= 2;
    }
    String::from_utf8(s).unwrap()
}

fn rand_u64(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn jf_mmap_index_used_and_matches_all_truth_and_absent_keys() {
    for (name, canonical) in [
        ("jf_k21_c.jf", true),
        ("jf_k21_nc.jf", false),
        ("jf_k31_c_cw2.jf", true),
    ] {
        let path = format!("tests/fixtures/interop/{name}");
        let truth_path = path.replace(".jf", ".truth.tsv");
        let truth: HashMap<String, u64> = std::fs::read_to_string(&truth_path)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let mut it = l.split_whitespace();
                let k = it.next().unwrap().to_string();
                let c = it.next().unwrap().parse::<u64>().unwrap();
                (k, c)
            })
            .collect();

        let mut reader =
            UnifiedQueryReader::open_with_format(&path, false, DbFormatArg::Auto).unwrap();
        assert!(
            matches!(reader, UnifiedQueryReader::ExternalIndex(_)),
            "JF binary/sorted should open with mmap ExternalIndex backend for {name}"
        );

        // Query every truth key via mixed string casing.
        for (kmer, &expected) in &truth {
            let q = if canonical {
                kmer.to_lowercase()
            } else {
                kmer.clone()
            };
            assert_eq!(
                reader.query_kmer(&q).unwrap(),
                Some(expected),
                "mismatch on {q} in {name}"
            );
        }

        // Query 20,000 random absent/other keys and compare against full truth lookup.
        let k = if name.contains("k31") { 31 } else { 21 };
        let bits = 2 * k;
        let mask: u128 = (1u128 << bits) - 1;
        let mut state = 0x5555_AAAA_1234_9876u64 ^ k as u64;
        let queries: Vec<String> = (0..20_000)
            .map(|_| {
                let raw = ((u128::from(rand_u64(&mut state)) << 64)
                    | u128::from(rand_u64(&mut state)))
                    & mask;
                kmer_string_from_u128(raw, k)
            })
            .collect();
        let batch = reader.query_multiple(&queries).unwrap();
        for (q, got) in batch {
            let expected = truth.get(&q).copied().unwrap_or(0);
            assert_eq!(got, expected, "random query {q} mismatch in {name}");
        }
    }
}

#[test]
fn jf_mmap_index_falls_back_cleanly_when_mmap_index_rejects_header() {
    use rustkmer::database::external_index::JfIndexReader;

    let tmp = tempfile::tempdir().unwrap();
    let src = Path::new("tests/fixtures/interop/jf_k21_c.jf");
    let bytes = std::fs::read(src).unwrap();
    let hsize: usize = std::str::from_utf8(&bytes[..9])
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let json = std::str::from_utf8(&bytes[9..9 + hsize]).unwrap();
    let size_pos = json
        .find("\"size\":")
        .expect("size field present in JF JSON header");
    let digits_start = size_pos + "\"size\":".len();
    let digits_end = digits_start
        + json[digits_start..]
            .bytes()
            .take_while(|b| b.is_ascii_digit())
            .count();
    // Replace size digits with same-length run of '9' (never a power of two), keeping byte length exact.
    let replacement = "9".repeat(digits_end - digits_start);
    let mut modified = String::with_capacity(hsize);
    modified.push_str(&json[..digits_start]);
    modified.push_str(&replacement);
    modified.push_str(&json[digits_end..]);
    assert_eq!(modified.len(), hsize);

    let p = tmp.path().join("fallback.jf");
    let mut new_bytes = Vec::with_capacity(bytes.len());
    new_bytes.extend_from_slice(&bytes[..9]);
    new_bytes.extend_from_slice(modified.as_bytes());
    new_bytes.extend_from_slice(&bytes[9 + hsize..]);
    std::fs::write(&p, &new_bytes).unwrap();

    assert!(
        JfIndexReader::open(&p).is_err(),
        "mmap index must reject non-power-of-two size"
    );

    // UnifiedQueryReader must transparently fall back to full-pair loading with identical answers.
    let mut reader =
        UnifiedQueryReader::open_with_format(p.to_str().unwrap(), false, DbFormatArg::Auto)
            .unwrap();
    assert!(matches!(reader, UnifiedQueryReader::SortedExternal { .. }));
    let truth = std::fs::read_to_string("tests/fixtures/interop/jf_k21_c.truth.tsv").unwrap();
    for line in truth.lines() {
        let (k, c) = line.split_once('\t').unwrap();
        let got = reader.query_kmer(k).unwrap().unwrap_or(0);
        assert_eq!(got, c.parse::<u64>().unwrap());
    }
}

#[test]
fn kmc_sorted_external_fast_decoder_matches_all_fixtures_truth() {
    for name in [
        "kmc_k21_c",
        "kmc_k21_b",
        "kmc_k31_c",
        "kmc_k21_ci2",
        "kmc_k21_kmc1",
    ] {
        let pre = format!("tests/fixtures/interop/{name}.kmc_pre");
        let truth_path = format!("tests/fixtures/interop/{name}.truth.tsv");
        let truth: HashMap<String, u64> = std::fs::read_to_string(&truth_path)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let mut it = l.split_whitespace();
                let k = it.next().unwrap().to_string();
                let c = it.next().unwrap().parse::<u64>().unwrap();
                (k, c)
            })
            .collect();
        let mut reader =
            UnifiedQueryReader::open_with_format(&pre, false, DbFormatArg::Auto).unwrap();
        for (kmer, &expected) in &truth {
            assert_eq!(
                reader.query_kmer(kmer).unwrap().unwrap_or(0),
                expected,
                "KMC query mismatch for {kmer} in {name}"
            );
        }
    }
}
