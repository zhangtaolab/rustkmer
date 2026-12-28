//! Pure single-key algebra kernels (SPEC §4 and §5).
//!
//! Every stream inside the executor obeys the invariant that stored pairs have `count >= 1`
//! and zero counts are omitted from outputs. Accordingly, within a per-key `counts` slice,
//! `counts[i] == 0` denotes *absence of input i at this key*, while `counts[i] >= 1` denotes
//! presence with that exact count.

use crate::algebra::expr::{LabelOp, NaryOp, SimilarityMetric, UnaryOp, MAX_NARY_INPUTS};
use crate::error::{ProcessingError, ProcessingResult};

/// Fixed-capacity 256-bit label bitmap backed by four little-endian-ordered `u64` words
/// (SPEC §11.1): sample `i` is bit `i % 64` of word `i / 64`. Bits `>= n_samples` are always zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LabelBits(pub [u64; 4]);

impl LabelBits {
    pub const ZERO: Self = Self([0, 0, 0, 0]);

    pub fn single_bit(idx: usize) -> Self {
        assert!(idx < 256, "label bit index out of range: {idx}");
        let mut w = [0u64; 4];
        w[idx / 64] = 1u64 << (idx % 64);
        Self(w)
    }

    /// Low `n` bits set (`full_mask` in SPEC §11.3), all bits `>= n` zero.
    pub fn full_mask(n_samples: usize) -> Self {
        let mut w = [0u64; 4];
        for (i, slot) in w.iter_mut().enumerate() {
            let base = 64 * i;
            if n_samples >= base + 64 {
                *slot = u64::MAX;
            } else if n_samples > base {
                *slot = (1u64 << (n_samples - base)) - 1;
            } else {
                *slot = 0;
            }
        }
        Self(w)
    }

    pub fn count_ones(self) -> u32 {
        self.0[0].count_ones()
            + self.0[1].count_ones()
            + self.0[2].count_ones()
            + self.0[3].count_ones()
    }

    pub fn is_zero(self) -> bool {
        self == Self::ZERO
    }

    /// Encode as `"0x"` + lowercase hex of the first `ceil(n_samples / 8)` little-endian bytes
    /// (SPEC §11.1-4 fixed byte-array encoding; unused high bits must already be zero).
    pub fn to_le_hex(self, n_samples: usize) -> String {
        let byte_len = n_samples.div_ceil(8);
        let mut bytes = [0u8; 32];
        for (i, word) in self.0.iter().enumerate() {
            bytes[i * 8..i * 8 + 8].copy_from_slice(&word.to_le_bytes());
        }
        let mut out = String::with_capacity(2 + byte_len * 2);
        out.push_str("0x");
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for &b in &bytes[..byte_len] {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        out
    }
}

impl std::ops::BitAnd for LabelBits {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self([
            self.0[0] & rhs.0[0],
            self.0[1] & rhs.0[1],
            self.0[2] & rhs.0[2],
            self.0[3] & rhs.0[3],
        ])
    }
}

impl std::ops::BitOr for LabelBits {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self([
            self.0[0] | rhs.0[0],
            self.0[1] | rhs.0[1],
            self.0[2] | rhs.0[2],
            self.0[3] | rhs.0[3],
        ])
    }
}

impl std::ops::BitXor for LabelBits {
    type Output = Self;
    fn bitxor(self, rhs: Self) -> Self {
        Self([
            self.0[0] ^ rhs.0[0],
            self.0[1] ^ rhs.0[1],
            self.0[2] ^ rhs.0[2],
            self.0[3] ^ rhs.0[3],
        ])
    }
}

/// Pure N-ary label bitset kernel (`label-and`/`label-or`/`label-xor`; SPEC §11.3).
pub fn eval_label_nary_bits(op: LabelOp, slots: &[LabelBits]) -> LabelBits {
    if slots.is_empty() {
        return LabelBits::ZERO;
    }
    let mut acc = slots[0];
    for s in &slots[1..] {
        acc = match op {
            LabelOp::And => acc & *s,
            LabelOp::Or => acc | *s,
            LabelOp::Xor => acc ^ *s,
            LabelOp::Not | LabelOp::Popcount => {
                unreachable!("non-nary label op passed to label N-ary kernel")
            }
        };
    }
    acc
}

fn usage(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::usage(msg)
}

fn overflow(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::overflow(msg)
}

/// Evaluate an N-ary set operator on the per-input count slice (`0` = absent, `>=1` = present).
pub fn eval_nary(op: NaryOp, counts: &[u64], clamp_min: bool) -> ProcessingResult<Option<u64>> {
    let n = counts.len();
    if n == 0 || n > MAX_NARY_INPUTS {
        return Err(usage(format!(
            "operator '{}' requires 1..={} inputs, got {}",
            op.as_str(),
            MAX_NARY_INPUTS,
            n
        )));
    }
    if clamp_min && !op.allows_clamp_min() {
        return Err(usage(format!(
            "clamp_min is not supported for operator '{}'",
            op.as_str()
        )));
    }

    match op {
        NaryOp::Sum => {
            let mut acc: u64 = 0;
            for &c in counts.iter().filter(|&&c| c != 0) {
                acc = acc
                    .checked_add(c)
                    .ok_or_else(|| overflow("sum overflow: u64::MAX exceeded"))?;
            }
            Ok(if acc == 0 { None } else { Some(acc) })
        }
        NaryOp::Union => {
            let present = counts.iter().filter(|&&c| c != 0).count() as u64;
            Ok(if present == 0 { None } else { Some(present) })
        }
        NaryOp::UnionMin => {
            let mut best: Option<u64> = None;
            for &c in counts.iter().filter(|&&c| c != 0) {
                best = Some(match best {
                    Some(b) => b.min(c),
                    None => c,
                });
            }
            Ok(best)
        }
        NaryOp::UnionMax => {
            let mut best: Option<u64> = None;
            for &c in counts.iter().filter(|&&c| c != 0) {
                best = Some(match best {
                    Some(b) => b.max(c),
                    None => c,
                });
            }
            Ok(best)
        }
        NaryOp::Intersect | NaryOp::IntersectMin | NaryOp::IntersectMax | NaryOp::IntersectSum => {
            if counts.contains(&0) {
                return Ok(None);
            }
            match op {
                NaryOp::Intersect => Ok(Some(counts[0])),
                NaryOp::IntersectMin => Ok(Some(*counts.iter().min().unwrap_or(&1))),
                NaryOp::IntersectMax => Ok(Some(*counts.iter().max().unwrap_or(&1))),
                NaryOp::IntersectSum => {
                    let mut acc: u64 = 0;
                    for &c in counts {
                        acc = acc
                            .checked_add(c)
                            .ok_or_else(|| overflow("intersect-sum overflow: u64::MAX exceeded"))?;
                    }
                    Ok(Some(acc))
                }
                _ => Ok(None),
            }
        }
        NaryOp::Difference => {
            if counts[0] == 0 || counts[1..].iter().any(|&c| c != 0) {
                Ok(None)
            } else {
                Ok(Some(counts[0]))
            }
        }
        NaryOp::Subtract => {
            let c0 = counts[0];
            if c0 == 0 {
                return Ok(None);
            }
            // Exact mathematical sum of up to 256 u64 values fits in u128 (< 2^72).
            let s: u128 = counts[1..].iter().map(|&c| u128::from(c)).sum();
            if u128::from(c0) > s {
                Ok(Some((u128::from(c0) - s) as u64))
            } else if clamp_min {
                Ok(Some(1))
            } else {
                Ok(None)
            }
        }
        NaryOp::SymmetricDifference => {
            let mut only: Option<u64> = None;
            let mut cnt = 0usize;
            for &c in counts {
                if c != 0 {
                    cnt += 1;
                    only = Some(c);
                }
            }
            Ok(if cnt == 1 { only } else { None })
        }
    }
}

/// Evaluate a unary comparison or arithmetic operator on a present key (`c >= 1`).
/// For `c == 0` (absent key), always returns `Ok(None)` per SPEC §1.3.
pub fn eval_unary(
    op: UnaryOp,
    c: u64,
    param: u64,
    clamp_min: bool,
) -> ProcessingResult<Option<u64>> {
    if op.requires_nonzero_param() && param == 0 {
        return Err(usage(format!(
            "operator '{}' requires a non-zero parameter",
            op.as_str()
        )));
    }
    if clamp_min && !op.allows_clamp_min() {
        return Err(usage(format!(
            "clamp_min is not supported for operator '{}'",
            op.as_str()
        )));
    }
    if c == 0 {
        return Ok(None);
    }

    match op {
        UnaryOp::LessThan => Ok(if c < param { Some(c) } else { None }),
        UnaryOp::GreaterThan => Ok(if c > param { Some(c) } else { None }),
        UnaryOp::EqualTo => Ok(if c == param { Some(c) } else { None }),
        UnaryOp::NotEqualTo => Ok(if c != param { Some(c) } else { None }),
        UnaryOp::AtLeast => Ok(if c >= param { Some(c) } else { None }),
        UnaryOp::AtMost => Ok(if c <= param { Some(c) } else { None }),
        UnaryOp::Increase => {
            let v = c
                .checked_add(param)
                .ok_or_else(|| overflow("increase overflow: u64::MAX exceeded"))?;
            Ok(Some(v))
        }
        UnaryOp::Decrease => {
            if c > param {
                Ok(Some(c - param))
            } else if clamp_min {
                Ok(Some(1))
            } else {
                Ok(None)
            }
        }
        UnaryOp::Multiply => {
            let v = c
                .checked_mul(param)
                .ok_or_else(|| overflow("multiply overflow: u64::MAX exceeded"))?;
            Ok(if v == 0 { None } else { Some(v) })
        }
        UnaryOp::Divide => {
            let q = c / param;
            Ok(if q == 0 { None } else { Some(q) })
        }
        UnaryOp::DivideRound => {
            let q0 = c / param;
            let r = c % param;
            // r >= X - r  <=>  2*r >= X, without multiplying by 2.
            // q0 + 1 never overflows u64 because q0 == c only when param == 1 (then r == 0).
            let q = if r >= param - r { q0 + 1 } else { q0 };
            Ok(Some(q.max(1)))
        }
        UnaryOp::Modulo => {
            let r = c % param;
            Ok(if r == 0 { None } else { Some(r) })
        }
    }
}

pub(crate) fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// Exact rational similarity result (§5): `num/den` reduced by gcd, zero denominator → `0/1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimilarityRatio {
    pub num: u128,
    pub den: u128,
}

impl SimilarityRatio {
    pub fn new(num: u128, den: u128) -> Self {
        if den == 0 || num == 0 {
            return Self { num: 0, den: 1 };
        }
        let g = gcd_u128(num, den);
        Self {
            num: num / g,
            den: den / g,
        }
    }

    pub fn as_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }
}

/// Metric-specific ratio from `(|K_A|, |K_B|, |K_A ∩ K_B|, Σ min(c_A,c_B), Σ max(c_A,c_B))`.
pub fn ratio_for_metric(metric: SimilarityMetric, stats: &SimilarityStats) -> SimilarityRatio {
    match metric {
        SimilarityMetric::Jaccard => {
            SimilarityRatio::new(stats.intersection_keys, stats.union_keys())
        }
        SimilarityMetric::WeightedJaccard => SimilarityRatio::new(stats.sum_min, stats.sum_max),
        SimilarityMetric::ContainmentAInB => {
            SimilarityRatio::new(stats.intersection_keys, stats.keys_a)
        }
        SimilarityMetric::ContainmentBInA => {
            SimilarityRatio::new(stats.intersection_keys, stats.keys_b)
        }
    }
}

/// Aggregate key-count statistics computed by streaming two sorted streams in lockstep.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SimilarityStats {
    pub keys_a: u128,
    pub keys_b: u128,
    pub intersection_keys: u128,
    pub sum_min: u128,
    pub sum_max: u128,
}

impl SimilarityStats {
    pub fn union_keys(self) -> u128 {
        self.keys_a + self.keys_b - self.intersection_keys
    }
}
