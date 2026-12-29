//! `info` subcommand (Phase 20a): human-readable and JSON metadata + provenance for RKDB v2/v3
//! (including gzip v3 archive outer headers).

use std::io::Write as _;

use serde_json::Value;

use crate::database::format_v3::{
    read_v3_header_and_meta, V3FileReader, V3Metadata, CODEC_GZIP, CODEC_NONE, CODEC_ZLIB_BLOCKS,
};
use crate::database::pairs_io::read_db_summary_info;
use crate::database::text_reader::{resolve_db_kind, DatabaseFileKind, DbFormatArg};
use crate::error::{ProcessingError, ProcessingResult};

#[derive(clap::Args, Debug)]
pub struct InfoArgs {
    /// RKDB database file (v2 or v3; v3 gzip archives show outer header and archive provenance)
    pub database: std::path::PathBuf,

    /// Output format (text or json)
    #[arg(long = "format", default_value = "text", value_parser = ["text", "json"])]
    pub format: String,

    /// Shorthand for --format json
    #[arg(long = "json")]
    pub json: bool,

    /// Database container format (auto sniffs .rkdb v2/v3, .jf, .kmc, .kff by magic/header)
    #[arg(long = "db-format", value_enum, default_value = "auto")]
    pub db_format: DbFormatArg,
}

fn sha_hex(d: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(64);
    for b in d {
        let _ = write!(s, "{:02x}", b);
    }
    s
}

fn provenance_json(m: &V3Metadata) -> Value {
    let sha_list: Vec<String> = m.input_digests.iter().map(|d| sha_hex(&d.sha256)).collect();
    let digest_objs: Vec<Value> = m
        .input_digests
        .iter()
        .map(|d| serde_json::json!({"size": d.size, "sha256": sha_hex(&d.sha256)}))
        .collect();
    serde_json::json!({
        "rustkmer_version": m.rustkmer_version,
        "git_commit": m.git_commit,
        "strand": m.strand,
        "compress": m.compress_param,
        "min_count": m.min_count,
        "max_count": m.max_count,
        "input_sha256": sha_list,
        "input_digests": digest_objs,
    })
}

pub fn execute_info(args: &InfoArgs) -> ProcessingResult<()> {
    if !args.database.exists() && !crate::database::kmc_format::kmc_files_exist(&args.database) {
        return Err(ProcessingError::invalid_input(format!(
            "Database file does not exist: {}",
            args.database.display()
        )));
    }
    let kind = resolve_db_kind(&args.database, args.db_format)?;

    let mut root = serde_json::Map::new();
    let mut v3_meta_for_text: Option<V3Metadata> = None;
    let mut extra_text: Vec<(String, String)> = Vec::new();

    match kind {
        DatabaseFileKind::BinaryV3 => {
            let (h, m) = read_v3_header_and_meta(&args.database)?;
            let codec_str = match h.codec {
                CODEC_NONE => "none",
                CODEC_GZIP => "gzip",
                CODEC_ZLIB_BLOCKS => "zlib-blocks",
                _ => "unknown",
            };
            root.insert("format_version".into(), serde_json::json!(3));
            root.insert("version".into(), serde_json::json!(3));
            root.insert("kmer_size".into(), serde_json::json!(h.kmer_size));
            root.insert("canonical".into(), serde_json::json!(h.is_canonical()));
            root.insert("sorted".into(), serde_json::json!(h.is_sorted()));
            root.insert("total_distinct".into(), serde_json::json!(h.total_distinct));
            root.insert("total_kmers".into(), serde_json::json!(h.total_distinct));
            root.insert(
                "total_observations".into(),
                serde_json::json!(h.total_observations),
            );
            root.insert("codec".into(), serde_json::json!(codec_str));
            root.insert("key_bytes".into(), serde_json::json!(h.key_bytes));
            root.insert(
                "default_block_keys".into(),
                serde_json::json!(h.default_block_keys),
            );
            root.insert("prefix_bits".into(), serde_json::json!(h.prefix_bits));
            root.insert("flags".into(), serde_json::json!(h.flags));
            root.insert("meta_offset".into(), serde_json::json!(h.meta_offset));
            root.insert("data_offset".into(), serde_json::json!(h.data_offset));
            root.insert("index_offset".into(), serde_json::json!(h.index_offset));
            root.insert("file_size".into(), serde_json::json!(h.file_size));

            if h.codec == CODEC_NONE || h.codec == CODEC_ZLIB_BLOCKS {
                let reader = V3FileReader::open(&args.database)?;
                let total_blocks: u64 = reader
                    .buckets()
                    .iter()
                    .map(|b| u64::from(b.block_count))
                    .sum();
                root.insert(
                    "bucket_count".into(),
                    serde_json::json!(reader.buckets().len()),
                );
                root.insert("total_blocks".into(), serde_json::json!(total_blocks));
                root.insert(
                    "split_tree_hash".into(),
                    serde_json::json!(m.split_tree_hash),
                );
                root.insert(
                    "bucket_skew_max_mean".into(),
                    serde_json::json!(m.bucket_skew_max_mean),
                );
                root.insert(
                    "empty_bucket_count".into(),
                    serde_json::json!(m.empty_bucket_count),
                );
                extra_text.push(("bucket_count".into(), reader.buckets().len().to_string()));
                extra_text.push(("total_blocks".into(), total_blocks.to_string()));
                extra_text.push((
                    "split_tree_hash".into(),
                    format!("{:#018x}", m.split_tree_hash),
                ));
                extra_text.push((
                    "bucket_skew_max_mean".into(),
                    format!("{:.6}", m.bucket_skew_max_mean),
                ));
            } else {
                root.insert("bucket_count".into(), Value::Null);
                root.insert("total_blocks".into(), Value::Null);
                root.insert(
                    "archive_uncompressed_size".into(),
                    serde_json::json!(m.archive_uncompressed_size),
                );
                root.insert(
                    "archive_uncompressed_sha256".into(),
                    serde_json::json!(m.archive_uncompressed_sha256.as_ref().map(sha_hex)),
                );
                if let Some(sz) = m.archive_uncompressed_size {
                    extra_text.push(("archive_uncompressed_size".into(), sz.to_string()));
                }
                if let Some(ref d) = m.archive_uncompressed_sha256 {
                    extra_text.push(("archive_uncompressed_sha256".into(), sha_hex(d)));
                }
            }
            root.insert("producer".into(), serde_json::json!(m.producer));
            root.insert("build_params".into(), m.build_params_value());
            root.insert("provenance".into(), provenance_json(&m));
            root.insert(
                "runtime_context".into(),
                serde_json::json!({"arch": std::env::consts::ARCH, "os": std::env::consts::OS}),
            );
            v3_meta_for_text = Some(m);
        }
        DatabaseFileKind::Binary => {
            let info = read_db_summary_info(&args.database)?;
            root.insert("format_version".into(), serde_json::json!(2));
            root.insert("version".into(), serde_json::json!(2));
            root.insert("kmer_size".into(), serde_json::json!(info.kmer_size));
            root.insert("canonical".into(), serde_json::json!(info.canonical));
            root.insert("sorted".into(), serde_json::json!(info.sorted));
            root.insert(
                "total_distinct".into(),
                serde_json::json!(info.total_distinct),
            );
            root.insert("total_kmers".into(), serde_json::json!(info.total_distinct));
            root.insert("codec".into(), serde_json::json!("none"));
            let mut f = std::fs::File::open(&args.database)?;
            let dh = crate::database::format::DatabaseHeader::read_from(&mut f)
                .map_err(|e| ProcessingError::invalid_input(format!("Invalid v2 header: {}", e)))?;
            root.insert("data_offset".into(), serde_json::json!(dh.data_offset));
            root.insert("index_offset".into(), serde_json::json!(dh.index_offset));
            root.insert("file_size".into(), serde_json::json!(dh.file_size));
        }
        DatabaseFileKind::Text => {
            let info = read_db_summary_info(&args.database)?;
            root.insert(
                "format_version".into(),
                serde_json::json!(info.format_version),
            );
            root.insert("version".into(), serde_json::json!(info.format_version));
            root.insert("kmer_size".into(), serde_json::json!(info.kmer_size));
            root.insert("canonical".into(), serde_json::json!(info.canonical));
            root.insert("sorted".into(), serde_json::json!(info.sorted));
            root.insert(
                "total_distinct".into(),
                serde_json::json!(info.total_distinct),
            );
            root.insert("total_kmers".into(), serde_json::json!(info.total_distinct));
            root.insert("codec".into(), serde_json::json!("none"));
        }
        DatabaseFileKind::Jellyfish => {
            let (jh, pairs) = crate::database::jf_format::read_jf_pairs(&args.database)?;
            let file_size = std::fs::metadata(&args.database)
                .map(|m| m.len())
                .unwrap_or(jh.file_size);
            root.insert("format_version".into(), serde_json::json!(0));
            root.insert("version".into(), serde_json::json!(0));
            root.insert("kmer_size".into(), serde_json::json!(jh.k));
            root.insert("canonical".into(), serde_json::json!(jh.canonical));
            root.insert("sorted".into(), serde_json::json!(false));
            root.insert("total_distinct".into(), serde_json::json!(pairs.len()));
            root.insert("total_kmers".into(), serde_json::json!(pairs.len()));
            root.insert("codec".into(), serde_json::json!("none"));
            root.insert("container_format".into(), serde_json::json!("jellyfish"));
            root.insert("jf_format".into(), serde_json::json!("binary/sorted"));
            root.insert("key_bytes".into(), serde_json::json!(jh.key_bytes));
            root.insert("counter_bytes".into(), serde_json::json!(jh.counter_bytes));
            root.insert("data_offset".into(), serde_json::json!(jh.data_offset));
            root.insert("file_size".into(), serde_json::json!(file_size));
            extra_text.push(("container_format".into(), "jellyfish".into()));
            extra_text.push(("jf_format".into(), "binary/sorted".into()));
            extra_text.push(("counter_bytes".into(), jh.counter_bytes.to_string()));
        }
        DatabaseFileKind::Kmc => {
            let (kh, pairs) = crate::database::kmc_format::read_kmc_pairs(&args.database)?;
            root.insert("format_version".into(), serde_json::json!(0));
            root.insert("version".into(), serde_json::json!(0));
            root.insert("kmer_size".into(), serde_json::json!(kh.k));
            root.insert("canonical".into(), serde_json::json!(kh.canonical));
            root.insert("sorted".into(), serde_json::json!(false));
            root.insert("total_distinct".into(), serde_json::json!(pairs.len()));
            root.insert("total_kmers".into(), serde_json::json!(pairs.len()));
            root.insert("codec".into(), serde_json::json!("none"));
            root.insert("container_format".into(), serde_json::json!("kmc"));
            root.insert("kmc_version".into(), serde_json::json!(kh.kmc_version));
            root.insert("counter_bytes".into(), serde_json::json!(kh.counter_size));
            root.insert(
                "lut_prefix_len".into(),
                serde_json::json!(kh.lut_prefix_len),
            );
            root.insert("signature_len".into(), serde_json::json!(kh.signature_len));
            root.insert("min_count".into(), serde_json::json!(kh.min_count));
            root.insert("max_count".into(), serde_json::json!(kh.max_count));
            extra_text.push(("container_format".into(), "kmc".into()));
            extra_text.push(("kmc_version".into(), format!("{:#x}", kh.kmc_version)));
            extra_text.push(("lut_prefix_len".into(), kh.lut_prefix_len.to_string()));
            extra_text.push(("signature_len".into(), kh.signature_len.to_string()));
        }
        DatabaseFileKind::Kff => {
            let (kh, pairs) = crate::database::kff_format::read_kff_pairs(&args.database)?;
            root.insert("format_version".into(), serde_json::json!(0));
            root.insert("version".into(), serde_json::json!(0));
            root.insert("kmer_size".into(), serde_json::json!(kh.k));
            root.insert("canonical".into(), serde_json::json!(kh.canonical));
            root.insert("sorted".into(), serde_json::json!(kh.ordered));
            root.insert("total_distinct".into(), serde_json::json!(pairs.len()));
            root.insert("total_kmers".into(), serde_json::json!(pairs.len()));
            root.insert("codec".into(), serde_json::json!("none"));
            root.insert("container_format".into(), serde_json::json!("kff"));
            root.insert(
                "kff_version".into(),
                serde_json::json!(format!("{}.{}", kh.version_major, kh.version_minor)),
            );
            root.insert("counter_bytes".into(), serde_json::json!(kh.counter_size));
            root.insert("min_count".into(), serde_json::json!(kh.min_count));
            root.insert("max_count".into(), serde_json::json!(kh.max_count));
            root.insert("file_size".into(), serde_json::json!(kh.file_size));
            extra_text.push(("container_format".into(), "kff".into()));
            extra_text.push((
                "kff_version".into(),
                format!("{}.{}", kh.version_major, kh.version_minor),
            ));
        }
        DatabaseFileKind::LargeK => {
            let r = crate::largek::LargeKReader::open(&args.database)?;
            root.insert(
                "format_version".into(),
                serde_json::json!(crate::largek::LARGEK_FORMAT_VERSION),
            );
            root.insert(
                "version".into(),
                serde_json::json!(crate::largek::LARGEK_FORMAT_VERSION),
            );
            root.insert("kmer_size".into(), serde_json::json!(r.k()));
            root.insert("canonical".into(), serde_json::json!(r.canonical()));
            root.insert("sorted".into(), serde_json::json!(true));
            root.insert("total_distinct".into(), serde_json::json!(r.record_count()));
            root.insert("total_kmers".into(), serde_json::json!(r.record_count()));
            root.insert("codec".into(), serde_json::json!("none"));
            root.insert("container_format".into(), serde_json::json!("RKDBK1"));
            root.insert(
                "key_bytes".into(),
                serde_json::json!((2 * r.k()).div_ceil(8)),
            );
            root.insert("data_offset".into(), serde_json::json!(24));
            root.insert("file_size".into(), serde_json::json!(r.file_size()));
            extra_text.push(("container_format".into(), "RKDBK1".into()));
        }
    }

    let mut out = std::io::stdout().lock();
    if args.json || args.format == "json" {
        let val = Value::Object(root);
        let s = serde_json::to_string_pretty(&val).map_err(|e| {
            ProcessingError::invalid_input(format!("JSON serialization failed: {}", e))
        })?;
        out.write_all(s.as_bytes())?;
        out.write_all(b"\n")?;
        out.flush()?;
        return Ok(());
    }

    for key in [
        "format_version",
        "version",
        "kmer_size",
        "canonical",
        "sorted",
        "total_distinct",
        "total_observations",
        "total_kmers",
        "codec",
        "key_bytes",
        "default_block_keys",
        "prefix_bits",
        "flags",
        "meta_offset",
        "data_offset",
        "index_offset",
        "file_size",
        "archive_uncompressed_size",
        "archive_uncompressed_sha256",
    ] {
        if let Some(v) = root.get(key) {
            let rendered = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            if rendered != "null" {
                writeln!(out, "{}: {}", key, rendered)?;
            }
        }
    }
    for (k, v) in &extra_text {
        writeln!(out, "{}: {}", k, v)?;
    }
    if let Some(ref m) = v3_meta_for_text {
        writeln!(out, "rustkmer_version: {}", m.rustkmer_version)?;
        writeln!(out, "git_commit: {}", m.git_commit)?;
        writeln!(out, "strand: {}", m.strand)?;
        writeln!(out, "compress_param: {}", m.compress_param)?;
        if let Some(mc) = m.min_count {
            writeln!(out, "min_count: {}", mc)?;
        }
        if let Some(mc) = m.max_count {
            writeln!(out, "max_count: {}", mc)?;
        }
        if !m.producer.is_empty() {
            writeln!(out, "producer: {}", m.producer)?;
        }
        writeln!(out, "input_sha256_count: {}", m.input_digests.len())?;
        for (i, d) in m.input_digests.iter().enumerate() {
            writeln!(
                out,
                "input_sha256[{}] (size={}): {}",
                i,
                d.size,
                sha_hex(&d.sha256)
            )?;
        }
    }
    writeln!(out, "runtime_arch: {}", std::env::consts::ARCH)?;
    writeln!(out, "runtime_os: {}", std::env::consts::OS)?;
    out.flush()?;
    Ok(())
}
