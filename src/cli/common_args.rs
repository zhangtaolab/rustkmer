//! Shared CLI parameter constants, parsers and small helpers (CLI contract v1).
//!
//! Single source of truth for k-mer size bounds (`MIN_K..=MAX_K`) and the
//! compact backend maximum key width (`COMPACT_MAX_K`) used by clap help,
//! value parsers and runtime validation.

/// Minimum supported k-mer size across encoding/counting paths.
pub const MIN_K: usize = 1;
/// Maximum supported k-mer size for u128-backed encoding/counting.
pub const MAX_K: usize = 64;
/// Maximum k-mer size supported by the compact lock-free table core.
pub const COMPACT_MAX_K: usize = 32;

/// Human-readable range string shared by CLI help and error messages.
pub const K_RANGE_DISPLAY: &str = "1..=64";

/// True iff `k` lies in `MIN_K..=MAX_K` (`1..=64`).
#[inline]
pub fn is_valid_k(k: usize) -> bool {
    (MIN_K..=MAX_K).contains(&k)
}

/// Canonical runtime error message containing both `1..=64` and `between 1 and 64`.
pub fn k_range_error_message(k: usize) -> String {
    format!(
        "Invalid k-mer size: {k}. Must be between {MIN_K} and {MAX_K} (supported range: {MIN_K}..={MAX_K})"
    )
}

/// Clap value parser accepting integers in `1..=64` with the shared range text.
pub fn parse_k_1_64(value: &str) -> Result<usize, String> {
    let k: usize = value.parse().map_err(|_| {
        format!("invalid k-mer size '{value}': expected integer in {K_RANGE_DISPLAY}")
    })?;
    if is_valid_k(k) {
        Ok(k)
    } else {
        Err(format!(
            "k-mer size {k} out of range: supported range {K_RANGE_DISPLAY} (between {MIN_K} and {MAX_K})"
        ))
    }
}
