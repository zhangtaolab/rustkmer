//! Phase 19 `k <= 32` SoA count table: 16-slot buckets, two-choice cuckoo placement,
//! and one packed `u64` SWAR tag word per bucket (`10.5 B/slot` exact).
//!
//! Frozen layout and gate specification: `scripts/bench/micro/SPEC.md`.
//! - `keys: Vec<u64>` (`nb * 16` entries, full 64-bit packed keys, never truncated);
//! - `counts: Vec<u16>` (`nb * 16` entries, exact inline counts `0..=65534`; `0xFFFF` sentinel
//!   means exact `u64` count lives in `overflow`);
//! - `tags: Vec<u64>` (`nb` entries, one packed 16x4-bit tag word per bucket; nibble `0` = empty,
//!   `1..=15` = fingerprint). Exact zero-borrow SWAR matches all 16 tags in one word load.
//!
//! Capacity `nb` is a non-power-of-two integer (`>= MIN_BUCKETS`), so:
//! - `capacity_slots() = nb * 16` is always even and non-power-of-two;
//! - `slot_array_bytes() = nb * 168 = capacity_slots() * 10.5` exactly (`10.5 B/slot`).
//!
//! Lookups touch at most two buckets (1–2 cache lines for tag words via compact `tags` array),
//! avoiding multi-cache-line linear/double-hash probe chains at `alpha ~ 0.91`. Hot counting uses
//! `increment_batch_checked` with software prefetch mini-batches (non-faulting prefetch hints).

use crate::error::{ProcessingError, ProcessingResult};

/// Inline max count in a `u16` slot (`0..=65534` all inline; `0xFFFF` is side table).
pub const INLINE_MAX_COUNT: u32 = (u16::MAX as u32) - 1;
/// Sentinel `u16` value marking a count stored in the `u64` overflow side table.
pub const OVERFLOW_SENTINEL: u16 = u16::MAX;
/// Empty-slot tag nibble value (`1..=15` are valid fingerprints).
pub const EMPTY_TAG: u8 = 0;
/// Slots per bucket (one `u64` holds 16 packed 4-bit tags).
pub const BUCKET_SLOTS: usize = 16;
/// Minimum bucket count (non-power-of-two -> non-power-of-two slot capacity).
pub const MIN_BUCKETS: usize = 5;
/// Minimum slot capacity (non-power-of-two, multiple of 16).
pub const MIN_SLOTS: usize = MIN_BUCKETS * BUCKET_SLOTS;
/// Bounded cuckoo kick chain length before falling back to the exact side map.
pub const MAX_KICKS: u64 = 256;

/// Target steady load alpha for pre-sizing and normalization (`0.91`).
pub const TARGET_ALPHA_NUM: usize = 91;
pub const TARGET_ALPHA_DEN: usize = 100;
/// Grow trigger load (`0.925`, strictly `< 0.93`).
pub const MAX_LOAD_NUM: usize = 925;
pub const MAX_LOAD_DEN: usize = 1000;
/// Minimum steady alpha bound (`0.90`, lower bound of `[0.90, 0.93)`).
pub const MIN_ALPHA_NUM: usize = 90;
pub const MIN_ALPHA_DEN: usize = 100;
/// Growth ratio on emergency resize (`7/5` = 1.4x).
pub const GROWTH_NUM: usize = 7;
pub const GROWTH_DEN: usize = 5;
/// Minimum shard size for end-of-count load normalization (tiny test tables keep exact cap).
pub const MIN_NORMALIZE_LEN: usize = 2_048;
/// Mini-batch size for software-prefetch pipelined counting.
const BATCH_CHUNK: usize = 128;

/// Mix seed (frozen in `scripts/bench/micro/SPEC.md`).
pub const HASH_SEED: u64 = 0x9E37_79B9_7F4A_7C15;
/// Second-bucket derivation multiplier.
const SECOND_MULT: u64 = 0x9E37_79B9_7F4A_7C15;
/// Second-bucket derivation XOR constant.
const SECOND_XOR: u64 = 0xD6E8_FEB8_6659_FD93;

/// Stafford's 13-variant 64-bit integer finalizer (2 multiplies, strong avalanche).
#[inline]
pub fn mix64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Non-faulting cache prefetch read hint (AArch64 `prfm` / x86 `_mm_prefetch`; no-op elsewhere).
#[inline(always)]
fn prefetch_read<T>(ptr: *const T) {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: AArch64 `prfm pldl1keep` is an architecturally non-faulting cache prefetch hint:
    // it never reads data into general-purpose registers and never modifies memory.
    unsafe {
        std::arch::asm!(
            "prfm pldl1keep, [{p}]",
            p = in(reg) ptr,
            options(nostack, preserves_flags, readonly)
        );
    }
    #[cfg(target_arch = "x86_64")]
    // SAFETY: `_mm_prefetch` is a non-faulting cache prefetch hint; only addresses derived from live Vec bounds (+16 lookahead within chunk bounds) are passed.
    unsafe {
        std::arch::x86_64::_mm_prefetch(ptr as *const i8, std::arch::x86_64::_MM_HINT_T0);
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        let _ = ptr;
    }
}

#[inline(always)]
fn reduce_bucket(h: u64, nb: usize) -> usize {
    ((h as u128).wrapping_mul(nb as u128) >> 64) as usize
}

#[inline(always)]
fn bucket_pair_h(h: u64, nb: usize) -> (usize, usize) {
    let b1 = reduce_bucket(h, nb);
    let h2 = h.wrapping_mul(SECOND_MULT) ^ SECOND_XOR;
    let raw_b2 = reduce_bucket(h2, nb);
    let b2 = if raw_b2 == b1 { (b1 + 1) % nb } else { raw_b2 };
    (b1, b2)
}

#[inline(always)]
fn tag_of(h: u64) -> u64 {
    let t = (h >> 40) & 0xF;
    t + (t == 0) as u64
}

#[inline(always)]
fn swar_zero_nibbles(x: u64) -> u64 {
    let n0 = x | (x >> 2);
    let n1 = (x >> 1) | (x >> 3);
    !((n0 | n1) << 3) & 0x8888_8888_8888_8888
}

/// Exact 4-bit nibble equality mask (bit `4*j + 3` set iff nibble `j` of `word` equals `tag`).
#[inline(always)]
fn swar_nibble_eq(word: u64, tag: u64) -> u64 {
    swar_zero_nibbles(word ^ tag.wrapping_mul(0x1111_1111_1111_1111))
}

#[inline(always)]
fn nibble_offset(high_bit_mask: u64) -> usize {
    (high_bit_mask.trailing_zeros() as usize) >> 2
}

#[inline(always)]
fn get_nibble(tags_word: u64, slot_in_bucket: usize) -> u8 {
    ((tags_word >> (slot_in_bucket * 4)) & 0xF) as u8
}

#[inline(always)]
fn set_nibble(tags_word: &mut u64, slot_in_bucket: usize, tag: u64) {
    let sh = slot_in_bucket * 4;
    *tags_word = (*tags_word & !(0xFu64 << sh)) | (tag << sh);
}

/// Round up to slot capacity that is a multiple of 16 with a non-power-of-two bucket count.
pub fn even_non_pow2_capacity(slots: usize) -> usize {
    nb_for_min_slots(slots) * BUCKET_SLOTS
}

#[inline]
fn nb_for_min_slots(slots: usize) -> usize {
    let mut nb = slots.div_ceil(BUCKET_SLOTS).max(MIN_BUCKETS);
    while nb.is_power_of_two() {
        nb += 1;
    }
    nb
}

fn slots_for_target(keys: usize, alpha_num: usize, alpha_den: usize) -> usize {
    let min_nb = (keys * alpha_den).div_ceil(alpha_num * BUCKET_SLOTS);
    even_non_pow2_capacity(min_nb * BUCKET_SLOTS)
}

/// Shared verbatim overflow error used by both dense and wide accumulators.
pub(crate) fn count_overflow_error(max_count: u32) -> ProcessingError {
    ProcessingError::new(format!(
        "K-mer count overflow reached maximum value {}",
        max_count
    ))
}

/// Owned compacted entries of a dense table without a 16-byte `(u64, u32)` Vec.
///
/// `keys` and `counts` hold compact inline entries (`counts[i] < 0xFFFF` inline, `0xFFFF` looks
/// up `overflow[key]`); `extra` holds any rare unplaced entries (`(key, exact u32 count)`).
/// Total inline memory is `8 + 2 = 10 B/entry` (`keys`/`counts` Vecs are reused in place).
#[derive(Debug)]
pub struct CompactedDenseEntries {
    /// Occupied bucket keys (length == `counts.len()`, excluding `extra`).
    pub keys: Vec<u64>,
    /// Inline `u16` counts parallel to `keys` (`0xFFFF` means `overflow` side map).
    pub counts: Vec<u16>,
    /// Exact `u64` counts for `0xFFFF` entries (empty on Benchmark B).
    pub overflow: hashbrown::HashMap<u64, u64, ahash::RandomState>,
    /// Any rare unplaced keys with exact `u32` counts (empty in normal runs).
    pub extra: Vec<(u64, u32)>,
}

impl CompactedDenseEntries {
    /// Total number of compacted key entries.
    pub fn len(&self) -> usize {
        self.keys.len() + self.extra.len()
    }

    /// Whether no entries are held.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.extra.is_empty()
    }

    /// Exact `u32` count at inline index `i` (`i < self.keys.len()`).
    #[inline]
    pub fn count_at(&self, i: usize) -> u32 {
        let c = self.counts[i];
        if c == OVERFLOW_SENTINEL {
            self.overflow.get(&self.keys[i]).copied().unwrap_or(0) as u32
        } else {
            c as u32
        }
    }
}

/// Compact `u64` -> exact count dense table (`k <= 32`).
#[derive(Debug)]
pub struct SoaDenseTable {
    keys: Vec<u64>,
    counts: Vec<u16>,
    tags: Vec<u64>,
    overflow: hashbrown::HashMap<u64, u64, ahash::RandomState>,
    unplaced: hashbrown::HashMap<u64, u32, ahash::RandomState>,
    len: usize,
    max_len: usize,
}

impl SoaDenseTable {
    /// Create an empty table pre-sized for `capacity_keys` at `TARGET_ALPHA` (`0.91`).
    pub fn with_capacity(capacity_keys: usize) -> Self {
        Self::with_slot_capacity(slots_for_target(
            capacity_keys,
            TARGET_ALPHA_NUM,
            TARGET_ALPHA_DEN,
        ))
    }

    /// Create an empty table with an explicit slot capacity rounded to non-power-of-two buckets.
    pub fn with_slot_capacity(slots: usize) -> Self {
        Self::with_bucket_count(nb_for_min_slots(slots))
    }

    fn with_bucket_count(nb: usize) -> Self {
        let mut nb = nb.max(MIN_BUCKETS);
        while nb.is_power_of_two() {
            nb += 1;
        }
        let cap = nb * BUCKET_SLOTS;
        Self {
            keys: vec![0u64; cap],
            counts: vec![0u16; cap],
            tags: vec![0u64; nb],
            overflow: hashbrown::HashMap::with_capacity_and_hasher(0, ahash::RandomState::new()),
            unplaced: hashbrown::HashMap::with_capacity_and_hasher(0, ahash::RandomState::new()),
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

    /// Bucket count `nb` (non-power-of-two).
    #[inline]
    pub fn num_buckets(&self) -> usize {
        self.tags.len()
    }

    /// Slot capacity `cap = nb * 16` (even, non-power-of-two).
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

    /// Exact number of keys currently stored in the `u64` count-overflow side table.
    pub fn overflow_len(&self) -> usize {
        self.overflow.len()
    }

    /// Number of keys in the rare unplaced side map (`0` in normal operation).
    pub fn unplaced_len(&self) -> usize {
        self.unplaced.len()
    }

    /// Total bytes of slot arrays (`keys` + `counts` + `u64` bucket tag words).
    pub fn slot_array_bytes(&self) -> usize {
        self.keys.len() * 8 + self.counts.len() * 2 + self.tags.len() * 8
    }

    /// Amortized slot bytes (`10.5` exact by construction).
    pub fn amortized_slot_bytes(&self) -> f64 {
        self.slot_array_bytes() as f64 / self.capacity_slots() as f64
    }

    #[inline(always)]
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

    #[inline(always)]
    fn find_bucket_slot(&self, h: u64, key: u64) -> Option<usize> {
        let tag = tag_of(h);
        let (b1, b2) = bucket_pair_h(h, self.tags.len());
        for bkt in [b1, b2] {
            let m = swar_nibble_eq(self.tags[bkt], tag);
            if m != 0 {
                let mut mm = m;
                while mm != 0 {
                    let s = bkt * BUCKET_SLOTS + nibble_offset(mm);
                    if self.keys[s] == key {
                        return Some(s);
                    }
                    mm &= mm - 1;
                }
            }
        }
        None
    }

    #[inline]
    pub fn get(&self, key: u64) -> Option<u32> {
        let h = mix64(key ^ HASH_SEED);
        if let Some(slot) = self.find_bucket_slot(h, key) {
            return Some(self.slot_count(slot, key) as u32);
        }
        if !self.unplaced.is_empty() {
            if let Some(&c) = self.unplaced.get(&key) {
                return Some(c);
            }
        }
        None
    }

    /// Probe work for `key`: `+1` per bucket tag word inspected and `+1` per candidate key
    /// comparison on tag match (frozen definition in `scripts/bench/micro/SPEC.md`).
    pub fn probe_steps(&self, key: u64) -> (Option<u32>, usize) {
        let h = mix64(key ^ HASH_SEED);
        let tag = tag_of(h);
        let (b1, b2) = bucket_pair_h(h, self.tags.len());
        let mut steps = 0usize;
        for bkt in [b1, b2] {
            steps += 1;
            let m = swar_nibble_eq(self.tags[bkt], tag);
            if m != 0 {
                let mut mm = m;
                while mm != 0 {
                    steps += 1;
                    let s = bkt * BUCKET_SLOTS + nibble_offset(mm);
                    if self.keys[s] == key {
                        return (Some(self.slot_count(s, key) as u32), steps);
                    }
                    mm &= mm - 1;
                }
            }
        }
        if !self.unplaced.is_empty() {
            steps += 1;
            if let Some(&c) = self.unplaced.get(&key) {
                return (Some(c), steps);
            }
        }
        (None, steps)
    }

    /// Add `delta` occurrences of `key` atomically w.r.t. error checking; returns `Ok(true)` iff new key.
    /// Fails loud with the verbatim overflow message without mutating when `cur + delta > max_count`.
    pub fn add_count_checked(
        &mut self,
        key: u64,
        delta: u32,
        max_count: u32,
    ) -> ProcessingResult<bool> {
        if delta == 0 {
            return Ok(false);
        }
        let h = mix64(key ^ HASH_SEED);
        if let Some(slot) = self.find_bucket_slot(h, key) {
            let cur = self.slot_count(slot, key);
            if cur + delta as u64 > max_count as u64 {
                return Err(count_overflow_error(max_count));
            }
            self.write_slot_count(slot, key, cur + delta as u64);
            return Ok(false);
        }
        if !self.unplaced.is_empty() {
            if let Some(uc) = self.unplaced.get_mut(&key) {
                let next = (*uc as u64) + delta as u64;
                if next > max_count as u64 {
                    return Err(count_overflow_error(max_count));
                }
                *uc = next as u32;
                return Ok(false);
            }
        }
        if self.len >= self.max_len {
            self.grow();
        }
        let tag = tag_of(h);
        let (b1, b2) = bucket_pair_h(h, self.tags.len());
        self.place_new_in_buckets(key, tag, b1, b2, delta);
        self.len += 1;
        Ok(true)
    }

    /// Increment `key` by 1 with fail-loud `max_count` guard; returns `Ok(true)` iff new key.
    #[inline]
    pub fn increment_checked(&mut self, key: u64, max_count: u32) -> ProcessingResult<bool> {
        let h = mix64(key ^ HASH_SEED);
        let tag = tag_of(h);
        let (b1, b2) = bucket_pair_h(h, self.tags.len());

        for bkt in [b1, b2] {
            let m = swar_nibble_eq(self.tags[bkt], tag);
            if m != 0 {
                let mut mm = m;
                while mm != 0 {
                    let s = bkt * BUCKET_SLOTS + nibble_offset(mm);
                    if self.keys[s] == key {
                        self.increment_slot(s, key, max_count)?;
                        return Ok(false);
                    }
                    mm &= mm - 1;
                }
            }
        }

        if !self.unplaced.is_empty() {
            if let Some(uc) = self.unplaced.get_mut(&key) {
                if *uc == max_count {
                    return Err(count_overflow_error(max_count));
                }
                *uc += 1;
                return Ok(false);
            }
        }

        if self.len >= self.max_len {
            self.grow();
        }
        let (b1n, b2n) = bucket_pair_h(h, self.tags.len());
        self.place_new_in_buckets(key, tag, b1n, b2n, 1);
        self.len += 1;
        Ok(true)
    }

    /// Pre-size capacity so `expected_keys` fit without resize (keeps current capacity if larger).
    /// Before counting starts on an empty table this only swaps `calloc` buffers (zero key copies).
    pub fn reserve_for_keys(&mut self, expected_keys: usize) {
        let target_nb = ((expected_keys * TARGET_ALPHA_DEN)
            .div_ceil(TARGET_ALPHA_NUM * BUCKET_SLOTS))
        .max(MIN_BUCKETS);
        if target_nb > self.tags.len() || expected_keys > self.max_len {
            let mut target = self.next_growth_nb().max(target_nb);
            while target.is_power_of_two() {
                target += 1;
            }
            let next = self.rebuild_at(target);
            *self = next;
        }
    }

    /// Software-prefetch pipelined batch increment (`k <= 32` dense hot path).
    ///
    /// Preserves exact `increment_checked` semantics per key: `u16` inline counts, `0xFFFF`
    /// `u64` overflow side table, `max_count` fail-loud verbatim error (no silent wrap), and
    /// batch-internal duplicate keys. Returns `Ok(())` (total increments succeeded).
    pub fn increment_batch_checked(
        &mut self,
        keys: &[u64],
        max_count: u32,
    ) -> ProcessingResult<()> {
        // Restrict fast inline batch path to full u32::MAX guard (production setting); custom
        // max_count guards use exact scalar increments per key.
        if max_count != u32::MAX || !self.unplaced.is_empty() {
            for &k in keys {
                self.increment_checked(k, max_count)?;
            }
            return Ok(());
        }

        for ch in keys.chunks(BATCH_CHUNK) {
            // Once overflow side table has entries (from >=65535 counts), use exact scalar path
            // for this mini-batch so no overflow entry ever wraps and no key is skipped.
            if !self.overflow.is_empty() {
                for &k in ch {
                    self.increment_checked(k, u32::MAX)?;
                }
                continue;
            }

            let n = ch.len();
            // Upper bound on new keys in batch is n; growing when `len + n > max_len` keeps all
            // inserts inside current capacity so slot pointers stay valid through mini-batch.
            while self.len + n > self.max_len {
                self.grow();
            }
            let cur_nb = self.tags.len();

            let mut b1s = [0u32; BATCH_CHUNK];
            let mut b2s = [0u32; BATCH_CHUNK];
            let mut tags = [0u64; BATCH_CHUNK];

            for i in 0..n {
                let h = mix64(ch[i] ^ HASH_SEED);
                let (b1, b2) = bucket_pair_h(h, cur_nb);
                b1s[i] = b1 as u32;
                b2s[i] = b2 as u32;
                tags[i] = tag_of(h);
                if i + 16 < n {
                    prefetch_read(&self.tags[b1s[i + 16] as usize]);
                    prefetch_read(&self.tags[b2s[i + 16] as usize]);
                }
            }

            let mut matched_slot = [0u32; BATCH_CHUNK];
            let mut miss_pos = [u16::MAX; BATCH_CHUNK];
            let mut cand_slots = [u32::MAX; BATCH_CHUNK];
            let mut n_match = 0usize;
            let mut n_miss = 0usize;

            for i in 0..n {
                let tag = tags[i];
                let mut found_s = usize::MAX;
                'b: for bkt in [b1s[i] as usize, b2s[i] as usize] {
                    let m = swar_nibble_eq(self.tags[bkt], tag);
                    if m != 0 {
                        let mut mm = m;
                        while mm != 0 {
                            let s = bkt * BUCKET_SLOTS + nibble_offset(mm);
                            if self.keys[s] == ch[i] {
                                found_s = s;
                                break 'b;
                            }
                            mm &= mm - 1;
                        }
                    }
                }
                if found_s != usize::MAX {
                    matched_slot[n_match] = found_s as u32;
                    n_match += 1;
                } else {
                    miss_pos[n_miss] = i as u16;
                    // Record a candidate empty slot in b1 or b2 from the tag words just read.
                    let e1 = swar_zero_nibbles(self.tags[b1s[i] as usize]);
                    let e2 = swar_zero_nibbles(self.tags[b2s[i] as usize]);
                    if e1 != 0 || e2 != 0 {
                        let (bkt, em) =
                            if e1 != 0 && (e2 == 0 || e1.count_ones() >= e2.count_ones()) {
                                (b1s[i] as usize, e1)
                            } else {
                                (b2s[i] as usize, e2)
                            };
                        cand_slots[i] = (bkt * BUCKET_SLOTS + nibble_offset(em)) as u32;
                    }
                    n_miss += 1;
                }
            }

            // Increment matched keys (prefetch count cache lines ahead). If any slot is at the
            // 65534 boundary (or 0xFFFF), finish this mini-batch's remaining matches and misses
            // through exact `increment_checked` without returning from the outer chunk loop.
            for j in 0..n_match {
                if j + 16 < n_match {
                    prefetch_read(&self.counts[matched_slot[j + 16] as usize]);
                }
            }
            let mut exact_from_match: Option<usize> = None;
            for (j, &sm) in matched_slot[..n_match].iter().enumerate() {
                let s = sm as usize;
                let c = self.counts[s];
                if c < INLINE_MAX_COUNT as u16 {
                    self.counts[s] = c + 1;
                } else {
                    exact_from_match = Some(j);
                    break;
                }
            }

            if let Some(start_j) = exact_from_match {
                for &sm in &matched_slot[start_j..n_match] {
                    let s2 = sm as usize;
                    let k2 = self.keys[s2];
                    self.increment_checked(k2, u32::MAX)?;
                }
                for &mp in &miss_pos[..n_miss] {
                    let k_miss = ch[mp as usize];
                    self.increment_checked(k_miss, u32::MAX)?;
                }
                continue;
            }

            // Handle misses: write directly into the Phase-1 candidate slot if its nibble is still
            // empty (O(1) verify, no re-probing); if an earlier insert in this batch took the slot
            // (duplicate key or neighbor insert), fall back to exact `increment_checked`.
            for &mp in &miss_pos[..n_miss] {
                let i = mp as usize;
                let cs = cand_slots[i] as usize;
                if cs != u32::MAX as usize {
                    let bkt = cs / BUCKET_SLOTS;
                    let j = cs % BUCKET_SLOTS;
                    let sh = j * 4;
                    if (self.tags[bkt] >> sh) & 0xF == 0 {
                        let k = ch[i];
                        self.keys[cs] = k;
                        self.counts[cs] = 1;
                        self.tags[bkt] |= tags[i] << sh;
                        self.len += 1;
                        continue;
                    }
                }
                self.increment_checked(ch[i], max_count)?;
            }
        }
        Ok(())
    }

    #[inline]
    fn place_new_in_buckets(&mut self, key: u64, tag: u64, b1: usize, b2: usize, count: u32) {
        let e1 = swar_zero_nibbles(self.tags[b1]);
        let e2 = swar_zero_nibbles(self.tags[b2]);
        if e1 != 0 || e2 != 0 {
            let (bkt, em) = if e1 != 0 && (e2 == 0 || e1.count_ones() >= e2.count_ones()) {
                (b1, e1)
            } else {
                (b2, e2)
            };
            let j = nibble_offset(em);
            let s = bkt * BUCKET_SLOTS + j;
            self.keys[s] = key;
            self.write_slot_count(s, key, count as u64);
            set_nibble(&mut self.tags[bkt], j, tag);
            return;
        }
        self.kick_or_side_table(key, tag, count, b1);
    }

    #[cold]
    #[inline(never)]
    fn kick_or_side_table(&mut self, key: u64, tag: u64, count: u32, b1: usize) {
        let mut cur_k = key;
        let mut cur_tag = tag;
        let mut cur_cnt = count;
        let mut cur_b = b1;

        for chain in 1..=MAX_KICKS {
            let h_sel = mix64(cur_k ^ chain.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let j = (h_sel & 0xF) as usize;
            let s = cur_b * BUCKET_SLOTS + j;
            let vk = self.keys[s];
            let vc = self.counts[s];
            let vcnt = if vc == OVERFLOW_SENTINEL {
                self.overflow.remove(&vk).unwrap_or(0)
            } else {
                vc as u64
            };
            let vt = get_nibble(self.tags[cur_b], j) as u64;

            self.keys[s] = cur_k;
            if cur_cnt > INLINE_MAX_COUNT {
                self.counts[s] = OVERFLOW_SENTINEL;
                self.overflow.insert(cur_k, cur_cnt as u64);
            } else {
                self.counts[s] = cur_cnt as u16;
            }
            set_nibble(&mut self.tags[cur_b], j, cur_tag);

            let hv = mix64(vk ^ HASH_SEED);
            let (vb1, vb2) = bucket_pair_h(hv, self.tags.len());
            let order = if vb1 == cur_b { [vb2, vb1] } else { [vb1, vb2] };
            let mut placed = false;
            for vb in order {
                let em = swar_zero_nibbles(self.tags[vb]);
                if em != 0 {
                    let ej = nibble_offset(em);
                    let es = vb * BUCKET_SLOTS + ej;
                    self.keys[es] = vk;
                    self.write_slot_count(es, vk, vcnt);
                    set_nibble(&mut self.tags[vb], ej, vt);
                    placed = true;
                    break;
                }
            }
            if placed {
                return;
            }

            cur_k = vk;
            cur_tag = vt;
            cur_cnt = vcnt as u32;
            cur_b = order[0];
        }

        self.unplaced.insert(cur_k, cur_cnt);
    }

    #[inline]
    fn increment_slot(&mut self, slot: usize, key: u64, max_count: u32) -> ProcessingResult<()> {
        let c = self.counts[slot];
        if c < OVERFLOW_SENTINEL {
            let cur = c as u32;
            if cur == max_count {
                return Err(count_overflow_error(max_count));
            }
            if cur < INLINE_MAX_COUNT {
                self.counts[slot] = c + 1;
                return Ok(());
            }
            self.counts[slot] = OVERFLOW_SENTINEL;
            self.overflow.insert(key, 65_535u64);
            return Ok(());
        }
        self.increment_side_table(slot, key, max_count)
    }

    #[cold]
    #[inline(never)]
    fn increment_side_table(
        &mut self,
        slot: usize,
        key: u64,
        max_count: u32,
    ) -> ProcessingResult<()> {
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
        Ok(())
    }

    /// Seed a key directly at `count` (`0` is a valid inline count). Returns `(total_delta, is_new)`.
    pub fn seed(&mut self, key: u64, count: u32) -> (u64, bool) {
        let h = mix64(key ^ HASH_SEED);
        if let Some(slot) = self.find_bucket_slot(h, key) {
            let old = self.slot_count(slot, key) as u32;
            let delta = count.saturating_sub(old) as u64;
            self.write_slot_count(slot, key, count as u64);
            return (delta, false);
        }
        if !self.unplaced.is_empty() {
            if let Some(uc) = self.unplaced.get_mut(&key) {
                let old = *uc;
                *uc = count;
                return (count.saturating_sub(old) as u64, false);
            }
        }
        if self.len >= self.max_len {
            self.grow();
        }
        let tag = tag_of(h);
        let (b1, b2) = bucket_pair_h(h, self.tags.len());
        self.place_new_in_buckets(key, tag, b1, b2, count);
        self.len += 1;
        (count as u64, true)
    }

    fn next_growth_nb(&self) -> usize {
        let nb = self.tags.len();
        let by_ratio = nb * GROWTH_NUM / GROWTH_DEN + 1;
        let by_target =
            ((self.len + 1) * TARGET_ALPHA_DEN).div_ceil(TARGET_ALPHA_NUM * BUCKET_SLOTS);
        let mut n = by_ratio.max(by_target).max(MIN_BUCKETS);
        while n.is_power_of_two() {
            n += 1;
        }
        n
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        let mut target_nb = self.next_growth_nb();
        loop {
            let next = self.rebuild_at(target_nb);
            if next.len < next.max_len {
                *self = next;
                return;
            }
            target_nb += 2;
            while target_nb.is_power_of_two() {
                target_nb += 1;
            }
        }
    }

    fn rebuild_at(&self, new_nb: usize) -> Self {
        let mut next = Self::with_bucket_count(new_nb);
        next.overflow = hashbrown::HashMap::with_capacity_and_hasher(
            self.overflow.len(),
            ahash::RandomState::new(),
        );
        for bkt in 0..self.tags.len() {
            let tword = self.tags[bkt];
            if tword == 0 {
                continue;
            }
            for j in 0..BUCKET_SLOTS {
                let tag = get_nibble(tword, j) as u64;
                if tag == 0 {
                    continue;
                }
                let s = bkt * BUCKET_SLOTS + j;
                let k = self.keys[s];
                let cnt = self.slot_count(s, k);
                next.reinsert_entry(k, tag, cnt);
                next.len += 1;
            }
        }
        for (&k, &c) in &self.unplaced {
            let hk = mix64(k ^ HASH_SEED);
            let (b1, b2) = bucket_pair_h(hk, next.tags.len());
            next.place_new_in_buckets(k, tag_of(hk), b1, b2, c);
            next.len += 1;
        }
        debug_assert_eq!(next.len, self.len);
        next
    }

    fn reinsert_entry(&mut self, key: u64, tag: u64, count: u64) {
        let h = mix64(key ^ HASH_SEED);
        let (b1, b2) = bucket_pair_h(h, self.tags.len());
        let e1 = swar_zero_nibbles(self.tags[b1]);
        let e2 = swar_zero_nibbles(self.tags[b2]);
        if e1 != 0 || e2 != 0 {
            let (bkt, em) = if e1 != 0 && (e2 == 0 || e1.count_ones() >= e2.count_ones()) {
                (b1, e1)
            } else {
                (b2, e2)
            };
            let j = nibble_offset(em);
            let s = bkt * BUCKET_SLOTS + j;
            self.keys[s] = key;
            self.write_slot_count(s, key, count);
            set_nibble(&mut self.tags[bkt], j, tag);
        } else {
            let c32 = count.min(u32::MAX as u64) as u32;
            self.kick_or_side_table(key, tag, c32, b1);
            if count > INLINE_MAX_COUNT as u64 {
                if let Some(s) = self.find_bucket_slot(h, key) {
                    self.write_slot_count(s, key, count);
                }
            }
        }
    }

    /// Normalize load factor to `[0.90, 0.93)` (targeting `0.91`) for tables above
    /// `MIN_NORMALIZE_LEN`. Final table capacity matches actual distinct keys.
    pub fn normalize_target_alpha(&mut self) {
        if self.len < MIN_NORMALIZE_LEN {
            return;
        }
        let alpha = self.load_factor();
        if (0.90..0.93).contains(&alpha) {
            return;
        }
        let mut target_nb = ((self.len * TARGET_ALPHA_DEN)
            .div_ceil(TARGET_ALPHA_NUM * BUCKET_SLOTS))
        .max(MIN_BUCKETS);
        loop {
            while target_nb.is_power_of_two() {
                target_nb += 1;
            }
            let next = self.rebuild_at(target_nb);
            let a = next.load_factor();
            if (0.90..0.93).contains(&a) {
                *self = next;
                return;
            }
            target_nb += 1;
        }
    }

    /// Consuming conversion to compacted inline arrays (reuses `keys`/`counts` allocations,
    /// compacts in place, drops tag words and shrinks tails — no 16B `(u64, u32)` pair Vec).
    pub fn into_compacted_entries(self) -> CompactedDenseEntries {
        let mut keys = self.keys;
        let mut counts = self.counts;
        let tags = self.tags;
        let mut write = 0usize;
        for (bkt, &tword) in tags.iter().enumerate() {
            if tword == 0 {
                continue;
            }
            for j in 0..BUCKET_SLOTS {
                if get_nibble(tword, j) == 0 {
                    continue;
                }
                let s = bkt * BUCKET_SLOTS + j;
                if write != s {
                    keys[write] = keys[s];
                    counts[write] = counts[s];
                }
                write += 1;
            }
        }
        debug_assert_eq!(write + self.unplaced.len(), self.len);
        keys.truncate(write);
        keys.shrink_to_fit();
        counts.truncate(write);
        counts.shrink_to_fit();
        let mut extra: Vec<(u64, u32)> = Vec::with_capacity(self.unplaced.len());
        for (k, c) in self.unplaced {
            extra.push((k, c));
        }
        CompactedDenseEntries {
            keys,
            counts,
            overflow: self.overflow,
            extra,
        }
    }

    /// Lazy iterator over occupied `(key, count)` pairs (`0` heap allocations for bucket entries).
    pub fn iter(&self) -> impl Iterator<Item = (u64, u32)> + '_ {
        let tags = &self.tags;
        let keys = &self.keys;
        let counts = &self.counts;
        let overflow = &self.overflow;
        (0..tags.len())
            .flat_map(move |bkt| {
                let tword = tags[bkt];
                (0..BUCKET_SLOTS).filter_map(move |j| {
                    if get_nibble(tword, j) == 0 {
                        None
                    } else {
                        let s = bkt * BUCKET_SLOTS + j;
                        let k = keys[s];
                        let c = counts[s];
                        let v = if c == OVERFLOW_SENTINEL {
                            overflow.get(&k).copied().unwrap_or(0) as u32
                        } else {
                            c as u32
                        };
                        Some((k, v))
                    }
                })
            })
            .chain(self.unplaced.iter().map(|(&k, &c)| (k, c)))
    }

    /// Consuming drain appending `(u64, u32)` pairs into `out`.
    pub fn drain_into(self, out: &mut Vec<(u64, u32)>) {
        for (k, c) in self.iter() {
            out.push((k, c));
        }
    }

    /// Structural invariant checker for tests.
    pub fn invariant_holds(&self) -> bool {
        if !self.capacity_slots().is_multiple_of(BUCKET_SLOTS)
            || self.capacity_slots().is_power_of_two()
            || self.tags.len().is_power_of_two()
            || self.keys.len() != self.capacity_slots()
            || self.counts.len() != self.capacity_slots()
            || (self.amortized_slot_bytes() - 10.5).abs() > 1e-9
        {
            return false;
        }
        let mut occ_count = 0usize;
        let mut sentinel_count = 0usize;
        let mut seen = std::collections::HashSet::with_capacity(self.len);
        for bkt in 0..self.tags.len() {
            for j in 0..BUCKET_SLOTS {
                let t = get_nibble(self.tags[bkt], j);
                if t == EMPTY_TAG {
                    continue;
                }
                let s = bkt * BUCKET_SLOTS + j;
                let k = self.keys[s];
                let h = mix64(k ^ HASH_SEED);
                let (b1, b2) = bucket_pair_h(h, self.tags.len());
                if bkt != b1 && bkt != b2 {
                    return false;
                }
                if t != tag_of(h) as u8 {
                    return false;
                }
                if self.counts[s] == OVERFLOW_SENTINEL {
                    sentinel_count += 1;
                    if !self.overflow.contains_key(&k) {
                        return false;
                    }
                }
                occ_count += 1;
                if !seen.insert(k) {
                    return false;
                }
            }
        }
        if sentinel_count != self.overflow.len() || occ_count + self.unplaced.len() != self.len {
            return false;
        }
        for &uk in self.unplaced.keys() {
            if seen.contains(&uk) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn swar_nibble_eq_exhaustive_all_pairs() {
        let mut word = 0u64;
        for i in 0..16 {
            word |= (i as u64) << (i * 4);
        }
        for target in 0..16u64 {
            let m = swar_nibble_eq(word, target);
            let mut expected = 0u64;
            for j in 0..16usize {
                if (j as u64) == target {
                    expected |= 0x8u64 << (4 * j);
                }
            }
            assert_eq!(m, expected, "SWAR mismatch for target tag {target}");
        }
    }

    #[test]
    fn slot_width_and_non_pow2_capacity_invariants() {
        for hint in [0usize, 1, 16_000, 1_000_000] {
            let t = SoaDenseTable::with_capacity(hint);
            assert!(!t.num_slots().is_power_of_two());
            assert!(t.num_slots().is_multiple_of(2));
            assert_eq!(
                t.slot_array_bytes() as f64,
                10.5 * t.capacity_slots() as f64
            );
            assert!(t.amortized_slot_bytes() <= 10.5 + 1e-12);
            assert_eq!(t.overflow_len(), 0);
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
        assert_eq!(t.overflow_len(), 0);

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
    fn count_exact_100000_via_repeated_increments_across_grows() {
        let mut t = SoaDenseTable::with_capacity(1_000);
        let key = 0xABCD_EF01_2345u64;
        for _ in 0..100_000 {
            t.increment_checked(key, u32::MAX).unwrap();
        }
        assert_eq!(t.get(key), Some(100_000));
        assert_eq!(t.overflow_len(), 1);
        for k in 0..30_000u64 {
            t.increment_checked(k.wrapping_mul(0x9E37), u32::MAX)
                .unwrap();
        }
        assert_eq!(t.get(key), Some(100_000));
        assert!(t.invariant_holds());
    }

    #[test]
    fn random_seed_increment_differential_against_hashmap() {
        let mut t = SoaDenseTable::with_capacity(16);
        let mut oracle: HashMap<u64, u32> = HashMap::new();
        let mut state = 0x123456789abcdef0u64;

        for step in 0..120_000u64 {
            state = mix64(state.wrapping_add(step.wrapping_mul(0x9E37_79B9)));
            let k = state % 40_000;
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
    fn batch_increment_matches_scalar_including_duplicates_and_overflow() {
        let mut t1 = SoaDenseTable::with_capacity(500);
        let mut t2 = SoaDenseTable::with_capacity(500);
        let mut seed = 42u64;
        for round in 0..200usize {
            let mut batch = Vec::new();
            let bsize = 1 + (round * 13) % 500;
            for _ in 0..bsize {
                seed = mix64(seed.wrapping_add(0x9E37));
                // Heavy key reuse + duplicates within batch
                let k = (seed % 2_000) * 0x1000 + 7;
                if round % 17 == 0 {
                    batch.push(777_777u64); // hot key to push past u16 overflow
                } else {
                    batch.push(k);
                }
            }
            if round % 19 == 0 {
                t1.seed(777_777, 65_530);
                t2.seed(777_777, 65_530);
            }
            if t1.len() >= t1.max_len {
                t1.normalize_target_alpha();
            }
            for &k in &batch {
                t1.increment_checked(k, u32::MAX).unwrap();
            }
            t2.increment_batch_checked(&batch, u32::MAX).unwrap();
            assert_eq!(t1.len(), t2.len());
            for (k, c) in t1.iter() {
                assert_eq!(
                    t2.get(k),
                    Some(c),
                    "batch mismatch at round {round} key {k}"
                );
            }
            assert!(t2.invariant_holds());
        }
        assert_eq!(t2.get(777_777), Some(t1.get(777_777).unwrap()));

        // Verify overflow u32::MAX error in batch matches verbatim message and WR-03.
        let mut t3 = SoaDenseTable::with_capacity(16);
        t3.seed(99, u32::MAX);
        let err = t3
            .increment_batch_checked(&[1, 2, 99], u32::MAX)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "K-mer count overflow reached maximum value 4294967295"
        );
        assert_eq!(t3.get(99), Some(u32::MAX));

        // Explicit multi-chunk boundary crossing: key `hot` sits at 65,533 and appears 20 times
        // early in a 600-key multi-chunk batch while other keys accompany it across chunks.
        let mut a = SoaDenseTable::with_capacity(1_000);
        let mut b = SoaDenseTable::with_capacity(1_000);
        a.seed(0xDEAD_BEEF, 65_533);
        b.seed(0xDEAD_BEEF, 65_533);
        let mut multi = Vec::new();
        for i in 0..600u64 {
            multi.push(10_000 + (i % 50));
            if i < 20 {
                multi.push(0xDEAD_BEEF);
            }
        }
        for &k in &multi {
            a.increment_checked(k, u32::MAX).unwrap();
        }
        b.increment_batch_checked(&multi, u32::MAX).unwrap();
        assert_eq!(a.len(), b.len());
        for (k, c) in a.iter() {
            assert_eq!(b.get(k), Some(c), "multi-chunk mismatch for key {k}");
        }
        assert_eq!(b.get(0xDEAD_BEEF), Some(65_553));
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
        assert!(
            (0.90..0.93).contains(&alpha),
            "pre-sized alpha {alpha} outside [0.90, 0.93)"
        );
        assert!(t.amortized_slot_bytes() <= 10.5 + 1e-12);
        assert_eq!(t.num_slots(), 17_584, "SPEC frozen slot capacity changed");
        assert!((alpha - 16_000_f64 / 17_584.0).abs() < 1e-12);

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
        assert!(avg <= 4.0, "avg probe {avg} exceeds 4.0");
        assert!(p99 <= 16, "p99 probe {p99} exceeds 16");

        let mut miss_probes: Vec<usize> = (0..16_000u64)
            .map(|i| {
                let k = mix64(i ^ 0x5555_AAAA_3333_2222) | (1u64 << 62);
                t.probe_steps(k).1
            })
            .collect();
        miss_probes.sort_unstable();
        let miss_p99 = miss_probes[miss_probes.len() * 99 / 100];
        assert!(miss_p99 <= 16, "miss p99 probe {miss_p99} exceeds 16");
        assert!(t.invariant_holds());
    }

    #[test]
    fn normalization_brings_low_alpha_into_band() {
        let mut t = SoaDenseTable::with_capacity(500_000);
        let n_keys = 50_000usize;
        for i in 0..n_keys as u64 {
            t.increment_checked(mix64(i ^ 0x9999), u32::MAX).unwrap();
        }
        assert!(t.load_factor() < 0.90);
        t.normalize_target_alpha();
        let alpha = t.load_factor();
        assert!((0.90..0.93).contains(&alpha));
        assert_eq!(t.len(), n_keys);
        assert!(t.invariant_holds());
        for i in 0..n_keys as u64 {
            assert_eq!(t.get(mix64(i ^ 0x9999)), Some(1));
        }
    }

    #[test]
    fn compacted_entries_preserve_overflow_counts_and_keys() {
        let mut t = SoaDenseTable::with_capacity(100);
        for k in 0..500u64 {
            t.seed(k, if k == 17 { 100_000 } else { (k % 30) as u32 });
        }
        let compacted = t.into_compacted_entries();
        assert_eq!(compacted.len(), 500);
        let mut map = HashMap::new();
        for i in 0..compacted.keys.len() {
            map.insert(compacted.keys[i], compacted.count_at(i));
        }
        for (k, c) in compacted.extra {
            map.insert(k, c);
        }
        assert_eq!(map.len(), 500);
        assert_eq!(map.get(&17), Some(&100_000));
        assert_eq!(map.get(&0), Some(&0));
    }

    #[test]
    fn spec_constants_match_document() {
        assert_eq!(BUCKET_SLOTS, 16);
        assert_eq!(INLINE_MAX_COUNT, 65534);
        assert_eq!(OVERFLOW_SENTINEL, 0xFFFF);
        assert_eq!(EMPTY_TAG, 0);
        assert_eq!((TARGET_ALPHA_NUM, TARGET_ALPHA_DEN), (91, 100));
        assert_eq!((MAX_LOAD_NUM, MAX_LOAD_DEN), (925, 1000));
        assert_eq!((GROWTH_NUM, GROWTH_DEN), (7, 5));
        assert_eq!(MIN_BUCKETS, 5);
        assert_eq!(MIN_SLOTS, 80);
        assert_eq!(MIN_NORMALIZE_LEN, 2_048);
        assert_eq!(HASH_SEED, 0x9E37_79B9_7F4A_7C15);
        assert_eq!(even_non_pow2_capacity(17_584), 17_584);
        assert_eq!(even_non_pow2_capacity(16_000), 16_000);
        assert_eq!(slots_for_target(16_000, 91, 100), 17_584);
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
            s.increment_batch_checked(&input, u32::MAX).unwrap();
            let e1 = t1.elapsed().as_secs_f64() * 1e9 / n_keys as f64;
            writeln!(
                err,
                "r{round} cuck16_batch_presized: {:.2} ns/key (alpha {:.3})",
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
                "r{round} cuck16_scalar_dynamic_15k: {:.2} ns/key (alpha {:.3})",
                e2,
                s2.load_factor()
            )
            .unwrap();
        }
    }
}
