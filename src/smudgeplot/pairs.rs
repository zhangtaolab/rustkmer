use crate::database::format::RKDatabase;
use crate::kmer::canonical::canonical_kmer_u128;
use crate::kmer::encoding::reverse_complement_u128;
use crate::smudgeplot::smu::{SmuRow, SmuTable};
use crate::smudgeplot::{SmudgeplotError, SmudgeplotResult};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// Configuration for canonicalization, symmetric expansion, and pair counting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairSearchConfig {
    /// Keep canonical classes whose merged count is at least this value (`L`).
    pub min_count: u64,
    /// A pair participates in degree counting only when its count sum is <= this value.
    pub sum_max: u64,
    /// Count each retained unordered oriented pair separately (current reference behavior).
    /// If false, deduplicate by unordered canonical-class IDs after oriented degree filtering.
    pub oriented_pair_counting: bool,
    /// Reproduce the reference output-loop omission of `minor == 500`.
    /// This is opt-in; the safe/default behavior includes that valid cell.
    pub legacy_exclude_minor_500: bool,
}

impl Default for PairSearchConfig {
    fn default() -> Self {
        Self {
            min_count: 1,
            sum_max: 1000,
            oriented_pair_counting: true,
            legacy_exclude_minor_500: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct OrientedEntry {
    key: u128,
    count: u64,
    class_id: usize,
}

/// Build a SMU histogram from raw `(low-bit-encoded k-mer, count)` entries.
///
/// Every key is canonicalized regardless of any external canonicality claim.
/// Duplicate canonical classes are merged before `L` filtering and expansion.
pub fn hetmer_histogram_from_entries(
    k: usize,
    entries: &[(u128, u32)],
    config: &PairSearchConfig,
) -> SmudgeplotResult<SmuTable> {
    search_entries(k, entries.iter().map(|&(k, c)| (k, u64::from(c))), config)
}

/// RKDB adapter. The database header's `canonical` and `sorted` flags are not trusted.
pub fn hetmer_histogram_from_rkdb(
    database: &RKDatabase,
    config: &PairSearchConfig,
) -> SmudgeplotResult<SmuTable> {
    search_entries(
        database.header.kmer_size as usize,
        database
            .entries
            .iter()
            .map(|entry| (entry.kmer, u64::from(entry.count))),
        config,
    )
}

/// Exact `u64`-count adapter (used for RKDB v3 streaming pair extraction).
pub fn hetmer_histogram_from_u64_entries(
    k: usize,
    entries: impl IntoIterator<Item = (u128, u64)>,
    config: &PairSearchConfig,
) -> SmudgeplotResult<SmuTable> {
    search_entries(k, entries, config)
}

fn search_entries(
    k: usize,
    input: impl IntoIterator<Item = (u128, u64)>,
    config: &PairSearchConfig,
) -> SmudgeplotResult<SmuTable> {
    validate_config(k, config)?;

    let mut canonical = BTreeMap::<u128, u64>::new();
    for (index, (key, count)) in input.into_iter().enumerate() {
        if count == 0 {
            return Err(SmudgeplotError::InvalidCount { index, count: 0 });
        }
        if k < 64 && key >= (1u128 << (2 * k)) {
            return Err(SmudgeplotError::InvalidKmerEncoding { kmer: key, k });
        }
        let canonical_key =
            canonical_kmer_u128(key, k).map_err(|_| SmudgeplotError::InvalidKmerSize(k))?;
        let merged = canonical.entry(canonical_key).or_insert(0);
        *merged = merged
            .checked_add(count)
            .ok_or(SmudgeplotError::ArithmeticOverflow(
                "canonical class counts",
            ))?;
    }

    let mut oriented = Vec::new();
    for (class_id, (key, count)) in canonical.into_iter().enumerate() {
        if count < config.min_count || count >= config.sum_max {
            continue;
        }
        let reverse = reverse_complement_u128(key, k);
        oriented.push(OrientedEntry {
            key,
            count,
            class_id,
        });
        if reverse != key {
            oriented.push(OrientedEntry {
                key: reverse,
                count,
                class_id,
            });
        }
    }
    oriented.sort_unstable_by_key(|entry| entry.key);

    let mut degrees = vec![0u32; oriented.len()];
    walk_pairs(&oriented, k, |left, right| {
        if pair_sum(&oriented, left, right)? <= config.sum_max {
            degrees[left] = degrees[left]
                .checked_add(1)
                .ok_or(SmudgeplotError::ArithmeticOverflow("pair degree"))?;
            degrees[right] = degrees[right]
                .checked_add(1)
                .ok_or(SmudgeplotError::ArithmeticOverflow("pair degree"))?;
        }
        Ok(())
    })?;

    let mut histogram = BTreeMap::<(u32, u32), u64>::new();
    let mut canonical_pairs = BTreeSet::<(usize, usize)>::new();
    walk_pairs(&oriented, k, |left, right| {
        let sum = pair_sum(&oriented, left, right)?;
        if sum > config.sum_max || degrees[left] != 1 || degrees[right] != 1 {
            return Ok(());
        }
        if !config.oriented_pair_counting {
            let a = oriented[left].class_id;
            let b = oriented[right].class_id;
            let physical_pair = if a <= b { (a, b) } else { (b, a) };
            if !canonical_pairs.insert(physical_pair) {
                return Ok(());
            }
        }

        let left_count = oriented[left].count;
        let right_count = oriented[right].count;
        let minor = left_count.min(right_count) as u32;
        let major = left_count.max(right_count) as u32;
        if config.legacy_exclude_minor_500 && minor == 500 {
            return Ok(());
        }
        let frequency = histogram.entry((minor, major)).or_insert(0);
        *frequency = frequency
            .checked_add(1)
            .ok_or(SmudgeplotError::ArithmeticOverflow("pair frequency"))?;
        Ok(())
    })?;

    SmuTable::from_rows(histogram.into_iter().map(|((cov_b, cov_a), freq)| SmuRow {
        cov_b,
        cov_a,
        freq,
    }))
}

fn validate_config(k: usize, config: &PairSearchConfig) -> SmudgeplotResult<()> {
    if !(1..=64).contains(&k) {
        return Err(SmudgeplotError::InvalidKmerSize(k));
    }
    if config.min_count == 0 {
        return Err(SmudgeplotError::InvalidPairConfig(
            "min_count must be positive".to_string(),
        ));
    }
    if config.sum_max < 2 || config.sum_max > u64::from(u32::MAX) {
        return Err(SmudgeplotError::InvalidPairConfig(
            "sum_max must be in 2..=u32::MAX so SMU coverages cannot overflow".to_string(),
        ));
    }
    Ok(())
}

fn pair_sum(entries: &[OrientedEntry], left: usize, right: usize) -> SmudgeplotResult<u64> {
    entries[left]
        .count
        .checked_add(entries[right].count)
        .ok_or(SmudgeplotError::ArithmeticOverflow("pair count sum"))
}

/// Enumerate every unordered oriented Hamming-1 pair exactly once without storing edges.
fn walk_pairs(
    entries: &[OrientedEntry],
    k: usize,
    mut emit: impl FnMut(usize, usize) -> SmudgeplotResult<()>,
) -> SmudgeplotResult<()> {
    walk_range(entries, k, 0..entries.len(), 0, &mut emit)
}

fn walk_range(
    entries: &[OrientedEntry],
    k: usize,
    range: Range<usize>,
    position: usize,
    emit: &mut impl FnMut(usize, usize) -> SmudgeplotResult<()>,
) -> SmudgeplotResult<()> {
    if range.len() < 2 || position >= k {
        return Ok(());
    }

    let shift = 2 * (k - position - 1);
    let suffix_mask = if shift == 0 { 0 } else { (1u128 << shift) - 1 };
    let mut groups: [Range<usize>; 4] = std::array::from_fn(|_| 0..0);
    let mut cursor = range.start;
    for (base, group) in groups.iter_mut().enumerate() {
        let start = cursor;
        while cursor < range.end && ((entries[cursor].key >> shift) & 0b11) == base as u128 {
            cursor += 1;
        }
        *group = start..cursor;
    }

    let mut cursors: [usize; 4] = std::array::from_fn(|base| groups[base].start);
    loop {
        let mut minimum_suffix: Option<u128> = None;
        for base in 0..4 {
            if cursors[base] < groups[base].end {
                let suffix = entries[cursors[base]].key & suffix_mask;
                minimum_suffix = Some(match minimum_suffix {
                    None => suffix,
                    Some(current) => current.min(suffix),
                });
            }
        }
        let Some(minimum_suffix) = minimum_suffix else {
            break;
        };

        let mut matching = [0usize; 4];
        let mut matching_len = 0;
        for base in 0..4 {
            if cursors[base] < groups[base].end
                && entries[cursors[base]].key & suffix_mask == minimum_suffix
            {
                matching[matching_len] = cursors[base];
                matching_len += 1;
                cursors[base] += 1;
            }
        }
        for left in 0..matching_len {
            for right in (left + 1)..matching_len {
                emit(matching[left], matching[right])?;
            }
        }
    }

    for group in groups {
        walk_range(entries, k, group, position + 1, emit)?;
    }
    Ok(())
}
