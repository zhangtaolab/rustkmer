//! `convert` subcommand (Phase 20a): RKDB v2/v3/text conversion, canonical v3 fixed-point
//! re-serialization, and pure-Rust gzip archive compression / verified decompression.

use std::path::Path;

use crate::database::format::KmerEntry;
use crate::database::format_v3::{
    decompress_gzip_archive_to_file, read_v3_header_and_meta, sha256_and_size_of_files,
    write_gzip_archive_from_file, write_v3_sorted_to_file, write_v3_sorted_to_file_with_policy,
    V3FileReader, V3Metadata, CODEC_GZIP,
};
use crate::database::jf_format::write_jf_file;
use crate::database::kff_format::write_kff_file;
use crate::database::pairs_io::{
    read_db_pairs_u64, read_db_pairs_u64_with_format, read_db_summary_info,
    read_db_summary_info_with_format,
};
use crate::database::text_reader::{resolve_db_kind, DatabaseFileKind, DbFormatArg};
use crate::error::{ProcessingError, ProcessingResult};
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy};

#[derive(clap::Args, Debug)]
pub struct ConvertArgs {
    /// Input RKDB database (v2 or v3) or strict text table
    #[arg(short = 'i', long = "input", value_name = "FILE")]
    pub input: std::path::PathBuf,

    /// Output path
    #[arg(short = 'o', long = "output", value_name = "FILE")]
    pub output: std::path::PathBuf,

    /// Target RKDB format version (2 or 3; default 3 unless --compress is set, which implies v3 archive)
    #[arg(long = "format-version", value_parser = clap::value_parser!(u16).range(2..=3))]
    pub format_version: Option<u16>,

    /// Compress an uncompressed v3 database into a gzip v3 archive (implies v3; cannot combine with --format-version 2)
    #[arg(long = "compress", conflicts_with = "decompress")]
    pub compress: bool,

    /// Decompress a gzip v3 archive back to byte-identical uncompressed v3 RKDB
    #[arg(long = "decompress", conflicts_with = "compress")]
    pub decompress: bool,

    /// Write directly queryable per-block compressed RKDB v3 (codec=zlib-blocks; implies v3, supports point query without full decompression)
    #[arg(long = "compress-blocks", conflicts_with = "compress")]
    pub compress_blocks: bool,

    /// Refuse to overwrite an existing output path (exit code 3)
    #[arg(long = "no-clobber")]
    pub no_clobber: bool,

    /// Input database container format (auto sniffs .rkdb v2/v3, .jf, .kmc, .kff by magic/header)
    #[arg(long = "db-format", value_enum, default_value = "auto")]
    pub db_format: DbFormatArg,

    /// Output container format: auto (by .jf/.kff extension or rkdb default), rkdb, jf, or kff. Jellyfish output writes binary/sorted .jf readable by `jellyfish dump/histo/query`; KFF output writes KFF v1 raw sections readable by KMC `kmc_tools`. KMC `.kmc` pair output is not supported (export rkdb/text and convert with kmc_tools).
    #[arg(long = "output-format", default_value = "auto", value_parser = ["auto", "rkdb", "jf", "kff"])]
    pub output_format: String,
}

fn write_v2_sorted(
    path: &Path,
    k: u8,
    canonical: bool,
    pairs: &[(u128, u64)],
    policy: OverwritePolicy,
) -> ProcessingResult<()> {
    let mut counts_u32: Vec<(u128, u32)> = Vec::with_capacity(pairs.len());
    for &(k_val, c) in pairs {
        let cu = u32::try_from(c).map_err(|_| {
            ProcessingError::overflow(
                "k-mer count exceeds u32::MAX for RKDB v2 output; use --format-version 3",
            )
        })?;
        if cu > 0 {
            counts_u32.push((k_val, cu));
        }
    }
    let mut header =
        crate::database::format::DatabaseHeader::new(k, counts_u32.len() as u64, canonical);
    header.sorted = true;
    let mut atomic = AtomicFileWriter::with_capacity(path, policy, 4 * 1024 * 1024)?;
    header.write_to(&mut atomic)?;
    for (k_val, cu) in counts_u32 {
        KmerEntry::new(k_val, cu).write_to(&mut atomic)?;
    }
    atomic.commit()?;
    Ok(())
}

pub fn execute_convert(args: &ConvertArgs) -> ProcessingResult<()> {
    if !args.input.exists() && !crate::database::kmc_format::kmc_files_exist(&args.input) {
        return Err(ProcessingError::invalid_input(format!(
            "Input database does not exist: {}",
            args.input.display()
        )));
    }
    let kind = resolve_db_kind(&args.input, args.db_format)?;
    let policy = if args.no_clobber {
        OverwritePolicy::NoClobber
    } else {
        OverwritePolicy::AllowOverwrite
    };
    let out_jf = match args.output_format.as_str() {
        "jf" => true,
        "rkdb" | "kff" => false,
        _ => args
            .output
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jf")),
    };
    let out_kff = match args.output_format.as_str() {
        "kff" => true,
        "rkdb" | "jf" => false,
        _ => args
            .output
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("kff")),
    };

    if args.compress_blocks && args.decompress {
        return Err(ProcessingError::usage(
            "--compress-blocks cannot be combined with --decompress".to_string(),
        ));
    }
    if args.compress_blocks && args.format_version == Some(2) {
        return Err(ProcessingError::usage(
            "--compress-blocks writes RKDB v3 block-compressed output; cannot combine with --format-version 2"
                .to_string(),
        ));
    }

    if out_jf {
        if args.compress || args.decompress || args.format_version.is_some() || args.compress_blocks
        {
            return Err(ProcessingError::usage(
                "Jellyfish .jf output cannot be combined with --compress, --decompress, --compress-blocks, or --format-version",
            ));
        }
        let info = read_db_summary_info_with_format(&args.input, args.db_format)?;
        let pairs = read_db_pairs_u64_with_format(&args.input, args.db_format)?;
        write_jf_file(
            &args.output,
            u16::from(info.kmer_size),
            info.canonical,
            &pairs,
            policy,
        )?;
        return Ok(());
    }

    if out_kff {
        if args.compress || args.decompress || args.format_version.is_some() || args.compress_blocks
        {
            return Err(ProcessingError::usage(
                "KFF .kff output cannot be combined with --compress, --decompress, --compress-blocks, or --format-version",
            ));
        }
        let info = read_db_summary_info_with_format(&args.input, args.db_format)?;
        let pairs = read_db_pairs_u64_with_format(&args.input, args.db_format)?;
        write_kff_file(
            &args.output,
            u16::from(info.kmer_size),
            info.canonical,
            &pairs,
            policy,
        )?;
        return Ok(());
    }

    if args.decompress {
        if args.format_version == Some(2) {
            return Err(ProcessingError::usage(
                "--decompress restores uncompressed RKDB v3; cannot combine with --format-version 2",
            ));
        }
        if kind != DatabaseFileKind::BinaryV3 {
            return Err(ProcessingError::invalid_input(
                "--decompress input is not a compressed RKDB v3 archive (magic is not RKDB v3)",
            ));
        }
        let (hdr, _) = read_v3_header_and_meta(&args.input)?;
        if hdr.codec != CODEC_GZIP {
            return Err(ProcessingError::invalid_input(
                "--decompress input is an uncompressed v3 file (codec=none), not a gzip archive (codec=gzip)",
            ));
        }
        decompress_gzip_archive_to_file(&args.input, &args.output, args.no_clobber)?;
        return Ok(());
    }

    if args.compress {
        if args.format_version == Some(2) {
            return Err(ProcessingError::usage(
                "--compress creates an RKDB v3 gzip archive; cannot combine with --format-version 2",
            ));
        }
        if kind == DatabaseFileKind::BinaryV3 {
            let (hdr, _) = read_v3_header_and_meta(&args.input)?;
            if hdr.codec == CODEC_GZIP {
                return Err(ProcessingError::invalid_input(
                    "Input is already a compressed v3 archive (codec=gzip); cannot --compress again",
                ));
            }
            write_gzip_archive_from_file(&args.input, &args.output, args.no_clobber)?;
            return Ok(());
        }
        // v2 or text input: convert to uncompressed v3 in a temporary directory, then stream-compress.
        let tmp_dir = tempfile::Builder::new()
            .prefix(".rustkmer-convert-")
            .tempdir()
            .map_err(|e| {
                ProcessingError::with_context("Failed to create temporary directory", e)
            })?;
        let tmp_v3 = tmp_dir.path().join("canonical_v3.rkdb");
        let info = read_db_summary_info(&args.input)?;
        let mut pairs = read_db_pairs_u64(&args.input)?;
        pairs.sort_unstable_by_key(|p| p.0);
        let mut meta = V3Metadata::new(u16::from(info.kmer_size), info.canonical)?;
        meta.producer = "convert".to_string();
        meta.input_digests = if kind == DatabaseFileKind::Kmc {
            Vec::new()
        } else {
            sha256_and_size_of_files(std::slice::from_ref(&args.input))?
        };
        write_v3_sorted_to_file(
            &tmp_v3,
            u16::from(info.kmer_size),
            info.canonical,
            meta,
            pairs,
        )?;
        write_gzip_archive_from_file(&tmp_v3, &args.output, args.no_clobber)?;
        return Ok(());
    }

    let target_v = args.format_version.unwrap_or(3);

    // Materialize uncompressed v3 input location (decompressing to temp if input is a gzip archive).
    let mut tmp_holder: Option<tempfile::TempDir> = None;
    let effective_input = if kind == DatabaseFileKind::BinaryV3 {
        let (hdr, _) = read_v3_header_and_meta(&args.input)?;
        if hdr.codec == CODEC_GZIP {
            let dir = tempfile::Builder::new()
                .prefix(".rustkmer-convert-")
                .tempdir()
                .map_err(|e| {
                    ProcessingError::with_context("Failed to create temporary directory", e)
                })?;
            let inner_path = dir.path().join("inner_v3.rkdb");
            decompress_gzip_archive_to_file(&args.input, &inner_path, false)?;
            let ret = inner_path;
            tmp_holder = Some(dir);
            ret
        } else {
            args.input.clone()
        }
    } else {
        args.input.clone()
    };
    let _keep_temp_alive = &tmp_holder;

    if args.compress_blocks {
        if kind == DatabaseFileKind::BinaryV3 {
            // `effective_input` is uncompressed plain v3 here (gzip archives already decompressed to temp).
            // Transcode streaming preserving source provenance via V3FileReader metadata.
            crate::database::format_v3::transcode_v3_to_zlib_blocks_file(
                &effective_input,
                &args.output,
                policy,
            )?;
        } else {
            let info = read_db_summary_info(&effective_input)?;
            let mut pairs = read_db_pairs_u64(&effective_input)?;
            pairs.sort_unstable_by_key(|p| p.0);
            pairs.dedup_by_key(|p| p.0);
            let mut meta = V3Metadata::new(u16::from(info.kmer_size), info.canonical)?;
            meta.producer = "convert".to_string();
            meta.input_digests = if kind == DatabaseFileKind::Kmc {
                Vec::new()
            } else {
                crate::database::format_v3::sha256_and_size_of_files(std::slice::from_ref(
                    &args.input,
                ))?
            };
            crate::database::format_v3::write_v3_zlib_blocks_to_file_with_policy(
                &args.output,
                u16::from(info.kmer_size),
                info.canonical,
                meta,
                pairs,
                policy,
            )?;
        }
        return Ok(());
    }

    if target_v == 3 {
        if kind == DatabaseFileKind::BinaryV3 {
            // Uncompressed v3 -> v3 fixed point: preserve source metadata byte-for-byte.
            let reader = V3FileReader::open(&effective_input)?;
            let h = reader.header().clone();
            let meta = reader.metadata().clone();
            let pairs = reader.collect_sorted_pairs()?;
            write_v3_sorted_to_file_with_policy(
                &args.output,
                h.kmer_size,
                h.is_canonical(),
                meta,
                pairs,
                policy,
            )?;
        } else {
            let info = read_db_summary_info(&effective_input)?;
            let mut pairs = read_db_pairs_u64(&effective_input)?;
            pairs.sort_unstable_by_key(|p| p.0);
            pairs.dedup_by_key(|p| p.0);
            let mut meta = V3Metadata::new(u16::from(info.kmer_size), info.canonical)?;
            meta.producer = "convert".to_string();
            meta.input_digests = if kind == DatabaseFileKind::Kmc {
                Vec::new()
            } else {
                sha256_and_size_of_files(std::slice::from_ref(&args.input))?
            };
            write_v3_sorted_to_file_with_policy(
                &args.output,
                u16::from(info.kmer_size),
                info.canonical,
                meta,
                pairs,
                policy,
            )?;
        }
    } else {
        let info = read_db_summary_info(&effective_input)?;
        let mut pairs = read_db_pairs_u64(&effective_input)?;
        pairs.sort_unstable_by_key(|p| p.0);
        pairs.dedup_by_key(|p| p.0);
        write_v2_sorted(&args.output, info.kmer_size, info.canonical, &pairs, policy)?;
    }

    Ok(())
}
