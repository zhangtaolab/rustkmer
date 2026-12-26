//! Phase 19 L2 component microbenchmark gate (`scripts/bench/micro/SPEC.md` §5).
//!
//! Structural gates (slot width <= 10.5 B, alpha in [0.90, 0.93), probe avg <= 4 / P99 <= 16,
//! overflow exactness) live in `src/hash/soa_table.rs` unit tests and run everywhere.
//!
//! The throughput gate (>= 20 M windows/s/core) is timing-sensitive and ignored by default:
//! run only in release on the benchmark host:
//! `cargo test --release --offline --test p19_micro_gate_tests -- --ignored --nocapture`

use std::io::Write as _;
use std::time::Instant;

use rustkmer::hash::soa_table::{mix64, SoaDenseTable};

const N_KEYS: usize = 16_000;
const FROZEN_CAP: usize = 17_584;

fn l2_key(i: usize) -> u64 {
    mix64((i as u64) ^ 0xABCDEF1234567890) & ((1u64 << 62) - 1)
}

/// Branchless ASCII -> 2-bit code lookup table (A/a=0, C/c=1, G/g=2, T/t=3, others=0xFF).
const CODE_LUT: [u8; 256] = build_code_lut();

const fn build_code_lut() -> [u8; 256] {
    let mut lut = [0xFFu8; 256];
    lut[b'A' as usize] = 0;
    lut[b'a' as usize] = 0;
    lut[b'C' as usize] = 1;
    lut[b'c' as usize] = 1;
    lut[b'G' as usize] = 2;
    lut[b'g' as usize] = 2;
    lut[b'T' as usize] = 3;
    lut[b't' as usize] = 3;
    lut
}

/// Decode a 62-bit packed key into 31 bases of 2-bit DNA (`A,C,G,T` ASCII) and re-encode branchlessly.
#[inline(always)]
fn roundtrip_2bit_key(mut k: u64) -> u64 {
    let mut seq = [0u8; 31];
    for pos in (0..31).rev() {
        seq[pos] = b"ACGT"[(k & 3) as usize];
        k >>= 2;
    }
    let mut out = 0u64;
    for &b in &seq {
        out = (out << 2) | CODE_LUT[b as usize] as u64;
    }
    out
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx]
}

#[test]
#[ignore = "performance gate: run in release on benchmark machine"]
fn l2_spec_insert_encode_throughput_gate() {
    if cfg!(debug_assertions) {
        panic!("L2 throughput gate must run in release mode (--release)");
    }

    let keys: Vec<u64> = (0..N_KEYS).map(l2_key).collect();
    // Warm-up table build to verify table never grows during the 16,000-key workload.
    let mut probe_table = SoaDenseTable::with_capacity(N_KEYS);
    assert_eq!(probe_table.num_slots(), FROZEN_CAP);
    for &k in &keys {
        assert!(probe_table.increment_checked(k, u32::MAX).unwrap());
    }
    let alpha = probe_table.load_factor();
    assert!((0.90..0.93).contains(&alpha));
    assert!(probe_table.amortized_slot_bytes() <= 10.5 + 1e-12);

    // Fresh-fill insert-only rate.
    let mut fresh_rates = Vec::new();
    for rep in 0..7 {
        let t0 = Instant::now();
        let mut t = SoaDenseTable::with_capacity(N_KEYS);
        for &k in &keys {
            t.increment_checked(k, u32::MAX).unwrap();
        }
        let dt = t0.elapsed().as_secs_f64();
        assert_eq!(t.num_slots(), FROZEN_CAP);
        if rep > 0 {
            fresh_rates.push(N_KEYS as f64 / dt / 1e6);
        }
    }

    // Main frozen workload: 2-bit decode/re-encode + increment_checked into pre-sized table.
    // Each measured iteration creates a fresh pre-sized table and inserts all 16,000 encoded windows
    // (insert path) — then a second pass over the same 16,000 keys measures steady-state increment path.
    let mut insert_encode_rates = Vec::new();
    let mut steady_rates = Vec::new();

    for rep in 0..7 {
        // 1) fresh insert + 2-bit roundtrip encode
        let mut t = SoaDenseTable::with_capacity(N_KEYS);
        let t0 = Instant::now();
        for &k in &keys {
            let encoded = roundtrip_2bit_key(k);
            t.increment_checked(encoded, u32::MAX).unwrap();
        }
        let dt_insert = t0.elapsed().as_secs_f64();
        assert_eq!(t.num_slots(), FROZEN_CAP, "pre-sized table must not resize");
        assert_eq!(t.len(), N_KEYS);

        // 2) steady-state lookup/increment + 2-bit roundtrip encode on pre-populated table
        for _warm in 0..2 {
            for &k in &keys {
                t.increment_checked(k, u32::MAX).unwrap();
            }
        }
        let rounds = 50u32;
        let t1 = Instant::now();
        for _ in 0..rounds {
            for &k in &keys {
                let encoded = roundtrip_2bit_key(k);
                t.increment_checked(encoded, u32::MAX).unwrap();
            }
        }
        let dt_inc = t1.elapsed().as_secs_f64();
        let rate_inc = (N_KEYS as f64 * rounds as f64) / dt_inc / 1e6;
        assert_eq!(t.load_factor(), alpha);

        if rep > 0 {
            insert_encode_rates.push(N_KEYS as f64 / dt_insert / 1e6);
            steady_rates.push(rate_inc);
        }
    }

    insert_encode_rates.sort_by(|a, b| a.partial_cmp(b).unwrap());
    steady_rates.sort_by(|a, b| a.partial_cmp(b).unwrap());
    fresh_rates.sort_by(|a, b| a.partial_cmp(b).unwrap());

    let median_insert_encode = percentile(&insert_encode_rates, 0.5);
    let median_steady = percentile(&steady_rates, 0.5);
    let median_fresh = percentile(&fresh_rates, 0.5);

    let mut err = std::io::stderr();
    let report = serde_json::json!({
        "n_keys": N_KEYS,
        "slots": FROZEN_CAP,
        "alpha": alpha,
        "amortized_slot_bytes": probe_table.amortized_slot_bytes(),
        "insert_plus_2bit_encode_m_windows_per_s": {
            "median": median_insert_encode,
            "p25": percentile(&insert_encode_rates, 0.25),
            "p75": percentile(&insert_encode_rates, 0.75),
            "all": insert_encode_rates,
        },
        "steady_increment_plus_2bit_encode_m_windows_per_s": {
            "median": median_steady,
            "p25": percentile(&steady_rates, 0.25),
            "p75": percentile(&steady_rates, 0.75),
            "all": steady_rates,
        },
        "fresh_insert_only_m_keys_per_s": {
            "median": median_fresh,
            "all": fresh_rates,
        },
        "gate_min_m_windows_per_s": 20.0,
        "gate_pass": median_insert_encode >= 20.0,
    });
    writeln!(err, "L2_MICRO_GATE_JSON={}", report).unwrap();

    assert!(
        median_insert_encode >= 20.0,
        "L2 insert+encode throughput {median_insert_encode:.2} M/s < 20.0 M/s gate"
    );
}
