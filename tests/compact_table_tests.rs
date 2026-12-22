//! Phase 05 plan 05-01 — the TRACER: an end-to-end vertical slice proving the
//! compact lock-free counting core (corrected Design A1′) produces sorted `.rkdb`
//! output **byte-identical** to an independent oracle, at the table boundary,
//! BEFORE any facade wiring (Plan 02).
//!
//! Slice: deterministic FASTA-like corpus → production `RollingKmerEncoder` →
//! `CompactTable` count → reconstruct + sort → `format.rs` canonical writer
//! (`RKDatabase::from_kmer_pairs` / `KmerEntry::write_to`) → SHA-256.
//!
//! **Independence (the 03-06 self-fulfilling-oracle lesson).** The reference is a
//! plain `BTreeMap<u64, u32>` accumulator fed by the per-window
//! `encode_kmer_bytes_u128` + `canonical_kmer_u128` family — deliberately NOT
//! `KmerCounter` and NOT the table under test. So this tracer stays non-vacuous
//! after Plan 02 re-routes the facade to `CompactTable`: a regression in the
//! compact path diverges from the BTreeMap oracle and goes red. (Plan 02 adds the
//! explicit `new_dashmap_oracle` differential on top.)
//!
//! **D-04: compare at the DECODED `(kmer_string, count)` level too**, never only
//! at raw integers. Both encoder families here are right-aligned (low `2k` bits),
//! so the raw `u64` multisets must also agree — asserting both localizes any
//! divergence to either the encoder or the table.
//!
//! Test bodies use `anyhow::Result<()>` + `?` per TESTING.md (same as
//! `tests/golden_sha256_tests.rs` / `tests/dense_differential_tests.rs`).

use anyhow::Result;
use rustkmer::database::format::RKDatabase;
use rustkmer::hash::compact::CompactTable;
use rustkmer::hash::{CountFilter, CountOutcome};
use rustkmer::kmer::canonical::canonical_kmer_u128;
use rustkmer::kmer::encoding::{decode_kmer_u128, encode_kmer_bytes_u128, RollingKmerEncoder};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use tempfile::TempDir;

/// Literal, deterministic corpus: mixed case, an `N` run (invalid-base reset),
/// short reads (< k, skipped), a long all-A run (the raw=0 / key=0 k-mer), and
/// repetitive motifs that force count accumulation.
const LITERAL_CORPUS: &[&str] = &[
    "ACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTAC",
    "TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT",
    "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    "ACACACACACACACACACACACACACACACACACACACACACACACACACACACACACACACACAC",
    "GTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGT",
    "AAAACCCCGGGGTTTTAAAACCCCGGGGTTTTAAAACCCCGGGGTTTTAAAACCCCGGGGTTTTAA",
    "GATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATT",
    // mixed case — the encoder upper-cases, so this matches the ACGT... read.
    "acgtacgtacgtacgtacgtacgtacgtacgtacgtacgtacgtacgtacgtacgtacgtacgtac",
    // N run resets the valid window; flanking valid k-mers still count.
    "CCCCCCCCCCCCCCCCCCCCNNNNNNNNNNCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC",
    // short reads (< 21) contribute nothing.
    "ACGT",
    "A",
    "",
    "GATTACA",
    // another repetitive motif to accumulate counts on a few distinct k-mers.
    "TTAACCGGTTAACCGGTTAACCGGTTAACCGGTTAACCGGTTAACCGGTTAACCGGTTAACCGGTTAA",
];

/// Deterministic pseudo-random DNA corpus (xorshift64, fixed seed) used to drive
/// the table to a load that exercises triangular reprobing.
fn generated_corpus(n_reads: usize, read_len: usize, seed: u64) -> Vec<String> {
    let mut state = seed;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let bases = [b'A', b'C', b'G', b'T'];
    (0..n_reads)
        .map(|_| {
            (0..read_len)
                .map(|_| bases[(next() % 4) as usize] as char)
                .collect()
        })
        .collect()
}

/// Compact arm input: feed every record through the PRODUCTION rolling encoder
/// (reset between records), collecting the canonical/forward `u64` codes.
fn rolling_codes(corpus: &[String], k: usize, canonical: bool) -> Result<Vec<u64>> {
    let mut enc = RollingKmerEncoder::new(k)?;
    let mut codes = Vec::new();
    for seq in corpus {
        enc.reset();
        for &b in seq.as_bytes() {
            if let Some(code) = enc.push(b, canonical) {
                // k <= 32 ⇒ the rolling code fits u64 exactly (high bits zero).
                codes.push(code as u64);
            }
        }
    }
    Ok(codes)
}

/// INDEPENDENT oracle: per-window `encode_kmer_bytes_u128` + `canonical_kmer_u128`
/// accumulated into a plain `BTreeMap<u64, u32>` with saturating counts. No
/// `KmerCounter`, no `CompactTable` — a different accumulator AND a different
/// encoder family from the rolling arm.
fn oracle_map(corpus: &[String], k: usize, canonical: bool) -> Result<BTreeMap<u64, u32>> {
    let mut acc: BTreeMap<u64, u32> = BTreeMap::new();
    for seq in corpus {
        let bytes = seq.as_bytes();
        if bytes.len() < k {
            continue;
        }
        for window in bytes.windows(k) {
            // Skip windows containing an invalid base (the rolling encoder resets
            // on these); encode_kmer_bytes_u128 errors on them.
            let encoded = match encode_kmer_bytes_u128(window) {
                Ok(e) => e,
                Err(_) => continue,
            };
            let kmer = if canonical {
                canonical_kmer_u128(encoded, k)?
            } else {
                encoded
            };
            let key = kmer as u64;
            let entry = acc.entry(key).or_insert(0);
            *entry = entry.saturating_add(1);
        }
    }
    Ok(acc)
}

/// Count codes through a fresh CompactTable (propagating any overflow/full Err).
fn count_compact(codes: &[u64], k: usize, capacity: usize, max_count: u32) -> Result<CompactTable> {
    let table = CompactTable::new(k, capacity, max_count)?;
    for &key in codes {
        table.increment_no_total(key)?;
    }
    Ok(table)
}

/// Collect the compact table's sorted `(u128, u32)` stream.
fn compact_sorted_pairs(
    table: &CompactTable,
    filter: &Option<CountFilter>,
) -> Result<Vec<(u128, u32)>> {
    let mut pairs: Vec<(u128, u32)> = Vec::new();
    table.for_each_sorted(filter, |k, c| {
        pairs.push((k, c));
        Ok(())
    })?;
    Ok(pairs)
}

/// Oracle pairs in ascending key order (BTreeMap iter is already sorted).
fn oracle_pairs(oracle: &BTreeMap<u64, u32>) -> Vec<(u128, u32)> {
    oracle.iter().map(|(&k, &c)| (k as u128, c)).collect()
}

/// Write pairs through the canonical format.rs writer and return the file bytes.
fn write_rkdb(
    pairs: Vec<(u128, u32)>,
    k: usize,
    canonical: bool,
    dir: &TempDir,
    name: &str,
) -> Result<Vec<u8>> {
    let db = RKDatabase::from_kmer_pairs(pairs, k as u8, canonical, true)?;
    let path = dir.path().join(name);
    db.to_file_path(&path)?;
    Ok(std::fs::read(&path)?)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Decode `(u128, u32)` pairs to a string-keyed count map (D-04).
fn decoded_map(pairs: &[(u128, u32)], k: usize) -> HashMap<String, u32> {
    pairs
        .iter()
        .map(|(encoded, count)| (decode_kmer_u128(*encoded, k), *count))
        .collect()
}

fn as_strings(corpus: &[&str]) -> Vec<String> {
    corpus.iter().map(|s| s.to_string()).collect()
}

/// The full tracer assertion bundle (a)–(d) + conservation + streaming filter
/// count, for one corpus / k / canonical / capacity configuration.
fn run_tracer(corpus: &[String], k: usize, canonical: bool, capacity: usize) -> Result<()> {
    let codes = rolling_codes(corpus, k, canonical)?;
    let oracle = oracle_map(corpus, k, canonical)?;
    let table = count_compact(&codes, k, capacity, u32::MAX)?;

    // (c) unique conservation: distinct keys == oracle distinct.
    assert_eq!(
        table.len() as usize,
        oracle.len(),
        "unique/distinct conservation"
    );
    assert_eq!(
        table.filtered_entry_count(&None) as usize,
        oracle.len(),
        "streaming entry count"
    );

    let compact_pairs = compact_sorted_pairs(&table, &None)?;
    let ref_pairs = oracle_pairs(&oracle);

    // (b) decoded multiset == independent oracle (D-04), and raw multiset too
    // (both encoder families are right-aligned for k <= 32).
    assert_eq!(
        decoded_map(&compact_pairs, k),
        decoded_map(&ref_pairs, k),
        "decoded multiset"
    );
    assert_eq!(
        compact_pairs, ref_pairs,
        "raw sorted (u128,u32) multiset + order"
    );

    // (c) total conservation: sum of counts == number of counted windows.
    let compact_total: u64 = compact_pairs.iter().map(|(_, c)| *c as u64).sum();
    let oracle_total: u64 = oracle.values().map(|&c| c as u64).sum();
    assert_eq!(compact_total, oracle_total, "total conservation vs oracle");
    assert_eq!(
        compact_total,
        codes.len() as u64,
        "total == counted windows (no overflow at u32::MAX)"
    );

    // (a) BYTE IDENTITY: compact-produced .rkdb == independent-oracle .rkdb.
    let dir = TempDir::new()?;
    let compact_bytes = write_rkdb(compact_pairs.clone(), k, canonical, &dir, "compact.rkdb")?;
    let ref_bytes = write_rkdb(ref_pairs.clone(), k, canonical, &dir, "reference.rkdb")?;
    assert_eq!(
        sha256_hex(&compact_bytes),
        sha256_hex(&ref_bytes),
        "sha256 byte-identity"
    );
    assert_eq!(
        compact_bytes, ref_bytes,
        "full .rkdb bytes (header + records) identical"
    );

    // (d) all-A k-mer (raw=0, key=0 in canonical mode) inserts/looks up/iterates.
    if canonical {
        let has_all_a = corpus.iter().any(|s| {
            s.bytes().filter(|&b| b == b'A' || b == b'a').count() >= k
                && s.chars().all(|c| c == 'A' || c == 'a')
        });
        if has_all_a {
            let expected = oracle.get(&0).copied();
            assert_eq!(table.get_count(0), expected, "all-A key=0 lookup");
            if let Some(c) = expected {
                assert!(c >= 1);
                assert!(
                    compact_pairs.iter().any(|&(kk, cc)| kk == 0 && cc == c),
                    "all-A key=0 iterates"
                );
            }
        }
    }

    // Streaming filter count matches the oracle under a min-count filter.
    let filter = Some(CountFilter::new(Some(2), None));
    let compact_kept = table.filtered_entry_count(&filter);
    let oracle_kept = oracle.values().filter(|&&c| c >= 2).count() as u64;
    assert_eq!(
        compact_kept, oracle_kept,
        "filtered_entry_count(min=2) streams correctly"
    );

    Ok(())
}

#[test]
fn tracer_canonical_k21_literal_byte_identical() -> Result<()> {
    run_tracer(&as_strings(LITERAL_CORPUS), 21, true, 1024)
}

#[test]
fn tracer_noncanonical_k21_literal_byte_identical() -> Result<()> {
    run_tracer(&as_strings(LITERAL_CORPUS), 21, false, 4096)
}

#[test]
fn tracer_canonical_k21_high_load_reprobing() -> Result<()> {
    // ~600 windows ⇒ load ~0.58 at 1024 slots: abundant home collisions force
    // triangular reprobing, so byte-identity here proves reconstruction at load.
    let corpus = generated_corpus(20, 50, 0x1234_5678_9abc_def0);
    let oracle = oracle_map(&corpus, 21, true)?;
    assert!(oracle.len() < 1024, "corpus must fit capacity 1024");
    assert!(
        oracle.len() as f64 / 1024.0 > 0.4,
        "load must exercise reprobing"
    );
    run_tracer(&corpus, 21, true, 1024)
}

#[test]
fn tracer_canonical_k21_low_load_large_table() -> Result<()> {
    let corpus = generated_corpus(20, 50, 0x1234_5678_9abc_def0);
    run_tracer(&corpus, 21, true, 65536)
}

#[test]
fn tracer_noncanonical_k21_generated() -> Result<()> {
    let corpus = generated_corpus(15, 45, 0xdead_beef_cafe_f00d);
    run_tracer(&corpus, 21, false, 4096)
}

#[test]
fn tracer_k1_degenerate_identity_embedding() -> Result<()> {
    // k=1 ⇒ 2k=2 <= lsize=10: identity embedding, raw=0, home==key.
    let corpus = as_strings(&[
        "AAAACCCCGGGGTTTT",
        "ACGTACGTACGT",
        "TTTTTTTTTTTTTTTTTTTT",
        "N",
        "A",
    ]);
    run_tracer(&corpus, 1, true, 1024)?;
    run_tracer(&corpus, 1, false, 1024)
}

#[test]
fn tracer_all_a_raw_zero_kmer() -> Result<()> {
    // Focused (d): a long all-A run yields the canonical key 0 (raw=0). It must
    // occupy a NON-zero word (count>=1), look up, and iterate — never collide
    // with the empty marker.
    let corpus = as_strings(&[
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", // 40 A's ⇒ 20 all-A windows
        "ACGTACGTACGTACGTACGTACGTACGTACGTACGTACGT",
    ]);
    let k = 21;
    let codes = rolling_codes(&corpus, k, true)?;
    let oracle = oracle_map(&corpus, k, true)?;
    let table = count_compact(&codes, k, 1024, u32::MAX)?;

    let expected = *oracle.get(&0).expect("all-A key 0 present in oracle");
    assert_eq!(expected, 20, "40 A's ⇒ 20 canonical all-A windows");
    assert_eq!(table.get_count(0), Some(expected), "key=0 lookup");
    assert_eq!(table.get_count(0).unwrap(), expected);

    let pairs = compact_sorted_pairs(&table, &None)?;
    assert!(
        pairs.iter().any(|&(kk, cc)| kk == 0 && cc == expected),
        "key=0 iterates with correct count"
    );

    // word==0 reads as absent: a key not in the corpus returns None.
    let absent = 0x1234_5678_9abcu64 & ((1u64 << 42) - 1);
    if !oracle.contains_key(&absent) {
        assert_eq!(table.get_count(absent), None, "absent key reads None");
    }

    let dir = TempDir::new()?;
    let compact_bytes = write_rkdb(pairs, k, true, &dir, "compact.rkdb")?;
    let ref_bytes = write_rkdb(oracle_pairs(&oracle), k, true, &dir, "reference.rkdb")?;
    assert_eq!(
        sha256_hex(&compact_bytes),
        sha256_hex(&ref_bytes),
        "all-A corpus byte-identity"
    );
    Ok(())
}

#[test]
fn tracer_overflow_max_count_3_stays_saturated() -> Result<()> {
    // (e) forced overflow: max_count=3, one key observed 5×. The 4th increment
    // returns Err with the VERBATIM message and the count stays 3.
    let k = 21;
    let key = 0x0123_4567_89abu64 & ((1u64 << 42) - 1);
    let read = decode_kmer_u128(key as u128, k);
    let corpus: Vec<String> = (0..5).map(|_| read.clone()).collect();
    let codes = rolling_codes(&corpus, k, false)?;
    assert!(
        codes.iter().all(|&c| c == key),
        "non-canonical rolling code == crafted key"
    );

    let table = CompactTable::new(k, 1024, 3)?;
    let mut overflowed = false;
    for (i, &c) in codes.iter().enumerate() {
        match table.increment_no_total(c) {
            Ok(outcome) => {
                if i == 0 {
                    assert_eq!(outcome, CountOutcome::Inserted);
                } else {
                    assert_eq!(outcome, CountOutcome::Incremented);
                }
            }
            Err(e) => {
                assert_eq!(i, 3, "overflow on the 4th observation");
                assert_eq!(
                    e.to_string(),
                    "K-mer count overflow reached maximum value 3",
                    "verbatim overflow message"
                );
                overflowed = true;
                break;
            }
        }
    }
    assert!(overflowed, "4th increment must return Err");
    assert_eq!(
        table.get_count(key),
        Some(3),
        "count stays saturated at max_count"
    );
    assert_eq!(table.len(), 1, "overflow does not create a new key");

    // A different key is unaffected by the saturated one.
    let other = (key ^ 0x1555_5555_5555u64) & ((1u64 << 42) - 1);
    table.increment_no_total(other)?;
    assert_eq!(table.get_count(other), Some(1));
    assert_eq!(table.get_count(key), Some(3));
    Ok(())
}

#[test]
fn tracer_same_raw_aliasing_keeps_distinct_counts() -> Result<()> {
    // (f) distinct keys sharing the SAME high raw bits must keep distinct counts
    // (home-compare disambiguates); absent same-raw keys never false-hit.
    let k = 21;
    let capacity = 1024; // lsize=10 ⇒ raw = key >> 10
    let lsize = 10u32;
    let raw1: u64 = 0x1234_5678;
    let raw2: u64 = 0x0abc_def0;

    let mut keys: Vec<u64> = Vec::new();
    for low in 0..600u64 {
        keys.push((raw1 << lsize) | low);
    }
    for low in 0..100u64 {
        keys.push((raw2 << lsize) | low);
    }
    // Each crafted key decodes to a 21-base read; non-canonical ⇒ one window == key.
    let corpus: Vec<String> = keys
        .iter()
        .map(|&key| decode_kmer_u128(key as u128, k))
        .collect();
    let codes = rolling_codes(&corpus, k, false)?;
    assert_eq!(codes.len(), keys.len());
    for (&c, &key) in codes.iter().zip(keys.iter()) {
        assert_eq!(c, key, "non-canonical rolling code == crafted key");
    }

    let oracle = oracle_map(&corpus, k, false)?;
    assert_eq!(oracle.len(), keys.len(), "all crafted keys distinct");
    let table = count_compact(&codes, k, capacity, u32::MAX)?;
    assert_eq!(
        table.len() as usize,
        keys.len(),
        "no same-raw merges (unique conservation)"
    );

    // Every key keeps count 1; sum == number of keys.
    for &key in &keys {
        assert_eq!(
            table.get_count(key),
            Some(1),
            "distinct count preserved for key {key:#x}"
        );
    }
    // Absent same-raw keys (unused lows) never false-hit.
    for low in 600..1024u64 {
        let absent = (raw1 << lsize) | low;
        assert_eq!(
            table.get_count(absent),
            None,
            "absent same-raw key must not false-hit"
        );
    }

    let pairs = compact_sorted_pairs(&table, &None)?;
    let total: u64 = pairs.iter().map(|(_, c)| *c as u64).sum();
    assert_eq!(
        total,
        keys.len() as u64,
        "total conservation under aliasing"
    );

    let dir = TempDir::new()?;
    let compact_bytes = write_rkdb(pairs, k, false, &dir, "compact.rkdb")?;
    let ref_bytes = write_rkdb(oracle_pairs(&oracle), k, false, &dir, "reference.rkdb")?;
    assert_eq!(
        sha256_hex(&compact_bytes),
        sha256_hex(&ref_bytes),
        "aliasing corpus byte-identity"
    );
    Ok(())
}

#[test]
fn tracer_unsorted_slot_scan_matches_oracle_multiset() -> Result<()> {
    let corpus = generated_corpus(12, 40, 0xfeed_face_1234_5678);
    let k = 21;
    let codes = rolling_codes(&corpus, k, true)?;
    let oracle = oracle_map(&corpus, k, true)?;
    let table = count_compact(&codes, k, 4096, u32::MAX)?;

    let mut unsorted: Vec<(u128, u32)> = Vec::new();
    let written = table.for_each_unsorted(&None, |key, count| {
        unsorted.push((key, count));
        Ok(())
    })?;
    assert_eq!(written as usize, oracle.len());

    let mut sorted_unsorted = unsorted.clone();
    sorted_unsorted.sort_unstable();
    assert_eq!(
        sorted_unsorted,
        oracle_pairs(&oracle),
        "unsorted slot scan multiset == oracle"
    );
    Ok(())
}

#[test]
fn tracer_filtered_sorted_output_byte_identical() -> Result<()> {
    // A min-count filter applied at the table boundary must produce the same
    // bytes as the same filter applied to the independent oracle.
    let corpus = as_strings(LITERAL_CORPUS);
    let k = 21;
    let codes = rolling_codes(&corpus, k, true)?;
    let oracle = oracle_map(&corpus, k, true)?;
    let table = count_compact(&codes, k, 1024, u32::MAX)?;

    let filter = Some(CountFilter::new(Some(3), None));
    let compact_pairs = compact_sorted_pairs(&table, &filter)?;
    let ref_pairs: Vec<(u128, u32)> = oracle
        .iter()
        .filter(|(_, &c)| c >= 3)
        .map(|(&key, &c)| (key as u128, c))
        .collect();
    assert_eq!(
        compact_pairs, ref_pairs,
        "filtered sorted pairs == filtered oracle"
    );
    assert_eq!(table.filtered_entry_count(&filter), ref_pairs.len() as u64);

    let dir = TempDir::new()?;
    let compact_bytes = write_rkdb(compact_pairs, k, true, &dir, "compact_filtered.rkdb")?;
    let ref_bytes = write_rkdb(ref_pairs, k, true, &dir, "reference_filtered.rkdb")?;
    assert_eq!(
        sha256_hex(&compact_bytes),
        sha256_hex(&ref_bytes),
        "filtered byte-identity"
    );
    Ok(())
}
