//! Unified small helpers to read header summary or sorted `(key, u64 count)` pairs from v2, v3,
//! or strict text databases without truncating v3 `u64` counts.

use std::path::Path;

use crate::database::format::{DatabaseHeader, RKDatabase};
use crate::database::format_v3::{read_v3_header_and_meta, V3FileReader};
use crate::database::text_reader::{resolve_db_kind, DatabaseFileKind, DbFormatArg, TextDbReader};
use crate::error::{ProcessingError, ProcessingResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbSummaryInfo {
    pub kmer_size: u8,
    pub canonical: bool,
    pub sorted: bool,
    pub total_distinct: u64,
    pub format_version: u16,
}

fn invalid(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::invalid_input(msg)
}

/// Read header-level summary (k, canonical, sorted, distinct count, format version) from v2, v3
/// (including outer headers of compressed v3 archives), or text databases.
pub fn read_db_summary_info(path: &Path) -> ProcessingResult<DbSummaryInfo> {
    read_db_summary_info_with_format(path, DbFormatArg::Auto)
}

/// Like [`read_db_summary_info`], honoring an explicit `--db-format` constraint.
pub fn read_db_summary_info_with_format(
    path: &Path,
    db_format: DbFormatArg,
) -> ProcessingResult<DbSummaryInfo> {
    match resolve_db_kind(path, db_format)? {
        DatabaseFileKind::Binary => {
            let mut f = std::fs::File::open(path).map_err(|e| {
                ProcessingError::with_context(
                    format!("Failed to open database {}", path.display()),
                    e,
                )
            })?;
            let h = DatabaseHeader::read_from(&mut f)
                .map_err(|e| invalid(format!("Invalid v2 database header: {}", e)))?;
            h.validate().map_err(|e| invalid(e.to_string()))?;
            Ok(DbSummaryInfo {
                kmer_size: h.kmer_size,
                canonical: h.canonical,
                sorted: h.sorted,
                total_distinct: h.total_kmers,
                format_version: 2,
            })
        }
        DatabaseFileKind::BinaryV3 => {
            let (h, _m) = read_v3_header_and_meta(path)?;
            Ok(DbSummaryInfo {
                kmer_size: h.kmer_size as u8,
                canonical: h.is_canonical(),
                sorted: h.is_sorted(),
                total_distinct: h.total_distinct,
                format_version: 3,
            })
        }
        DatabaseFileKind::Text => {
            let r = TextDbReader::from_file(path)?;
            let info = r.get_info();
            Ok(DbSummaryInfo {
                kmer_size: info.kmer_size,
                canonical: info.canonical,
                sorted: info.sorted,
                total_distinct: info.total_kmers,
                format_version: info.version,
            })
        }
        DatabaseFileKind::Jellyfish => {
            let h = crate::database::jf_format::read_jf_header(path)?;
            Ok(DbSummaryInfo {
                kmer_size: h.k as u8,
                canonical: h.canonical,
                sorted: false,
                total_distinct: h.distinct,
                format_version: 0,
            })
        }
        DatabaseFileKind::Kmc => {
            let h = crate::database::kmc_format::read_kmc_header(path)?;
            Ok(DbSummaryInfo {
                kmer_size: h.k as u8,
                canonical: h.canonical,
                sorted: false,
                total_distinct: h.total_kmers,
                format_version: 0,
            })
        }
        DatabaseFileKind::Kff => {
            let h = crate::database::kff_format::read_kff_header(path)?;
            Ok(DbSummaryInfo {
                kmer_size: h.k as u8,
                canonical: h.canonical,
                sorted: h.ordered,
                total_distinct: h.total_kmers,
                format_version: 0,
            })
        }
        DatabaseFileKind::LargeK => {
            let r = crate::largek::LargeKReader::open(path)?;
            Ok(DbSummaryInfo {
                kmer_size: r.k().min(255) as u8,
                canonical: r.canonical(),
                sorted: true,
                total_distinct: r.record_count(),
                format_version: crate::largek::LARGEK_FORMAT_VERSION,
            })
        }
    }
}

/// Read all `(key, count)` records with exact `u64` counts, returned in strictly ascending key order.
/// Compressed v3 archives are rejected by `V3FileReader` with an actionable `convert --decompress` hint.
pub fn read_db_pairs_u64(path: &Path) -> ProcessingResult<Vec<(u128, u64)>> {
    read_db_pairs_u64_with_format(path, DbFormatArg::Auto)
}

/// Like [`read_db_pairs_u64`], honoring an explicit `--db-format` constraint.
pub fn read_db_pairs_u64_with_format(
    path: &Path,
    db_format: DbFormatArg,
) -> ProcessingResult<Vec<(u128, u64)>> {
    let mut pairs: Vec<(u128, u64)> = match resolve_db_kind(path, db_format)? {
        DatabaseFileKind::Binary => {
            let db = RKDatabase::from_file_path(path)?;
            db.all_kmers()?
                .into_iter()
                .map(|(k, c)| (k, u64::from(c)))
                .collect()
        }
        DatabaseFileKind::BinaryV3 => {
            let r = V3FileReader::open(path)?;
            r.collect_sorted_pairs()?
        }
        DatabaseFileKind::Text => {
            let r = TextDbReader::from_file(path)?;
            r.entries()
                .iter()
                .map(|e| (e.kmer, u64::from(e.count)))
                .collect()
        }
        DatabaseFileKind::Jellyfish => {
            let (_, pairs) = crate::database::jf_format::read_jf_pairs(path)?;
            pairs
        }
        DatabaseFileKind::Kmc => {
            let (_, pairs) = crate::database::kmc_format::read_kmc_pairs(path)?;
            pairs
        }
        DatabaseFileKind::Kff => {
            let (_, pairs) = crate::database::kff_format::read_kff_pairs(path)?;
            pairs
        }
        DatabaseFileKind::LargeK => {
            return Err(ProcessingError::usage(
                "u128 pair readers do not support large-k (k>64) databases; use `query`, `dump`, or `histogram --database`",
            ));
        }
    };
    if !pairs.is_sorted_by_key(|p| p.0) {
        pairs.sort_unstable_by_key(|p| p.0);
    }
    // Merge accidental duplicate keys in place (two cursors, no extra Vec) with checked u64 sum.
    let mut write_idx = 0usize;
    for read_idx in 0..pairs.len() {
        let (k, c) = pairs[read_idx];
        if write_idx > 0 && pairs[write_idx - 1].0 == k {
            let last = &mut pairs[write_idx - 1];
            last.1 = last.1.checked_add(c).ok_or_else(|| {
                ProcessingError::overflow("u64 count overflow in read_db_pairs_u64")
            })?;
        } else {
            pairs[write_idx] = (k, c);
            write_idx += 1;
        }
    }
    pairs.truncate(write_idx);
    pairs.retain(|(_, c)| *c > 0);
    Ok(pairs)
}
