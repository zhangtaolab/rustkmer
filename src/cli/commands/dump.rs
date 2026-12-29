//! Dump command implementation
//!
//! Implements database inspection and conversion functionality for RKDB binary
//! files and strictly validated text count tables. Non-RKDB, non-text or
//! truncated inputs fail with `INPUT_INVALID` (exit code 4) before emitting any
//! output rows or claiming success.

use std::io::{BufWriter, Write};
use std::path::Path;

use crate::cli::args::Args;
use crate::database::format::{DatabaseHeader, KmerEntry};
use crate::database::{DatabaseFileKind, TextDbReader};
use crate::error::{KmerError, ProcessingError, ProcessingResult};

/// Execute the dump command
pub fn execute_dump(args: &Args) -> ProcessingResult<()> {
    match &args.command {
        crate::cli::args::Commands::Dump {
            database,
            output,
            db_format,
            format,
        } => dump_database(database, output.as_deref(), *db_format, format),
        _ => Err(KmerError::ProcessingError("Invalid command for execute_dump".to_string()).into()),
    }
}

/// Dump database contents to text or FASTA format.
fn dump_database(
    database_path: &str,
    output_path: Option<&str>,
    db_format: crate::database::DbFormatArg,
    out_format: &str,
) -> ProcessingResult<()> {
    let path = Path::new(database_path);

    if !path.exists() && !crate::database::kmc_format::kmc_files_exist(path) {
        return Err(KmerError::FileNotFound(database_path.to_string()).into());
    }

    let format = crate::database::resolve_db_kind(path, db_format)?;

    if out_format == "fasta" {
        if format == DatabaseFileKind::LargeK {
            return dump_largek_database(path, output_path, true);
        }
        return dump_fasta_database(path, output_path, db_format);
    }

    eprintln!("Detected database format: {:?}", format);
    eprintln!("Dumping database: {}", database_path);

    match format {
        DatabaseFileKind::Binary => dump_rkdb_database(path, output_path)?,
        DatabaseFileKind::BinaryV3 => dump_v3_database(path, output_path)?,
        DatabaseFileKind::Text => dump_text_database(path, output_path)?,
        DatabaseFileKind::Jellyfish | DatabaseFileKind::Kmc | DatabaseFileKind::Kff => {
            dump_external_database(path, output_path, format, db_format)?
        }
        DatabaseFileKind::LargeK => dump_largek_database(path, output_path, false)?,
    }

    if let Some(output) = output_path {
        eprintln!("Database dumped to: {}", output);
    } else {
        eprintln!("Database dumped to stdout");
    }

    Ok(())
}

/// Dump RKDB format database
fn dump_rkdb_database(path: &Path, output_path: Option<&str>) -> ProcessingResult<()> {
    use std::fs::File;
    use std::io::BufReader;

    let file = File::open(path).map_err(KmerError::Io)?;
    let mut reader = BufReader::new(file);

    // Read RKDB header
    let header = DatabaseHeader::read_from(&mut reader).map_err(|e| {
        ProcessingError::invalid_input(format!("Failed to read database header: {}", e))
    })?;

    // Validate header and record body size BEFORE touching stdout or output file.
    header
        .validate()
        .map_err(|e| ProcessingError::invalid_input(format!("Invalid database header: {}", e)))?;
    let file_len = std::fs::metadata(path).map_err(KmerError::Io)?.len();
    let rec_size = crate::database::format::record_size(header.version, header.kmer_size);
    let record_bytes = header
        .total_kmers
        .checked_mul(rec_size)
        .ok_or_else(|| ProcessingError::invalid_input("total_kmers record byte count overflow"))?;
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

    eprintln!("Database info:");
    eprintln!("  K-mer size: {}", header.kmer_size);
    eprintln!("  Total k-mers: {}", header.total_kmers);
    eprintln!("  Sorted: {}", header.sorted);
    eprintln!("  Canonical: {}", header.canonical);
    eprintln!("  Format version: {}", header.version);

    // Create output writer
    let mut writer: Box<dyn Write> = if let Some(out_path) = output_path {
        let file = std::fs::File::create(out_path).map_err(|e| {
            KmerError::FileWriteError(format!("Failed to create output file: {}", e))
        })?;
        Box::new(BufWriter::new(file))
    } else {
        Box::new(BufWriter::new(std::io::stdout()))
    };

    // Write header comment
    writeln!(writer, "# rustkmer database dump")?;
    writeln!(writer, "# k: {}", header.kmer_size)?;
    writeln!(writer, "# total_kmers: {}", header.total_kmers)?;
    writeln!(writer, "# sorted: {}", header.sorted)?;
    writeln!(writer, "# canonical: {}", header.canonical)?;
    writeln!(writer, "# format: RKDB")?;
    writeln!(writer, "#")?;

    // v2 records are always u128 (16B LE) + u32 (4B LE) = 20 bytes for every k.
    for i in 0..header.total_kmers {
        let entry = KmerEntry::read_from(&mut reader).map_err(|e| {
            ProcessingError::invalid_input(format!(
                "Failed to read k-mer record {} of {}: {}",
                i, header.total_kmers, e
            ))
        })?;
        let sequence = decode_kmer_to_sequence_u128(entry.kmer, header.kmer_size as usize);
        writeln!(writer, "{}\t{}", sequence, entry.count)
            .map_err(|e| ProcessingError::with_context("Failed to write k-mer entry", e))?;

        if (i + 1).is_multiple_of(100_000) {
            eprintln!("Processed {} k-mers...", i + 1);
        }
    }

    writer
        .flush()
        .map_err(|e| ProcessingError::with_context("Failed to flush dump output", e))?;
    eprintln!("Successfully dumped {} k-mers", header.total_kmers);
    Ok(())
}

/// Dump a validated text database to dump text format.
fn dump_text_database(path: &Path, output_path: Option<&str>) -> ProcessingResult<()> {
    let reader = TextDbReader::from_file(path)?;
    let header = reader.get_info();

    eprintln!("Database info:");
    eprintln!("  K-mer size: {}", header.kmer_size);
    eprintln!("  Total k-mers: {}", header.total_kmers);
    eprintln!("  Sorted: {}", header.sorted);
    eprintln!("  Canonical: {}", header.canonical);
    eprintln!("  Format: text");

    let mut writer: Box<dyn Write> = if let Some(out_path) = output_path {
        let file = std::fs::File::create(out_path).map_err(|e| {
            KmerError::FileWriteError(format!("Failed to create output file: {}", e))
        })?;
        Box::new(BufWriter::new(file))
    } else {
        Box::new(BufWriter::new(std::io::stdout()))
    };

    writeln!(writer, "# rustkmer database dump")?;
    writeln!(writer, "# k: {}", header.kmer_size)?;
    writeln!(writer, "# total_kmers: {}", header.total_kmers)?;
    writeln!(writer, "# sorted: {}", header.sorted)?;
    writeln!(writer, "# canonical: {}", header.canonical)?;
    writeln!(writer, "# format: text")?;
    writeln!(writer, "#")?;

    for entry in reader.entries() {
        let sequence = decode_kmer_to_sequence_u128(entry.kmer, header.kmer_size as usize);
        writeln!(writer, "{}\t{}", sequence, entry.count)
            .map_err(|e| ProcessingError::with_context("Failed to write k-mer entry", e))?;
    }

    writer
        .flush()
        .map_err(|e| ProcessingError::with_context("Failed to flush dump output", e))?;
    eprintln!("Successfully dumped {} k-mers", header.total_kmers);
    Ok(())
}

/// Dump an external `.jf` or `.kmc` database after reading all records up front (no partial output on error).
fn dump_external_database(
    path: &Path,
    output_path: Option<&str>,
    format: DatabaseFileKind,
    db_format: crate::database::DbFormatArg,
) -> ProcessingResult<()> {
    let info = crate::database::pairs_io::read_db_summary_info_with_format(path, db_format)?;
    let pairs = crate::database::pairs_io::read_db_pairs_u64_with_format(path, db_format)?;
    let format_name = match format {
        DatabaseFileKind::Jellyfish => "JF",
        DatabaseFileKind::Kff => "KFF",
        _ => "KMC",
    };

    eprintln!("Database info:");
    eprintln!("  K-mer size: {}", info.kmer_size);
    eprintln!("  Total k-mers: {}", pairs.len());
    eprintln!("  Sorted: true (canonical key order in output)");
    eprintln!("  Canonical: {}", info.canonical);
    eprintln!("  Format: {}", format_name);

    let mut writer: Box<dyn Write> = if let Some(out_path) = output_path {
        let file = std::fs::File::create(out_path).map_err(|e| {
            KmerError::FileWriteError(format!("Failed to create output file: {}", e))
        })?;
        Box::new(BufWriter::new(file))
    } else {
        Box::new(BufWriter::new(std::io::stdout()))
    };

    writeln!(writer, "# rustkmer database dump")?;
    writeln!(writer, "# k: {}", info.kmer_size)?;
    writeln!(writer, "# total_kmers: {}", pairs.len())?;
    writeln!(writer, "# sorted: true")?;
    writeln!(writer, "# canonical: {}", info.canonical)?;
    writeln!(writer, "# format: {}", format_name)?;
    writeln!(writer, "#")?;

    let k = usize::from(info.kmer_size);
    for &(key, count) in &pairs {
        let sequence = crate::kmer::encoding::decode_kmer_u128(key, k);
        writeln!(writer, "{}\t{}", sequence, count)
            .map_err(|e| ProcessingError::with_context("Failed to write k-mer entry", e))?;
    }
    writer
        .flush()
        .map_err(|e| ProcessingError::with_context("Failed to flush dump output", e))?;
    eprintln!("Successfully dumped {} k-mers", pairs.len());
    Ok(())
}

/// Export k-mers as Jellyfish-compatible FASTA records (`>count` followed by the k-mer sequence).
///
/// Sequence-level export for alignment/inspection: re-ingesting this FASTA as reads does not
/// reconstruct original k-mer multiplicities. For lossless count round-trips use `convert`.
fn dump_fasta_database(
    path: &Path,
    output_path: Option<&str>,
    db_format: crate::database::DbFormatArg,
) -> ProcessingResult<()> {
    // Validate and read all records up front so invalid/truncated inputs never emit partial FASTA.
    let info = crate::database::pairs_io::read_db_summary_info_with_format(path, db_format)?;
    let pairs = crate::database::pairs_io::read_db_pairs_u64_with_format(path, db_format)?;
    let k = usize::from(info.kmer_size);

    let write_body = |writer: &mut dyn Write| -> ProcessingResult<()> {
        let mut buf = Vec::with_capacity(256 * 1024);
        for &(key, count) in &pairs {
            let seq = crate::kmer::encoding::decode_kmer_u128(key, k);
            buf.extend_from_slice(format!(">{}\n{}\n", count, seq).as_bytes());
            if buf.len() >= 256 * 1024 {
                writer
                    .write_all(&buf)
                    .map_err(|e| ProcessingError::with_context("Failed to write FASTA dump", e))?;
                buf.clear();
            }
        }
        if !buf.is_empty() {
            writer
                .write_all(&buf)
                .map_err(|e| ProcessingError::with_context("Failed to write FASTA dump", e))?;
        }
        Ok(())
    };

    if let Some(out) = output_path {
        let mut atomic = crate::io::atomic::AtomicFileWriter::with_capacity(
            Path::new(out),
            crate::io::atomic::OverwritePolicy::AllowOverwrite,
            4 * 1024 * 1024,
        )?;
        write_body(&mut atomic)?;
        atomic.commit()?;
    } else {
        let stdout = std::io::stdout();
        let mut lock = BufWriter::new(stdout.lock());
        write_body(&mut lock)?;
        lock.flush()
            .map_err(|e| ProcessingError::with_context("Failed to flush FASTA stdout", e))?;
    }

    eprintln!(
        "Successfully dumped {} k-mers as FASTA (count in header; sequence-level export)",
        pairs.len()
    );
    Ok(())
}

/// Stream a large-k (`k > 64`) database in sorted order to `seq<TAB>count` or FASTA text.
fn dump_largek_database(
    path: &Path,
    output_path: Option<&str>,
    fasta: bool,
) -> ProcessingResult<()> {
    // Open and structurally validate header/size before creating any output file.
    let reader = crate::largek::LargeKReader::open(path)?;
    let k = reader.k();
    let total = reader.record_count();
    let canonical = reader.canonical();

    let mut writer: Box<dyn Write> = if let Some(out_path) = output_path {
        let file = std::fs::File::create(out_path).map_err(KmerError::Io)?;
        Box::new(BufWriter::new(file))
    } else {
        Box::new(BufWriter::new(std::io::stdout()))
    };

    if !fasta {
        writeln!(writer, "# rustkmer database dump")?;
        writeln!(writer, "# k: {}", k)?;
        writeln!(writer, "# total_kmers: {}", total)?;
        writeln!(writer, "# sorted: true")?;
        writeln!(writer, "# canonical: {}", canonical)?;
        writeln!(writer, "# format: RKDBK1")?;
        writeln!(writer, "#")?;
    }

    let mut out_buf: Vec<u8> = Vec::with_capacity(256 * 1024);
    let write_res = reader.for_each(|key, count| {
        let seq = key.to_dna_string(k);
        if fasta {
            out_buf.extend_from_slice(format!(">{}\n{}\n", count, seq).as_bytes());
        } else {
            out_buf.extend_from_slice(seq.as_bytes());
            out_buf.push(b'\t');
            out_buf.extend_from_slice(count.to_string().as_bytes());
            out_buf.push(b'\n');
        }
        if out_buf.len() >= 256 * 1024 {
            writer.write_all(&out_buf).map_err(|e| {
                ProcessingError::with_context("Failed to write large-k dump rows", e)
            })?;
            out_buf.clear();
        }
        Ok(())
    });
    write_res?;
    if !out_buf.is_empty() {
        writer
            .write_all(&out_buf)
            .map_err(|e| ProcessingError::with_context("Failed to write large-k dump rows", e))?;
    }
    writer
        .flush()
        .map_err(|e| ProcessingError::with_context("Failed to flush large-k dump output", e))?;
    eprintln!("Successfully dumped {} k-mers", total);
    Ok(())
}

/// Dump a v3 database after full structural validation so corrupt inputs never emit partial rows.
fn dump_v3_database(path: &Path, output_path: Option<&str>) -> ProcessingResult<()> {
    let reader = crate::database::format_v3::V3FileReader::open(path)?;
    let info = reader.header();
    let k = info.kmer_size as usize;
    let total = info.total_distinct;
    let canonical = info.is_canonical();

    eprintln!("Database info:");
    eprintln!("  K-mer size: {}", k);
    eprintln!("  Total k-mers: {}", total);
    eprintln!("  Sorted: true");
    eprintln!("  Canonical: {}", canonical);
    eprintln!("  Format version: 3");

    let mut writer: Box<dyn Write> = if let Some(out_path) = output_path {
        let file = std::fs::File::create(out_path).map_err(|e| {
            KmerError::FileWriteError(format!("Failed to create output file: {}", e))
        })?;
        Box::new(BufWriter::new(file))
    } else {
        Box::new(BufWriter::new(std::io::stdout()))
    };

    writeln!(writer, "# rustkmer database dump")?;
    writeln!(writer, "# k: {}", k)?;
    writeln!(writer, "# total_kmers: {}", total)?;
    writeln!(writer, "# sorted: true")?;
    writeln!(writer, "# canonical: {}", canonical)?;
    writeln!(writer, "# format: RKDB")?;
    writeln!(writer, "#")?;

    reader.for_each_entry(|key, count| {
        let sequence = decode_kmer_to_sequence_u128(key, k);
        writeln!(writer, "{}\t{}", sequence, count)?;
        Ok(())
    })?;

    writer
        .flush()
        .map_err(|e| ProcessingError::with_context("Failed to flush dump output", e))?;
    eprintln!("Successfully dumped {} k-mers", total);
    Ok(())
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
    fn test_decode_kmer_u128_round_trip() {
        for seq in ["ACGT", "AAAA", "TTTT", "ACGTTGCAACGT"] {
            let encoded = crate::kmer::encoding::encode_kmer_bytes_u128(seq.as_bytes()).unwrap();
            assert_eq!(decode_kmer_to_sequence_u128(encoded, seq.len()), seq);
        }
    }

    #[test]
    fn test_text_dump_reads_strict_tsv_and_rejects_corrupt() {
        let dir = std::env::temp_dir().join(format!("rk_dump_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.txt");
        std::fs::write(
            &good,
            b"# rustkmer-text v1 k=4 canonical=0 total=2\nACGT\t5\nTTTA\t0\n",
        )
        .unwrap();
        let out = dir.join("dumped.txt");
        dump_database(
            good.to_str().unwrap(),
            Some(out.to_str().unwrap()),
            crate::database::DbFormatArg::Auto,
            "text",
        )
        .unwrap();
        let dumped = std::fs::read_to_string(&out).unwrap();
        assert!(dumped.contains("ACGT\t5\n"), "dump output: {}", dumped);
        assert!(dumped.contains("TTTA\t0\n"), "dump output: {}", dumped);

        let bad = dir.join("bad.txt");
        std::fs::write(
            &bad,
            b"# rustkmer-text v1 k=4 canonical=0 total=2\nACGT\t5\n",
        )
        .unwrap();
        let bad_out = dir.join("bad_out.txt");
        assert!(dump_database(
            bad.to_str().unwrap(),
            Some(bad_out.to_str().unwrap()),
            crate::database::DbFormatArg::Auto,
            "text",
        )
        .is_err());
        assert!(
            !bad_out.exists(),
            "corrupt input must not create output file"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
