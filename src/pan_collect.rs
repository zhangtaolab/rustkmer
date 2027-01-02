//! Pure-Rust k-mer collection (openness) curve computation.
//!
//! The incremental union of distinct k-mers is tracked as samples are added in a
//! given order. With a seed, a permutation envelope (per-step min/max across
//! seeded Fisher–Yates permutations) brackets the input-order reference curve.
//! No persistent index is built; the union histogram is O(U) in distinct keys.
//!
//! Samples are loaded on demand via a caller closure so the core holds only the
//! O(U) union plus one sample at a time (not N resident collections). Permutations
//! re-load samples in permuted order (P passes), trading I/O for bounded memory
//! (design Decision 6).

use std::collections::HashSet;
use std::io::{self, Write};

use serde_json::{json, Value};

use crate::error::ProcessingResult;

/// One point on the collection curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollectPoint {
    /// Number of samples added so far (1-based).
    pub samples_added: usize,
    /// Input-order reference cumulative distinct-k-mer union cardinality.
    pub union_kmers: u64,
    /// Permutation-envelope lower bound (equals `union_kmers` without a seed).
    pub env_low: u64,
    /// Permutation-envelope upper bound (equals `union_kmers` without a seed).
    pub env_high: u64,
}

/// Collection curve configuration.
#[derive(Debug, Clone, Copy)]
pub struct CollectConfig {
    /// When `Some`, enables the seeded permutation envelope.
    pub seed: Option<u64>,
    /// Number of permutations (used only when `seed` is `Some`).
    pub permutations: usize,
}

impl CollectConfig {
    /// Whether the output carries envelope columns.
    pub fn with_envelope(self) -> bool {
        self.seed.is_some()
    }
}

/// Canonical fixed-seed SplitMix64 PRNG.
///
/// Stability contract: the increment/multiply constants below are the standard
/// SplitMix64 parameters and MUST NOT change; a given seed therefore yields a
/// reproducible permutation sequence across releases (design Decision 2).
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// In-place Fisher–Yates shuffle driven by `rng`.
fn fisher_yates(order: &mut [usize], rng: &mut SplitMix64) {
    for i in (1..order.len()).rev() {
        let j = (rng.next_u64() % (i as u64 + 1)) as usize;
        order.swap(i, j);
    }
}

/// Compute the collection curve over `n` samples loaded on demand.
///
/// `load_sample(i)` returns the sorted distinct retained key set of sample `i`
/// (called repeatedly for permutations). The reference curve follows input order;
/// with a seed, `permutations` Fisher–Yates permutations produce the per-step
/// min/max envelope. Only the union and one sample's keys are resident at a time.
pub fn collect_curve<F>(
    n: usize,
    cfg: &CollectConfig,
    mut load_sample: F,
) -> ProcessingResult<Vec<CollectPoint>>
where
    F: FnMut(usize) -> ProcessingResult<Vec<u128>>,
{
    let mut union: HashSet<u128> = HashSet::new();
    let mut points: Vec<CollectPoint> = Vec::with_capacity(n);
    for i in 0..n {
        union.extend(load_sample(i)?);
        let u = union.len() as u64;
        points.push(CollectPoint {
            samples_added: i + 1,
            union_kmers: u,
            env_low: u,
            env_high: u,
        });
    }

    if let Some(seed) = cfg.seed {
        let mut lows = vec![u64::MAX; n];
        let mut highs = vec![0u64; n];
        let mut rng = SplitMix64::new(seed);
        let mut order: Vec<usize> = (0..n).collect();
        for _ in 0..cfg.permutations {
            fisher_yates(&mut order, &mut rng);
            let mut u: HashSet<u128> = HashSet::new();
            for (step, &idx) in order.iter().enumerate() {
                u.extend(load_sample(idx)?);
                let sz = u.len() as u64;
                lows[step] = lows[step].min(sz);
                highs[step] = highs[step].max(sz);
            }
        }
        for i in 0..n {
            points[i].env_low = lows[i];
            points[i].env_high = highs[i];
        }
    }

    Ok(points)
}

/// Write the curve as TSV. Columns: `samples_added,union_kmers` and, when
/// `with_envelope`, `env_low,env_high`.
pub fn write_collect_tsv<W: Write>(
    mut writer: W,
    points: &[CollectPoint],
    with_envelope: bool,
    no_header: bool,
) -> io::Result<()> {
    if !no_header {
        if with_envelope {
            writeln!(writer, "samples_added\tunion_kmers\tenv_low\tenv_high")?;
        } else {
            writeln!(writer, "samples_added\tunion_kmers")?;
        }
    }
    for p in points {
        if with_envelope {
            writeln!(
                writer,
                "{}\t{}\t{}\t{}",
                p.samples_added, p.union_kmers, p.env_low, p.env_high
            )?;
        } else {
            writeln!(writer, "{}\t{}", p.samples_added, p.union_kmers)?;
        }
    }
    Ok(())
}

/// Build the JSON representation of the curve.
pub fn collect_to_json(points: &[CollectPoint], cfg: &CollectConfig) -> Value {
    let rows: Vec<Value> = points
        .iter()
        .map(|p| {
            if cfg.with_envelope() {
                json!({
                    "samples_added": p.samples_added,
                    "union_kmers": p.union_kmers,
                    "env_low": p.env_low,
                    "env_high": p.env_high,
                })
            } else {
                json!({
                    "samples_added": p.samples_added,
                    "union_kmers": p.union_kmers,
                })
            }
        })
        .collect();
    json!({
        "seed": cfg.seed,
        "permutations": if cfg.with_envelope() { json!(cfg.permutations) } else { Value::Null },
        "envelope": cfg.with_envelope(),
        "curve": rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Vec<Vec<u128>> {
        vec![vec![1, 2, 3], vec![3, 4, 5], vec![5, 6, 7]]
    }

    fn curve(s: &[Vec<u128>], cfg: &CollectConfig) -> Vec<CollectPoint> {
        collect_curve(s.len(), cfg, |i| Ok(s[i].clone())).unwrap()
    }

    #[test]
    fn input_order_union_cardinality() {
        let cfg = CollectConfig {
            seed: None,
            permutations: 100,
        };
        let pts = curve(&samples(), &cfg);
        let unions: Vec<u64> = pts.iter().map(|p| p.union_kmers).collect();
        assert_eq!(unions, vec![3, 5, 7]);
        assert_eq!(pts[0].samples_added, 1);
        assert_eq!(pts[2].samples_added, 3);
        for p in &pts {
            assert_eq!(p.env_low, p.union_kmers);
            assert_eq!(p.env_high, p.union_kmers);
        }
    }

    #[test]
    fn single_sample_and_empty() {
        let cfg = CollectConfig {
            seed: None,
            permutations: 100,
        };
        let one = curve(&[vec![9, 9, 10]], &cfg);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].union_kmers, 2);
        let empty = curve(&[vec![], vec![]], &cfg);
        assert_eq!(
            empty.iter().map(|p| p.union_kmers).collect::<Vec<_>>(),
            vec![0, 0]
        );
        assert!(collect_curve(0, &cfg, |_| Ok(vec![])).unwrap().is_empty());
    }

    #[test]
    fn seeded_envelope_reproducible_and_brackets_reference() {
        let cfg = CollectConfig {
            seed: Some(42),
            permutations: 200,
        };
        let s = samples();
        let a = curve(&s, &cfg);
        let b = curve(&s, &cfg);
        assert_eq!(a, b);
        for p in &a {
            assert!(p.env_low <= p.union_kmers);
            assert!(p.union_kmers <= p.env_high);
            assert!(p.env_low <= p.env_high);
        }
        let last = a.last().unwrap();
        assert_eq!(last.env_low, 7);
        assert_eq!(last.env_high, 7);
    }

    #[test]
    fn first_point_envelope_spans_sample_sizes() {
        // Varied sample sizes: step-1 envelope is min/max individual size, not equal.
        let s = vec![vec![1, 2], vec![3, 4, 5, 6], vec![7]];
        let cfg = CollectConfig {
            seed: Some(7),
            permutations: 300,
        };
        let pts = curve(&s, &cfg);
        assert_eq!(pts[0].env_low, 1); // smallest sample
        assert_eq!(pts[0].env_high, 4); // largest sample
    }

    #[test]
    fn different_seeds_differ() {
        let mut r1 = SplitMix64::new(1);
        let mut r2 = SplitMix64::new(2);
        assert_ne!(r1.next_u64(), r2.next_u64());
    }

    #[test]
    fn tsv_columns_match_envelope_flag() {
        let pts = curve(
            &samples(),
            &CollectConfig {
                seed: None,
                permutations: 100,
            },
        );
        let mut buf = Vec::new();
        write_collect_tsv(&mut buf, &pts, false, false).unwrap();
        let text = String::from_utf8(buf).unwrap();
        assert!(text.starts_with("samples_added\tunion_kmers\n"));
        assert!(!text.contains("env_low"));

        let pts = curve(
            &samples(),
            &CollectConfig {
                seed: Some(7),
                permutations: 20,
            },
        );
        let mut buf = Vec::new();
        write_collect_tsv(&mut buf, &pts, true, false).unwrap();
        let text = String::from_utf8(buf).unwrap();
        assert!(text.starts_with("samples_added\tunion_kmers\tenv_low\tenv_high\n"));
    }
}
