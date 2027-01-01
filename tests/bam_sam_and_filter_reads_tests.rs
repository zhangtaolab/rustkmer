//! Integration tests for pure-Rust BAM/SAM input support and `filter-reads`.
//!
//! All expected values below are self-contained (no KMC/Jellyfish/samtools needed at
//! test runtime). The k-mer count hashes and filter outputs were cross-validated
//! locally against KMC 3.2.4 (`kmc -fbam`, `kmc_dump`, and `kmc_tools filter`):
//!
//! - BAM `sample_reads.bam` (k=21, `-ci1 -cs4294967295 -m4 -t4`), KMC `kmc_dump` vs RK:
//!   - canonical (`-C` for RK): KMC distinct=77,148, total=77,608; RK BAM == KMC full map
//!     (0 differing keys) and RK SAM == KMC full map. Sorted `kmer\tcount\n` SHA256:
//!     `ee6372877e262444dc48dac8cfa4f2c87b8bac6f12e3db7aa73ff0899cd6bf14`
//!   - non-canonical (`-b` for KMC, no `-C` for RK): KMC distinct=77,148, total=77,608;
//!     full map match True. Sorted SHA256:
//!     `b02324ec9e79ec70f6e2a0e3d3138b6d1dd36ae14781f892f1ddc8f9e5aeb211`
//! - KMC `-fbam` flag/orientation probes (single-record BAMs via pysam, k=5):
//!   flag 0x10 reverse-complements stored SEQ; flag 0x4 unmapped included; flag 0x100
//!   secondary and 0x800 supplementary excluded; flag 0x200 QC-fail and 0x400 dup
//!   included; l_seq=0 yields 0 k-mers. Our BAM reader matches all of these.
//! - `filter-reads` cross-checks against `kmc_tools filter` on `filter_ref.fa` (k=7,
//!   non-canonical DB built with `kmc -k7 -fa -b -ci1`) and `filter_reads.fq`:
//!   - default drop (`--min-kmers 2` vs `kmc_tools filter DB -ci1 IN -ci2 OUT`): 0 diffs.
//!   - `--min-kmers 1` (vs read `-ci1`): 0 diffs.
//!   - `--trim --min-kmers 1` (vs `kmc_tools filter -t DB -ci1 IN -ci1 OUT`): 0 sequence
//!     diffs on all 8 reads >= k (KMC segfaults with SIGSEGV on reads shorter than k
//!     due to unchecked `counters[0]` in `FilterReadTrim`; our code handles them cleanly).
//!   - `--hard-mask` (vs `kmc_tools filter -hm DB -ci1 IN -ci1 OUT`): 0 sequence or
//!     quality diffs on all 9 reads (union of invalid windows `i..i+k`, qual preserved).

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use flate2::read::GzDecoder;
use rustkmer::database::pairs_io::read_db_pairs_u64;
use rustkmer::io::sequence_stream::{SequenceRecord, SequenceStream};
use rustkmer::kmer::encoding::{decode_kmer_u128, encode_kmer_bytes_u128};
use sha2::{Digest, Sha256};

fn rk_bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/interop")
}

fn run_rk(args: &[&str]) -> Output {
    Command::new(rk_bin())
        .args(args)
        .output()
        .expect("spawn rustkmer")
}

fn run_rk_ok(args: &[&str]) -> Output {
    let out = run_rk(args);
    assert!(
        out.status.success(),
        "rustkmer {:?} failed with {:?}\nstdout: {}\nstderr: {}",
        args,
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn build_ref7_db(tmp: &Path) -> PathBuf {
    let db = tmp.join("ref7.rkdb");
    let fa = fixtures().join("filter_ref.fa");
    run_rk_ok(&[
        "count",
        "-k",
        "7",
        "-i",
        fa.to_str().unwrap(),
        "-o",
        db.to_str().unwrap(),
        "--format-version",
        "2",
        "-t",
        "2",
        "-q",
    ]);
    db
}

fn parse_fastq_records(bytes: &[u8]) -> Vec<(String, String, String)> {
    let text = std::str::from_utf8(bytes).expect("utf8 fastq");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len() % 4,
        0,
        "FASTQ line count not multiple of 4: {}",
        lines.len()
    );
    let mut out = Vec::new();
    for chunk in lines.chunks_exact(4) {
        assert!(chunk[0].starts_with('@'), "bad FASTQ header: {}", chunk[0]);
        assert!(chunk[2].starts_with('+'), "bad FASTQ plus: {}", chunk[2]);
        assert_eq!(chunk[1].len(), chunk[3].len(), "seq/qual length mismatch");
        out.push((
            chunk[0][1..].to_string(),
            chunk[1].to_string(),
            chunk[3].to_string(),
        ));
    }
    out
}

#[test]
fn bam_and_sam_count_match_kmc_verified_values() {
    let tmp = tempfile::tempdir().unwrap();
    let bam = fixtures().join("sample_reads.bam");
    let sam = fixtures().join("sample_reads.sam");

    for (canon, expected_sha) in [
        (
            true,
            "ee6372877e262444dc48dac8cfa4f2c87b8bac6f12e3db7aa73ff0899cd6bf14",
        ),
        (
            false,
            "b02324ec9e79ec70f6e2a0e3d3138b6d1dd36ae14781f892f1ddc8f9e5aeb211",
        ),
    ] {
        let mut maps = Vec::new();
        for (label, input, threads) in [
            ("bam_parallel", &bam, "4"),
            ("bam_seq", &bam, "1"),
            ("sam_parallel", &sam, "4"),
            ("sam_seq", &sam, "1"),
        ] {
            let out = tmp.path().join(format!("{}_{}.rkdb", label, canon));
            let mut args = vec![
                "count",
                "-k",
                "21",
                "-i",
                input.to_str().unwrap(),
                "-o",
                out.to_str().unwrap(),
                "-t",
                threads,
                "-q",
            ];
            if canon {
                args.push("-C");
            }
            run_rk_ok(&args);
            let pairs = read_db_pairs_u64(&out).unwrap();
            let distinct = pairs.len() as u64;
            let total: u64 = pairs.iter().map(|p| p.1).sum();
            assert_eq!(distinct, 77_148, "{label} canonical={canon} distinct");
            assert_eq!(total, 77_608, "{label} canonical={canon} total");

            let mut hasher = Sha256::new();
            for &(key, count) in &pairs {
                let km = decode_kmer_u128(key, 21);
                hasher.update(format!("{}\t{}\n", km, count).as_bytes());
            }
            let hex = format!("{:x}", hasher.finalize());
            assert_eq!(
                hex, expected_sha,
                "{label} canonical={canon} KMC sha256 mismatch"
            );

            maps.push(pairs);
        }
        // BAM and SAM (parallel & sequential) yield identical full count maps.
        for m in &maps[1..] {
            assert_eq!(*m, maps[0], "BAM vs SAM maps differ for canonical={canon}");
        }
    }

    // BAM content sniffing without `.bam` extension (BGZF `BC` extra field magic).
    let no_ext = tmp.path().join("bam_payload_no_extension");
    fs::copy(&bam, &no_ext).unwrap();
    let out_noext = tmp.path().join("noext.rkdb");
    run_rk_ok(&[
        "count",
        "-k",
        "21",
        "-i",
        no_ext.to_str().unwrap(),
        "-o",
        out_noext.to_str().unwrap(),
        "-C",
        "-q",
    ]);
    let p_noext = read_db_pairs_u64(&out_noext).unwrap();
    assert_eq!(p_noext.len(), 77_148);

    // BAM from stdin (`-i -`) via BGZF magic sniffing of spooled stream.
    {
        use std::io::Write;
        use std::process::Stdio;
        let stdin_db = tmp.path().join("stdin_bam.rkdb");
        let mut child = Command::new(rk_bin())
            .args([
                "count",
                "-k",
                "21",
                "-i",
                "-",
                "-o",
                stdin_db.to_str().unwrap(),
                "-C",
                "-t",
                "4",
                "-q",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&fs::read(&bam).unwrap())
            .unwrap();
        let st = child.wait().unwrap();
        assert!(st.success(), "stdin BAM count failed: {:?}", st.code());
        let p_stdin = read_db_pairs_u64(&stdin_db).unwrap();
        assert_eq!(p_stdin.len(), 77_148);
    }

    // Compact engine also routes through SequenceStream cleanly for BAM/SAM.
    let compact_out = tmp.path().join("compact_bam.rkdb");
    run_rk_ok(&[
        "count",
        "-k",
        "21",
        "-i",
        bam.to_str().unwrap(),
        "-o",
        compact_out.to_str().unwrap(),
        "--engine",
        "compact",
        "-q",
    ]);
    let compact_pairs = read_db_pairs_u64(&compact_out).unwrap();
    assert_eq!(compact_pairs.len(), 77_148);
}

#[test]
fn sequence_stream_bam_sam_records_and_query_histogram() {
    let bam = fixtures().join("sample_reads.bam");
    let sam = fixtures().join("sample_reads.sam");

    let mut bam_stream = SequenceStream::open(&bam).unwrap();
    assert_eq!(
        bam_stream.format(),
        rustkmer::io::sequence_stream::SequenceFormat::Fastq
    );
    let mut bam_seqs = Vec::new();
    let mut by_id = HashMap::new();
    let mut rec = SequenceRecord::default();
    while bam_stream.next_into(&mut rec).unwrap() {
        rec.check().unwrap();
        by_id.insert(
            rec.id().to_string(),
            String::from_utf8(rec.seq().to_vec()).unwrap(),
        );
        bam_seqs.push(String::from_utf8(rec.seq().to_vec()).unwrap());
    }
    assert_eq!(bam_seqs.len(), 1012);
    assert_eq!(
        by_id.get("edge_fwd_odd").map(String::as_str),
        Some("ACGTTGCACGTAGTTAACCGGTT")
    );
    assert_eq!(
        by_id.get("edge_rev").map(String::as_str),
        Some("ACGTACTACGTATGCATGCA")
    );
    assert!(by_id.contains_key("edge_unmap"));
    assert!(by_id.contains_key("edge_qcfail_dup"));
    assert!(!by_id.contains_key("edge_sec_skip"));
    assert!(!by_id.contains_key("edge_supp_skip"));
    assert!(!by_id.contains_key("edge_empty"));

    // SAM yields exactly the same sequence order (one `*` SEQ row skipped).
    let mut sam_stream = SequenceStream::open(&sam).unwrap();
    let mut sam_seqs = Vec::new();
    while let Some(r) = sam_stream.next_record().unwrap() {
        r.check().unwrap();
        sam_seqs.push(String::from_utf8(r.seq().to_vec()).unwrap());
    }
    assert_eq!(bam_seqs, sam_seqs);

    let tmp = tempfile::tempdir().unwrap();
    // histogram --approximate on BAM and SAM.
    for inp in [&bam, &sam] {
        let hout = tmp.path().join(format!(
            "h_{}.tsv",
            inp.extension().unwrap().to_str().unwrap()
        ));
        run_rk_ok(&[
            "histogram",
            "-i",
            inp.to_str().unwrap(),
            "-k",
            "21",
            "--approximate",
            "-o",
            hout.to_str().unwrap(),
        ]);
        assert!(fs::metadata(&hout).unwrap().len() > 0);
    }

    // query -s on BAM and SAM against a database built from BAM.
    let db = tmp.path().join("bam_db.rkdb");
    run_rk_ok(&[
        "count",
        "-k",
        "21",
        "-i",
        bam.to_str().unwrap(),
        "-o",
        db.to_str().unwrap(),
        "-C",
        "-q",
    ]);
    for inp in [&bam, &sam] {
        let qout = tmp.path().join(format!(
            "q_{}.txt",
            inp.extension().unwrap().to_str().unwrap()
        ));
        run_rk_ok(&[
            "query",
            db.to_str().unwrap(),
            "-s",
            inp.to_str().unwrap(),
            "-o",
            qout.to_str().unwrap(),
        ]);
        assert!(fs::metadata(&qout).unwrap().len() > 0);
    }
}

#[test]
fn large_plain_sam_bypasses_raw_fastq_chunking() {
    let tmp = tempfile::tempdir().unwrap();
    let sam_path = tmp.path().join("large.sam");
    let mut sam_text = String::from("@HD\tVN:1.4\n@SQ\tSN:chr1\tLN:1000000\n");
    let mut state = 12345u64;
    let bases = b"ACGT";
    let mut expected: HashMap<u128, u64> = HashMap::new();
    let mut lines = Vec::new();
    for i in 0..30_000 {
        let mut s = Vec::with_capacity(70);
        for _ in 0..70 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            s.push(bases[((state >> 33) % 4) as usize]);
        }
        if i % 17 == 0 {
            s[20] = b'N';
        }
        let quals = "I".repeat(70);
        lines.push(format!(
            "q{i}\t0\tchr1\t1\t60\t70M\t*\t0\t0\t{}\t{}",
            String::from_utf8(s.clone()).unwrap(),
            quals
        ));
        for w in s.windows(21) {
            if let Ok(key) = encode_kmer_bytes_u128(w) {
                *expected.entry(key).or_insert(0) += 1;
            }
        }
    }
    sam_text.push_str(&lines.join("\n"));
    sam_text.push('\n');
    fs::write(&sam_path, sam_text.as_bytes()).unwrap();
    assert!(fs::metadata(&sam_path).unwrap().len() > 4 * 1024 * 1024);

    let out_db = tmp.path().join("large_sam.rkdb");
    run_rk_ok(&[
        "count",
        "-k",
        "21",
        "-i",
        sam_path.to_str().unwrap(),
        "-o",
        out_db.to_str().unwrap(),
        "-t",
        "4",
        "-q",
    ]);
    let got: HashMap<u128, u64> = read_db_pairs_u64(&out_db).unwrap().into_iter().collect();
    assert_eq!(got, expected);
}

#[test]
fn malformed_bam_sam_and_edge_sam_exit_codes() {
    let tmp = tempfile::tempdir().unwrap();
    let bad_bam = tmp.path().join("corrupt.bam");
    fs::write(&bad_bam, b"this is definitely not a BAM file").unwrap();
    let out1 = tmp.path().join("o1.rkdb");
    assert_eq!(
        run_rk(&[
            "count",
            "-k",
            "21",
            "-i",
            bad_bam.to_str().unwrap(),
            "-o",
            out1.to_str().unwrap(),
            "-q",
        ])
        .status
        .code(),
        Some(4)
    );

    // Truncated mid-BGZF-stream BAM must fail loudly with rc=4 (not silent short counts).
    let real = fs::read(fixtures().join("sample_reads.bam")).unwrap();
    let trunc_bam = tmp.path().join("truncated.bam");
    fs::write(&trunc_bam, &real[..1500]).unwrap();
    assert_eq!(
        run_rk(&[
            "count",
            "-k",
            "21",
            "-i",
            trunc_bam.to_str().unwrap(),
            "-o",
            out1.to_str().unwrap(),
            "-q",
        ])
        .status
        .code(),
        Some(4)
    );

    let bad_sam = tmp.path().join("short_fields.sam");
    fs::write(&bad_sam, b"@HD\tVN:1.4\nr1\t0\tchr1\n").unwrap();
    assert_eq!(
        run_rk(&[
            "count",
            "-k",
            "21",
            "-i",
            bad_sam.to_str().unwrap(),
            "-o",
            out1.to_str().unwrap(),
            "-q",
        ])
        .status
        .code(),
        Some(4)
    );

    let bad_qual_sam = tmp.path().join("bad_qual.sam");
    fs::write(
        &bad_qual_sam,
        b"@SQ\tSN:chr1\tLN:100\nr1\t0\tchr1\t1\t60\t8M\t*\t0\t0\tACGTACGT\tIII\n",
    )
    .unwrap();
    assert_eq!(
        run_rk(&[
            "count",
            "-k",
            "21",
            "-i",
            bad_qual_sam.to_str().unwrap(),
            "-o",
            out1.to_str().unwrap(),
            "-q",
        ])
        .status
        .code(),
        Some(4)
    );

    // Header-only / `*` SEQ SAM -> clean 0-k-mer database.
    let empty_sam = tmp.path().join("only_star.sam");
    fs::write(
        &empty_sam,
        b"@HD\tVN:1.4\n@SQ\tSN:chr1\tLN:100\nr1\t4\t*\t0\t0\t*\t*\t0\t0\t*\t*\n",
    )
    .unwrap();
    let ok_db = tmp.path().join("empty_ok.rkdb");
    run_rk_ok(&[
        "count",
        "-k",
        "21",
        "-i",
        empty_sam.to_str().unwrap(),
        "-o",
        ok_db.to_str().unwrap(),
        "-q",
    ]);
    assert_eq!(read_db_pairs_u64(&ok_db).unwrap().len(), 0);
}

#[test]
fn headerless_sam_without_extension_sniffs_as_sam() {
    let tmp = tempfile::tempdir().unwrap();
    // No `.sam` extension and no `@` header: the first line is a standard
    // 11-field SAM alignment, which content sniffing must recognize as SAM.
    let path = tmp.path().join("headerless_reads");
    let seq = "ACGT".repeat(8); // 32 bases -> 12 windows at k=21
    let qual = "I".repeat(seq.len());
    let text = format!(
        "r1\t0\tchr1\t1\t60\t{}M\t*\t0\t0\t{}\t{}\n",
        seq.len(),
        seq,
        qual
    );
    fs::write(&path, text.as_bytes()).unwrap();
    let out = tmp.path().join("hl.rkdb");
    run_rk_ok(&[
        "count",
        "-k",
        "21",
        "-i",
        path.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "-q",
    ]);
    let total: u64 = read_db_pairs_u64(&out)
        .unwrap()
        .iter()
        .map(|(_, c)| *c)
        .sum();
    assert_eq!(
        total, 12,
        "headerless 11-field SAM must sniff as SAM and count all windows"
    );

    // Boundary: a 10-field alignment (missing QUAL) is not a valid SAM sniff
    // and, without a `.sam` extension, stays an unrecognized format (rc=4).
    let short = tmp.path().join("ten_fields");
    fs::write(
        &short,
        format!("r1\t0\tchr1\t1\t60\t{}M\t*\t0\t0\t{}\n", seq.len(), seq).as_bytes(),
    )
    .unwrap();
    let out2 = tmp.path().join("short.rkdb");
    assert_eq!(
        run_rk(&[
            "count",
            "-k",
            "21",
            "-i",
            short.to_str().unwrap(),
            "-o",
            out2.to_str().unwrap(),
            "-q",
        ])
        .status
        .code(),
        Some(4)
    );
}

#[test]
fn filter_reads_kmc_verified_modes_and_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let db = build_ref7_db(tmp.path());
    let fq = fixtures().join("filter_reads.fq");

    // 1. Default drop mode (min-kmers default 2), k & canonical inferred from DB header (k=7, non-canon).
    let def_out = tmp.path().join("default.fq");
    run_rk_ok(&[
        "filter-reads",
        "-d",
        db.to_str().unwrap(),
        "-i",
        fq.to_str().unwrap(),
        "-o",
        def_out.to_str().unwrap(),
    ]);
    let def_exp = [
        ("allgood desc one", "ACGTACGTACGT", "IIIIIIIIIIII"),
        ("bad_tail", "ACGTACGTTTTTTT", "JJJJJJJJJJJJJJ"),
        (
            "bad_mid_recover",
            "ACGTACGTTTTTTACGTACGTACGT",
            "IIIIIIIIIIIIIIIIIIIIIIIII",
        ),
        ("bad_head", "TTTTTTACGTACGTACGT", "HHHHHHHHHHHHHHHHHH"),
        ("n_middle", "ACGTACGTNACGTACGT", "IIIIIIIIIIIIIIIII"),
        ("partial_min", "ACGTACGACGTACG", "IIIIIIIIIIIIII"),
    ];
    assert_eq!(
        parse_fastq_records(&fs::read(&def_out).unwrap()),
        def_exp
            .iter()
            .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
            .collect::<Vec<_>>()
    );

    // 2. Integer min-kmers 1 vs min-kmers 2 (adds one_valid_win with 1 valid window).
    let min1_out = tmp.path().join("min1.fq");
    run_rk_ok(&[
        "filter-reads",
        "-d",
        db.to_str().unwrap(),
        "-i",
        fq.to_str().unwrap(),
        "-o",
        min1_out.to_str().unwrap(),
        "--min-kmers",
        "1",
    ]);
    let min1_recs = parse_fastq_records(&fs::read(&min1_out).unwrap());
    assert_eq!(min1_recs.len(), 7);
    assert_eq!(
        min1_recs.last().unwrap(),
        &(
            "one_valid_win".to_string(),
            "ACGTACGGGGGG".to_string(),
            "IIIIIIIIIIII".to_string()
        )
    );

    // 3. Fraction 0.5 vs 0 semantics.
    let frac_out = tmp.path().join("frac05.fq");
    run_rk_ok(&[
        "filter-reads",
        "-d",
        db.to_str().unwrap(),
        "-i",
        fq.to_str().unwrap(),
        "-o",
        frac_out.to_str().unwrap(),
        "--min-kmers",
        "0.5",
    ]);
    let frac_ids: Vec<String> = parse_fastq_records(&fs::read(&frac_out).unwrap())
        .into_iter()
        .map(|r| r.0)
        .collect();
    assert_eq!(
        frac_ids,
        vec![
            "allgood desc one",
            "bad_mid_recover",
            "bad_head",
            "short_read"
        ]
    );

    let frac0_out = tmp.path().join("frac0.fq");
    run_rk_ok(&[
        "filter-reads",
        "-d",
        db.to_str().unwrap(),
        "-i",
        fq.to_str().unwrap(),
        "-o",
        frac0_out.to_str().unwrap(),
        "--min-kmers",
        "0",
    ]);
    assert_eq!(parse_fastq_records(&fs::read(&frac0_out).unwrap()).len(), 9);

    // 4. Trim mode: exact KMC -t boundary sequences and truncated qualities.
    let trim_out = tmp.path().join("trim.fq");
    run_rk_ok(&[
        "filter-reads",
        "-d",
        db.to_str().unwrap(),
        "-i",
        fq.to_str().unwrap(),
        "-o",
        trim_out.to_str().unwrap(),
        "--trim",
        "--min-kmers",
        "1",
    ]);
    let trim_exp = [
        ("allgood desc one", "ACGTACGTACGT", "IIIIIIIIIIII"),
        ("bad_tail", "ACGTACGT", "JJJJJJJJ"),
        ("bad_mid_recover", "ACGTACGT", "IIIIIIII"),
        ("n_middle", "ACGTACGT", "IIIIIIII"),
        ("partial_min", "ACGTACG", "IIIIIII"),
        ("one_valid_win", "ACGTACG", "IIIIIII"),
    ];
    assert_eq!(
        parse_fastq_records(&fs::read(&trim_out).unwrap()),
        trim_exp
            .iter()
            .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
            .collect::<Vec<_>>()
    );

    // 5. Hard-mask mode: exact union-of-invalid-windows N coverage and original quality.
    let hm_out = tmp.path().join("hm.fq");
    run_rk_ok(&[
        "filter-reads",
        "-d",
        db.to_str().unwrap(),
        "-i",
        fq.to_str().unwrap(),
        "-o",
        hm_out.to_str().unwrap(),
        "--hard-mask",
    ]);
    let hm_exp = [
        ("allgood desc one", "ACGTACGTACGT", "IIIIIIIIIIII"),
        ("bad_tail", "ACNNNNNNNNNNNN", "JJJJJJJJJJJJJJ"),
        (
            "bad_mid_recover",
            "ACNNNNNNNNNNNNNNNNCGTACGT",
            "IIIIIIIIIIIIIIIIIIIIIIIII",
        ),
        ("bad_head", "NNNNNNNNNNNCGTACGT", "HHHHHHHHHHHHHHHHHH"),
        ("allbad", "NNNNNNNNNNNNNN", "!!!!!!!!!!!!!!"),
        ("short_read", "ACGTA", "IIIII"),
        ("n_middle", "ACNNNNNNNNNNNNNGT", "IIIIIIIIIIIIIIIII"),
        ("partial_min", "ANNNNNNNNNNNNG", "IIIIIIIIIIIIII"),
        ("one_valid_win", "ANNNNNNNNNNN", "IIIIIIIIIIII"),
    ];
    assert_eq!(
        parse_fastq_records(&fs::read(&hm_out).unwrap()),
        hm_exp
            .iter()
            .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
            .collect::<Vec<_>>()
    );

    // 6. Reference DB count threshold --db-min-count changes reference validity.
    let dbmin_strict = tmp.path().join("dbmin_strict.fq");
    run_rk_ok(&[
        "filter-reads",
        "-d",
        db.to_str().unwrap(),
        "-i",
        fq.to_str().unwrap(),
        "-o",
        dbmin_strict.to_str().unwrap(),
        "--db-min-count",
        "2",
        "--min-kmers",
        "5",
    ]);
    let strict_ids: Vec<String> = parse_fastq_records(&fs::read(&dbmin_strict).unwrap())
        .into_iter()
        .map(|r| r.0)
        .collect();
    assert!(!strict_ids.contains(&"allgood desc one".to_string()));
    let dbmin_loose = tmp.path().join("dbmin_loose.fq");
    run_rk_ok(&[
        "filter-reads",
        "-d",
        db.to_str().unwrap(),
        "-i",
        fq.to_str().unwrap(),
        "-o",
        dbmin_loose.to_str().unwrap(),
        "--min-kmers",
        "5",
    ]);
    let loose_ids: Vec<String> = parse_fastq_records(&fs::read(&dbmin_loose).unwrap())
        .into_iter()
        .map(|r| r.0)
        .collect();
    assert!(loose_ids.contains(&"allgood desc one".to_string()));
}

#[test]
fn filter_reads_formats_gz_no_clobber_usage_and_alt_dbs() {
    let tmp = tempfile::tempdir().unwrap();
    let db = build_ref7_db(tmp.path());
    let fa = fixtures().join("filter_reads.fa");

    // FASTA input defaults to FASTA output, preserving full header (id + description).
    let fa_out = tmp.path().join("out.fa");
    run_rk_ok(&[
        "filter-reads",
        "--database",
        db.to_str().unwrap(),
        "--input",
        fa.to_str().unwrap(),
        "--output",
        fa_out.to_str().unwrap(),
        "--min-kmers",
        "1",
        "--quiet",
    ]);
    let fa_txt = fs::read_to_string(&fa_out).unwrap();
    assert!(fa_txt.starts_with(">allgood desc one\nACGTACGTACGT\n"));
    assert!(fa_txt.contains(">bad_head\nTTTTTTACGTACGTACGT\n"));

    // Explicit fastq output from FASTA input + gzip output round-trip.
    let gz_out = tmp.path().join("out.fastq.gz");
    run_rk_ok(&[
        "filter-reads",
        "-d",
        db.to_str().unwrap(),
        "-i",
        fa.to_str().unwrap(),
        "-o",
        gz_out.to_str().unwrap(),
        "--output-format",
        "fastq",
        "--min-kmers",
        "1",
        "-q",
    ]);
    let mut gz_bytes = Vec::new();
    GzDecoder::new(fs::File::open(&gz_out).unwrap())
        .read_to_end(&mut gz_bytes)
        .unwrap();
    assert_eq!(parse_fastq_records(&gz_bytes).len(), 7);

    // BAM and SAM inputs to filter-reads produce FASTQ with quality lengths matching sequences.
    for ext in ["bam", "sam"] {
        let inp = fixtures().join(format!("sample_reads.{}", ext));
        let out_p = tmp.path().join(format!("filtered_from_bam_{}.fq", ext));
        run_rk_ok(&[
            "filter-reads",
            "-d",
            db.to_str().unwrap(),
            "-i",
            inp.to_str().unwrap(),
            "-o",
            out_p.to_str().unwrap(),
            "--min-kmers",
            "0",
            "-q",
        ]);
        let recs = parse_fastq_records(&fs::read(&out_p).unwrap());
        assert_eq!(recs.len(), 1012);
    }

    // --no-clobber on existing file -> rc=3 and leaves original bytes intact.
    let existing = tmp.path().join("existing.fq");
    fs::write(&existing, b"ORIGINAL").unwrap();
    let nc = run_rk(&[
        "filter-reads",
        "-d",
        db.to_str().unwrap(),
        "-i",
        fa.to_str().unwrap(),
        "-o",
        existing.to_str().unwrap(),
        "--no-clobber",
    ]);
    assert_eq!(
        nc.status.code(),
        Some(3),
        "stderr: {}",
        String::from_utf8_lossy(&nc.stderr)
    );
    assert_eq!(fs::read(&existing).unwrap(), b"ORIGINAL");

    // Omitting required --database -> clap exit code 2.
    assert_eq!(
        run_rk(&[
            "filter-reads",
            "-i",
            fa.to_str().unwrap(),
            "-o",
            tmp.path().join("x.fq").to_str().unwrap(),
        ])
        .status
        .code(),
        Some(2)
    );

    // Nonexistent --database path -> INPUT_INVALID rc=4.
    assert_eq!(
        run_rk(&[
            "filter-reads",
            "-d",
            tmp.path().join("missing_db.rkdb").to_str().unwrap(),
            "-i",
            fa.to_str().unwrap(),
            "-o",
            tmp.path().join("x2.fq").to_str().unwrap(),
        ])
        .status
        .code(),
        Some(4)
    );

    // Conflicting --trim and --hard-mask -> rc=2.
    assert_eq!(
        run_rk(&[
            "filter-reads",
            "-d",
            db.to_str().unwrap(),
            "-i",
            fa.to_str().unwrap(),
            "-o",
            tmp.path().join("x3.fq").to_str().unwrap(),
            "--trim",
            "--hard-mask",
        ])
        .status
        .code(),
        Some(2)
    );

    // Reference DB formats .jf and .kmc auto-detected with k/canonical read from headers.
    let ifix = fixtures();
    let jf_db = ifix.join("jf_k21_c.jf");
    let kmc_db = ifix.join("kmc_k21_c"); // prefix form
    let k21_fa = tmp.path().join("k21.fa");
    fs::write(&k21_fa, b">s1\nACGTACGTACGTACGTACGTACGTACGTAC\n").unwrap();
    for ref_db in [&jf_db, &kmc_db] {
        let o = tmp.path().join(format!(
            "alt_{}.fq",
            ref_db.file_name().unwrap().to_str().unwrap()
        ));
        let out = run_rk(&[
            "filter-reads",
            "-d",
            ref_db.to_str().unwrap(),
            "-i",
            k21_fa.to_str().unwrap(),
            "-o",
            o.to_str().unwrap(),
        ]);
        assert!(
            out.status.success(),
            "filter-reads on {:?} failed: {}",
            ref_db,
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("k=21 canonical=true"),
            "summary: {}",
            stderr
        );
    }
}

#[test]
fn filter_reads_canonical_db_flag_and_override() {
    let tmp = tempfile::tempdir().unwrap();
    let ref_fa = tmp.path().join("cref.fa");
    fs::write(&ref_fa, b">r\nACGTACGT\n").unwrap(); // canonical k=5 keys from ACGTACGT
    let cdb = tmp.path().join("cref.rkdb");
    run_rk_ok(&[
        "count",
        "-k",
        "5",
        "-C",
        "-i",
        ref_fa.to_str().unwrap(),
        "-o",
        cdb.to_str().unwrap(),
        "-q",
    ]);
    let infq = tmp.path().join("reads.fq");
    fs::write(&infq, b"@r1\nACGTAACGTA\n+\nIIIIIIIIII\n").unwrap();
    let out_fq = tmp.path().join("canon.fq");
    let o = run_rk(&[
        "filter-reads",
        "-d",
        cdb.to_str().unwrap(),
        "-i",
        infq.to_str().unwrap(),
        "-o",
        out_fq.to_str().unwrap(),
    ]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("k=5 canonical=true"), "summary: {}", stderr);
    assert!(stderr.contains("kept_reads=1"), "summary: {}", stderr);

    // --no-canonical override on reverse-complement-only match differs for asymmetric key:
    // ref only ACGTA canon is ACGTA (rc TACGT). Non-canonical read TACGT matches canonical key
    // in canonical mode, and only matches forward when forward ACGTA used. Use ACGTA non-canon DB
    // with -C vs --no-canonical to test canonicalization of query windows.
    let nc_ref = tmp.path().join("nc_ref.fa");
    fs::write(&nc_ref, b">r\nACGTA\n").unwrap();
    let ncdb = tmp.path().join("ncdb.rkdb");
    run_rk_ok(&[
        "count",
        "-k",
        "5",
        "-i",
        nc_ref.to_str().unwrap(),
        "-o",
        ncdb.to_str().unwrap(),
        "-q",
    ]);
    // Database stored key is forward ACGTA (canonical flag false). Query TACGT with -C
    // canonicalizes query to min(ACGTA, TACGT) = ACGTA and canonicalizes DB key (already ACGTA)
    // -> matches! Without -C (canonical=false from DB) forward TACGT != ACGTA -> no match.
    let qfq = tmp.path().join("q.fq");
    fs::write(&qfq, b"@q\nTACGT\n+\nIIIII\n").unwrap();
    let o_canon = tmp.path().join("q_canon.fq");
    run_rk_ok(&[
        "filter-reads",
        "-d",
        ncdb.to_str().unwrap(),
        "-i",
        qfq.to_str().unwrap(),
        "-o",
        o_canon.to_str().unwrap(),
        "-C",
        "--min-kmers",
        "1",
    ]);
    assert_eq!(parse_fastq_records(&fs::read(&o_canon).unwrap()).len(), 1);
    let o_nc = tmp.path().join("q_nc.fq");
    run_rk_ok(&[
        "filter-reads",
        "-d",
        ncdb.to_str().unwrap(),
        "-i",
        qfq.to_str().unwrap(),
        "-o",
        o_nc.to_str().unwrap(),
        "--min-kmers",
        "1",
    ]);
    assert_eq!(parse_fastq_records(&fs::read(&o_nc).unwrap()).len(), 0);
}
