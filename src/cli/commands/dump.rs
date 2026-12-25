//! Dump command implementation
//!
//! Implements database inspection and conversion functionality.

use std::io::{BufWriter, Write};
use std::path::Path;

use crate::cli::args::Args;
use crate::database::format::{DatabaseHeader, DATABASE_MAGIC};
use crate::error::{KmerError, ProcessingResult};

/// Execute the dump command
pub fn execute_dump(args: &Args) -> ProcessingResult<()> {
    match &args.command {
        crate::cli::args::Commands::Dump { database, output } => {
            dump_database(database, output.as_deref())
        }
        _ => Err(KmerError::ProcessingError("Invalid command for execute_dump".to_string()).into()),
    }
}

/// Dump database contents to text format
fn dump_database(database_path: &str, output_path: Option<&str>) -> ProcessingResult<()> {
    let path = Path::new(database_path);

    if !path.exists() {
        return Err(KmerError::FileNotFound(database_path.to_string()).into());
    }

    // Detect database format and dump accordingly
    let format = detect_database_format(path)?;

    eprintln!("Detected database format: {:?}", format);
    eprintln!("Dumping database: {}", database_path);

    match format {
        DatabaseFormat::Rkdb => dump_rkdb_database(path, output_path)?,
        DatabaseFormat::Bincode => dump_bincode_database(path, output_path)?,
        DatabaseFormat::Unknown => {
            return Err(KmerError::ProcessingError(
                "Unknown database format. Supported formats: Rkdb, bincode".to_string(),
            )
            .into());
        }
    }

    if let Some(output) = output_path {
        eprintln!("Database dumped to: {}", output);
    } else {
        eprintln!("Database dumped to stdout");
    }

    Ok(())
}

/// Database format types
#[derive(Debug, Clone, PartialEq)]
enum DatabaseFormat {
    Rkdb,
    Bincode,
    #[allow(dead_code)]
    Unknown,
}

/// Detect database format by reading file header
fn detect_database_format(path: &Path) -> ProcessingResult<DatabaseFormat> {
    use std::fs::File;
    use std::io::{BufReader, Read};

    let file = File::open(path).map_err(KmerError::Io)?;

    let mut reader = BufReader::new(file);
    let mut header_bytes = [0u8; 4];

    // Try to read first 4 bytes to detect magic number
    if reader.read_exact(&mut header_bytes).is_ok() && header_bytes == *DATABASE_MAGIC {
        return Ok(DatabaseFormat::Rkdb);
    }

    // If not RKDB, try to detect as bincode by attempting to deserialize
    // Bincode doesn't have a magic number, so we'll try to parse it
    Ok(DatabaseFormat::Bincode)
}

/// Dump RKDB format database
fn dump_rkdb_database(path: &Path, output_path: Option<&str>) -> ProcessingResult<()> {
    use std::fs::File;
    use std::io::{BufReader, BufWriter};

    let file = File::open(path).map_err(KmerError::Io)?;

    let mut reader = BufReader::new(file);

    // Read RKDB header
    let header = DatabaseHeader::read_from(&mut reader).map_err(|e| {
        KmerError::ProcessingError(format!("Failed to read database header: {}", e))
    })?;

    // Validate header
    header
        .validate()
        .map_err(|e| KmerError::ProcessingError(format!("Invalid database header: {}", e)))?;

    eprintln!("Database info:");
    eprintln!("  K-mer size: {}", header.kmer_size);
    eprintln!("  Total k-mers: {}", header.total_kmers);
    eprintln!("  Sorted: {}", header.sorted);
    eprintln!("  Canonical: {}", header.canonical);
    eprintln!("  Format version: {}", header.version);

    // Create output writer
    let writer: Box<dyn Write> = if let Some(output_path) = output_path {
        let file = std::fs::File::create(output_path).map_err(|e| {
            KmerError::FileWriteError(format!("Failed to create output file: {}", e))
        })?;
        Box::new(BufWriter::new(file))
    } else {
        Box::new(BufWriter::new(std::io::stdout()))
    };

    let mut writer = writer;

    // Write header comment
    writeln!(writer, "# rustkmer database dump")?;
    writeln!(writer, "# k: {}", header.kmer_size)?;
    writeln!(writer, "# total_kmers: {}", header.total_kmers)?;
    writeln!(writer, "# sorted: {}", header.sorted)?;
    writeln!(writer, "# canonical: {}", header.canonical)?;
    writeln!(writer, "# format: RKDB")?;
    writeln!(writer, "#")?;

    // Read and dump k-mer entries
    // Note: KmerEntry::read_from handles endianness internally

    // Calculate the number of entries in the database
    // For RKDB format, entries are stored from data_offset to end of file
    // Each entry is: u64/u128 (k-mer) + u32 (count) = 12 or 20 bytes
    let entry_size = if header.version == 2 && header.kmer_size > 32 {
        20 // u128 (16 bytes) + u32 (4 bytes)
    } else {
        12 // u64 (8 bytes) + u32 (4 bytes)
    };

    let num_entries = (path.metadata()?.len() - header.data_offset) / entry_size;
    eprintln!("Calculated database entries: {}", num_entries);

    use crate::database::format::KmerEntry;

    let mut processed = 0u64;
    while processed < num_entries {
        // Read k-mer entry using the proper reader that handles endianness
        match KmerEntry::read_from(&mut reader) {
            Ok(entry) => {
                // Decode k-mer back to DNA sequence based on size
                let sequence = if header.version == 2 && header.kmer_size > 32 {
                    decode_kmer_to_sequence_u128(entry.kmer, header.kmer_size as usize)
                } else {
                    // Truncate u128 to u64 for k <= 32
                    decode_kmer_to_sequence(entry.kmer as u64, header.kmer_size as usize)
                };

                writeln!(writer, "{}\t{}", sequence, entry.count).map_err(|e| {
                    KmerError::FileWriteError(format!("Failed to write k-mer entry: {}", e))
                })?;

                processed += 1;

                // Progress reporting for large databases
                if processed.is_multiple_of(100_000) {
                    eprintln!("Processed {} k-mers...", processed);
                }
            }
            Err(e) => {
                // EOF or read error - expected at end of file
                if processed > 0 {
                    eprintln!("Reached end of file at {} k-mers", processed);
                    break;
                } else {
                    return Err(KmerError::ProcessingError(format!(
                        "Failed to read k-mer entry at position {}: {}",
                        processed, e
                    ))
                    .into());
                }
            }
        }
    }

    eprintln!("Successfully dumped {} k-mers", processed);
    Ok(())
}

/// Decode a legacy `(usize, Vec<(u64, u32)>)` tuple using the exact byte layout
/// produced by `bincode` 1.x's default (`fixint`, little-endian, trailing bytes
/// allowed) configuration: `u64` k-mer length, `u64` element count, followed by
/// `count` little-endian `(u64, u32)` records.
fn read_legacy_bincode_tuple<R: std::io::Read>(reader: &mut R) -> std::io::Result<(usize, Vec<(u64, u32)>)> {
    use std::io::{Error, ErrorKind};

    let mut len_buf = [0u8; 8];
    reader.read_exact(&mut len_buf)?;
    let kmer_length_u64 = u64::from_le_bytes(len_buf);
    let kmer_length = usize::try_from(kmer_length_u64)
        .map_err(|_| Error::new(ErrorKind::InvalidData, "k-mer length does not fit usize"))?;
    if !(1..=128).contains(&kmer_length) {
        return Err(Error::new(ErrorKind::InvalidData, "unreasonable legacy k-mer length"));
    }

    reader.read_exact(&mut len_buf)?;
    let count_u64 = u64::from_le_bytes(len_buf);
    let count = usize::try_from(count_u64)
        .map_err(|_| Error::new(ErrorKind::InvalidData, "record count does not fit usize"))?;

    // Cap initial reservation so a corrupt count cannot trigger a huge allocation;
    // `read_exact` returns UnexpectedEof immediately if the stream is shorter.
    let mut kmers: Vec<(u64, u32)> = Vec::with_capacity(count.min(65_536));
    let mut rec_buf = [0u8; 12];
    for _ in 0..count {
        reader.read_exact(&mut rec_buf)?;
        let kmer = u64::from_le_bytes(rec_buf[0..8].try_into().unwrap());
        let count_val = u32::from_le_bytes(rec_buf[8..12].try_into().unwrap());
        kmers.push((kmer, count_val));
    }
    Ok((kmer_length, kmers))
}

/// Dump bincode format database (legacy format)
fn dump_bincode_database(path: &Path, output_path: Option<&str>) -> ProcessingResult<()> {
    use std::fs::File;
    use std::io::BufReader;

    let file = File::open(path).map_err(KmerError::Io)?;

    let mut reader = BufReader::new(file);

    // Legacy `(usize, Vec<(u64, u32)>)` layout encoded by bincode 1.x default
    // config (little-endian fixint, allow_trailing_bytes): u64 k, u64 len,
    // then len * (u64 key, u32 count). Decoded manually to avoid the
    // archived bincode dependency and to guard against bogus huge lengths.
    let (kmer_length, kmers) = read_legacy_bincode_tuple(&mut reader).map_err(|_| {
        KmerError::ProcessingError(
            "Failed to parse as bincode format. This might not be a valid rustkmer database."
                .to_string(),
        )
    })?;

    eprintln!("Database info:");
    eprintln!("  K-mer size: {}", kmer_length);
    eprintln!("  Total k-mers: {}", kmers.len());
    eprintln!("  Format: bincode (legacy)");

    // Create output writer
    let writer: Box<dyn Write> = if let Some(out_path) = output_path {
        let file = std::fs::File::create(out_path).map_err(|e| {
            KmerError::FileWriteError(format!("Failed to create output file: {}", e))
        })?;
        Box::new(BufWriter::new(file))
    } else {
        Box::new(BufWriter::new(std::io::stdout()))
    };

    let mut writer = writer;

    // Write header comment
    writeln!(writer, "# rustkmer database dump")?;
    writeln!(writer, "# k: {}", kmer_length)?;
    writeln!(writer, "# total_kmers: {}", kmers.len())?;
    writeln!(writer, "# format: bincode (legacy)")?;
    writeln!(writer, "#")?;

    // Dump k-mers
    let kmer_count = kmers.len();
    for (kmer, count) in kmers {
        let sequence = decode_kmer_to_sequence(kmer, kmer_length);
        writeln!(writer, "{}\t{}", sequence, count).map_err(|e| {
            KmerError::FileWriteError(format!("Failed to write k-mer entry: {}", e))
        })?;
    }

    eprintln!("Successfully dumped {} k-mers", kmer_count);
    Ok(())
}

/// Decode a k-mer from encoded format back to DNA sequence
fn decode_kmer_to_sequence(kmer: u64, k: usize) -> String {
    let mut sequence = String::with_capacity(k);
    let mut encoded = kmer;

    for _ in 0..k {
        let base = encoded & 0b11;
        let char = match base {
            0 => 'A',
            1 => 'C',
            2 => 'G',
            3 => 'T',
            _ => 'N',
        };
        sequence.push(char);
        encoded >>= 2;
    }

    sequence.chars().rev().collect()
}

/// Decode a u128 k-mer from encoded format back to DNA sequence
fn decode_kmer_to_sequence_u128(kmer: u128, k: usize) -> String {
    let mut sequence = String::with_capacity(k);
    let mut encoded = kmer;

    for _ in 0..k {
        let base = encoded & 0b11;
        let char = match base {
            0 => 'A',
            1 => 'C',
            2 => 'G',
            3 => 'T',
            _ => 'N',
        };
        sequence.push(char);
        encoded >>= 2;
    }

    sequence.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_legacy_bincode_tuple_exact_layout_and_trailing_bytes() {
        // bincode 1.x fixint little-endian: u64 k=5, u64 len=2, two (u64,u32) pairs.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&5u64.to_le_bytes());
        bytes.extend_from_slice(&2u64.to_le_bytes());
        bytes.extend_from_slice(&0x1234u64.to_le_bytes());
        bytes.extend_from_slice(&7u32.to_le_bytes());
        bytes.extend_from_slice(&0xABCDu64.to_le_bytes());
        bytes.extend_from_slice(&42u32.to_le_bytes());
        bytes.extend_from_slice(b"trailing bytes allowed by bincode default config");

        let (k, items) = read_legacy_bincode_tuple(&mut &bytes[..]).unwrap();
        assert_eq!(k, 5);
        assert_eq!(items, vec![(0x1234, 7), (0xABCD, 42)]);
    }

    #[test]
    fn test_legacy_bincode_tuple_rejects_truncated_and_huge_len() {
        // Truncated mid-record must fail.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&5u64.to_le_bytes());
        bytes.extend_from_slice(&2u64.to_le_bytes());
        bytes.extend_from_slice(&0x1234u64.to_le_bytes());
        assert!(read_legacy_bincode_tuple(&mut &bytes[..]).is_err());

        // Corrupt exabyte-scale Vec length on a tiny file must fail fast (EOF),
        // never attempt a giant allocation.
        let mut evil = Vec::new();
        evil.extend_from_slice(&5u64.to_le_bytes());
        evil.extend_from_slice(&u64::MAX.to_le_bytes());
        evil.extend_from_slice(&[0u8; 64]);
        assert!(read_legacy_bincode_tuple(&mut &evil[..]).is_err());
    }

    #[test]
    fn test_decode_kmer_to_sequence() {
        // Test basic k-mer decoding
        let encoded = 0b00_01_10_11; // ACGT in reverse order (LSB first)
        let sequence = decode_kmer_to_sequence(encoded, 4);
        assert_eq!(sequence, "ACGT"); // Decoded: LSB first (T,G,C,A) then reversed
    }

    #[test]
    fn test_database_format_detection() {
        // TODO: database format detection requires fixture .rkdb files;
        // the function exists but is not exercised here. Tracked separately
        // (the round-trip + legacy-readback tests in tests/ cover the format).
        let _ = "database format detection requires fixture files";
    }
}
