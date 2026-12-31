//! Pure-Rust k-mer cutoff heuristics compatible with smudgeplot's `L` and legacy `U`.
//!
//! Unlike the reference script (which indexes raw file rows assuming contiguous
//! coverages), histograms are expanded to a dense frequency vector indexed by real
//! coverage (`ys[c]` is the frequency at coverage `c`, missing bins are zero).

use std::collections::BTreeMap;

use crate::error::{ProcessingError, ProcessingResult};

pub const MAX_DENSE_COVERAGE: u64 = 50_000_000;
pub const U_MODE_WARNING: &str = "Warning: We discourage using the original hetmer algorithm. The updated (recommended) version does not require U.";

/// Indices `i` satisfying official `local_min` boundary conditions.
pub fn local_min(ys: &[u64]) -> Vec<usize> {
    (0..ys.len())
        .filter(|&i| (i == 0 || ys[i - 1] >= ys[i]) && (i + 1 == ys.len() || ys[i] < ys[i + 1]))
        .collect()
}

/// Exact Python `round(1.25 * m)` (round-half-to-even) using integer math on `5*m/4`.
pub fn round_1_25_half_even(m: u64) -> u64 {
    let scaled = m.saturating_mul(5);
    let q = scaled / 4;
    let r = scaled % 4;
    if r > 2 || (r == 2 && q % 2 == 1) {
        q.saturating_add(1)
    } else {
        q
    }
}

/// Estimate recommended lower cutoff `L = max(10, round_half_even(1.25 * first_local_min))`.
#[allow(non_snake_case)]
pub fn estimate_lower_cutoff_L(ys: &[u64]) -> ProcessingResult<u64> {
    let m = local_min(ys).first().copied().ok_or_else(|| {
        ProcessingError::invalid_input("histogram has no local minimum for L cutoff estimation")
    })?;
    Ok((10u64).max(round_1_25_half_even(m as u64)))
}

/// Official `round_up_nice`: `digits = ceil(log10(x))`, multiplier `10^(digits-1)` when
/// `digits <= 1` (using `1` for `x <= 1` to keep integer arithmetic exact) and
/// `10^(digits-2)` otherwise, returning `ceil(x/multiplier)*multiplier`.
/// Thus x=1->1, 9->9, 10->10, 11->11, 50->50, 99->99, 100->100, 101->110, 123->130.
pub fn round_up_nice(x: u64) -> u64 {
    if x <= 1 {
        return x;
    }
    // Smallest d with 10^d >= x is ceil(log10(x)) for all x >= 1.
    let mut power = 1u64;
    let mut digits = 0u32;
    while power < x {
        power = power.saturating_mul(10);
        digits += 1;
    }
    let multiplier = if digits <= 1 {
        1
    } else {
        10u64.pow(digits - 2)
    };
    x.div_ceil(multiplier) * multiplier
}

/// Estimate legacy upper cutoff `U` from the first coverage `i >= 1` whose cumulative
/// frequency share over coverages `1..=i` exceeds `0.998`, rounded by `round_up_nice`.
#[allow(non_snake_case)]
pub fn estimate_upper_cutoff_U(ys: &[u64]) -> ProcessingResult<u64> {
    let total: u128 = ys.iter().skip(1).map(|&f| u128::from(f)).sum();
    if total == 0 {
        return Err(ProcessingError::invalid_input(
            "histogram has zero frequency for coverage >= 1; cannot estimate U",
        ));
    }
    let mut cumulative = 0u128;
    for (i, &freq) in ys.iter().enumerate().skip(1) {
        cumulative += u128::from(freq);
        // cumulative / total > 0.998, cross-multiplied exactly.
        if cumulative * 1000 > total * 998 {
            return Ok(round_up_nice(i as u64));
        }
    }
    Ok(round_up_nice((ys.len() - 1) as u64))
}

/// Expand sparse `(coverage, frequency)` bins into dense `ys[c] = frequency`.
pub fn dense_histogram(bins: &BTreeMap<u64, u64>) -> ProcessingResult<Vec<u64>> {
    if bins.is_empty() {
        return Err(ProcessingError::invalid_input(
            "histogram contains no numeric coverage/frequency data rows",
        ));
    }
    let max_coverage = *bins.keys().next_back().unwrap();
    if max_coverage > MAX_DENSE_COVERAGE {
        return Err(ProcessingError::invalid_input(format!(
            "frequency spectrum max coverage {max_coverage} exceeds supported coverage span {MAX_DENSE_COVERAGE}"
        )));
    }
    let mut ys = vec![0u64; max_coverage as usize + 1];
    for (&coverage, &frequency) in bins {
        ys[coverage as usize] = frequency;
    }
    // Coverage 0 is not a k-mer count class; pin its slot to coverage 1 so the
    // `i == 0` boundary rule of `local_min` cannot create a spurious minimum at 0.
    if ys.len() > 1 {
        ys[0] = ys[1];
    }
    Ok(ys)
}

/// Parse two-column `coverage<TAB>frequency` text, tolerating comments, blanks,
/// headers/non-numeric rows, and merging duplicate coverage bins.
pub fn parse_histogram_text(content: &str) -> ProcessingResult<BTreeMap<u64, u64>> {
    let mut bins = BTreeMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut fields = trimmed.split_whitespace();
        let (Some(cov), Some(freq)) = (fields.next(), fields.next()) else {
            continue;
        };
        if let (Ok(c), Ok(f)) = (cov.parse::<u64>(), freq.parse::<u64>()) {
            let slot = bins.entry(c).or_insert(0u64);
            *slot = slot.checked_add(f).ok_or_else(|| {
                ProcessingError::invalid_input("histogram frequency sum overflowed u64")
            })?;
        }
    }
    Ok(bins)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_min_boundaries_and_valleys() {
        assert_eq!(local_min(&[5, 3, 4, 2, 1]), vec![1, 4]);
        assert_eq!(local_min(&[10, 20, 30]), vec![0]);
        assert_eq!(local_min(&[7]), vec![0]);
    }

    #[test]
    fn half_even_rounding_and_floor() {
        assert_eq!(round_1_25_half_even(0), 0);
        assert_eq!(round_1_25_half_even(2), 2); // 2.5 -> 2
        assert_eq!(round_1_25_half_even(4), 5);
        assert_eq!(round_1_25_half_even(6), 8); // 7.5 -> 8
        assert_eq!(round_1_25_half_even(8), 10);
        assert_eq!(round_1_25_half_even(10), 12); // 12.5 -> 12 (round-half-to-even)
        assert_eq!(round_1_25_half_even(12), 15);
        // Verify exact L floor and rounding together.
        let ys = |m: usize| {
            let mut v = vec![100u64; m + 2];
            v[m] = 1;
            v
        };
        assert_eq!(estimate_lower_cutoff_L(&ys(0)).unwrap(), 10);
        assert_eq!(estimate_lower_cutoff_L(&ys(2)).unwrap(), 10);
        assert_eq!(estimate_lower_cutoff_L(&ys(6)).unwrap(), 10);
        assert_eq!(estimate_lower_cutoff_L(&ys(8)).unwrap(), 10);
        assert_eq!(estimate_lower_cutoff_L(&ys(10)).unwrap(), 12);
        assert_eq!(estimate_lower_cutoff_L(&ys(12)).unwrap(), 15);
    }

    #[test]
    fn round_up_nice_official_cases() {
        let cases = [
            (1, 1),
            (9, 9),
            (10, 10),
            (11, 11),
            (50, 50),
            (99, 99),
            (100, 100),
            (101, 110),
            (123, 130),
        ];
        for (input, expected) in cases {
            assert_eq!(round_up_nice(input), expected, "x={input}");
        }
    }

    #[test]
    fn u_cutoff_finds_99_8_percent_coverage() {
        let mut ys = vec![0u64; 101];
        ys[1] = 9980;
        ys[20] = 15;
        ys[50] = 5;
        // cumulative at 20 is 9995/10000 = 0.9995 > 0.998 -> coverage 20 -> nice 20
        assert_eq!(estimate_upper_cutoff_U(&ys).unwrap(), 20);
    }
}
