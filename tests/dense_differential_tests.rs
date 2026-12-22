//! DENSE-03 (plan 03-03) — the sharp correctness tool: a `u64`-storage
//! counter versus a `u128`-storage counter on identical input.
//!
//! **D-05: the `u128`-vs-`u64` differential is the correctness proof for this
//! plan.** k-mer counting is integer addition — commutative and associative —
//! so any count divergence between the two storage widths on the same input is
//! a packing or canonicalization bug, not an ordering artifact. That is exactly
//! the DENSE-03 failure mode ("canonicalization stays correct under `u64`
//! packing"), and it is the Phase 2 `1`-vs-`N` thread differential (PCOUNT-04)
//! transplanted onto the width axis.
//!
//! **D-04: compare at the DECODED `(kmer_string, count)` level, never at the
//! raw-integer level.** The two encoder families are *not* guaranteed to produce
//! the same integer for the same biological k-mer — `encode_kmer_bytes` (u64)
//! and `encode_kmer_bytes_u128` (u128) each apply their own alignment, and
//! `decode_kmer` / `decode_kmer_u128` are only the respective inverses. An
//! `assert_eq!(u64_int, u128_int)` would therefore be asserting an incidental
//! implementation detail, and would fail (or, worse, pass for the wrong reason)
//! the moment either encoder's alignment changes. Every assertion in this file
//! decodes to k-mer strings first.
//!
//! Three independent references are used, so a divergence localizes:
//!
//! | Reference | What it is | Catches |
//! |---|---|---|
//! | `u128_reference_map` | pure `u128` encode → canonical → `BTreeMap` accumulator, **no `KmerCounter` involved** | counter-internal key collisions / lost counts |
//! | `u128_encoded_counter` | `KmerCounter` fed by the `u128` encoder (what production `count.rs` / `pyo3` do) | the D-13 reference pipeline |
//! | `u64_encoded_counter` | `KmerCounter` fed by the `u64` encoder (the dense path proper) | packing + canonicalization under `u64` |
//! | `golden_decoded_map` | the committed Phase 1/2 `.rkdb` fixtures (D-10 ground truth) | drift from the pre-refactor baseline |
//!
//! **D-13 coverage matrix carry-forward:** `k ∈ {21, 32, 64}` × canonical.
//! k=21 and k=32 select the dense `u64` storage width (DENSE-01); k=64
//! selects the wide `u128` width and is the *regression guard* proving the
//! pre-existing path is untouched.
//!
//! Test bodies use `anyhow::Result<()>` + `?` per the project's TESTING.md
//! convention (same as `tests/golden_tests.rs`).
//!
//! `mod common;` is deliberately omitted — the differential compares decoded
//! maps directly and needs none of the `RKDatabase` factories in
//! `tests/common/`. Same reasoning as `tests/parallel_count_tests.rs`.

use anyhow::Result;
use rustkmer::database::format::RKDatabase;
use rustkmer::hash::table::{KmerCounter, KmerCounterBuilder};
use rustkmer::hash::CountFilter;
use rustkmer::kmer::canonical::{canonical_kmer, canonical_kmer_u128};
use rustkmer::kmer::encoding::{
    decode_kmer, decode_kmer_u128, encode_kmer_bytes, encode_kmer_bytes_u128,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Fixed, deterministic DNA input — MUST match
/// `tests/golden_generate.rs::GOLDEN_INPUT` character for character, otherwise
/// the k-mer sets differ and the golden-fixture comparison is meaningless.
const GOLDEN_INPUT: &[&str] = &[
    "ACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTAC",
    "TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT",
    "ACACACACACACACACACACACACACACACACACACACACACACACACACACACACACACACACAC",
    "GTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGTGT",
    "AAAACCCCGGGGTTTTAAAACCCCGGGGTTTTAAAACCCCGGGGTTTTAAAACCCCGGGGTTTTAA",
    "GATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATTACAGATT",
];

/// Stored key width for the dense (`DashMap<u64, u32>`) table — DENSE-01.
///
/// Read from the TYPE, not hard-coded, so the assertion cannot drift from the
/// representation it claims to observe. The live-variant assertions below
/// compare `KmerCounter::stored_key_bytes()` against this; that accessor
/// matches the counter's actual `CounterTable` variant.
const DENSE_STORED_KEY_BYTES: usize = std::mem::size_of::<u64>();
/// Stored key width for the wide (`DashMap<u128, u32>`) table — unchanged from
/// pre-Phase-3.
const WIDE_STORED_KEY_BYTES: usize = std::mem::size_of::<u128>();

/// Which encoder family produced the integers in a count map.
///
/// Selects the *matching* decoder — the only correct pairing, because
/// `decode_kmer` inverts `encode_kmer_bytes` and `decode_kmer_u128` inverts
/// `encode_kmer_bytes_u128`. Decoding a `u128`-encoded integer with the `u64`
/// decoder is exactly the mistake D-04 forbids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Width {
    /// `encode_kmer_bytes` / `decode_kmer` — the dense path proper.
    U64,
    /// `encode_kmer_bytes_u128` / `decode_kmer_u128` — the unchanged path.
    U128,
}

impl Width {
    fn decode(self, encoded: u128, k: usize) -> String {
        match self {
            Width::U64 => decode_kmer(encoded as u64, k),
            Width::U128 => decode_kmer_u128(encoded, k),
        }
    }
}

/// DENSE-03 helper (03-RESEARCH §Pattern 4): decode a counter's counts into a
/// `HashMap<String, u32>` keyed by **k-mer string**, never by raw integer.
///
/// `width` must describe how the counter was *populated*, not what width the
/// counter internally chose — the caller knows the encoder it used.
fn counter_to_decoded_map(counter: &KmerCounter, k: usize, width: Width) -> HashMap<String, u32> {
    decoded_map_from_pairs(&counter.get_all_counts(), k, width)
}

/// Decode `(encoded, count)` pairs into a string-keyed map (DENSE-03 / D-04).
fn decoded_map_from_pairs(pairs: &[(u128, u32)], k: usize, width: Width) -> HashMap<String, u32> {
    pairs
        .iter()
        .map(|(encoded, count)| (width.decode(*encoded, k), *count))
        .collect()
}

/// The `u128` reference pipeline: encode → canonicalize → accumulate into a
/// plain `BTreeMap`, deliberately **not** going through `KmerCounter`.
///
/// This is the independent oracle. If `KmerCounter` disagreed with it, the bug
/// is inside the counter's key handling rather than in the shared encoders.
fn u128_reference_map(k: usize, canonical: bool) -> Result<HashMap<String, u32>> {
    let mut acc: BTreeMap<u128, u32> = BTreeMap::new();
    for seq in GOLDEN_INPUT {
        let bytes = seq.as_bytes();
        if bytes.len() < k {
            continue;
        }
        for window in bytes.windows(k) {
            let encoded = encode_kmer_bytes_u128(window)?;
            let kmer = if canonical {
                canonical_kmer_u128(encoded, k)?
            } else {
                encoded
            };
            *acc.entry(kmer).or_insert(0) += 1;
        }
    }
    Ok(decoded_map_from_pairs(
        &acc.into_iter().collect::<Vec<_>>(),
        k,
        Width::U128,
    ))
}

/// Feed `GOLDEN_INPUT` through a `KmerCounter` using the **`u128` encoder
/// family** — byte-for-byte the loop production runs in
/// `src/cli/commands/count.rs` and `pyo3/src/counter.rs`.
///
/// For k ≤ 32 this counter stores `u64` keys (the dense width); the
/// integers it is fed already fit in 64 bits because `encode_kmer_bytes_u128`
/// is called on a k ≤ 32 window.
fn u128_encoded_counter(k: usize, canonical: bool) -> Result<KmerCounter> {
    let counter = KmerCounter::new(k, canonical, 4096, 1)?;
    for seq in GOLDEN_INPUT {
        let bytes = seq.as_bytes();
        if bytes.len() < k {
            continue;
        }
        for window in bytes.windows(k) {
            let encoded = encode_kmer_bytes_u128(window)?;
            let kmer = if canonical {
                canonical_kmer_u128(encoded, k)?
            } else {
                encoded
            };
            counter.increment(kmer)?;
        }
    }
    Ok(counter)
}

/// Feed `GOLDEN_INPUT` through a `KmerCounter` using the **`u64` encoder
/// family** — the dense path proper, and the one DENSE-03 is about.
///
/// Only valid for k ≤ 32 (`encode_kmer_bytes` rejects longer windows); the
/// stored keys are `u64` because `k <= MAX_KMER_SIZE_IN_U64`.
fn u64_encoded_counter(k: usize, canonical: bool) -> Result<KmerCounter> {
    let counter = KmerCounter::new(k, canonical, 4096, 1)?;
    for seq in GOLDEN_INPUT {
        let bytes = seq.as_bytes();
        if bytes.len() < k {
            continue;
        }
        for window in bytes.windows(k) {
            let encoded = encode_kmer_bytes(window)?;
            let kmer = if canonical {
                canonical_kmer(encoded, k)?
            } else {
                encoded
            };
            // `kmer` is a `u64`; the widening is the public API contract and the
            // counter narrows it straight back to the dense `u64` width.
            counter.increment(kmer as u128)?;
        }
    }
    Ok(counter)
}

/// Load a committed Phase 1/2 golden `.rkdb` fixture and decode it to a
/// string-keyed count map. D-10 carry-forward: these are the pre-refactor
/// `u128`-path baselines, used as ground truth, never regenerated.
fn golden_decoded_map(k: usize, canonical: bool) -> Result<HashMap<String, u32>> {
    let mode = if canonical { "canon" } else { "noncanon" };
    let name = format!("golden_k{}_{}_sorted.rkdb", k, mode);
    let path = format!("tests/fixtures/{}", name);
    let db = RKDatabase::from_file_path(std::path::Path::new(&path))?;
    let pairs = db.all_kmers()?;
    Ok(decoded_map_from_pairs(&pairs, k, Width::U128))
}

fn canon_label(canonical: bool) -> &'static str {
    if canonical {
        "canon"
    } else {
        "noncanon"
    }
}

/// The full DENSE-03 assertion set for one (k, canonical) cell where k ≤ 32, so
/// both storage widths are live.
///
/// Every comparison is between **decoded** maps (D-04).
fn assert_dense_cell_matches(k: usize, canonical: bool) -> Result<()> {
    let label = format!("k={} {}", k, canon_label(canonical));

    // --- 0. The counter really is on the dense width ----------------------------
    // These assert the STORED representation, read from the live `CounterTable`
    // variant via `stored_key_bytes()` / `uses_dense_storage()`. The
    // `memory_usage()`-equals-a-model-constant assertion that used to stand here
    // was self-fulfilling: `memory_usage()` derived its key width from
    // `kmer_length`, so `memory_usage() == n * DENSE_BYTES_PER_ENTRY` held for
    // ANY width and stayed green under the mutation "always store the wide
    // variant" (03-VERIFICATION.md §Nyquist BLOCKER-1, Mutation A).
    // `memory_usage()` is still a model; `stored_key_bytes()` is the observation.
    //
    // The DECODED-level comparisons below are the DENSE-03 correctness claim and
    // are unchanged — they are verified sound (Mutation B in 03-VERIFICATION.md).
    // This storage assertion is a separate, additional claim.
    let dense_counter = u64_encoded_counter(k, canonical)?;
    let n = dense_counter.get_all_counts().len();
    assert!(
        n > 0,
        "{}: fixture input produced no k-mers — differential would be vacuous",
        label
    );
    assert_eq!(
        dense_counter.stored_key_bytes(),
        DENSE_STORED_KEY_BYTES,
        "{}: k <= 32 must store 8-byte (u64) keys (DENSE-01) — read from the \
         live table variant, not restated from kmer_length",
        label
    );
    assert!(
        dense_counter.uses_dense_storage(),
        "{}: k <= 32 must be on the dense storage path (DENSE-01)",
        label
    );

    let u128_counter = u128_encoded_counter(k, canonical)?;
    assert_eq!(
        u128_counter.stored_key_bytes(),
        DENSE_STORED_KEY_BYTES,
        "{}: the production (u128-encoder) path must also store at the dense \
         8-byte width for k <= 32 (DENSE-01)",
        label
    );
    assert!(
        u128_counter.uses_dense_storage(),
        "{}: the production (u128-encoder) path must also be on the dense \
         storage path for k <= 32 (DENSE-01)",
        label
    );

    // --- 1. counter internals vs the independent u128 oracle -------------------
    let reference = u128_reference_map(k, canonical)?;
    let dense_map = counter_to_decoded_map(&dense_counter, k, Width::U64);
    let dense_via_u128_encoder = counter_to_decoded_map(&u128_counter, k, Width::U128);

    assert_eq!(
        dense_map.len(),
        reference.len(),
        "{}: u64-path unique-k-mer count differs from the u128 reference",
        label
    );
    assert_eq!(
        dense_map, reference,
        "{}: u64 path decoded map must equal the u128 reference decoded map (DENSE-03)",
        label
    );
    assert_eq!(
        dense_via_u128_encoder, reference,
        "{}: KmerCounter fed by the u128 encoder must equal the u128 reference (DENSE-03)",
        label
    );

    // --- 2. THE differential: u64 path vs u128 path ----------------------------
    assert_eq!(
        dense_map, dense_via_u128_encoder,
        "{}: u64-storage and u128-encoder pipelines must produce identical \
         decoded (String, u32) maps (DENSE-03 / D-04 / D-05)",
        label
    );

    // --- 3. aggregate sanity: every k-mer window is accounted for -------------
    let total: u64 = dense_map.values().map(|c| *c as u64).sum();
    let expected_total: u64 = GOLDEN_INPUT
        .iter()
        .filter(|s| s.len() >= k)
        .map(|s| (s.len() - k + 1) as u64)
        .sum();
    assert_eq!(
        total, expected_total,
        "{}: counts must sum to the number of k-mer windows fed in — a lost or \
         double-counted k-mer shows up here even if the maps happened to match",
        label
    );
    assert_eq!(
        dense_counter.total_kmers(),
        expected_total,
        "{}: total_kmers atomic must match the number of windows",
        label
    );
    assert_eq!(
        dense_counter.unique_kmers(),
        n as u64,
        "{}: unique_kmers atomic must match the number of map entries",
        label
    );

    // --- 4. Phase 1/2 golden ground truth (D-10) -------------------------------
    let golden = golden_decoded_map(k, canonical)?;
    assert_eq!(
        dense_via_u128_encoder, golden,
        "{}: the dense counter's decoded output must equal the committed Phase 1/2 \
         golden .rkdb baseline (D-10 carry-forward / DENSE-03)",
        label
    );

    Ok(())
}

/// The regression guard for the wide width: k=64 has no dense path (k > 32), so
/// these cells prove the `DashMap<u128, u32>` table is byte-for-byte the old
/// behavior. A bug here would mean the width selection regressed the
/// pre-existing path.
fn assert_wide_cell_unchanged(k: usize, canonical: bool) -> Result<()> {
    let label = format!("k={} {}", k, canon_label(canonical));

    let counter = u128_encoded_counter(k, canonical)?;
    let n = counter.get_all_counts().len();
    assert!(n > 0, "{}: fixture input produced no k-mers", label);
    assert_eq!(
        counter.stored_key_bytes(),
        WIDE_STORED_KEY_BYTES,
        "{}: k > 32 must store 16-byte (u128) keys — read from the live table \
         variant, not restated from kmer_length",
        label
    );
    assert!(
        !counter.uses_dense_storage(),
        "{}: k > 32 must not be on the dense storage path",
        label
    );

    // The u64 encoder genuinely cannot represent a 64-mer — this is what makes
    // k=64 the regression guard rather than a second dense case.
    assert!(
        encode_kmer_bytes(&GOLDEN_INPUT[0].as_bytes()[..k]).is_err(),
        "{}: encode_kmer_bytes must reject a {}-mer (MAX_KMER_SIZE_IN_U64 = 32), \
         otherwise k=64 is not exercising a distinct width",
        label,
        k
    );

    let wide_map = counter_to_decoded_map(&counter, k, Width::U128);
    let reference = u128_reference_map(k, canonical)?;
    assert_eq!(
        wide_map, reference,
        "{}: the u128-storage path must be unchanged by the width split (DENSE-03)",
        label
    );

    let golden = golden_decoded_map(k, canonical)?;
    assert_eq!(
        wide_map, golden,
        "{}: the u128-storage path must still match the committed Phase 1/2 golden \
         baseline (D-10 carry-forward)",
        label
    );

    Ok(())
}

// --- D-13 matrix: the u64 cells (dense path) ---

#[test]
fn dense_u64_matches_u128_k21_canon() -> Result<()> {
    assert_dense_cell_matches(21, true)
}

#[test]
fn dense_u64_matches_u128_k21_noncanon() -> Result<()> {
    assert_dense_cell_matches(21, false)
}

#[test]
fn dense_u64_matches_u128_k32_canon() -> Result<()> {
    assert_dense_cell_matches(32, true)
}

#[test]
fn dense_u64_matches_u128_k32_noncanon() -> Result<()> {
    assert_dense_cell_matches(32, false)
}

// --- D-13 matrix: the u128 cells (regression guard) ---

#[test]
fn dense_u128_unchanged_k64_canon() -> Result<()> {
    assert_wide_cell_unchanged(64, true)
}

#[test]
fn dense_u128_unchanged_k64_noncanon() -> Result<()> {
    assert_wide_cell_unchanged(64, false)
}

// ============================================================================
// Phase 5 (plan 05-02, 05-V1): compact-vs-oracle differential extension.
//
// The dense (k <= 32) production path now runs on CompactTable. These tests
// prove it is differential-identical to TWO independent references — the
// retained DashMap oracle (new_dashmap_oracle) and a pure u128 BTreeMap
// accumulator — across canonical/non-canonical, overflow, small-capacity,
// Wide, and below-floor-fallback regimes. The compact table is NEVER compared
// to itself: compact_capacity().is_some() asserts it is actually engaged, and
// the references are independent (the 03-06 self-fulfilling-oracle lesson).
// ============================================================================

/// Seeded synthetic corpus (deterministic, CI-safe) stressing the differential:
/// invalid bases (N), lowercase, short reads, empty records, palindromic-rich
/// repeats, and long records so k up to 64 still yields windows. A fixed
/// literal/repeat construction is reproducible without an RNG (seed-equivalent).
fn synthetic_corpus() -> Vec<String> {
    let mut v: Vec<String> = vec![
        String::new(),                              // empty record
        "AC".to_string(),                           // short read (< k for k >= 5)
        "N".to_string(),                            // single invalid base
        "acgtacgtacgtacgtacgtacgt".to_string(),     // lowercase
        "ACGTNACGTACGTNACGTACGTACGT".to_string(),   // embedded invalid bases
        "TTTTTTTTTTTTTTTTTTTTTTTTTT".to_string(),   // homopolymer
        "ACACACACACACACACACACACACACAC".to_string(), // dinucleotide repeat
        "GTGTGTGTGTGTGTGTGTGTGTGTGTGT".to_string(),
        "AAAACCCCGGGGTTTTAAAACCCCGGGG".to_string(), // blocky
        "NNNNACGTNNNNACGTNNNNACGTNN".to_string(),   // N-interspersed
        "acgtnACGTNacgt".to_string(),               // mixed case + N
        "AGCTAGCTAGCTAGCTAGCTAGCTAG".to_string(),   // palindromic
    ];
    // Long records (>= 70 bases) so k in {31, 32, 64} still produce windows.
    v.push("ACGT".repeat(20)); // 80 bases, palindromic-rich
    v.push("GATTACA".repeat(12)); // 84 bases
    v.push("acgt".repeat(18)); // 72 bases, lowercase
    v.push("ACGTN".repeat(16)); // 80 bases, N-interspersed
    v.push("AAAAACCCCCGGGGGTTTTT".repeat(5)); // 100 bases, blocky
    v
}

/// Feed a corpus through a counter via the chosen encoder family, skipping
/// invalid-base windows exactly as production count.rs does (encode returns Err
/// on N / non-ACGT; lowercase is uppercased by the encoder). Returns the number
/// of windows successfully counted.
fn count_corpus(
    counter: &KmerCounter,
    corpus: &[String],
    k: usize,
    canonical: bool,
    width: Width,
) -> Result<u64> {
    let mut counted = 0u64;
    for seq in corpus {
        let bytes = seq.as_bytes();
        if bytes.len() < k {
            continue;
        }
        for window in bytes.windows(k) {
            let kmer = match width {
                Width::U64 => {
                    let encoded = match encode_kmer_bytes(window) {
                        Ok(e) => e,
                        Err(_) => continue,
                    };
                    if canonical {
                        canonical_kmer(encoded, k)? as u128
                    } else {
                        encoded as u128
                    }
                }
                Width::U128 => {
                    let encoded = match encode_kmer_bytes_u128(window) {
                        Ok(e) => e,
                        Err(_) => continue,
                    };
                    if canonical {
                        canonical_kmer_u128(encoded, k)?
                    } else {
                        encoded
                    }
                }
            };
            counter.increment(kmer)?;
            counted += 1;
        }
    }
    Ok(counted)
}

/// Independent u128 reference over an arbitrary corpus (BTreeMap accumulator,
/// no KmerCounter), skipping invalid-base windows.
fn reference_map_from_corpus(
    corpus: &[String],
    k: usize,
    canonical: bool,
) -> Result<HashMap<String, u32>> {
    let mut acc: BTreeMap<u128, u32> = BTreeMap::new();
    for seq in corpus {
        let bytes = seq.as_bytes();
        if bytes.len() < k {
            continue;
        }
        for window in bytes.windows(k) {
            let encoded = match encode_kmer_bytes_u128(window) {
                Ok(e) => e,
                Err(_) => continue,
            };
            let kmer = if canonical {
                canonical_kmer_u128(encoded, k)?
            } else {
                encoded
            };
            *acc.entry(kmer).or_insert(0) += 1;
        }
    }
    Ok(decoded_map_from_pairs(
        &acc.into_iter().collect::<Vec<_>>(),
        k,
        Width::U128,
    ))
}

/// 05-V1 core: compact (production, both encoder families) == independent
/// DashMap oracle == independent u128 reference, over the synthetic corpus, for
/// one (k, canonical) cell. Asserts compact is ACTUALLY engaged (non-vacuous).
fn assert_compact_matches_oracle(k: usize, canonical: bool) -> Result<()> {
    let label = format!("k={} {}", k, canon_label(canonical));
    let corpus = synthetic_corpus();

    let compact128 = KmerCounter::new(k, canonical, 4096, 1)?;
    let compact64 = KmerCounter::new(k, canonical, 4096, 1)?;
    assert!(
        compact128.compact_capacity().is_some(),
        "{}: compact core must be engaged (u128 production path) — non-vacuous",
        label
    );
    assert!(
        compact64.compact_capacity().is_some(),
        "{}: compact core must be engaged (u64 packing path) — non-vacuous",
        label
    );
    let t128 = count_corpus(&compact128, &corpus, k, canonical, Width::U128)?;
    let t64 = count_corpus(&compact64, &corpus, k, canonical, Width::U64)?;

    let oracle = KmerCounter::new_dashmap_oracle(k, canonical, 4096, 1)?;
    assert!(
        oracle.compact_capacity().is_none(),
        "{}: the oracle must be the retained sharded DashMap path, not compact",
        label
    );
    let to = count_corpus(&oracle, &corpus, k, canonical, Width::U128)?;

    let reference = reference_map_from_corpus(&corpus, k, canonical)?;
    assert!(
        !reference.is_empty(),
        "{}: corpus produced no k-mers — differential would be vacuous",
        label
    );

    let m128 = counter_to_decoded_map(&compact128, k, Width::U128);
    let m64 = counter_to_decoded_map(&compact64, k, Width::U64);
    let mo = counter_to_decoded_map(&oracle, k, Width::U128);

    assert_eq!(
        m128, reference,
        "{}: compact(u128) decoded map != u128 reference",
        label
    );
    assert_eq!(
        m64, reference,
        "{}: compact(u64) decoded map != u128 reference",
        label
    );
    assert_eq!(m128, mo, "{}: compact decoded map != DashMap oracle", label);
    assert_eq!(
        t128, to,
        "{}: windows counted (u128) differ from oracle",
        label
    );
    assert_eq!(
        t64, to,
        "{}: windows counted (u64) differ from oracle",
        label
    );
    assert_eq!(
        compact128.total_kmers(),
        oracle.total_kmers(),
        "{}: total_kmers atomic differs",
        label
    );
    assert_eq!(
        compact64.total_kmers(),
        oracle.total_kmers(),
        "{}: total_kmers(u64) atomic differs",
        label
    );
    assert_eq!(
        compact128.unique_kmers(),
        oracle.unique_kmers(),
        "{}: unique_kmers atomic differs",
        label
    );
    assert_eq!(
        compact128.unique_kmers(),
        reference.len() as u64,
        "{}: unique != reference len",
        label
    );
    let sum: u64 = m128.values().map(|c| *c as u64).sum();
    assert_eq!(
        sum, t128,
        "{}: counts must sum to the windows counted",
        label
    );
    Ok(())
}

// --- 05-V1 compact-vs-oracle matrix: k in {1,5,15,21} x canonical {on,off} ---

#[test]
fn compact_matches_oracle_k1() -> Result<()> {
    assert_compact_matches_oracle(1, true)?;
    assert_compact_matches_oracle(1, false)
}

#[test]
fn compact_matches_oracle_k5() -> Result<()> {
    assert_compact_matches_oracle(5, true)?;
    assert_compact_matches_oracle(5, false)
}

#[test]
fn compact_matches_oracle_k15() -> Result<()> {
    assert_compact_matches_oracle(15, true)?;
    assert_compact_matches_oracle(15, false)
}

#[test]
fn compact_matches_oracle_k21() -> Result<()> {
    assert_compact_matches_oracle(21, true)?;
    assert_compact_matches_oracle(21, false)
}

/// Forced overflow (builder max_count(3)) on repetitive input: Err + saturated
/// count, identical between compact and the independent saturating u128
/// reference, with a live DashMap-oracle cross-check of the saturated value.
#[test]
fn forced_overflow_compact_matches_oracle() -> Result<()> {
    let compact = KmerCounterBuilder::new(21)
        .canonical(false)
        .capacity(4096)
        .max_count(3)
        .build()?;
    assert!(
        compact.compact_capacity().is_some(),
        "the overflow test must engage the compact core"
    );

    // Independent u128 reference with saturation modeled at the SAME ceiling.
    // new_dashmap_oracle uses the u32::MAX ceiling, so the saturating reference
    // is the independent oracle for the overflow regime (not compact itself).
    let ceiling: u32 = 3;
    let mut ref_count: u32 = 0;
    let mut ref_overflow = false;
    for _ in 0..5 {
        if ref_count == ceiling {
            ref_overflow = true;
        } else {
            ref_count += 1;
        }
    }

    // Repetitive input: one fixed 21-mer fed 5 times.
    let key = encode_kmer_bytes_u128(b"ACGTACGTACGTACGTACGTA")?;
    for i in 0..5u32 {
        let r = compact.increment(key);
        if i < ceiling {
            assert!(
                r.is_ok(),
                "increment {} below the ceiling must succeed",
                i + 1
            );
        } else {
            let e = r.expect_err("increment past the ceiling must Err");
            let msg = format!("{}", e);
            assert!(
                msg.contains("K-mer count overflow reached maximum value 3"),
                "overflow message must be verbatim, got: {}",
                msg
            );
        }
    }
    assert_eq!(
        compact.get_count(key),
        Some(3),
        "compact count must saturate at the ceiling"
    );
    assert_eq!(ref_count, 3);
    assert!(
        ref_overflow,
        "the reference must flag overflow past the ceiling"
    );
    assert_eq!(
        compact.get_count(key),
        Some(ref_count),
        "compact saturated count == independent reference"
    );
    // WR-03: only the 3 successful increments count toward the total.
    assert_eq!(
        compact.total_kmers(),
        3,
        "overflow must not count toward the total (WR-03)"
    );
    assert_eq!(compact.unique_kmers(), 1);

    // Live DashMap-oracle cross-check: fed to the same ceiling (3), no overflow
    // at u32::MAX, the count value matches compact's saturated count.
    let oracle = KmerCounter::new_dashmap_oracle(21, false, 4096, 1)?;
    for _ in 0..3 {
        oracle.increment(key)?;
    }
    assert_eq!(oracle.get_count(key), Some(3));
    assert_eq!(
        compact.get_count(key),
        oracle.get_count(key),
        "compact saturated count == DashMap oracle count at the ceiling"
    );
    Ok(())
}

/// Forced small capacity: compact at k=21 capacity 1024 filled past the load
/// guard returns the typed HashFull error. Compact-only assertion (the DashMap
/// oracle does not HashFull at this load) — assert the error type/message.
#[test]
fn forced_small_capacity_returns_hashfull() -> Result<()> {
    let compact = KmerCounter::new(21, false, 1024, 1)?;
    let cap = compact
        .compact_capacity()
        .expect("k=21 at capacity 1024 must engage compact (2048 slots >= floor 1024)");
    let mut err = None;
    for i in 0..(cap as u128 + 256) {
        if let Err(e) = compact.increment(i) {
            err = Some(e);
            break;
        }
    }
    let e = err.expect("compact must return HashFull when filled past capacity");
    let msg = format!("{}", e);
    assert!(
        msg.contains("Compact hash table full") || msg.contains("raise --size"),
        "expected the typed HashFull message, got: {}",
        msg
    );
    Ok(())
}

/// Fallback routing: k=31/32 at small capacity (below the compact floor) route
/// to the retained DashMap Dense path (compact_capacity().is_none()) and stay
/// differential-identical to the oracle + u128 reference (routing-boundary guard).
#[test]
fn fallback_routing_k31_k32_below_floor() -> Result<()> {
    for k in [31usize, 32] {
        for canonical in [true, false] {
            let label = format!("k={} {}", k, canon_label(canonical));
            let counter = KmerCounter::new(k, canonical, 1000, 1)?;
            assert!(
                counter.compact_capacity().is_none(),
                "{}: below the floor must route to the DashMap fallback",
                label
            );
            assert!(
                counter.uses_dense_storage(),
                "{}: still the dense width",
                label
            );
            assert_eq!(counter.stored_key_bytes(), 8, "{}: dense 8-byte key", label);

            let oracle = KmerCounter::new_dashmap_oracle(k, canonical, 1000, 1)?;
            assert!(
                oracle.compact_capacity().is_none(),
                "{}: oracle is DashMap",
                label
            );

            let corpus = synthetic_corpus();
            let tc = count_corpus(&counter, &corpus, k, canonical, Width::U128)?;
            let to = count_corpus(&oracle, &corpus, k, canonical, Width::U128)?;
            let mc = counter_to_decoded_map(&counter, k, Width::U128);
            let mo = counter_to_decoded_map(&oracle, k, Width::U128);
            let reference = reference_map_from_corpus(&corpus, k, canonical)?;
            assert_eq!(mc, mo, "{}: fallback decoded map != oracle", label);
            assert_eq!(
                mc, reference,
                "{}: fallback decoded map != u128 reference",
                label
            );
            assert_eq!(tc, to, "{}: windows counted differ", label);
            assert_eq!(
                counter.total_kmers(),
                oracle.total_kmers(),
                "{}: total differs",
                label
            );
            assert_eq!(
                counter.unique_kmers(),
                oracle.unique_kmers(),
                "{}: unique differs",
                label
            );
        }
    }
    Ok(())
}

/// Wide alignment (D-02): k=64 stays DashMap<u128> (compact NOT engaged),
/// differential-identical to the independent u128 reference.
#[test]
fn wide_alignment_k64_unchanged() -> Result<()> {
    for canonical in [true, false] {
        let counter = KmerCounter::new(64, canonical, 4096, 1)?;
        assert!(
            counter.compact_capacity().is_none(),
            "k=64 must not engage compact"
        );
        assert!(!counter.uses_dense_storage(), "k=64 must be the wide path");
        assert_eq!(counter.stored_key_bytes(), 16, "k=64 wide 16-byte key");
        let corpus = synthetic_corpus();
        count_corpus(&counter, &corpus, 64, canonical, Width::U128)?;
        let reference = reference_map_from_corpus(&corpus, 64, canonical)?;
        let map = counter_to_decoded_map(&counter, 64, Width::U128);
        assert_eq!(
            map, reference,
            "k=64 wide path must equal the u128 reference (D-02)"
        );
    }
    Ok(())
}

/// Sorted .rkdb byte/sha equality: the compact-produced sorted output bytes
/// equal the oracle-produced sorted output bytes for a fixed literal corpus
/// (DENSE-02 byte-identity through the compact write path).
#[test]
fn sorted_rkdb_bytes_compact_equals_oracle() -> Result<()> {
    let k = 21usize;
    let canonical = true;
    let corpus = synthetic_corpus();

    let compact = KmerCounter::new(k, canonical, 4096, 1)?;
    assert!(
        compact.compact_capacity().is_some(),
        "compact must be engaged"
    );
    count_corpus(&compact, &corpus, k, canonical, Width::U128)?;
    let oracle = KmerCounter::new_dashmap_oracle(k, canonical, 4096, 1)?;
    count_corpus(&oracle, &corpus, k, canonical, Width::U128)?;

    let sorted_bytes = |counter: &KmerCounter| -> Result<Vec<u8>> {
        let mut pairs: Vec<(u128, u32)> = Vec::new();
        counter.for_each_entry(&None, true, |key, count| {
            pairs.push((key, count));
            Ok(())
        })?;
        let db = RKDatabase::from_kmer_pairs(pairs, k as u8, canonical, true)?;
        let mut buf: Vec<u8> = Vec::new();
        db.write_to(&mut buf)?;
        Ok(buf)
    };
    let compact_bytes = sorted_bytes(&compact)?;
    let oracle_bytes = sorted_bytes(&oracle)?;
    assert!(!compact_bytes.is_empty(), "sorted output must be non-empty");
    assert_eq!(
        compact_bytes, oracle_bytes,
        "compact sorted .rkdb bytes must equal the oracle bytes"
    );
    let compact_sha = Sha256::digest(&compact_bytes);
    let oracle_sha = Sha256::digest(&oracle_bytes);
    assert_eq!(
        compact_sha, oracle_sha,
        "compact sorted .rkdb sha256 must equal the oracle sha256"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Plan 05-04 — prefix-bucketed sorted write: byte-identity + RAII temp proof
// ---------------------------------------------------------------------------

/// Serialize a `(u128, u32)` pair stream to `.rkdb` bytes through the canonical
/// `RKDatabase` writer (the same format.rs path production count.rs delegates
/// to). Sorted = true: `from_kmer_pairs` sorts by key, so the bytes depend only
/// on the pair multiset, not on the gather strategy.
fn rkdb_bytes_from_pairs(pairs: Vec<(u128, u32)>, k: usize, canonical: bool) -> Result<Vec<u8>> {
    let db = RKDatabase::from_kmer_pairs(pairs, k as u8, canonical, true)?;
    let mut buf: Vec<u8> = Vec::new();
    db.write_to(&mut buf)?;
    Ok(buf)
}

/// Collect the facade SORTED stream (pure compact ⇒ prefix-bucketed, Plan 05-04).
fn collect_sorted_pairs(counter: &KmerCounter) -> Result<Vec<(u128, u32)>> {
    let mut pairs: Vec<(u128, u32)> = Vec::new();
    counter.for_each_entry(&None, true, |key, count| {
        pairs.push((key, count));
        Ok(())
    })?;
    Ok(pairs)
}

/// Collect the retained KEYS-ONLY core sorted stream on the same live counter
/// (the pre-Plan-05-04 write behavior, exposed for differential reference).
fn collect_keys_only_sorted_pairs(counter: &KmerCounter) -> Result<Vec<(u128, u32)>> {
    let mut pairs: Vec<(u128, u32)> = Vec::new();
    counter.compact_for_each_sorted_keys_only(&None, |key, count| {
        pairs.push((key, count));
        Ok(())
    })?;
    Ok(pairs)
}

/// Plan 05-04 T1 byte-identity gate: on the fixed literal GOLDEN_INPUT corpus
/// (k=21, canonical), the prefix-bucketed sorted output bytes equal BOTH the
/// keys-only sorted output bytes (same live compact table) AND the independent
/// DashMap oracle bytes AND the committed golden fixture bytes (D-10 ground
/// truth — never regenerated). Also asserts the corpus spans multiple prefix
/// buckets so the ordering proof is non-vacuous.
#[test]
fn bucketed_sorted_write_bytes_equal_keys_only_and_golden() -> Result<()> {
    let k = 21usize;
    let canonical = true;
    let compact = u64_encoded_counter(k, canonical)?;
    assert!(
        compact.compact_capacity().is_some(),
        "compact must be engaged (non-vacuous)"
    );
    let corpus: Vec<String> = GOLDEN_INPUT.iter().map(|s| s.to_string()).collect();
    let oracle = KmerCounter::new_dashmap_oracle(k, canonical, 4096, 1)?;
    count_corpus(&oracle, &corpus, k, canonical, Width::U64)?;

    let bucketed_pairs = collect_sorted_pairs(&compact)?;
    let keys_only_pairs = collect_keys_only_sorted_pairs(&compact)?;
    let oracle_pairs = collect_sorted_pairs(&oracle)?;

    // Multi-bucket non-vacuity: top 8 bits of the 2k-bit key space (k=21 ⇒
    // shift 34). GOLDEN_INPUT spans 19 distinct buckets (probe-verified).
    let shift = 2 * k - 8;
    let buckets: HashSet<u128> = bucketed_pairs.iter().map(|(key, _)| key >> shift).collect();
    assert!(
        buckets.len() >= 2,
        "corpus must span multiple prefix buckets, got {}",
        buckets.len()
    );

    let bucketed_bytes = rkdb_bytes_from_pairs(bucketed_pairs, k, canonical)?;
    let keys_only_bytes = rkdb_bytes_from_pairs(keys_only_pairs, k, canonical)?;
    let oracle_bytes = rkdb_bytes_from_pairs(oracle_pairs, k, canonical)?;
    let golden_bytes = std::fs::read("tests/fixtures/golden_k21_canon_sorted.rkdb")?;

    assert!(
        !bucketed_bytes.is_empty(),
        "sorted output must be non-empty"
    );
    assert_eq!(
        bucketed_bytes, keys_only_bytes,
        "bucketed sorted bytes must equal keys-only sorted bytes (same compact table)"
    );
    assert_eq!(
        bucketed_bytes, oracle_bytes,
        "bucketed sorted bytes must equal the independent DashMap oracle bytes"
    );
    assert_eq!(
        bucketed_bytes, golden_bytes,
        "bucketed sorted bytes must equal the committed golden fixture (D-10)"
    );
    assert_eq!(
        Sha256::digest(&bucketed_bytes),
        Sha256::digest(&golden_bytes),
        "bucketed sorted sha256 must equal the golden fixture sha256"
    );
    Ok(())
}

/// Plan 05-04 T1: multi-bucket synthetic corpus (21 distinct prefix buckets) —
/// bucketed == keys-only == oracle bytes, unfiltered AND filtered (min_count=2,
/// exercising the filter inside the spill scan).
#[test]
fn bucketed_sorted_write_multibucket_synthetic_and_filtered() -> Result<()> {
    let k = 21usize;
    let canonical = true;
    let corpus = synthetic_corpus();
    let compact = KmerCounter::new(k, canonical, 4096, 1)?;
    assert!(
        compact.compact_capacity().is_some(),
        "compact must be engaged"
    );
    count_corpus(&compact, &corpus, k, canonical, Width::U128)?;
    let oracle = KmerCounter::new_dashmap_oracle(k, canonical, 4096, 1)?;
    count_corpus(&oracle, &corpus, k, canonical, Width::U128)?;

    let bucketed = collect_sorted_pairs(&compact)?;
    let keys_only = collect_keys_only_sorted_pairs(&compact)?;
    let oracle_pairs = collect_sorted_pairs(&oracle)?;
    let shift = 2 * k - 8;
    let buckets: HashSet<u128> = bucketed.iter().map(|(key, _)| key >> shift).collect();
    assert!(
        buckets.len() >= 8,
        "synthetic corpus must span >= 8 prefix buckets, got {}",
        buckets.len()
    );
    let bucketed_bytes = rkdb_bytes_from_pairs(bucketed, k, canonical)?;
    assert_eq!(
        bucketed_bytes,
        rkdb_bytes_from_pairs(keys_only, k, canonical)?,
        "multi-bucket bucketed bytes must equal keys-only bytes"
    );
    assert_eq!(
        bucketed_bytes,
        rkdb_bytes_from_pairs(oracle_pairs, k, canonical)?,
        "multi-bucket bucketed bytes must equal oracle bytes"
    );

    // Filtered: the spill scan must apply min_count identically to keys-only.
    let filter = Some(CountFilter::new(Some(2), None));
    let mut fb: Vec<(u128, u32)> = Vec::new();
    compact.for_each_entry(&filter, true, |key, count| {
        fb.push((key, count));
        Ok(())
    })?;
    let mut fk: Vec<(u128, u32)> = Vec::new();
    compact.compact_for_each_sorted_keys_only(&filter, |key, count| {
        fk.push((key, count));
        Ok(())
    })?;
    assert!(!fb.is_empty(), "filtered stream must be non-empty");
    assert_eq!(
        fb, fk,
        "filtered bucketed stream must equal filtered keys-only stream"
    );
    assert_eq!(
        rkdb_bytes_from_pairs(fb, k, canonical)?,
        rkdb_bytes_from_pairs(fk, k, canonical)?,
        "filtered bucketed bytes must equal filtered keys-only bytes"
    );
    Ok(())
}

/// Plan 05-04 T1 RAII proof (T-05-08): driving the core bucketed writer with an
/// EXPLICIT private temp root, the root must be empty after a successful write,
/// after an emit-error early return, and after an empty-table write — no
/// temp-file leaks on any path. Also checks global ascending order + exact
/// counts on a 300-key multi-bucket table.
#[test]
fn bucketed_temp_files_raii_cleanup_success_and_error() -> Result<()> {
    use rustkmer::hash::compact::CompactTable;

    let table = CompactTable::new(21, 1024, u32::MAX)?;
    // 300 distinct keys (odd multiplier ⇒ bijection mod 2^42), first 50 bumped
    // to count 2 — diverse top-8-bit prefixes across the 42-bit key space.
    let mask = (1u64 << 42) - 1;
    let mut expected: BTreeMap<u64, u32> = BTreeMap::new();
    for i in 0..300u64 {
        let key = i.wrapping_mul(2_654_435_761u64) & mask;
        table.increment_no_total(key)?;
        *expected.entry(key).or_insert(0) += 1;
    }
    for i in 0..50u64 {
        let key = i.wrapping_mul(2_654_435_761u64) & mask;
        table.increment_no_total(key)?;
        *expected.entry(key).or_insert(0) += 1;
    }
    let expected_pairs: Vec<(u128, u32)> = expected.iter().map(|(k, c)| (*k as u128, *c)).collect();

    let parent = tempfile::TempDir::new()?;

    // Success path: globally ascending, exact counts, RAII removes the subdir.
    let mut got: Vec<(u128, u32)> = Vec::new();
    let n = table.for_each_sorted_bucketed(
        &None,
        |key, count| {
            got.push((key, count));
            Ok(())
        },
        parent.path(),
    )?;
    assert_eq!(n, 300);
    assert_eq!(
        got, expected_pairs,
        "bucketed stream must be globally ascending with exact counts"
    );
    assert_eq!(
        std::fs::read_dir(parent.path())?.count(),
        0,
        "RAII must remove the bucket temp subdir on the success path"
    );

    // Error path: emit fails mid-stream ⇒ Err propagates AND RAII still cleans.
    let mut seen = 0u64;
    let err = table.for_each_sorted_bucketed(
        &None,
        |_, _| {
            seen += 1;
            if seen >= 5 {
                Err(rustkmer::error::ProcessingError::new(
                    "simulated emit failure",
                ))
            } else {
                Ok(())
            }
        },
        parent.path(),
    );
    assert!(err.is_err(), "emit error must propagate");
    assert_eq!(
        std::fs::read_dir(parent.path())?.count(),
        0,
        "RAII must remove the bucket temp subdir on the error path"
    );

    // Empty table: zero entries, zero leftovers.
    let empty = CompactTable::new(21, 1024, u32::MAX)?;
    let mut emitted = 0u64;
    let written = empty.for_each_sorted_bucketed(
        &None,
        |_, _| {
            emitted += 1;
            Ok(())
        },
        parent.path(),
    )?;
    assert_eq!(written, 0);
    assert_eq!(emitted, 0);
    assert_eq!(
        std::fs::read_dir(parent.path())?.count(),
        0,
        "empty-table bucketed write must leave no temp files"
    );
    Ok(())
}
