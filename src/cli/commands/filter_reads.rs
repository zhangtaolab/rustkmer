//! `filter-reads` subcommand: read filtering, trimming, and hard-masking against a
//! reference k-mer database, analogous to `kmc_tools filter` (`-t` and `-hm` modes).
//!
//! Semantics (cross-checked locally against KMC 3.2.4 `kmc_tools filter`):
//! - Reference validity: a k-mer is valid iff its count `c` in the reference DB
//!   satisfies `db_min_count <= c <= db_max_count` and its window contains only
//!   `A`/`C`/`G`/`T` (case-insensitive). Lookup keys use right-aligned 2-bit encoding
//!   (`A=00,C=01,G=10,T=11`), canonicalized with `min(fwd, revcomp)` when canonical.
//! - Default mode (drop): keeps a read iff its number of valid k-mer windows falls
//!   within `[min-kmers, max-kmers]`. Fraction cutoffs in `[0.0, 1.0)` compare against
//!   `floor(n_windows * cutoff)` (matching KMC's float `-ci`/`-cx` rule); cutoffs `>= 1.0`
//!   are absolute counts. With `0` windows (read shorter than `k`), `n_valid = 0` and
//!   fraction thresholds evaluate to `0` (so `--min-kmers 0` or `0.5` cleanly keeps them).
//! - `--trim` (`-t`): truncates the read at the end of the last contiguously valid
//!   k-mer window before the first invalid window — i.e. `trim_len = first_invalid + k - 1`
//!   (matching KMC `-t` boundary, verified locally). Reads whose very first window is
//!   invalid are dropped (never emitting a stub shorter than one k-mer), and read-level
//!   `--min-kmers`/`--max-kmers` are also checked on the input read's valid k-mer count.
//! - `--hard-mask` (`-hm`): sets every base covered by at least one invalid k-mer window
//!   `i..i+k` to `'N'` and preserves original quality bytes. Like KMC `-hm`, it outputs
//!   every read without dropping by read-level min/max thresholds.
//! - Writes via `AtomicFileWriter` (atomic rename; `--no-clobber` exits with code 3) and
//!   optionally gzip-compresses output when `--output` ends in `.gz`.

use std::io::Write;
use std::path::PathBuf;

use flate2::write::GzEncoder;
use flate2::Compression;
use foldhash::fast::RandomState as FoldRandom;
use hashbrown::HashSet;

use crate::database::pairs_io::{read_db_pairs_u64_with_format, read_db_summary_info_with_format};
use crate::database::text_reader::DbFormatArg;
use crate::error::{ProcessingError, ProcessingResult};
use crate::io::atomic::{AtomicFileWriter, OverwritePolicy};
use crate::io::sequence_stream::{SequenceFormat, SequenceRecord, SequenceStream};
use crate::kmer::encoding::reverse_complement_u64;

fn parse_nonnegative_f64(s: &str) -> Result<f64, String> {
    let v: f64 = s
        .parse()
        .map_err(|_| format!("Invalid numeric threshold '{s}'"))?;
    if !v.is_finite() || v < 0.0 {
        return Err(format!("Threshold '{s}' must be a finite number >= 0"));
    }
    Ok(v)
}

#[derive(clap::Args, Debug)]
#[command(
    about = "Filter, trim, or hard-mask reads by k-mer membership in a reference database (kmc_tools filter style)"
)]
pub struct FilterReadsArgs {
    /// Reference k-mer database (.rkdb, .jf, .kmc prefix, or .kff KFF container)
    #[arg(
        short = 'd',
        visible_short_alias = 'r',
        long = "database",
        value_name = "DB"
    )]
    pub database: PathBuf,

    /// Input reads (FASTA/FASTQ, .gz/.bz2/.xz, .bam, .sam)
    #[arg(short = 'i', long = "input", value_name = "FILE")]
    pub input: PathBuf,

    /// Output reads path (appending .gz writes gzip-compressed output)
    #[arg(short = 'o', long = "output", value_name = "FILE")]
    pub output: PathBuf,

    /// K-mer length (default: reference database header k-mer size, else 21)
    #[arg(short = 'k', long = "kmer-length", value_parser = crate::cli::common_args::parse_k_1_64)]
    pub kmer_length: Option<usize>,

    /// Canonical k-mer matching (default: reference database canonical flag)
    #[arg(short = 'C', long = "canonical", conflicts_with = "no_canonical")]
    pub canonical: bool,

    /// Force non-canonical k-mer matching even when reference DB is canonical
    #[arg(long = "no-canonical", conflicts_with = "canonical")]
    pub no_canonical: bool,

    /// Minimum reference DB k-mer count for a reference k-mer to count as valid (default: 1)
    #[arg(long = "db-min-count", default_value_t = 1)]
    pub db_min_count: u64,

    /// Maximum reference DB k-mer count for a reference k-mer to count as valid (default: u64::MAX)
    #[arg(long = "db-max-count", default_value_t = u64::MAX)]
    pub db_max_count: u64,

    /// Read-level minimum valid k-mers: fraction in [0,1) of read windows (floor(n_windows*x)) or integer >=1 (default: 2)
    #[arg(long = "min-kmers", default_value = "2", value_parser = parse_nonnegative_f64)]
    pub min_kmers: f64,

    /// Read-level maximum valid k-mers: fraction in [0,1) of read windows (floor(n_windows*x)) or integer >=1 (default: 1e9)
    #[arg(long = "max-kmers", default_value = "1e9", value_parser = parse_nonnegative_f64)]
    pub max_kmers: f64,

    /// Trim read at the first invalid k-mer (keep through last contiguous valid k-mer end)
    #[arg(long = "trim", conflicts_with = "hard_mask")]
    pub trim: bool,

    /// Hard-mask bases covered by invalid k-mers as N (keeps all reads; like KMC -hm)
    #[arg(long = "hard-mask", conflicts_with = "trim")]
    pub hard_mask: bool,

    /// Output format: fasta or fastq (default: FASTQ for FASTQ/BAM/SAM input, FASTA for FASTA input)
    #[arg(long = "output-format", value_parser = ["fasta", "fastq"])]
    pub output_format: Option<String>,

    /// Refuse to overwrite an existing output file (exit code 3)
    #[arg(long = "no-clobber")]
    pub no_clobber: bool,

    /// Suppress stderr summary
    #[arg(short = 'q', long = "quiet")]
    pub quiet: bool,

    /// Reference database container format (auto sniffs .rkdb v2/v3, .jf, .kmc, .kff)
    #[arg(long = "db-format", value_enum, default_value = "auto")]
    pub db_format: DbFormatArg,
}

#[derive(Debug, Default)]
struct FilterStats {
    input_reads: u64,
    kept_reads: u64,
    trimmed_reads: u64,
    masked_reads: u64,
}

#[inline]
fn base2bit(b: u8) -> u8 {
    match b {
        b'A' | b'a' => 0,
        b'C' | b'c' => 1,
        b'G' | b'g' => 2,
        b'T' | b't' => 3,
        _ => 4,
    }
}

/// SWAR reverse complement on the low `2*k` bits (`k` in `1..=64`).
#[inline]
fn revcomp_u128_swar(encoded: u128, k: usize) -> u128 {
    let mask: u128 = if k == 64 {
        u128::MAX
    } else {
        (1u128 << (2 * k)) - 1
    };
    let mut v = !encoded & mask;
    v = ((v & 0x3333_3333_3333_3333_3333_3333_3333_3333u128) << 2)
        | ((v >> 2) & 0x3333_3333_3333_3333_3333_3333_3333_3333u128);
    v = ((v & 0x0F0F_0F0F_0F0F_0F0F_0F0F_0F0F_0F0F_0F0Fu128) << 4)
        | ((v >> 4) & 0x0F0F_0F0F_0F0F_0F0F_0F0F_0F0F_0F0F_0F0Fu128);
    v.swap_bytes() >> (128 - 2 * k)
}

enum RefKeys {
    Small(HashSet<u64, FoldRandom>),
    Large(HashSet<u128, FoldRandom>),
}

impl RefKeys {
    fn len(&self) -> usize {
        match self {
            RefKeys::Small(s) => s.len(),
            RefKeys::Large(s) => s.len(),
        }
    }
}

#[inline]
fn threshold_u64(cutoff: f64, n_windows: usize) -> u64 {
    if cutoff < 1.0 {
        (n_windows as f64 * cutoff).floor() as u64
    } else {
        cutoff.floor() as u64
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FilterMode {
    Drop,
    Trim,
    HardMask,
}

enum ScanOutcome {
    DropDecision(bool),
    TrimWindows {
        n_valid: u64,
        first_inv: Option<usize>,
    },
    MaskResult {
        any_invalid: bool,
    },
}

#[allow(clippy::too_many_arguments)]
fn scan_u64(
    seq: &[u8],
    k: usize,
    canonical: bool,
    mask: u64,
    t_min: u64,
    t_max: u64,
    mode: FilterMode,
    set: &HashSet<u64, FoldRandom>,
    masked_seq: &mut [u8],
) -> ScanOutcome {
    let n_win = seq.len().saturating_sub(k - 1);
    let rc_shift = 2 * (k - 1);
    if mode == FilterMode::Drop {
        let nw = n_win as u64;
        if t_min > nw {
            return ScanOutcome::DropDecision(false);
        }
        if t_min == 0 && t_max >= nw {
            return ScanOutcome::DropDecision(true);
        }
        let can_keep_sc = t_max >= nw;
        let mut n_valid = 0u64;
        let mut fwd: u64 = 0;
        let mut rc: u64 = 0;
        let mut run: usize = 0;
        for (pos, &b) in seq.iter().enumerate() {
            let code = base2bit(b);
            if code < 4 {
                run += 1;
                fwd = ((fwd << 2) | u64::from(code)) & mask;
                if canonical {
                    rc = (rc >> 2) | (u64::from(3 - code) << rc_shift);
                }
            } else {
                run = 0;
                fwd = 0;
                rc = 0;
            }
            if pos + 1 >= k {
                if run >= k {
                    let key = if canonical { fwd.min(rc) } else { fwd };
                    if set.contains(&key) {
                        n_valid += 1;
                    }
                }
                if n_valid > t_max {
                    return ScanOutcome::DropDecision(false);
                }
                if n_valid >= t_min && can_keep_sc {
                    return ScanOutcome::DropDecision(true);
                }
            }
        }
        return ScanOutcome::DropDecision(n_valid >= t_min && n_valid <= t_max);
    }

    let mut n_valid = 0u64;
    let mut first_inv: Option<usize> = None;
    let mut any_invalid = false;
    let mut covered_upto = 0usize;
    let mut fwd: u64 = 0;
    let mut rc: u64 = 0;
    let mut run: usize = 0;
    for (pos, &b) in seq.iter().enumerate() {
        let code = base2bit(b);
        if code < 4 {
            run += 1;
            fwd = ((fwd << 2) | u64::from(code)) & mask;
            if canonical {
                rc = (rc >> 2) | (u64::from(3 - code) << rc_shift);
            }
        } else {
            run = 0;
            fwd = 0;
            rc = 0;
        }
        if pos + 1 >= k {
            let ok = if run >= k {
                let key = if canonical { fwd.min(rc) } else { fwd };
                set.contains(&key)
            } else {
                false
            };
            if ok {
                n_valid += 1;
            } else {
                let wi = pos + 1 - k;
                if first_inv.is_none() {
                    first_inv = Some(wi);
                }
                if mode == FilterMode::HardMask {
                    any_invalid = true;
                    let end = wi + k;
                    if end > covered_upto {
                        let start = covered_upto.max(wi);
                        masked_seq[start..end].fill(b'N');
                        covered_upto = end;
                    }
                }
            }
        }
    }
    if mode == FilterMode::Trim {
        ScanOutcome::TrimWindows { n_valid, first_inv }
    } else {
        ScanOutcome::MaskResult { any_invalid }
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_u128(
    seq: &[u8],
    k: usize,
    canonical: bool,
    mask: u128,
    t_min: u64,
    t_max: u64,
    mode: FilterMode,
    set: &HashSet<u128, FoldRandom>,
    masked_seq: &mut [u8],
) -> ScanOutcome {
    let n_win = seq.len().saturating_sub(k - 1);
    let rc_shift = 2 * (k - 1);
    if mode == FilterMode::Drop {
        let nw = n_win as u64;
        if t_min > nw {
            return ScanOutcome::DropDecision(false);
        }
        if t_min == 0 && t_max >= nw {
            return ScanOutcome::DropDecision(true);
        }
        let can_keep_sc = t_max >= nw;
        let mut n_valid = 0u64;
        let mut fwd: u128 = 0;
        let mut rc: u128 = 0;
        let mut run: usize = 0;
        for (pos, &b) in seq.iter().enumerate() {
            let code = base2bit(b);
            if code < 4 {
                run += 1;
                fwd = ((fwd << 2) | u128::from(code)) & mask;
                if canonical {
                    rc = (rc >> 2) | (u128::from(3 - code) << rc_shift);
                }
            } else {
                run = 0;
                fwd = 0;
                rc = 0;
            }
            if pos + 1 >= k {
                if run >= k {
                    let key = if canonical { fwd.min(rc) } else { fwd };
                    if set.contains(&key) {
                        n_valid += 1;
                    }
                }
                if n_valid > t_max {
                    return ScanOutcome::DropDecision(false);
                }
                if n_valid >= t_min && can_keep_sc {
                    return ScanOutcome::DropDecision(true);
                }
            }
        }
        return ScanOutcome::DropDecision(n_valid >= t_min && n_valid <= t_max);
    }

    let mut n_valid = 0u64;
    let mut first_inv: Option<usize> = None;
    let mut any_invalid = false;
    let mut covered_upto = 0usize;
    let mut fwd: u128 = 0;
    let mut rc: u128 = 0;
    let mut run: usize = 0;
    for (pos, &b) in seq.iter().enumerate() {
        let code = base2bit(b);
        if code < 4 {
            run += 1;
            fwd = ((fwd << 2) | u128::from(code)) & mask;
            if canonical {
                rc = (rc >> 2) | (u128::from(3 - code) << rc_shift);
            }
        } else {
            run = 0;
            fwd = 0;
            rc = 0;
        }
        if pos + 1 >= k {
            let ok = if run >= k {
                let key = if canonical { fwd.min(rc) } else { fwd };
                set.contains(&key)
            } else {
                false
            };
            if ok {
                n_valid += 1;
            } else {
                let wi = pos + 1 - k;
                if first_inv.is_none() {
                    first_inv = Some(wi);
                }
                if mode == FilterMode::HardMask {
                    any_invalid = true;
                    let end = wi + k;
                    if end > covered_upto {
                        let start = covered_upto.max(wi);
                        masked_seq[start..end].fill(b'N');
                        covered_upto = end;
                    }
                }
            }
        }
    }
    if mode == FilterMode::Trim {
        ScanOutcome::TrimWindows { n_valid, first_inv }
    } else {
        ScanOutcome::MaskResult { any_invalid }
    }
}

fn write_record<W: Write>(
    writer: &mut W,
    buf: &mut Vec<u8>,
    is_fasta: bool,
    id: &str,
    desc: Option<&str>,
    seq: &[u8],
    qual: &[u8],
) -> ProcessingResult<()> {
    let write_err =
        |e: std::io::Error| ProcessingError::with_context("Write filter-reads output failed", e);
    buf.clear();
    buf.push(if is_fasta { b'>' } else { b'@' });
    buf.extend_from_slice(id.as_bytes());
    if let Some(d) = desc.filter(|s| !s.is_empty()) {
        buf.push(b' ');
        buf.extend_from_slice(d.as_bytes());
    }
    buf.push(b'\n');
    buf.extend_from_slice(seq);
    buf.push(b'\n');
    if !is_fasta {
        buf.extend_from_slice(b"+\n");
        if qual.len() == seq.len() {
            buf.extend_from_slice(qual);
        } else {
            // FASTA input converted to FASTQ: synthesize Phred 40 ('I') quality.
            let start = buf.len();
            buf.resize(start + seq.len(), b'I');
        }
        buf.push(b'\n');
    }
    writer.write_all(buf).map_err(write_err)
}

#[allow(clippy::too_many_arguments)]
fn run_filter<W: Write>(
    args: &FilterReadsArgs,
    k: usize,
    canonical: bool,
    db_keys: &RefKeys,
    writer: &mut W,
) -> ProcessingResult<(FilterStats, bool)> {
    let mut stream = SequenceStream::open(&args.input).map_err(|e| {
        ProcessingError::with_context(
            format!("Failed to open input reads {}", args.input.display()),
            e,
        )
    })?;
    let is_fasta = match args.output_format.as_deref() {
        Some("fasta") => true,
        Some("fastq") => false,
        _ => stream.format() == SequenceFormat::Fasta,
    };

    let min_cut = args.min_kmers;
    let max_cut = args.max_kmers;
    if min_cut >= 1.0 && max_cut >= 1.0 && min_cut.floor() > max_cut.floor() {
        return Err(ProcessingError::usage(format!(
            "--min-kmers ({min_cut}) exceeds --max-kmers ({max_cut})"
        )));
    }
    let mode = if args.hard_mask {
        FilterMode::HardMask
    } else if args.trim {
        FilterMode::Trim
    } else {
        FilterMode::Drop
    };
    let mask64: u64 = if k >= 32 {
        u64::MAX
    } else {
        (1u64 << (2 * k)) - 1
    };
    let mask128: u128 = if k == 64 {
        u128::MAX
    } else {
        (1u128 << (2 * k)) - 1
    };

    let mut stats = FilterStats::default();
    let mut rec = SequenceRecord::default();
    let mut masked_seq: Vec<u8> = Vec::new();
    let mut write_buf: Vec<u8> = Vec::with_capacity(64 * 1024);
    loop {
        let has = stream.next_into(&mut rec).map_err(|e| {
            ProcessingError::with_context(
                format!("Failed to read input record from {}", args.input.display()),
                e,
            )
        })?;
        if !has {
            break;
        }
        rec.check()
            .map_err(|e| ProcessingError::invalid_input(format!("Invalid input record: {e}")))?;
        stats.input_reads += 1;

        let seq = rec.seq();
        let qual = rec.qual();
        let n_win = seq.len().saturating_sub(k - 1);
        let t_min = threshold_u64(min_cut, n_win);
        let t_max = threshold_u64(max_cut, n_win);
        if mode == FilterMode::HardMask {
            masked_seq.clear();
            masked_seq.extend_from_slice(seq);
        }
        let outcome = match db_keys {
            RefKeys::Small(set) => scan_u64(
                seq,
                k,
                canonical,
                mask64,
                t_min,
                t_max,
                mode,
                set,
                &mut masked_seq,
            ),
            RefKeys::Large(set) => scan_u128(
                seq,
                k,
                canonical,
                mask128,
                t_min,
                t_max,
                mode,
                set,
                &mut masked_seq,
            ),
        };

        if args.hard_mask {
            if let ScanOutcome::MaskResult { any_invalid } = outcome {
                if any_invalid {
                    stats.masked_reads += 1;
                }
                write_record(
                    writer,
                    &mut write_buf,
                    is_fasta,
                    rec.id(),
                    rec.desc(),
                    &masked_seq,
                    qual,
                )?;
                stats.kept_reads += 1;
            }
        } else if args.trim {
            if let ScanOutcome::TrimWindows { n_valid, first_inv } = outcome {
                let trim_len = match first_inv {
                    Some(0) => 0,
                    Some(i) => (i + k - 1).min(seq.len()),
                    None => seq.len(),
                };
                let passes_read_thresholds = n_valid >= t_min && n_valid <= t_max;
                // Match KMC -t: never emit a stub with zero valid leading k-mers when
                // the read actually has k-mer windows; also honor read-level cutoffs.
                let stub_drop = n_win > 0 && trim_len == 0;
                if !stub_drop && passes_read_thresholds && trim_len > 0 {
                    write_record(
                        writer,
                        &mut write_buf,
                        is_fasta,
                        rec.id(),
                        rec.desc(),
                        &seq[..trim_len],
                        &qual[..qual.len().min(trim_len)],
                    )?;
                    stats.kept_reads += 1;
                    if trim_len < seq.len() {
                        stats.trimmed_reads += 1;
                    }
                }
            }
        } else if matches!(outcome, ScanOutcome::DropDecision(true)) {
            write_record(
                writer,
                &mut write_buf,
                is_fasta,
                rec.id(),
                rec.desc(),
                seq,
                qual,
            )?;
            stats.kept_reads += 1;
        }
    }
    Ok((stats, is_fasta))
}

/// Execute `filter-reads`.
pub fn execute_filter_reads(args: &FilterReadsArgs) -> ProcessingResult<()> {
    if !args.database.exists() && !crate::database::kmc_format::kmc_files_exist(&args.database) {
        return Err(ProcessingError::invalid_input(format!(
            "Reference database does not exist: {}",
            args.database.display()
        )));
    }
    if !args.input.exists() {
        return Err(ProcessingError::invalid_input(format!(
            "Input reads file does not exist: {}",
            args.input.display()
        )));
    }
    if args.db_min_count > args.db_max_count {
        return Err(ProcessingError::usage(format!(
            "--db-min-count ({}) cannot exceed --db-max-count ({})",
            args.db_min_count, args.db_max_count
        )));
    }

    let summary = read_db_summary_info_with_format(&args.database, args.db_format).ok();
    let k = args
        .kmer_length
        .or_else(|| summary.map(|s| usize::from(s.kmer_size)))
        .unwrap_or(21);
    if !(1..=64).contains(&k) {
        return Err(ProcessingError::usage(format!(
            "K-mer length {k} out of supported range 1..=64"
        )));
    }
    let canonical = if args.canonical {
        true
    } else if args.no_canonical {
        false
    } else {
        summary.is_some_and(|s| s.canonical)
    };

    let pairs = read_db_pairs_u64_with_format(&args.database, args.db_format)?;
    let db_canonical = summary.is_some_and(|s| s.canonical);
    let db_min = args.db_min_count;
    let db_max = args.db_max_count;
    let n_qual = pairs
        .iter()
        .filter(|&&(_, c)| c >= db_min && c <= db_max)
        .count();
    let db_keys = if k <= 32 {
        let mut set: HashSet<u64, FoldRandom> =
            HashSet::with_capacity_and_hasher(n_qual, FoldRandom::default());
        // Already-canonical DB keys need no re-canonicalization for canonical queries.
        let do_canon = canonical && !db_canonical;
        for (key, count) in pairs {
            if count < db_min || count > db_max {
                continue;
            }
            let kv = key as u64;
            let stored = if do_canon {
                kv.min(reverse_complement_u64(kv, k))
            } else {
                kv
            };
            set.insert(stored);
        }
        RefKeys::Small(set)
    } else {
        let mut set: HashSet<u128, FoldRandom> =
            HashSet::with_capacity_and_hasher(n_qual, FoldRandom::default());
        let do_canon = canonical && !db_canonical;
        for (key, count) in pairs {
            if count < db_min || count > db_max {
                continue;
            }
            let stored = if do_canon {
                key.min(revcomp_u128_swar(key, k))
            } else {
                key
            };
            set.insert(stored);
        }
        RefKeys::Large(set)
    };

    let policy = if args.no_clobber {
        OverwritePolicy::NoClobber
    } else {
        OverwritePolicy::AllowOverwrite
    };
    let gz_out = args
        .output
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gz"));
    let path_label = args.output.display().to_string();

    let (stats, is_fasta) = if gz_out {
        let atomic = AtomicFileWriter::with_capacity(&args.output, policy, 256 * 1024)?;
        let mut enc = GzEncoder::new(atomic, Compression::default());
        let res = run_filter(args, k, canonical, &db_keys, &mut enc)?;
        let atomic = enc.finish().map_err(|e| {
            ProcessingError::with_context("Finish gzip filter-reads output failed", e)
        })?;
        atomic.commit()?;
        res
    } else {
        let mut atomic = AtomicFileWriter::with_capacity(&args.output, policy, 256 * 1024)?;
        let res = run_filter(args, k, canonical, &db_keys, &mut atomic)?;
        atomic.commit()?;
        res
    };

    if !args.quiet {
        let fmt_label = if is_fasta { "fasta" } else { "fastq" };
        eprintln!(
            "filter-reads: output={} input_reads={} kept_reads={} trimmed_reads={} masked_reads={} format={} k={} canonical={} ref_keys={}",
            path_label,
            stats.input_reads,
            stats.kept_reads,
            stats.trimmed_reads,
            stats.masked_reads,
            fmt_label,
            k,
            canonical,
            db_keys.len()
        );
    }
    Ok(())
}
