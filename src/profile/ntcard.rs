//! Streaming approximate k-mer histogram estimation via the ntCard statistical model.
//!
//! Reference: Mohamadi, Khan & Birol (2017), *ntCard: a streaming algorithm for
//! cardinality estimation in genomics data*, Bioinformatics 33(9):1324–1330,
//! DOI 10.1093/bioinformatics/btw832.
//!
//! Method (equations 14 and 16 in the paper):
//! 1. Hash each canonical (optional) k-mer to a uniform 64-bit integer `h`.
//! 2. Subsample k-mers whose top `s` bits are zero (sampling rate `2^{-s}`).
//!    Because hashing is deterministic per k-mer, every occurrence of a sampled
//!    k-mer is observed (and non-sampled k-mers never enter the table).
//! 3. Accumulate observed occurrences into `2^r` multiplicity buckets indexed by
//!    the low `r` bits of `h`: `t[i] += 1`. Memory is fixed at `8 * 2^r` bytes and
//!    never grows with the number of distinct k-mers.
//! 4. Reconstruct population coverage frequencies from bucket-value frequencies
//!    `p_i` via the collision-correcting recurrence (eq. 14) and distinct total
//!    `F_0 = -2^{s+r} ln(p_0)` (eq. 16).
//!
//! Output is a plain two-column `coverage\tfrequency` histogram compatible with
//! `rustkmer profile -i`. Estimates are explicitly marked approximate.

use std::collections::BTreeMap;

use crate::error::ProcessingError;
use crate::kmer::canonical::canonical_kmer_u128;

pub const DEFAULT_SAMPLE_BITS: u32 = 10;
pub const DEFAULT_RESOLUTION_BITS: u32 = 24;
pub const DEFAULT_MAX_COVERAGE: u64 = 2_000;

/// Splitmix64 finalizer: deterministic, uniform 64-bit avalanche mixing.
#[inline]
fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[inline]
fn base_code(byte: u8) -> Option<u128> {
    match byte {
        b'A' | b'a' => Some(0),
        b'C' | b'c' => Some(1),
        b'G' | b'g' => Some(2),
        b'T' | b't' => Some(3),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NtCardParams {
    pub kmer_size: usize,
    pub canonical: bool,
    /// `s`: top `s` bits of hash must be zero (sampling rate `1 / 2^s`).
    pub sample_bits: u32,
    /// `r`: number of resolution bits (bucket count `2^r`, memory `8 * 2^r` bytes).
    pub resolution_bits: u32,
    /// Maximum coverage bin emitted in the reconstructed histogram.
    pub max_coverage: u64,
}

impl NtCardParams {
    pub fn validate(&self) -> Result<(), ProcessingError> {
        self.validate_with_k_range(1, 64)
    }

    fn validate_with_k_range(&self, min_k: usize, max_k: usize) -> Result<(), ProcessingError> {
        if !(min_k..=max_k).contains(&self.kmer_size) {
            return Err(ProcessingError::usage(format!(
                "k-mer length must be in {min_k}..={max_k}, got {}",
                self.kmer_size
            )));
        }
        if !(1..=40).contains(&self.sample_bits) {
            return Err(ProcessingError::usage(format!(
                "--sample-bits must be in 1..=40, got {}",
                self.sample_bits
            )));
        }
        if !(12..=28).contains(&self.resolution_bits) {
            return Err(ProcessingError::usage(format!(
                "--resolution-bits must be in 12..=28, got {}",
                self.resolution_bits
            )));
        }
        if self.max_coverage == 0 {
            return Err(ProcessingError::usage(
                "--max-coverage must be at least 1".to_string(),
            ));
        }
        if self.sample_bits + self.resolution_bits >= 64 {
            return Err(ProcessingError::usage(
                "--sample-bits + --resolution-bits must be less than 64".to_string(),
            ));
        }
        Ok(())
    }

    pub fn sampling_rate(&self) -> f64 {
        2f64.powi(-(self.sample_bits as i32))
    }

    pub fn bucket_count(&self) -> usize {
        1usize << self.resolution_bits
    }
}

#[derive(Debug, Clone)]
pub struct NtCardEstimate {
    /// Sparse nonzero `(coverage, estimated_frequency)` pairs sorted by coverage.
    pub frequencies: BTreeMap<u64, u64>,
    /// Estimated total number of distinct k-mers (`F_0`).
    pub estimated_distinct: u64,
    /// Unbiased estimate of total valid k-mer windows (F1 = sampled_occurrences * 2^s),
    /// unaffected by the `--max-coverage` histogram display cap.
    pub estimated_total_windows: u64,
    /// Estimated sum of coverage * frequency over emitted bins.
    pub estimated_observations: u64,
    /// Highest coverage bin with nonzero estimated frequency (0 when empty).
    pub max_coverage: u64,
    /// Total valid ACGT-only k-mer windows read from input.
    pub total_windows: u64,
    /// Total occurrences that passed the sampling criterion.
    pub sampled_occurrences: u64,
    /// Fraction of buckets that are nonzero.
    pub bucket_occupancy: f64,
    pub params: NtCardParams,
}

pub struct NtCardEstimator {
    params: NtCardParams,
    buckets: Vec<u64>,
    mask: u128,
    sample_shift: u32,
    bucket_mask: u64,
    total_windows: u64,
    sampled_occurrences: u64,
}

/// Immutable, `Copy` parameters for stateless parallel chunk sampling.
///
/// Workers never hold a `2^r` multiplicity table; each worker only returns the bucket indices of
/// subsampled hits (expected `windows / 2^s` integers). Merging all hit lists into a single table
/// performs exact integer additions, so the resulting bucket table is identical to sequential
/// `add_sequence` regardless of worker count or scheduling order.
#[derive(Debug, Clone, Copy)]
pub struct NtCardChunkSampler {
    kmer_size: usize,
    canonical: bool,
    mask: u128,
    sample_shift: u32,
    bucket_mask: u64,
}

impl NtCardChunkSampler {
    /// Sample all valid k-mers in `bytes` (which may contain multiple sequences separated by any
    /// non-ACGT byte, e.g. `b'N'`), returning `(windows, sampled_occurrences, hit_bucket_indices)`.
    pub fn sample_chunk(&self, bytes: &[u8]) -> (u64, u64, Vec<u32>) {
        let k = self.kmer_size;
        let canonical = self.canonical;
        let mask = self.mask;
        let sample_shift = self.sample_shift;
        let bucket_mask = self.bucket_mask;
        let mut val: u128 = 0;
        let mut run_len: usize = 0;
        let mut windows = 0u64;
        let mut sampled = 0u64;
        let mut hits = Vec::new();
        for &byte in bytes {
            if let Some(code) = base_code(byte) {
                val = ((val << 2) | code) & mask;
                run_len += 1;
                if run_len >= k {
                    windows += 1;
                    let key = if canonical {
                        match canonical_kmer_u128(val, k) {
                            Ok(c) => c,
                            Err(_) => continue,
                        }
                    } else {
                        val
                    };
                    let h = mix64(
                        (key as u64) ^ ((key >> 64) as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93),
                    );
                    if (h >> sample_shift) == 0 {
                        let idx = (h & bucket_mask) as usize;
                        hits.push(idx as u32);
                        sampled += 1;
                    }
                }
            } else {
                val = 0;
                run_len = 0;
            }
        }
        (windows, sampled, hits)
    }
}

impl NtCardEstimator {
    pub fn new(params: NtCardParams) -> Result<Self, ProcessingError> {
        params.validate()?;
        Self::new_validated(params)
    }

    /// Construct an estimator for large k (`65..=256`) whose hit bucket indices are
    /// supplied externally via [`Self::merge_sample_hits`]. `add_sequence` and
    /// `chunk_sampler` remain u128-only and must not be used on such estimators.
    pub fn new_for_large_k(params: NtCardParams) -> Result<Self, ProcessingError> {
        params.validate_with_k_range(65, 256)?;
        Self::new_validated(params)
    }

    fn new_validated(params: NtCardParams) -> Result<Self, ProcessingError> {
        let n = params.bucket_count();
        let mask: u128 = if 2 * params.kmer_size >= 128 {
            u128::MAX
        } else {
            (1u128 << (2 * params.kmer_size)) - 1
        };
        Ok(Self {
            sample_shift: 64 - params.sample_bits,
            bucket_mask: (n as u64) - 1,
            params,
            buckets: vec![0; n],
            mask,
            total_windows: 0,
            sampled_occurrences: 0,
        })
    }

    /// Fixed table memory in bytes (`8 * 2^r`).
    pub fn table_bytes(&self) -> usize {
        std::mem::size_of::<u64>() * self.buckets.len()
    }

    /// Extract the `Copy` sampling context for parallel workers.
    pub fn chunk_sampler(&self) -> NtCardChunkSampler {
        NtCardChunkSampler {
            kmer_size: self.params.kmer_size,
            canonical: self.params.canonical,
            mask: self.mask,
            sample_shift: self.sample_shift,
            bucket_mask: self.bucket_mask,
        }
    }

    /// Merge pre-sampled hit bucket indices and window counters into this single multiplicity table.
    ///
    /// Because bucket accumulation is exact integer addition, merging partial hit lists produces
    /// the identical table as sequential `add_sequence` calls in any order.
    pub fn merge_sample_hits(
        &mut self,
        windows: u64,
        sampled_occurrences: u64,
        hit_bucket_indices: &[u32],
    ) -> Result<(), ProcessingError> {
        if sampled_occurrences != hit_bucket_indices.len() as u64 {
            return Err(ProcessingError::usage(format!(
                "internal ntCard merge mismatch: sampled_occurrences={} hit_len={}",
                sampled_occurrences,
                hit_bucket_indices.len()
            )));
        }
        for &idx in hit_bucket_indices {
            let slot = self.buckets.get_mut(idx as usize).ok_or_else(|| {
                ProcessingError::usage(format!("ntCard hit bucket index {idx} out of bounds"))
            })?;
            *slot = slot.saturating_add(1);
        }
        self.total_windows = self.total_windows.saturating_add(windows);
        self.sampled_occurrences = self.sampled_occurrences.saturating_add(sampled_occurrences);
        Ok(())
    }

    /// Feed one sequence record (skip-N semantics identical to exact `count`).
    pub fn add_sequence(&mut self, seq: &[u8]) -> Result<(), ProcessingError> {
        let k = self.params.kmer_size;
        if k > 64 {
            return Err(ProcessingError::usage(
                "NtCardEstimator::add_sequence only supports k<=64; feed large-k samples via merge_sample_hits"
                    .to_string(),
            ));
        }
        let canonical = self.params.canonical;
        let mut val: u128 = 0;
        let mut run_len: usize = 0;
        for &byte in seq {
            if let Some(code) = base_code(byte) {
                val = ((val << 2) | code) & self.mask;
                run_len += 1;
                if run_len >= k {
                    self.total_windows = self.total_windows.saturating_add(1);
                    let key = if canonical {
                        canonical_kmer_u128(val, k)?
                    } else {
                        val
                    };
                    let h = mix64(
                        (key as u64) ^ ((key >> 64) as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93),
                    );
                    if (h >> self.sample_shift) == 0 {
                        let idx = (h & self.bucket_mask) as usize;
                        self.buckets[idx] = self.buckets[idx].saturating_add(1);
                        self.sampled_occurrences += 1;
                    }
                }
            } else {
                val = 0;
                run_len = 0;
            }
        }
        Ok(())
    }

    /// Reconstruct the full-population histogram using equations (14) and (16).
    pub fn estimate(&self) -> Result<NtCardEstimate, ProcessingError> {
        let n = self.buckets.len() as f64;
        let t_rec = self.params.max_coverage.min(100_000) as usize;

        let mut nonzero_buckets: u64 = 0;
        // bucket value -> count of buckets holding that value (only for values <= t_rec)
        let mut val_counts = vec![0u64; t_rec + 1];
        for &v in &self.buckets {
            if v != 0 {
                nonzero_buckets += 1;
                if (v as usize) <= t_rec {
                    val_counts[v as usize] += 1;
                }
            }
        }
        let occupancy = nonzero_buckets as f64 / n;

        if self.total_windows == 0 || nonzero_buckets == 0 {
            return Ok(NtCardEstimate {
                frequencies: BTreeMap::new(),
                estimated_distinct: 0,
                estimated_total_windows: 0,
                estimated_observations: 0,
                max_coverage: 0,
                total_windows: self.total_windows,
                sampled_occurrences: self.sampled_occurrences,
                bucket_occupancy: occupancy,
                params: self.params,
            });
        }

        // p0 is the fraction of EMPTY buckets (bucket value == 0).
        let p0 = (self.buckets.len() as u64 - nonzero_buckets) as f64 / n;
        if p0 <= 1e-9 {
            return Err(ProcessingError::usage(format!(
                "ntCard bucket table is saturated (p0={:.3e}, occupancy={:.4}): decrease --sample-bits or increase --resolution-bits",
                p0, occupancy
            )));
        }
        let ln_p0 = p0.ln();
        let scale = 2f64.powi((self.params.sample_bits + self.params.resolution_bits) as i32);
        let f0_est = -scale * ln_p0;

        let p: Vec<f64> = val_counts.iter().map(|&c| c as f64 / n).collect();
        let mut f_hat = vec![0.0f64; t_rec + 1];
        let mut frequencies = BTreeMap::<u64, u64>::new();

        for i in 1..=t_rec {
            let mut inner = 0.0f64;
            for (j, fj) in f_hat.iter().enumerate().take(i).skip(1) {
                inner += (j as f64) * p[i - j] * fj;
            }
            let fi = -p[i] / (p0 * ln_p0) - inner / ((i as f64) * p0);
            f_hat[i] = fi;
            let est = (fi * f0_est).max(0.0).round();
            if est.is_finite() && est >= 0.5 {
                // Guard against u64 saturation on pathological inputs.
                let est_u64 = if est >= u64::MAX as f64 {
                    u64::MAX
                } else {
                    est as u64
                };
                frequencies.insert(i as u64, est_u64);
            }
        }

        let mut weighted: u128 = 0;
        for (&cov, &freq) in &frequencies {
            weighted = weighted.saturating_add(u128::from(cov).saturating_mul(u128::from(freq)));
        }
        let max_cov = frequencies.keys().next_back().copied().unwrap_or(0);
        let est_distinct = f0_est.round().clamp(0.0, u64::MAX as f64) as u64;
        let est_obs = weighted.min(u128::from(u64::MAX)) as u64;

        let f1_est = ((self.sampled_occurrences as u128) << self.params.sample_bits)
            .min(u128::from(u64::MAX)) as u64;
        Ok(NtCardEstimate {
            frequencies,
            estimated_distinct: est_distinct,
            estimated_total_windows: f1_est,
            estimated_observations: est_obs,
            max_coverage: max_cov,
            total_windows: self.total_windows,
            sampled_occurrences: self.sampled_occurrences,
            bucket_occupancy: occupancy,
            params: self.params,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_seq_from_kmer_key(key: u128, k: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(k);
        for i in (0..k).rev() {
            let code = (key >> (2 * i)) & 3;
            out.push(b"ACGT"[code as usize]);
        }
        out
    }

    #[test]
    fn ntcard_recovers_synthetic_multi_peak_histogram_within_tolerance() {
        // 40,000 k-mers at coverage 10, 25,000 at coverage 20, 15,000 at coverage 35.
        // Total distinct = 80,000. Use sample_bits=3 (1/8 sampling) and r=20 (1M buckets, 8 MiB)
        // so ~10,000 distinct keys are sampled and collisions are well modeled by eq. (14).
        let params = NtCardParams {
            kmer_size: 21,
            canonical: false,
            sample_bits: 3,
            resolution_bits: 20,
            max_coverage: 80,
        };
        let mut est = NtCardEstimator::new(params).unwrap();
        let mut rng: u64 = 123_456_789;
        let mut next_key = 1u128;
        for (target_count, n_keys) in [(10usize, 40_000usize), (20, 25_000), (35, 15_000)] {
            for _ in 0..n_keys {
                // Spread keys apart with random spacing to avoid identical high prefixes.
                rng = rng
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                next_key = next_key.wrapping_add((rng >> 48) as u128 % 97 + 1);
                let key = next_key & ((1u128 << 42) - 1);
                let seq = encode_seq_from_kmer_key(key, 21);
                // Separate flanks with an 'N' so windows never span across distinct keys.
                for _ in 0..target_count {
                    est.add_sequence(&seq).unwrap();
                    est.add_sequence(b"N").unwrap();
                }
            }
        }
        let out = est.estimate().unwrap();
        let total_distinct = out.estimated_distinct as f64;
        assert!(
            (total_distinct - 80_000.0).abs() / 80_000.0 < 0.06,
            "F0 estimate {total_distinct} too far from 80000"
        );
        let f1_est = out.estimated_total_windows as f64;
        assert!(
            (f1_est - 1_425_000.0).abs() / 1_425_000.0 < 0.03,
            "F1 (total windows) estimate {f1_est} too far from 1425000"
        );
        for (cov, true_val) in [(10u64, 40_000.0f64), (20, 25_000.0), (35, 15_000.0)] {
            let got = out.frequencies.get(&cov).copied().unwrap_or(0) as f64;
            assert!(
                (got - true_val).abs() / true_val < 0.18,
                "coverage bin {} estimate {} too far from {}",
                cov,
                got,
                true_val
            );
        }
    }

    #[test]
    fn ntcard_skip_n_and_canonical_invariance() {
        let seq = b"ACGTTGCAACGTNNNNACGTTGCAACGT";
        let params_nc = NtCardParams {
            kmer_size: 5,
            canonical: false,
            sample_bits: 1,
            resolution_bits: 16,
            max_coverage: 50,
        };
        let mut a = NtCardEstimator::new(params_nc).unwrap();
        a.add_sequence(seq).unwrap();

        let mut rc = Vec::with_capacity(seq.len());
        for &b in seq.iter().rev() {
            rc.push(match b {
                b'A' => b'T',
                b'T' => b'A',
                b'C' => b'G',
                b'G' => b'C',
                other => other,
            });
        }
        let mut b = NtCardEstimator::new(params_nc).unwrap();
        b.add_sequence(&rc).unwrap();
        assert_eq!(a.sampled_occurrences, b.sampled_occurrences);
        assert_eq!(a.total_windows, b.total_windows);

        let params_c = NtCardParams {
            canonical: true,
            ..params_nc
        };
        let mut c1 = NtCardEstimator::new(params_c).unwrap();
        let mut c2 = NtCardEstimator::new(params_c).unwrap();
        c1.add_sequence(seq).unwrap();
        c2.add_sequence(&rc).unwrap();
        assert_eq!(
            c1.buckets, c2.buckets,
            "canonical bucket tables must be strand-invariant"
        );
    }

    #[test]
    fn ntcard_empty_input_and_saturated_buckets_handled() {
        let base = NtCardParams {
            kmer_size: 21,
            canonical: false,
            sample_bits: 2,
            resolution_bits: 12,
            max_coverage: 50,
        };
        // 1. Truly empty input -> zero estimate, no error.
        let est = NtCardEstimator::new(base).unwrap();
        let empty = est.estimate().unwrap();
        assert_eq!(empty.estimated_distinct, 0);
        assert_eq!(empty.max_coverage, 0);
        assert!(empty.frequencies.is_empty());

        // 2. Non-empty input whose few distinct keys miss the sample -> clean zero estimate, no panic.
        let mut sparse = NtCardEstimator::new(base).unwrap();
        sparse.add_sequence(b"ACGTACGTACGTACGTACGTACGT").unwrap();
        let s_out = sparse.estimate().unwrap();
        assert!(s_out.total_windows > 0);
        if s_out.sampled_occurrences == 0 {
            assert_eq!(s_out.estimated_distinct, 0);
            assert!(s_out.frequencies.is_empty());
        }

        // 3. Saturated bucket table: many distinct k-mers pushed into only 4096 buckets at 50% sampling.
        let sat_params = NtCardParams {
            sample_bits: 1,
            resolution_bits: 12,
            max_coverage: 50,
            ..base
        };
        let mut sat = NtCardEstimator::new(sat_params).unwrap();
        for k in 0..50_000u128 {
            let seq = encode_seq_from_kmer_key(k.wrapping_mul(7919) & ((1u128 << 42) - 1), 21);
            sat.add_sequence(&seq).unwrap();
        }
        match sat.estimate() {
            Ok(out) => {
                assert!(out.bucket_occupancy > 0.999);
            }
            Err(e) => {
                assert_eq!(
                    e.exit_code(),
                    Some(2),
                    "saturation must be a usage error: {e}"
                );
            }
        }
    }

    #[test]
    fn ntcard_params_validation_rejects_bad_ranges() {
        let base = NtCardParams {
            kmer_size: 21,
            canonical: false,
            sample_bits: 10,
            resolution_bits: 20,
            max_coverage: 100,
        };
        assert!(base.validate().is_ok());
        for bad in [
            NtCardParams {
                sample_bits: 0,
                ..base
            },
            NtCardParams {
                sample_bits: 41,
                ..base
            },
            NtCardParams {
                resolution_bits: 11,
                ..base
            },
            NtCardParams {
                resolution_bits: 29,
                ..base
            },
            NtCardParams {
                max_coverage: 0,
                ..base
            },
            NtCardParams {
                sample_bits: 40,
                resolution_bits: 24,
                ..base
            },
        ] {
            assert!(
                bad.validate().is_err(),
                "expected validation error for {bad:?}"
            );
        }
    }
}
