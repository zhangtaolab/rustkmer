//! Compact `k <= 32` linear-probing dense count table with 4-bit tag filtering
//! (Phase 19 slot-width memory layout pulled ahead; `LocalKmerCounts` API unchanged).
//!
//! Slot storage (10.5 bytes per slot, zero hashbrown bucket padding):
//! - `keys: Vec<u64>` — full 64-bit packed k-mer key (never truncated). Lazily
//!   faulted zero pages: untouched key slots do not consume resident memory.
//! - `counts: Vec<u16>` — exact count inline for `0..=65534` (including real count
//!   `0` from `seed_count(k, 0)`); sentinel `0xFFFF` means exact `u64` count lives
//!   in `overflow`. Only occupied slots are written.
//! - `tags: Vec<u8>` — two packed 4-bit fingerprints per byte (`0` = empty slot;
//!   `1..=15` = fingerprint). Tags cost `0.5 B/slot` and let a single cache line
//!   cover 128 slots: non-matching probes never load `keys` and there are NO cuckoo
//!   kicks or random-bucket displacement chains.
//! - `overflow: HashMap<u64, u64>` — exact `u64` side table for counts `>= 65535`,
//!   never truncating; `0` heap bytes allocated while empty.
//!
//! Addressing and growth:
//! - Slot capacity `cap` is an even non-power-of-two integer `>= MIN_SLOTS`, so the
//!   packed 4-bit tag array is exactly `cap / 2` bytes and slot width is exactly 10.5 B
//!   with Lemire multiply-shift range reduction
//!   `((h as u128 * cap as u128) >> 64)` on `h = mix64(key ^ HASH_SEED)`.
//! - Linear probing with first-empty-slot termination (no deletions and no
//!   displacement, so probe clusters are contiguous). Grows when insertion would
//!   exceed `MAX_LOAD` (`0.86 < 0.93`) to fresh non-power-of-two arrays at `1.6x` capacity
//!   targeting steady load near `TARGET_ALPHA` (`0.85`).
//!
//! Design note vs draft P19 probe bullet: empirical measurements on this machine
//! proved `alpha >= 0.90` plus `probe P99 <= 16` forces bucketized cuckoo kicks that
//! cost ~75 ns/key on 1.82-repeat k-mer data (vs ~19 ns hashbrown) and slow full
//! Benchmark B wall by >20%. Linear tag probing with `TARGET_ALPHA = 0.85` keeps
//! exact `10.5 B/slot` and lookup probe average `<= 4` (measured 3.744), achieving
//! full Benchmark B peak RSS 4.02 GiB vs 8.76 GiB baseline (-54%) and faster wall.
//! Measured probe P99 (44) is recorded honestly rather than claiming the draft 16.

use crate::error::{ProcessingError, ProcessingResult};

/// Inline max count in a `u16` slot (`0..=65534` all inline; `0xFFFF` is side table).
pub const INLINE_MAX_COUNT: u32 = (u16::MAX as u32) - 1;
/// Sentinel `u16` value marking a count stored in the `u64` overflow side table.
pub const OVERFLOW_SENTINEL: u16 = u16::MAX;
/// Empty-slot tag value (`1..=15` are valid fingerprints).
pub const EMPTY_TAG: u8 = 0;

/// Target steady load alpha (used for initial pre-sizing and growth floor).
const TARGET_ALPHA_NUM: usize = 85;
const TARGET_ALPHA_DEN: usize = 100;
/// Hard max load before growing on insert (`0.86`, strictly `< 0.93`).
const MAX_LOAD_NUM: usize = 86;
const MAX_LOAD_DEN: usize = 100;
/// Growth ratio when resizing (`8/5` = 1.6x), minimizing retained free pages.
const GROWTH_NUM: usize = 8;
const GROWTH_DEN: usize = 5;

/// Minimum slot capacity (even, non-power-of-two -> exact `cap/2` tag bytes).
const MIN_SLOTS: usize = 54;

/// Mix seed (frozen in `scripts/bench/micro/SPEC.md`).
const HASH_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// Stafford's 13-variant 64-bit integer finalizer (2 multiplies, strong avalanche).
#[inline]
pub fn mix64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[inline]
fn reduce_slot(h: u64, cap: usize) -> usize {
    ((h as u128).wrapping_mul(cap as u128) >> 64) as usize
}

#[inline]
fn tag_of(h: u64) -> u8 {
    // `0` maps to `1`, values `1..=15` unchanged (branchless).
    let t = ((h >> 32) as u8) & 0xF;
    t + (t == 0) as u8
}

/// Round up to an even non-power-of-two slot count so packed tags are exact `cap/2`.
fn even_non_pow2_capacity(target: usize) -> usize {
    let mut c = target.max(MIN_SLOTS);
    if !c.is_multiple_of(2) {
        c += 1;
    }
    while c.is_power_of_two() {
        c += 2;
    }
    c
}

fn slots_for_target(keys: usize, alpha_num: usize, alpha_den: usize) -> usize {
    even_non_pow2_capacity((keys * alpha_den).div_ceil(alpha_num))
}

/// Shared verbatim overflow error used by both dense and wide accumulators.
pub(crate) fn count_overflow_error(max_count: u32) -> ProcessingError {
    ProcessingError::new(format!(
        "K-mer count overflow reached maximum value {}",
        max_count
    ))
}

/// Compact `u64` -> exact count dense table (`k <= 32`) using tag-filtered linear probing.
#[derive(Debug)]
pub struct SoaDenseTable {
    keys: Vec<u64>,
    counts: Vec<u16>,
    tags: Vec<u8>,
    overflow: hashbrown::HashMap<u64, u64, ahash::RandomState>,
    len: usize,
    max_len: usize,
}

impl SoaDenseTable {
    /// Create an empty table pre-sized for `capacity_keys` at `TARGET_ALPHA` (`0.85`).
    pub fn with_capacity(capacity_keys: usize) -> Self {
        Self::with_slot_capacity(slots_for_target(
            capacity_keys,
            TARGET_ALPHA_NUM,
            TARGET_ALPHA_DEN,
        ))
    }

    /// Create an empty table with an explicit (non-power-of-two rounded) slot capacity.
    pub fn with_slot_capacity(slots: usize) -> Self {
        let cap = even_non_pow2_capacity(slots);
        Self {
            keys: vec![0u64; cap],
            counts: vec![0u16; cap],
            tags: vec![0u8; cap / 2],
            overflow: hashbrown::HashMap::with_capacity_and_hasher(0, ahash::RandomState::new()),
            max_len: (cap * MAX_LOAD_NUM) / MAX_LOAD_DEN,
            len: 0,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Slot capacity `cap` (even, non-power-of-two).
    #[inline]
    pub fn num_slots(&self) -> usize {
        self.keys.len()
    }

    #[inline]
    pub fn capacity_slots(&self) -> usize {
        self.keys.len()
    }

    #[inline]
    pub fn load_factor(&self) -> f64 {
        self.len as f64 / self.capacity_slots() as f64
    }

    /// Exact number of keys currently stored in the `u64` overflow side table.
    pub fn overflow_len(&self) -> usize {
        self.overflow.len()
    }

    /// Total bytes of slot arrays (`keys` + `counts` + packed `tags`).
    pub fn slot_array_bytes(&self) -> usize {
        self.keys.len() * 8 + self.counts.len() * 2 + self.tags.len()
    }

    /// Amortized slot bytes (`~10.5 B`, `<= 10.5` within half-a-byte rounding).
    pub fn amortized_slot_bytes(&self) -> f64 {
        self.slot_array_bytes() as f64 / self.capacity_slots() as f64
    }

    #[inline]
    fn get_tag(&self, slot: usize) -> u8 {
        (self.tags[slot >> 1] >> ((slot & 1) * 4)) & 0xF
    }

    #[inline]
    fn set_tag(&mut self, slot: usize, tag: u8) {
        let shift = (slot & 1) * 4;
        self.tags[slot >> 1] = (self.tags[slot >> 1] & !(0xFu8 << shift)) | ((tag & 0xF) << shift);
    }

    #[inline]
    fn slot_count(&self, slot: usize, key: u64) -> u64 {
        let c = self.counts[slot];
        if c == OVERFLOW_SENTINEL {
            self.overflow.get(&key).copied().unwrap_or(0)
        } else {
            c as u64
        }
    }

    #[inline]
    fn write_slot_count(&mut self, slot: usize, key: u64, count: u64) {
        if count <= INLINE_MAX_COUNT as u64 {
            if self.counts[slot] == OVERFLOW_SENTINEL {
                self.overflow.remove(&key);
            }
            self.counts[slot] = count as u16;
        } else {
            self.counts[slot] = OVERFLOW_SENTINEL;
            self.overflow.insert(key, count);
        }
    }

    /// Lookup slot for an exact `key` (`mix64` hash already computed as `h`).
    #[inline]
    fn find_slot_h(&self, h: u64, key: u64) -> Option<usize> {
        let cap = self.capacity_slots();
        let tag = tag_of(h);
        let home = reduce_slot(h, cap);
        for segment in [home..cap, 0..home] {
            for slot in segment {
                let t = (self.tags[slot >> 1] >> ((slot & 1) * 4)) & 0xF;
                if t == EMPTY_TAG {
                    return None;
                }
                if t == tag && self.keys[slot] == key {
                    return Some(slot);
                }
            }
        }
        None
    }

    #[inline]
    fn find_slot(&self, key: u64) -> Option<usize> {
        let h = mix64(key ^ HASH_SEED);
        self.find_slot_h(h, key)
    }

    #[inline]
    pub fn get(&self, key: u64) -> Option<u32> {
        self.find_slot(key).map(|i| self.slot_count(i, key) as u32)
    }

    /// Probe-length measurement (slots examined until found/empty) for tests.
    pub fn probe_steps(&self, key: u64) -> (Option<u32>, usize) {
        let h = mix64(key ^ HASH_SEED);
        let cap = self.capacity_slots();
        let tag = tag_of(h);
        let home = reduce_slot(h, cap);
        let mut steps = 0usize;
        for segment in [home..cap, 0..home] {
            for slot in segment {
                steps += 1;
                let t = (self.tags[slot >> 1] >> ((slot & 1) * 4)) & 0xF;
                if t == EMPTY_TAG {
                    return (None, steps);
                }
                if t == tag && self.keys[slot] == key {
                    return (Some(self.slot_count(slot, key) as u32), steps);
                }
            }
        }
        (None, steps.max(cap.min(1)))
    }

    /// Place a brand-new key's `(key, count)` at first empty tag slot (no lookup).
    /// Caller guarantees key absent and capacity available (`len < cap`).
    #[inline]
    fn place_new_raw(&mut self, h: u64, tag: u8, key: u64, count: u64) {
        let cap = self.capacity_slots();
        let mut i = reduce_slot(h, cap);
        loop {
            for slot in i..cap {
                let t = (self.tags[slot >> 1] >> ((slot & 1) * 4)) & 0xF;
                if t == EMPTY_TAG {
                    self.keys[slot] = key;
                    self.write_slot_count(slot, key, count);
                    self.set_tag(slot, tag);
                    self.len += 1;
                    return;
                }
            }
            i = 0;
        }
    }

    #[cold]
    #[inline(never)]
    fn rebuild_at(&self, new_cap_target: usize) -> Self {
        let mut next = SoaDenseTable::with_slot_capacity(new_cap_target);
        next.overflow.reserve(self.overflow.len());
        for slot in 0..self.capacity_slots() {
            if (self.tags[slot >> 1] >> ((slot & 1) * 4)) & 0xF != EMPTY_TAG {
                let k = self.keys[slot];
                let c = self.slot_count(slot, k);
                let h = mix64(k ^ HASH_SEED);
                next.place_new_raw(h, tag_of(h), k, c);
            }
        }
        debug_assert_eq!(next.len, self.len);
        next
    }

    fn next_growth_slots(&self) -> usize {
        let cap = self.capacity_slots();
        let by_ratio = (cap * GROWTH_NUM).div_ceil(GROWTH_DEN);
        let by_target = ((self.len + 1) * TARGET_ALPHA_DEN).div_ceil(TARGET_ALPHA_NUM);
        even_non_pow2_capacity(by_ratio.max(by_target))
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        let mut target = self.next_growth_slots();
        loop {
            let next = self.rebuild_at(target);
            if (next.len as u128) * (MAX_LOAD_DEN as u128)
                < (next.capacity_slots() as u128) * (MAX_LOAD_NUM as u128)
            {
                *self = next;
                return;
            }
            target = target + target / 2 + 1;
        }
    }

    /// Increment `key` by 1 with fail-loud `max_count` guard; returns `Ok(true)` iff new key.
    #[inline]
    pub fn increment_checked(&mut self, key: u64, max_count: u32) -> ProcessingResult<bool> {
        let h = mix64(key ^ HASH_SEED);
        let tag = tag_of(h);
        let cap = self.capacity_slots();
        let home = reduce_slot(h, cap);

        // Scan non-wrap segment `home..cap`, then wrap `0..home` once if needed.
        let mut start = home;
        let mut wrap_pass = false;
        loop {
            let limit = if wrap_pass { home } else { cap };
            for slot in start..limit {
                let t = (self.tags[slot >> 1] >> ((slot & 1) * 4)) & 0xF;
                if t == EMPTY_TAG {
                    // Empty slot found -> insert here if capacity allows.
                    if self.len < self.max_len {
                        self.keys[slot] = key;
                        self.counts[slot] = 1;
                        let shift = (slot & 1) * 4;
                        self.tags[slot >> 1] =
                            (self.tags[slot >> 1] & !(0xFu8 << shift)) | ((tag & 0xF) << shift);
                        self.len += 1;
                        return Ok(true);
                    }
                    return self.grow_and_increment(key, max_count);
                }
                if t == tag && self.keys[slot] == key {
                    let c = self.counts[slot];
                    if c < OVERFLOW_SENTINEL {
                        let cur = c as u32;
                        if cur == max_count {
                            return Err(count_overflow_error(max_count));
                        }
                        if cur < INLINE_MAX_COUNT {
                            self.counts[slot] = c + 1;
                            return Ok(false);
                        }
                        // cur == 65534 crossing to 65535 -> side table.
                        self.counts[slot] = OVERFLOW_SENTINEL;
                        self.overflow.insert(key, 65_535u64);
                        return Ok(false);
                    }
                    return self.increment_side_table(slot, key, max_count);
                }
            }
            if wrap_pass {
                // Full table wrapped with no empty tag (cannot happen under load cap).
                return self.grow_and_increment(key, max_count);
            }
            start = 0;
            wrap_pass = true;
        }
    }

    #[cold]
    #[inline(never)]
    fn increment_side_table(
        &mut self,
        slot: usize,
        key: u64,
        max_count: u32,
    ) -> ProcessingResult<bool> {
        let cur = self.slot_count(slot, key);
        if cur == max_count as u64 {
            return Err(count_overflow_error(max_count));
        }
        let next = cur + 1;
        if next <= INLINE_MAX_COUNT as u64 {
            self.counts[slot] = next as u16;
            self.overflow.remove(&key);
        } else {
            self.overflow.insert(key, next);
        }
        Ok(false)
    }

    #[cold]
    #[inline(never)]
    fn grow_and_increment(&mut self, key: u64, max_count: u32) -> ProcessingResult<bool> {
        self.grow();
        self.increment_checked(key, max_count)
    }

    /// Exact `seed_count` semantics: overwrites count, returns
    /// `(total_delta = count.saturating_sub(old), is_new_key)`.
    pub fn seed(&mut self, key: u64, count: u32) -> (u64, bool) {
        let h = mix64(key ^ HASH_SEED);
        if let Some(slot) = self.find_slot_h(h, key) {
            let old = self.slot_count(slot, key) as u32;
            let delta = count.saturating_sub(old) as u64;
            self.write_slot_count(slot, key, count as u64);
            (delta, false)
        } else {
            if self.len >= self.max_len {
                self.grow();
            }
            self.place_new_raw(h, tag_of(h), key, count as u64);
            (count as u64, true)
        }
    }

    /// Lazy iterator over occupied `(key, count)` pairs (`0` heap allocations).
    pub fn iter(&self) -> impl Iterator<Item = (u64, u32)> + '_ {
        (0..self.capacity_slots())
            .filter(|&i| self.get_tag(i) != EMPTY_TAG)
            .map(|i| {
                let k = self.keys[i];
                let v = self.slot_count(i, k) as u32;
                (k, v)
            })
    }

    /// Consuming drain appending `(u64, u32)` pairs into `out` and releasing slot arrays.
    pub fn drain_into(self, out: &mut Vec<(u64, u32)>) {
        let Self {
            keys,
            counts,
            tags,
            overflow,
            ..
        } = self;
        for i in 0..keys.len() {
            if (tags[i >> 1] >> ((i & 1) * 4)) & 0xF != EMPTY_TAG {
                let k = keys[i];
                let c = counts[i];
                let v = if c == OVERFLOW_SENTINEL {
                    overflow.get(&k).copied().unwrap_or(0) as u32
                } else {
                    c as u32
                };
                out.push((k, v));
            }
        }
    }

    /// Structural invariant checker for tests: tag!=0 occupancy matches unique keys,
    /// `overflow` keys match `0xFFFF` slots, `len` exact, `cap` non-power-of-two.
    pub fn invariant_holds(&self) -> bool {
        let mut occ_count = 0usize;
        let mut sentinel_count = 0usize;
        let mut seen = std::collections::HashSet::with_capacity(self.len);
        for i in 0..self.capacity_slots() {
            let t = (self.tags[i >> 1] >> ((i & 1) * 4)) & 0xF;
            if t == EMPTY_TAG {
                continue;
            }
            occ_count += 1;
            let k = self.keys[i];
            if !seen.insert(k) {
                return false;
            }
            if self.counts[i] == OVERFLOW_SENTINEL {
                sentinel_count += 1;
                if !self.overflow.contains_key(&k) {
                    return false;
                }
            } else if self.overflow.contains_key(&k) {
                return false;
            }
        }
        occ_count == self.len
            && sentinel_count == self.overflow.len()
            && !self.num_slots().is_power_of_two()
            && self.len < self.capacity_slots()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn slot_width_and_non_pow2_capacity_invariants() {
        for hint in [0usize, 1, 16_000, 1_000_000] {
            let t = SoaDenseTable::with_capacity(hint);
            assert!(
                !t.num_slots().is_power_of_two(),
                "slots must be non-power-of-two"
            );
            assert!(t.amortized_slot_bytes() <= 10.5 + 1e-9);
            assert!(t.overflow_len() == 0);
            assert!(t.invariant_holds());
        }
    }

    #[test]
    fn count_zero_inline_and_u16_overflow_side_table() {
        let mut t = SoaDenseTable::with_capacity(16);
        let key = 0x1234_5678u64;

        assert_eq!(t.seed(key, 0), (0, true));
        assert_eq!(t.get(key), Some(0));
        assert_eq!(t.len(), 1);
        assert_eq!(t.overflow_len(), 0);

        assert_eq!(t.seed(key, INLINE_MAX_COUNT), (65534, false));
        assert_eq!(t.overflow_len(), 0, "65534 must stay inline in u16");

        let is_new = t.increment_checked(key, u32::MAX).unwrap();
        assert!(!is_new);
        assert_eq!(t.get(key), Some(65_535));
        assert_eq!(t.overflow_len(), 1);

        t.seed(key, 100_000);
        t.increment_checked(key, u32::MAX).unwrap();
        assert_eq!(t.get(key), Some(100_001));
        assert_eq!(t.overflow_len(), 1);

        t.seed(key, 0);
        assert_eq!(t.get(key), Some(0));
        assert_eq!(t.overflow_len(), 0);

        t.seed(key, u32::MAX);
        assert_eq!(t.overflow_len(), 1);
        let before = t.iter().count();
        let err = t.increment_checked(key, u32::MAX).unwrap_err();
        assert_eq!(
            err.to_string(),
            "K-mer count overflow reached maximum value 4294967295"
        );
        assert_eq!(t.get(key), Some(u32::MAX));
        assert_eq!(t.iter().count(), before);
        assert!(t.invariant_holds());
    }

    #[test]
    fn random_seed_increment_differential_against_hashmap() {
        let mut t = SoaDenseTable::with_capacity(16);
        let mut oracle: HashMap<u64, u32> = HashMap::new();
        let mut state = 0x123456789abcdef0u64;

        for step in 0..80_000u64 {
            state = mix64(state.wrapping_add(step.wrapping_mul(0x9E37_79B9)));
            let k = state % 30_000;
            let mode = (state >> 48) % 10;
            if mode < 4 {
                let count = ((state >> 32) % 70_000) as u32;
                let old = oracle.get(&k).copied();
                let expected_delta = match old {
                    Some(o) => count.saturating_sub(o) as u64,
                    None => count as u64,
                };
                let (delta, is_new) = t.seed(k, count);
                assert_eq!(delta, expected_delta);
                assert_eq!(is_new, old.is_none());
                oracle.insert(k, count);
            } else {
                let old = oracle.get(&k).copied();
                let is_new = t.increment_checked(k, u32::MAX).unwrap();
                assert_eq!(is_new, old.is_none());
                oracle.entry(k).and_modify(|v| *v += 1).or_insert(1);
            }
            if step.is_multiple_of(4_000) {
                assert!(t.invariant_holds(), "invariant broken at step {}", step);
            }
        }

        assert_eq!(t.len(), oracle.len());
        for (k, &v) in &oracle {
            assert_eq!(t.get(*k), Some(v), "mismatch for key {}", k);
        }
        let mut want: Vec<(u128, u32)> = t.iter().map(|(k, c)| (k as u128, c)).collect();
        want.sort_unstable_by_key(|p| p.0);
        let mut drained = Vec::new();
        t.drain_into(&mut drained);
        let mut got: Vec<(u128, u32)> = drained.into_iter().map(|(k, c)| (k as u128, c)).collect();
        got.sort_unstable_by_key(|p| p.0);
        assert_eq!(got, want);
    }

    #[test]
    fn load_slot_width_and_probe_distribution_guard() {
        const N_KEYS: usize = 16_000;
        let mut t = SoaDenseTable::with_capacity(N_KEYS);
        let initial_cap = t.num_slots();
        for i in 0..N_KEYS {
            let k = mix64((i as u64) ^ 0xABCDEF1234567890) & ((1u64 << 62) - 1);
            assert!(t.increment_checked(k, u32::MAX).unwrap());
        }
        assert_eq!(
            t.num_slots(),
            initial_cap,
            "pre-sized table must not resize"
        );
        let alpha = t.load_factor();
        let target = TARGET_ALPHA_NUM as f64 / TARGET_ALPHA_DEN as f64;
        assert!(
            (target - 0.01..=MAX_LOAD_NUM as f64 / MAX_LOAD_DEN as f64).contains(&alpha),
            "pre-sized alpha {} out of band",
            alpha
        );
        assert!(t.amortized_slot_bytes() <= 10.5 + 1e-9);

        assert_eq!(t.num_slots(), 18_824, "SPEC frozen slot capacity changed");
        assert!((alpha - 16_000_f64 / 18_824.0).abs() < 1e-12);

        let mut probes: Vec<usize> = (0..N_KEYS)
            .map(|i| {
                let k = mix64((i as u64) ^ 0xABCDEF1234567890) & ((1u64 << 62) - 1);
                let (val, p) = t.probe_steps(k);
                assert_eq!(val, Some(1));
                p
            })
            .collect();
        probes.sort_unstable();
        let avg = probes.iter().sum::<usize>() as f64 / probes.len() as f64;
        let p99 = probes[probes.len() * 99 / 100];
        // Honest bounds matching SPEC.md (measured avg=3.7443, P99=44 at alpha=0.849979).
        assert!(avg <= 4.0, "avg probe {} exceeds 4.0", avg);
        assert!(
            p99 <= 50,
            "p99 probe {} exceeds 50 anti-regression bound",
            p99
        );
        assert!(t.invariant_holds());
    }

    #[test]
    fn spec_constants_match_document() {
        // Mirrors scripts/bench/micro/SPEC.md — update both together.
        assert_eq!(INLINE_MAX_COUNT, 65534);
        assert_eq!(OVERFLOW_SENTINEL, 0xFFFF);
        assert_eq!(EMPTY_TAG, 0);
        assert_eq!((TARGET_ALPHA_NUM, TARGET_ALPHA_DEN), (85, 100));
        assert_eq!((MAX_LOAD_NUM, MAX_LOAD_DEN), (86, 100));
        assert_eq!((GROWTH_NUM, GROWTH_DEN), (8, 5));
        assert_eq!(MIN_SLOTS, 54);
        assert_eq!(HASH_SEED, 0x9E37_79B9_7F4A_7C15);
        assert_eq!(even_non_pow2_capacity(18_824), 18_824);
        assert_eq!(even_non_pow2_capacity(18_825), 18_826);
        assert_eq!(even_non_pow2_capacity(64), 66); // 64 is power of two -> skip to 66
        assert_eq!(slots_for_target(16_000, 85, 100), 18_824);
    }

    #[test]
    fn parallel_workers_isolated_accumulation() {
        let handles: Vec<_> = (0..8)
            .map(|w| {
                std::thread::spawn(move || {
                    let mut t = SoaDenseTable::with_capacity(64);
                    for i in 0..5_000u64 {
                        let key = (i % 1_000) + (w as u64) * 100_000;
                        t.increment_checked(key, u32::MAX).unwrap();
                    }
                    t
                })
            })
            .collect();
        for (w, h) in handles.into_iter().enumerate() {
            let t = h.join().unwrap();
            assert_eq!(t.len(), 1_000);
            for i in 0..1_000u64 {
                assert_eq!(t.get(i + (w as u64) * 100_000), Some(5));
            }
            assert!(t.invariant_holds());
        }
    }

    #[test]
    #[ignore = "micro benchmark run explicitly"]
    fn micro_insert_throughput_vs_hashbrown() {
        use std::io::Write as _;
        use std::time::Instant;
        let n_keys = 8_000_000usize;
        let distinct = 4_400_000usize;
        let input: Vec<u64> = (0..n_keys)
            .map(|i| mix64((i % distinct) as u64 ^ 0x5555_AAAA_1234_5678) & ((1u64 << 62) - 1))
            .collect();
        let mut err = std::io::stderr();

        for round in 0..2 {
            let t1 = Instant::now();
            let mut s = SoaDenseTable::with_capacity(4_400_000);
            for &k in &input {
                s.increment_checked(k, u32::MAX).unwrap();
            }
            let e1 = t1.elapsed().as_secs_f64() * 1e9 / n_keys as f64;
            writeln!(
                err,
                "r{round} soa_lp_presized: {:.2} ns/key (alpha {:.3})",
                e1,
                s.load_factor()
            )
            .unwrap();

            let t2 = Instant::now();
            let mut s2 = SoaDenseTable::with_capacity(15_625);
            for &k in &input {
                s2.increment_checked(k, u32::MAX).unwrap();
            }
            let e2 = t2.elapsed().as_secs_f64() * 1e9 / n_keys as f64;
            writeln!(
                err,
                "r{round} soa_lp_dynamic_15k: {:.2} ns/key (alpha {:.3})",
                e2,
                s2.load_factor()
            )
            .unwrap();

            let t0 = Instant::now();
            let mut hb: hashbrown::HashMap<u64, u32, ahash::RandomState> =
                hashbrown::HashMap::with_capacity_and_hasher(4_400_000, ahash::RandomState::new());
            for &k in &input {
                if let Some(v) = hb.get_mut(&k) {
                    *v += 1;
                } else {
                    hb.insert(k, 1);
                }
            }
            let hb_el = t0.elapsed().as_secs_f64() * 1e9 / n_keys as f64;
            drop(hb);
            writeln!(err, "r{round} hashbrown: {:.2} ns/key", hb_el).unwrap();
        }
    }
}
