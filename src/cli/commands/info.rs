//! `info` subcommand (Phase 20a): human-readable and JSON metadata + provenance for RKDB v2/v3
//! (including gzip v3 archive outer headers).

use std::io::Write as _;

use serde_json::Value;

use crate::database::format_v3::{
    read_v3_header_and_meta, V3FileReader, V3Metadata, CODEC_GZIP, CODEC_NONE,
};
use crate::database::pairs_io::read_db_summary_info;
use crate::database::text_reader::{detect_database_file_kind, DatabaseFileKind};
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
    if !args.database.exists() {
        return Err(ProcessingError::invalid_input(format!(
            "Database file does not exist: {}",
            args.database.display()
        )));
    }
    let kind = detect_database_file_kind(&args.database)?;

    let mut root = serde_json::Map::new();
    let mut v3_meta_for_text: Option<V3Metadata> = None;
    let mut extra_text: Vec<(String, String)> = Vec::new();

    match kind {
        DatabaseFileKind::BinaryV3 => {
            let (h, m) = read_v3_header_and_meta(&args.database)?;
            let codec_str = match h.codec {
                CODEC_NONE => "none",
                CODEC_GZIP => "gzip",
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

            if h.codec == CODEC_NONE {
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
