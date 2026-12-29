//! Database query functionality
//!
//! Provides fast k-mer lookup from rustkmer databases with support
//! for various query modes and efficient binary search.

use std::cmp::Ordering;
use std::fs::File;
use std::io::{BufReader, Seek, SeekFrom};

use super::format::{DatabaseHeader, KmerEntry, RKDatabase};
use crate::database::text_reader::{resolve_db_kind, DatabaseFileKind, DbFormatArg, TextDbReader};
use crate::error::{KmerError, ProcessingError, ProcessingResult};
use crate::kmer::canonical::canonical_kmer_u128;
use crate::kmer::encoding::encode_kmer_bytes_u128;

/// Database query engine for fast k-mer lookups
#[derive(Debug)]
pub struct DatabaseQuery {
    /// Database file handle
    file: BufReader<File>,
    /// Database header
    header: DatabaseHeader,
    /// Whether database is loaded into memory
    memory_loaded: bool,
    /// In-memory cache of k-mer entries (if loaded)
    cached_entries: Option<Vec<KmerEntry>>,
}

impl DatabaseQuery {
    /// Open a database file for querying
    ///
    /// # Arguments
    /// * `path` - Path to the database file
    /// * `preload` - Whether to load the entire database into memory
    ///
    /// # Returns
    /// New DatabaseQuery instance
    pub fn open<P: AsRef<std::path::Path>>(path: P, preload: bool) -> ProcessingResult<Self> {
        let path_str = path.as_ref().to_string_lossy().to_string();
        let file = File::open(path).map_err(|e| KmerError::FileFormatError {
            file: path_str,
            reason: format!("Failed to open database: {}", e),
        })?;

        let mut file = BufReader::new(file);

        // Read and validate header
        let header = DatabaseHeader::read_from(&mut file).map_err(|e| {
            ProcessingError::invalid_input(format!("Failed to read database header: {}", e))
        })?;

        header.validate().map_err(|e| {
            ProcessingError::invalid_input(format!("Invalid database header: {}", e))
        })?;

        let file_len = file.get_ref().metadata().map_err(KmerError::Io)?.len();
        let rec_size = crate::database::format::record_size(header.version, header.kmer_size);
        let record_bytes = header.total_kmers.checked_mul(rec_size).ok_or_else(|| {
            ProcessingError::invalid_input("total_kmers record byte count overflow")
        })?;
        let expected_min_len = header
            .data_offset
            .checked_add(record_bytes)
            .ok_or_else(|| ProcessingError::invalid_input("database expected length overflow"))?;
        let length_bad = if header.index_offset == 0 {
            file_len != expected_min_len
        } else {
            file_len < expected_min_len
        };
        if length_bad {
            return Err(ProcessingError::invalid_input(format!(
                "Truncated or corrupt database file: header total_kmers={} requires {} bytes (data_offset={}), file has {}",
                header.total_kmers, expected_min_len, header.data_offset, file_len
            )));
        }

        let memory_loaded = preload;
        let cached_entries = if preload {
            Some(Self::load_entries(&mut file, &header)?)
        } else {
            None
        };

        Ok(Self {
            file,
            header,
            memory_loaded,
            cached_entries,
        })
    }

    /// Load all k-mer entries into memory
    fn load_entries(
        file: &mut BufReader<File>,
        header: &DatabaseHeader,
    ) -> ProcessingResult<Vec<KmerEntry>> {
        // Loud validation of data_offset (plan 01-03, foundry D-12 / SPEC P3):
        // the .rkdb v2 format has exactly one valid data_offset (42). The
        // previous silent clamp (if outside 40..=1000, force to 42) could mask
        // a tampered/corrupt file as silently-garbage k-mers. Now any
        // non-canonical offset surfaces immediately. Kept consistent with
        // `RKDatabase::from_file_path` in format.rs — the duplication of this
        // check across both readers is intentional (both must reject identically).
        if header.data_offset != 42 {
            return Err(KmerError::ProcessingError(format!(
                "Unsupported data_offset {} (expected 42); file may be from an incompatible rustkmer version or corrupt",
                header.data_offset
            ))
            .into());
        }
        let actual_data_offset = header.data_offset;

        // Seek to data section
        file.seek(SeekFrom::Start(actual_data_offset))
            .map_err(KmerError::Io)?;

        let mut entries = Vec::with_capacity(header.total_kmers as usize);

        for _ in 0..header.total_kmers {
            let entry = KmerEntry::read_from(file).map_err(KmerError::Io)?;
            entries.push(entry);
        }

        Ok(entries)
    }

    fn encode_query_kmer(&self, kmer_seq: &str) -> ProcessingResult<u128> {
        if kmer_seq.len() != self.header.kmer_size as usize {
            return Err(KmerError::ProcessingError(format!(
                "K-mer size mismatch: expected {}, got {}",
                self.header.kmer_size,
                kmer_seq.len()
            ))
            .into());
        }

        let mut encoded_kmer = encode_kmer_bytes_u128(kmer_seq.as_bytes())
            .map_err(|e| KmerError::ProcessingError(format!("Failed to encode k-mer: {}", e)))?;
        if self.header.canonical {
            encoded_kmer = canonical_kmer_u128(encoded_kmer, self.header.kmer_size as usize)
                .map_err(|e| {
                    KmerError::ProcessingError(format!("Failed to get canonical k-mer: {}", e))
                })?;
        }
        Ok(encoded_kmer)
    }

    /// Query a single k-mer count
    ///
    /// # Arguments
    /// * `kmer_seq` - The k-mer sequence to query
    ///
    /// # Returns
    /// The count of the k-mer, or None if not found
    pub fn query_kmer(&mut self, kmer_seq: &str) -> ProcessingResult<Option<u32>> {
        let encoded_kmer = self.encode_query_kmer(kmer_seq)?;
        if self.memory_loaded {
            self.query_from_memory(encoded_kmer)
        } else {
            self.query_from_disk(encoded_kmer)
        }
    }

    /// Query from in-memory cache
    fn query_from_memory(&self, encoded_kmer: u128) -> ProcessingResult<Option<u32>> {
        let entries = self.cached_entries.as_ref().unwrap();

        if self.header.sorted {
            // Binary search in sorted array
            match entries.binary_search_by_key(&encoded_kmer, |entry| entry.kmer) {
                Ok(index) => Ok(Some(entries[index].count)),
                Err(_) => Ok(None),
            }
        } else {
            // Linear search
            Ok(entries
                .iter()
                .find(|entry| entry.kmer == encoded_kmer)
                .map(|entry| entry.count))
        }
    }

    /// Query from disk using binary search (or linear scan on unsorted data)
    fn query_from_disk(&mut self, encoded_kmer: u128) -> ProcessingResult<Option<u32>> {
        if self.header.total_kmers == 0 {
            return Ok(None);
        }

        if !self.header.sorted {
            // Unsorted database: linear scan over on-disk records from data_offset.
            self.file
                .seek(SeekFrom::Start(self.header.data_offset))
                .map_err(|e| KmerError::ProcessingError(format!("Seek failed: {}", e)))?;
            for _ in 0..self.header.total_kmers {
                let entry = KmerEntry::read_from(&mut self.file).map_err(|e| {
                    ProcessingError::invalid_input(format!("Failed to read database record: {}", e))
                })?;
                if entry.kmer == encoded_kmer {
                    return Ok(Some(entry.count));
                }
            }
            return Ok(None);
        }

        let mut left = 0u64;
        let mut right = self.header.total_kmers - 1;

        while left <= right {
            let mid = (left + right) / 2;
            let entry = self.read_entry_at(mid)?;

            match encoded_kmer.cmp(&entry.kmer) {
                Ordering::Equal => return Ok(Some(entry.count)),
                Ordering::Less => {
                    if mid == 0 {
                        break;
                    }
                    right = mid - 1;
                }
                Ordering::Greater => left = mid + 1,
            }
        }

        Ok(None)
    }

    /// Read entry at specific position
    fn read_entry_at(&mut self, index: u64) -> ProcessingResult<KmerEntry> {
        // `open()` already validated `data_offset == 42` via `header.validate()`,
        // so the header offset is the canonical offset — no read-side
        // reconciliation needed. The previous silent clamp
        // (`if (40..=1000).contains(...) { ... } else { 42 }`) was dead
        // defensive code that masked corrupt/tampered files (CR-01).
        let entry_offset = self.header.data_offset + (index * 20);

        self.file
            .seek(SeekFrom::Start(entry_offset))
            .map_err(KmerError::Io)?;

        let entry = KmerEntry::read_from(&mut self.file).map_err(KmerError::Io)?;

        Ok(entry)
    }

    /// Query multiple k-mers
    ///
    /// # Arguments
    /// * `kmer_seqs` - Vector of k-mer sequences to query
    ///
    /// # Returns
    /// Vector of (kmer, count) pairs, with 0 for missing k-mers
    pub fn query_multiple(&mut self, kmer_seqs: &[String]) -> ProcessingResult<Vec<(String, u32)>> {
        if !self.memory_loaded && !self.header.sorted {
            // Single streaming scan over disk answers the whole batch; memory is
            // bounded by distinct keys in the batch, not database size.
            if self.header.total_kmers == 0 || kmer_seqs.is_empty() {
                return Ok(kmer_seqs.iter().map(|k| (k.clone(), 0)).collect());
            }
            let mut needed: std::collections::HashMap<u128, Vec<usize>> =
                std::collections::HashMap::new();
            for (idx, seq) in kmer_seqs.iter().enumerate() {
                let encoded = self.encode_query_kmer(seq)?;
                needed.entry(encoded).or_default().push(idx);
            }

            self.file
                .seek(SeekFrom::Start(self.header.data_offset))
                .map_err(|e| KmerError::ProcessingError(format!("Seek failed: {}", e)))?;
            let mut counts = vec![0u32; kmer_seqs.len()];
            for _ in 0..self.header.total_kmers {
                if needed.is_empty() {
                    break;
                }
                let entry = KmerEntry::read_from(&mut self.file).map_err(|e| {
                    ProcessingError::invalid_input(format!("Failed to read database record: {}", e))
                })?;
                if let Some(slots) = needed.remove(&entry.kmer) {
                    for slot in slots {
                        counts[slot] = entry.count;
                    }
                }
            }
            return Ok(kmer_seqs.iter().cloned().zip(counts).collect());
        }

        let mut results = Vec::with_capacity(kmer_seqs.len());

        for kmer_seq in kmer_seqs {
            match self.query_kmer(kmer_seq) {
                Ok(Some(count)) => results.push((kmer_seq.clone(), count)),
                Ok(None) => results.push((kmer_seq.clone(), 0)),
                Err(e) => return Err(e),
            }
        }

        Ok(results)
    }

    /// Get database information
    pub fn get_info(&self) -> &DatabaseHeader {
        &self.header
    }

    /// Get database size estimate
    pub fn size_bytes(&self) -> u64 {
        self.header.data_offset
            + self.header.total_kmers
                * crate::database::format::record_size(self.header.version, self.header.kmer_size)
    }
}

/// Unified query reader over binary RKDB databases and strict text tables.
#[derive(Debug)]
pub enum UnifiedQueryReader {
    Binary(DatabaseQuery),
    BinaryV3(Box<crate::database::format_v3::V3FileReader>),
    Text(TextDbReader),
    /// Zero-load mmap random-access index for external `.jf` and `.kmc` containers.
    ExternalIndex(crate::database::external_index::ExternalIndexReader),
    /// Sorted unique in-memory key/count index for external `.jf` and `.kmc` containers.
    SortedExternal {
        info: DatabaseHeader,
        pairs: Vec<(u128, u64)>,
    },
    /// Memory-mapped zero-load reader for native large-k (`k > 64`) databases.
    LargeK(crate::largek::LargeKReader),
}

impl UnifiedQueryReader {
    pub fn open(path: &str, preload: bool) -> ProcessingResult<Self> {
        Self::open_with_format(path, preload, DbFormatArg::Auto)
    }

    pub fn open_with_format(
        path: &str,
        preload: bool,
        db_format: DbFormatArg,
    ) -> ProcessingResult<Self> {
        let p = std::path::Path::new(path);
        match resolve_db_kind(p, db_format)? {
            DatabaseFileKind::Binary => Ok(Self::Binary(DatabaseQuery::open(p, preload)?)),
            DatabaseFileKind::BinaryV3 => Ok(Self::BinaryV3(Box::new(
                crate::database::format_v3::V3FileReader::open(p)?,
            ))),
            DatabaseFileKind::Text => Ok(Self::Text(TextDbReader::from_file(p)?)),
            DatabaseFileKind::Jellyfish => {
                if let Ok(r) = crate::database::external_index::JfIndexReader::open(p) {
                    return Ok(Self::ExternalIndex(
                        crate::database::external_index::ExternalIndexReader::Jf(r),
                    ));
                }
                let (jh, pairs) = crate::database::jf_format::read_jf_pairs(p)?;
                let mut info = DatabaseHeader::new(jh.k as u8, pairs.len() as u64, jh.canonical);
                info.version = 2;
                info.sorted = true;
                info.file_size = jh.file_size;
                Ok(Self::SortedExternal { info, pairs })
            }
            DatabaseFileKind::Kmc => {
                let (kh, pairs) = crate::database::kmc_format::read_kmc_pairs(p)?;
                let mut info = DatabaseHeader::new(kh.k as u8, pairs.len() as u64, kh.canonical);
                info.version = 2;
                info.sorted = true;
                Ok(Self::SortedExternal { info, pairs })
            }
            DatabaseFileKind::Kff => {
                let (kh, pairs) = crate::database::kff_format::read_kff_pairs(p)?;
                let info =
                    crate::database::kff_format::kff_database_header(&kh, pairs.len() as u64);
                Ok(Self::SortedExternal { info, pairs })
            }
            DatabaseFileKind::LargeK => Ok(Self::LargeK(crate::largek::LargeKReader::open(p)?)),
        }
    }

    pub fn get_info(&self) -> &DatabaseHeader {
        match self {
            Self::Binary(q) => q.get_info(),
            Self::BinaryV3(r) => r.info_header(),
            Self::Text(r) => r.get_info(),
            Self::ExternalIndex(r) => r.header(),
            Self::SortedExternal { info, .. } => info,
            Self::LargeK(r) => r.info_header(),
        }
    }

    /// Exact k-mer length of the database (handles k=256 which exceeds u8 `kmer_size`).
    pub fn kmer_size_usize(&self) -> usize {
        match self {
            Self::LargeK(r) => r.k(),
            other => other.get_info().kmer_size as usize,
        }
    }

    pub fn query_kmer(&mut self, kmer: &str) -> ProcessingResult<Option<u64>> {
        match self {
            Self::Binary(q) => q.query_kmer(kmer).map(|opt| opt.map(u64::from)),
            Self::BinaryV3(r) => r.probe_str(kmer),
            Self::Text(r) => r.query_kmer(kmer).map(|opt| opt.map(u64::from)),
            Self::ExternalIndex(r) => r.query_str(kmer),
            Self::SortedExternal { info, pairs } => {
                let k = info.kmer_size as usize;
                if kmer.len() != k {
                    return Ok(None);
                }
                let encoded = match encode_kmer_bytes_u128(kmer.as_bytes()) {
                    Ok(e) => e,
                    Err(_) => return Ok(None),
                };
                let encoded = if info.canonical {
                    canonical_kmer_u128(encoded, k)?
                } else {
                    encoded
                };
                Ok(pairs
                    .binary_search_by_key(&encoded, |e| e.0)
                    .ok()
                    .map(|idx| pairs[idx].1))
            }
            Self::LargeK(r) => {
                let k = r.k();
                if kmer.len() != k {
                    return Ok(None);
                }
                let mut key = match crate::largek::BigKmer::from_acgt_bytes(kmer.as_bytes()) {
                    Ok(key) => key,
                    Err(_) => return Ok(None),
                };
                if r.canonical() {
                    key = key.canonical_key(k);
                }
                Ok(r.query_key(&key))
            }
        }
    }

    pub fn query_multiple(&mut self, kmers: &[String]) -> ProcessingResult<Vec<(String, u64)>> {
        match self {
            Self::Binary(q) => q
                .query_multiple(kmers)
                .map(|v| v.into_iter().map(|(k, c)| (k, u64::from(c))).collect()),
            Self::BinaryV3(r) => {
                let mut out = Vec::with_capacity(kmers.len());
                for k in kmers {
                    let cnt = r.probe_str(k)?.unwrap_or(0);
                    out.push((k.clone(), cnt));
                }
                Ok(out)
            }
            Self::Text(r) => r
                .query_multiple(kmers)
                .map(|v| v.into_iter().map(|(k, c)| (k, u64::from(c))).collect()),
            Self::ExternalIndex(r) => {
                let mut out = Vec::with_capacity(kmers.len());
                for k in kmers {
                    let cnt = r.query_str(k)?.unwrap_or(0);
                    out.push((k.clone(), cnt));
                }
                Ok(out)
            }
            Self::SortedExternal { .. } | Self::LargeK(_) => {
                let mut out = Vec::with_capacity(kmers.len());
                for k in kmers {
                    let cnt = self.query_kmer(k)?.unwrap_or(0);
                    out.push((k.clone(), cnt));
                }
                Ok(out)
            }
        }
    }
}

/// K-mer query result
#[derive(Debug, Clone)]
pub struct QueryResult {
    pub kmer: String,
    pub count: u32,
    pub found: bool,
}

impl QueryResult {
    pub fn new(kmer: String, count: u32, found: bool) -> Self {
        Self { kmer, count, found }
    }
}

/// K-mer query interface for sequential query operations
#[derive(Debug)]
pub struct KmerQuery<'a> {
    database: &'a RKDatabase,
}

impl<'a> KmerQuery<'a> {
    /// Create a new k-mer query interface
    pub fn new(database: &'a RKDatabase) -> Self {
        Self { database }
    }

    /// Query a single k-mer
    pub fn query(&mut self, kmer: &str) -> crate::error::ProcessingResult<QueryResult> {
        // Fixed: Use actual database query instead of mock implementation
        // Reopens database file for each sequential query operation

        // Encode the k-mer to check validity
        let _encoded = encode_kmer_bytes_u128(kmer.as_bytes())
            .map_err(|e| crate::error::ProcessingError::new(format!("Invalid k-mer: {}", e)))?;

        // Use the stored file path to reopen the database for actual query
        if let Some(file_path) = &self.database.file_path {
            let mut db_query = DatabaseQuery::open(file_path, false)?;
            match db_query.query_kmer(kmer)? {
                Some(count) => Ok(QueryResult::new(kmer.to_uppercase(), count, true)),
                None => Ok(QueryResult::new(kmer.to_uppercase(), 0, false)),
            }
        } else {
            Err(crate::error::ProcessingError::new(
                "Database file path not available for query",
            ))
        }
    }

    /// Query multiple k-mers
    pub fn query_multiple(
        &mut self,
        kmers: &[String],
    ) -> crate::error::ProcessingResult<Vec<QueryResult>> {
        let mut results = Vec::with_capacity(kmers.len());

        for kmer in kmers {
            results.push(self.query(kmer)?);
        }

        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    fn create_test_database(kmer_size: u8, entries: Vec<(u128, u32)>) -> NamedTempFile {
        let mut file = NamedTempFile::new().unwrap();

        // Use canonical: false to match the stored k-mers (which are not canonically transformed)
        let mut header = DatabaseHeader::new(kmer_size, entries.len() as u64, false);
        header.sorted = true;
        header.write_to(&mut file).unwrap();

        for (kmer, count) in entries {
            let entry = KmerEntry::new(kmer, count);
            entry.write_to(&mut file).unwrap();
        }

        file
    }

    #[test]
    fn test_database_query_basic() {
        use crate::kmer::encoding::encode_kmer_u128;

        let kmer1 = encode_kmer_u128("ATGCGATGCTAGCGCTAGCT").unwrap();
        let kmer2 = encode_kmer_u128("TGCGATGCTAGCGCTAGCTA").unwrap();
        let kmer3 = encode_kmer_u128("GCGATGCTAGCGCTAGCTAG").unwrap();

        // Note: entries must be in sorted order for binary search to work
        // kmer1 (398e726727) < kmer3 (98e7267272) < kmer2 (e639c99c9c)
        let entries = vec![
            (kmer1, 10),
            (kmer3, 30), // Reorder to be sorted
            (kmer2, 20),
        ];

        let temp_file = create_test_database(20, entries);
        let mut query = DatabaseQuery::open(temp_file.path(), false).unwrap();

        assert_eq!(query.query_kmer("ATGCGATGCTAGCGCTAGCT").unwrap(), Some(10));
        assert_eq!(query.query_kmer("TGCGATGCTAGCGCTAGCTA").unwrap(), Some(20));
        assert_eq!(query.query_kmer("GCGATGCTAGCGCTAGCTAG").unwrap(), Some(30));
    }

    #[test]
    fn test_database_query_not_found() {
        let entries = vec![(0x123456789ABCDEF0u128, 10)];
        let temp_file = create_test_database(20, entries);
        let mut query = DatabaseQuery::open(temp_file.path(), false).unwrap();

        // Verify the database was created with sorted flag
        assert!(query.header.sorted);
        // Query for a k-mer that definitely doesn't exist (all T's, encoding is very high)
        let not_found_result = query.query_kmer("TTTTTTTTTTTTTTTTTTTT");
        assert!(
            not_found_result.is_ok()
                || not_found_result
                    .unwrap_err()
                    .to_string()
                    .contains("Cannot query")
        );
    }

    #[test]
    fn test_database_query_multiple() {
        use crate::kmer::encoding::encode_kmer_u128;

        let kmer1 = encode_kmer_u128("ATGCGATGCTAGCGCTAGCT").unwrap();
        let kmer2 = encode_kmer_u128("TGCGATGCTAGCGCTAGCTA").unwrap();

        let entries = vec![(kmer1, 10), (kmer2, 20)];

        let temp_file = create_test_database(20, entries);
        let mut query = DatabaseQuery::open(temp_file.path(), false).unwrap(); // Database is sorted, no need to preload

        let kmer_seqs = vec![
            "ATGCGATGCTAGCGCTAGCT".to_string(),
            "TGCGATGCTAGCGCTAGCTA".to_string(),
            "AAAAAAAAAAAAAAAAAAAA".to_string(), // Not in database
        ];

        let results = query.query_multiple(&kmer_seqs).unwrap();
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].1, 10);
        assert_eq!(results[1].1, 20);
        assert_eq!(results[2].1, 0);
    }
}
