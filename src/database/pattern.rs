//! Unified wildcard/hybrid pattern compiler and exact matching predicate.
//!
//! Supports fixed `ACGT` runs, bare `N`, and brace groups `{N}`, `{Nn}` (multiple and
//! non-contiguous groups freely mixed, e.g. `AA{N2}TT`, `A{N2}T{N2}`, `AANNTT`).
//! Compiles to an expanded `ACGTN` string AST plus exact predicate `matches` and
//! a coarse closed numeric interval on `u128` encoded keys (leading fixed prefix).

use std::ops::Bound;

use crate::error::{ProcessingError, ProcessingResult};

/// Compiled pattern AST over expanded `ACGTN` symbols (`N` matches any ACGT base).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternAst {
    /// Expanded `ACGTN` representation (`{N2}` -> `NN`).
    pub expanded: String,
    /// All `0..expanded.len()` positions holding wildcard `N`.
    pub wildcard_positions: Vec<usize>,
    /// Leading fixed `ACGT` run before the first wildcard (`""` when none).
    pub prefix: String,
    /// Trailing fixed `ACGT` run after the last wildcard (`""` when none).
    pub suffix: String,
}

fn is_fixed_base(b: u8) -> bool {
    matches!(b, b'A' | b'C' | b'G' | b'T')
}

impl PatternAst {
    /// Compile a pattern string supporting `ACGT`, bare `N`, and `{N}` / `{Nn}` groups.
    pub fn compile(pattern: &str) -> ProcessingResult<Self> {
        let upper = pattern.trim().to_ascii_uppercase();
        if upper.is_empty() {
            return Err(ProcessingError::invalid_input("Pattern cannot be empty"));
        }

        let bytes = upper.as_bytes();
        let mut i = 0usize;
        let mut expanded = String::with_capacity(bytes.len());
        while i < bytes.len() {
            let b = bytes[i];
            if is_fixed_base(b) {
                expanded.push(b as char);
                i += 1;
            } else if b == b'N' {
                expanded.push('N');
                i += 1;
            } else if b == b'{' {
                let rest = &upper[i + 1..];
                let close = rest.find('}').ok_or_else(|| {
                    ProcessingError::invalid_input(format!(
                        "Unclosed brace group in pattern '{}'",
                        pattern
                    ))
                })?;
                let inner = rest[..close].trim();
                if inner.contains('{') || inner.contains('}') {
                    return Err(ProcessingError::invalid_input(format!(
                        "Nested brace group in pattern '{}'",
                        pattern
                    )));
                }
                let Some(after_n) = inner.strip_prefix('N') else {
                    return Err(ProcessingError::invalid_input(format!(
                        "Brace group '{{{}}}' must start with N (use {{N}} or {{Nm}})",
                        inner
                    )));
                };
                let count = if after_n.is_empty() {
                    1usize
                } else {
                    if !after_n.bytes().all(|c| c.is_ascii_digit()) {
                        return Err(ProcessingError::invalid_input(format!(
                            "Invalid repeat count in brace group '{{{}}}'",
                            inner
                        )));
                    }
                    after_n.parse::<usize>().map_err(|_| {
                        ProcessingError::invalid_input(format!(
                            "Repeat count out of range in '{{{}}}'",
                            inner
                        ))
                    })?
                };
                if count == 0 {
                    return Err(ProcessingError::invalid_input(format!(
                        "Repeat count must be positive in '{{{}}}'",
                        inner
                    )));
                }
                if count > 4096 || expanded.len().saturating_add(count) > 4096 {
                    return Err(ProcessingError::invalid_input(
                        "Pattern expanded length exceeds 4096 limit",
                    ));
                }
                for _ in 0..count {
                    expanded.push('N');
                }
                i = i + 1 + close + 1;
            } else {
                return Err(ProcessingError::invalid_input(format!(
                    "Invalid character '{}' in pattern '{}'",
                    b as char, pattern
                )));
            }
        }

        let wildcard_positions: Vec<usize> = expanded
            .bytes()
            .enumerate()
            .filter(|(_, b)| *b == b'N')
            .map(|(idx, _)| idx)
            .collect();
        let (prefix, suffix) = match (wildcard_positions.first(), wildcard_positions.last()) {
            (Some(&first), Some(&last)) => (
                expanded[..first].to_string(),
                expanded[last + 1..].to_string(),
            ),
            _ => (expanded.clone(), String::new()),
        };

        Ok(Self {
            expanded,
            wildcard_positions,
            prefix,
            suffix,
        })
    }

    /// Pattern length in bases after `{N...}` expansion.
    pub fn len(&self) -> usize {
        self.expanded.len()
    }

    pub fn is_empty(&self) -> bool {
        self.expanded.is_empty()
    }

    /// Exact wildcard predicate: `N` matches any base, fixed chars must match identically.
    pub fn matches(&self, kmer: &str) -> bool {
        let kb = kmer.as_bytes();
        if kb.len() != self.expanded.len() {
            return false;
        }
        for (&p, &k) in self.expanded.as_bytes().iter().zip(kb.iter()) {
            if p != b'N' && p != k {
                return false;
            }
        }
        true
    }

    /// Coarse closed interval `[start, end]` on encoded `u128` keys covering all matches.
    /// Uses leading fixed prefix (or `[Unbounded, Unbounded]` when pattern starts with `N`).
    pub fn coarse_interval(
        &self,
        kmer_size: usize,
    ) -> ProcessingResult<(Bound<u128>, Bound<u128>)> {
        use crate::kmer::encoding::encode_kmer_u128;
        if self.prefix.is_empty() {
            return Ok((Bound::Unbounded, Bound::Unbounded));
        }
        if self.prefix.len() >= kmer_size {
            let code = encode_kmer_u128(&self.expanded).map_err(|e| {
                ProcessingError::invalid_input(format!("Failed to encode full pattern: {}", e))
            })?;
            return Ok((Bound::Included(code), Bound::Included(code)));
        }
        let code = encode_kmer_u128(&self.prefix).map_err(|e| {
            ProcessingError::invalid_input(format!("Failed to encode pattern prefix: {}", e))
        })?;
        let shift = (kmer_size - self.prefix.len()) * 2;
        if shift >= 128 {
            return Ok((Bound::Unbounded, Bound::Unbounded));
        }
        let start = code << shift;
        let end = start | ((1u128 << shift) - 1);
        Ok((Bound::Included(start), Bound::Included(end)))
    }
}

/// Free-function exact predicate against a pattern string (compile once per call).
pub fn matches_pattern(kmer: &str, pattern: &str) -> bool {
    PatternAst::compile(pattern)
        .map(|ast| ast.matches(kmer))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kmer::encoding::encode_kmer_u128;

    #[test]
    fn expands_multiple_and_bare_wildcards() {
        let a = PatternAst::compile("AA{N2}TT").unwrap();
        assert_eq!(a.expanded, "AANNTT");
        assert_eq!(a.prefix, "AA");
        assert_eq!(a.suffix, "TT");

        let b = PatternAst::compile("a{n2}t{N}").unwrap();
        assert_eq!(b.expanded, "ANNTN");
        assert_eq!(b.prefix, "A");
        assert_eq!(b.suffix, "");

        let c = PatternAst::compile("A{N2}T{N2}").unwrap();
        assert_eq!(c.expanded, "ANNTNN");
        assert_eq!(c.prefix, "A");
        assert_eq!(c.suffix, "");
    }

    #[test]
    fn exact_predicate_matches_regex_bruteforce() {
        let alphabet = *b"ACGT";
        let pats = [
            "AA{N2}TT",
            "A{N2}T{N2}",
            "AANNTT",
            "AAA{N}C{N}",
            "A{N5}",
            "NNAAA",
            "AAAC",
        ];
        // Exhaustively enumerate k=6? Too big (4096) is tiny — 4^6 = 4096, enumerate all!
        for pat in &pats {
            let ast = PatternAst::compile(pat).unwrap();
            let plen = ast.len();
            if plen != 6 {
                continue;
            }
            let mut count = 0usize;
            for a in alphabet {
                for b in alphabet {
                    for c in alphabet {
                        for d in alphabet {
                            for e in alphabet {
                                for f in alphabet {
                                    let s = String::from_utf8(vec![a, b, c, d, e, f]).unwrap();
                                    let want = s
                                        .as_bytes()
                                        .iter()
                                        .zip(ast.expanded.as_bytes().iter())
                                        .all(|(x, y)| *y == b'N' || x == y);
                                    assert_eq!(ast.matches(&s), want, "pattern {} kmer {}", pat, s);
                                    if want {
                                        count += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // Expected 4^(number of N positions).
            assert_eq!(count, 4usize.pow(ast.wildcard_positions.len() as u32));
        }
    }

    #[test]
    fn interval_covers_all_matching_encodings() {
        let ast = PatternAst::compile("AA{N2}TT").unwrap();
        let (lo, hi) = ast.coarse_interval(6).unwrap();
        let (Bound::Included(lo), Bound::Included(hi)) = (lo, hi) else {
            panic!("expected closed interval");
        };
        assert_eq!(lo, encode_kmer_u128("AA").unwrap() << 8);
        assert_eq!(hi, (encode_kmer_u128("AA").unwrap() << 8) | 0xFF);
        for k in ["AAATTT", "AATTTT", "AATGTT"] {
            assert!(ast.matches(k));
            let e = encode_kmer_u128(k).unwrap();
            assert!(e >= lo && e <= hi);
        }
    }

    #[test]
    fn malformed_patterns_error_cleanly() {
        for bad in ["", "AA{N2", "A{M2}T", "A{N0}T", "AA}TT", "A{Z}T"] {
            assert!(PatternAst::compile(bad).is_err(), "should reject {}", bad);
        }
    }
}
