//! End-to-end verification of the P26-1 binned large-k engine and adaptive RKDBK1 widths.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use flate2::write::GzEncoder;
use flate2::Compression;
use rustkmer::hash::CountFilter;
use rustkmer::largek::count::count_largek_paths;
use rustkmer::largek::{BigKmer, LargeKReader, LARGEK_HEADER_LEN, LARGEK_MAGIC};

const RK: &str = env!("CARGO_BIN_EXE_rustkmer");

struct SplitMix64(u64);
impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

fn run_rk(args: &[&str]) -> Output {
    Command::new(RK)
        .args(args)
        .output()
        .expect("spawn rustkmer")
}

fn assert_ok(out: &Output, label: &str) {
    assert!(
        out.status.success(),
        "{label} failed: status={:?}\nstderr={}\nstdout={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
}

fn make_reads(seed: u64, n_reads: usize, k: usize) -> Vec<Vec<u8>> {
    let mut rng = SplitMix64(seed);
    let mut reads = Vec::with_capacity(n_reads);
    for i in 0..n_reads {
        let len = k + 30 + (rng.next() % 120) as usize;
        let mut s = Vec::with_capacity(len + 8);
        // Reuse short repeated motif chunks so many k-mers collide and counts exceed 1.
        let motif_start = (i % 12) * 7;
        for pos in 0..len {
            if (i + pos) % 97 == 0 {
                s.push(if pos % 2 == 0 { b'N' } else { b'n' });
            } else {
                let c = b"ACGTacgt"[(motif_start + pos * 3 + (pos / 17)) % 8];
                s.push(c);
            }
        }
        reads.push(s);
    }
    reads
}

fn naive_reference(
    reads: &[Vec<u8>],
    k: usize,
    canonical: bool,
    min_count: Option<u64>,
    max_count: Option<u64>,
) -> Vec<(BigKmer, u64)> {
    let mut map: HashMap<BigKmer, u64> = HashMap::new();
    for r in reads {
        let mut start = 0usize;
        for i in 0..=r.len() {
            let valid = i < r.len()
                && matches!(r[i], b'A' | b'a' | b'C' | b'c' | b'G' | b'g' | b'T' | b't');
            if !valid {
                if i - start >= k {
                    for ws in start..=(i - k) {
                        let key = BigKmer::from_acgt_bytes(&r[ws..ws + k]).unwrap();
                        let key = if canonical { key.canonical_key(k) } else { key };
                        *map.entry(key).or_insert(0) += 1;
                    }
                }
                start = i + 1;
            }
        }
    }
    let mut v: Vec<(BigKmer, u64)> = map
        .into_iter()
        .filter(|(_, c)| {
            if let Some(m) = min_count {
                if *c < m {
                    return false;
                }
            }
            if let Some(m) = max_count {
                if *c > m {
                    return false;
                }
            }
            true
        })
        .collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

fn write_fastq(path: &Path, reads: &[Vec<u8>]) {
    let mut f = std::fs::File::create(path).unwrap();
    for (i, r) in reads.iter().enumerate() {
        writeln!(f, "@read{i} desc").unwrap();
        // Multi-line FASTQ wrapping (hard line breaks mid-sequence are not valid
        // single-record FASTQ; wrap sequence in two lines via standard 2-line or
        // keep full sequence per line and multi-line FASTA separately).
        writeln!(f, "{}", String::from_utf8_lossy(r)).unwrap();
        writeln!(f, "+").unwrap();
        writeln!(f, "{}", "I".repeat(r.len())).unwrap();
    }
}

fn write_fasta(path: &Path, reads: &[Vec<u8>]) {
    let mut f = std::fs::File::create(path).unwrap();
    for (i, r) in reads.iter().enumerate() {
        writeln!(f, ">seq{i}").unwrap();
        let mid = r.len() / 2;
        writeln!(f, "{}", String::from_utf8_lossy(&r[..mid])).unwrap();
        writeln!(f, "{}", String::from_utf8_lossy(&r[mid..])).unwrap();
    }
}

fn write_fasta_gz(path: &Path, reads: &[Vec<u8>]) {
    let mut plain = Vec::new();
    for (i, r) in reads.iter().enumerate() {
        plain.extend_from_slice(format!(">seq{i}\n").as_bytes());
        let mid = r.len() / 2;
        plain.extend_from_slice(&r[..mid]);
        plain.push(b'\n');
        plain.extend_from_slice(&r[mid..]);
        plain.push(b'\n');
    }
    let f = std::fs::File::create(path).unwrap();
    let mut enc = GzEncoder::new(f, Compression::fast());
    enc.write_all(&plain).unwrap();
    enc.finish().unwrap();
}

#[test]
fn binned_matches_naive_across_k_and_formats() {
    let dir = tempfile::tempdir().unwrap();
    for &k in &[65usize, 100, 128, 160, 176, 200, 256] {
        for &canonical in &[true, false] {
            let reads = make_reads(0xABC0 + k as u64, 160, k);
            let fa = dir.path().join(format!("in_{k}_{canonical}.fa"));
            write_fasta(&fa, &reads);
            let expected = naive_reference(&reads, k, canonical, None, None);

            let lib_pairs = count_largek_paths(
                std::slice::from_ref(&fa),
                k,
                canonical,
                4,
                &CountFilter::new(None, None),
            )
            .unwrap();
            assert_eq!(
                lib_pairs, expected,
                "lib mismatch k={k} canonical={canonical}"
            );

            let out_db = dir.path().join(format!("out_{k}_{canonical}.rkdb"));
            let k_str = k.to_string();
            let mut args = vec![
                "count",
                "-k",
                &k_str,
                "-t",
                "4",
                "-i",
                fa.to_str().unwrap(),
                "-o",
                out_db.to_str().unwrap(),
            ];
            if canonical {
                args.push("-C");
            }
            let out = run_rk(&args);
            assert_ok(&out, "count fasta");
            let reader = LargeKReader::open(&out_db).unwrap();
            let pairs = reader.to_sorted_pairs().unwrap();
            assert_eq!(pairs, expected, "db mismatch k={k} canonical={canonical}");
            let max_c = expected.iter().map(|x| x.1).max().unwrap_or(0);
            let expected_cw = if max_c <= 255 {
                1
            } else if max_c <= 65535 {
                2
            } else {
                4
            };
            assert_eq!(reader.count_bytes(), expected_cw);
            let expected_size = LARGEK_HEADER_LEN as u64
                + expected.len() as u64 * ((2 * k).div_ceil(8) as u64 + expected_cw as u64);
            assert_eq!(reader.file_size(), expected_size);
        }
    }

    // Multi-line FASTA wrapping vs FASTQ vs gzip must produce identical counts.
    let k = 100usize;
    let reads = make_reads(0x5555, 200, k);
    let fq = dir.path().join("in.fq");
    let fa_wrap = dir.path().join("wrap.fa");
    let fa_gz = dir.path().join("in.fa.gz");
    write_fastq(&fq, &reads);
    write_fasta(&fa_wrap, &reads);
    write_fasta_gz(&fa_gz, &reads);

    let expected = naive_reference(&reads, k, true, None, None);
    for (idx, inp) in [&fq, &fa_wrap, &fa_gz].iter().enumerate() {
        let out_db = dir.path().join(format!("fmt_{idx}.rkdb"));
        assert_ok(
            &run_rk(&[
                "count",
                "-k",
                "100",
                "-C",
                "-i",
                inp.to_str().unwrap(),
                "-o",
                out_db.to_str().unwrap(),
            ]),
            "count format",
        );
        let r = LargeKReader::open(&out_db).unwrap();
        assert_eq!(r.to_sorted_pairs().unwrap(), expected, "format idx={idx}");
    }
}

#[test]
fn min_max_count_filter_and_thread_determinism() {
    let dir = tempfile::tempdir().unwrap();
    let k = 100usize;
    let reads = make_reads(0x7777, 120, k);
    let fq = dir.path().join("in.fq");
    write_fastq(&fq, &reads);

    let expected = naive_reference(&reads, k, true, Some(3), Some(8));
    let out_db = dir.path().join("filtered.rkdb");
    assert_ok(
        &run_rk(&[
            "count",
            "-k",
            "100",
            "-C",
            "-L",
            "3",
            "-U",
            "8",
            "-i",
            fq.to_str().unwrap(),
            "-o",
            out_db.to_str().unwrap(),
        ]),
        "filtered count",
    );
    let r = LargeKReader::open(&out_db).unwrap();
    assert_eq!(r.to_sorted_pairs().unwrap(), expected);

    // Threads 1 vs 8 must produce byte-for-byte identical files.
    let db_t1 = dir.path().join("t1.rkdb");
    let db_t8 = dir.path().join("t8.rkdb");
    for (t, path) in [("1", &db_t1), ("8", &db_t8)] {
        assert_ok(
            &run_rk(&[
                "count",
                "-k",
                "128",
                "-C",
                "-t",
                t,
                "-i",
                fq.to_str().unwrap(),
                "-o",
                path.to_str().unwrap(),
            ]),
            "thread determinism count",
        );
    }
    assert_eq!(
        std::fs::read(&db_t1).unwrap(),
        std::fs::read(&db_t8).unwrap()
    );
}

#[test]
fn query_batch_sequence_merge_and_legacy_compatibility() {
    let dir = tempfile::tempdir().unwrap();
    let k = 65usize;
    let reads = make_reads(0x9999, 150, k);
    let half = reads.len() / 2;
    let fq1 = dir.path().join("p1.fq");
    let fq2 = dir.path().join("p2.fq");
    write_fastq(&fq1, &reads[..half]);
    write_fastq(&fq2, &reads[half..]);
    let db1 = dir.path().join("d1.rkdb");
    let db2 = dir.path().join("d2.rkdb");
    let merged = dir.path().join("merged.rkdb");
    let union_db = dir.path().join("union.rkdb");
    for (inp, out) in [(&fq1, &db1), (&fq2, &db2)] {
        assert_ok(
            &run_rk(&[
                "count",
                "-k",
                "65",
                "-C",
                "-i",
                inp.to_str().unwrap(),
                "-o",
                out.to_str().unwrap(),
            ]),
            "partial count",
        );
    }
    assert_ok(
        &run_rk(&[
            "merge",
            "-i",
            db1.to_str().unwrap(),
            db2.to_str().unwrap(),
            "-o",
            merged.to_str().unwrap(),
        ]),
        "merge",
    );
    assert_ok(
        &run_rk(&[
            "count",
            "-k",
            "65",
            "-C",
            "-i",
            fq1.to_str().unwrap(),
            "-i",
            fq2.to_str().unwrap(),
            "-o",
            union_db.to_str().unwrap(),
        ]),
        "union count",
    );
    assert_eq!(
        std::fs::read(&merged).unwrap(),
        std::fs::read(&union_db).unwrap(),
        "merge output must be byte-identical to union count"
    );

    let r = LargeKReader::open(&union_db).unwrap();
    let pairs = r.to_sorted_pairs().unwrap();
    let map: HashMap<BigKmer, u64> = pairs.iter().copied().collect();
    let present: Vec<BigKmer> = pairs.iter().take(10).map(|x| x.0).collect();

    // Positional query.
    let mut qargs = vec!["query", union_db.to_str().unwrap()];
    let mut dna_args: Vec<String> = present.iter().map(|key| key.to_dna_string(k)).collect();
    for d in &dna_args {
        qargs.push(d);
    }
    let qout = run_rk(&qargs);
    assert_ok(&qout, "positional query");
    let qlines: Vec<&str> = std::str::from_utf8(&qout.stdout).unwrap().lines().collect();
    assert_eq!(qlines.len(), dna_args.len());
    for (line, key) in qlines.iter().zip(&present) {
        assert_eq!(*line, format!("{}\t{}", key.to_dna_string(k), map[key]));
    }

    // Batch query (-b).
    let batch_file = dir.path().join("batch.txt");
    let mut bf = std::fs::File::create(&batch_file).unwrap();
    for key in &present {
        writeln!(bf, "{}", key.to_dna_string(k)).unwrap();
    }
    drop(bf);
    let bout = run_rk(&[
        "query",
        union_db.to_str().unwrap(),
        "-b",
        batch_file.to_str().unwrap(),
    ]);
    assert_ok(&bout, "batch query");
    let blines: Vec<&str> = std::str::from_utf8(&bout.stdout).unwrap().lines().collect();
    assert_eq!(blines.len(), present.len());

    // Sequence query (-s).
    let s_db = dir.path().join("s_seq.fa");
    std::fs::write(
        &s_db,
        format!(
            ">s\n{}\n",
            reads[0].iter().map(|b| *b as char).collect::<String>()
        ),
    )
    .unwrap();
    let sout = run_rk(&[
        "query",
        union_db.to_str().unwrap(),
        "-s",
        s_db.to_str().unwrap(),
    ]);
    assert_ok(&sout, "sequence query -s");
    assert!(String::from_utf8_lossy(&sout.stdout).lines().count() > 0);
    dna_args.clear();

    // Hand-crafted legacy 8-byte-count container (byte 12 = 0) must still read & query.
    let legacy_path = dir.path().join("legacy.rkdb");
    let kb = 2 * k / 8 + usize::from(2 * k % 8 != 0);
    let mut raw = Vec::new();
    raw.extend_from_slice(&LARGEK_MAGIC);
    raw.extend_from_slice(&(k as u16).to_le_bytes());
    raw.push(1);
    raw.push(1);
    raw.extend_from_slice(&0u32.to_le_bytes());
    raw.extend_from_slice(&(pairs.len() as u64).to_le_bytes());
    for (key, c) in &pairs {
        raw.extend_from_slice(&key.to_be_bytes_compact(kb));
        raw.extend_from_slice(&c.to_le_bytes());
    }
    std::fs::write(&legacy_path, raw).unwrap();
    let legacy_reader = LargeKReader::open(&legacy_path).unwrap();
    assert_eq!(legacy_reader.count_bytes(), 8);
    assert_eq!(legacy_reader.to_sorted_pairs().unwrap(), pairs);
    let lq = run_rk(&[
        "query",
        legacy_path.to_str().unwrap(),
        &present[0].to_dna_string(k),
    ]);
    assert_ok(&lq, "legacy query");
    assert_eq!(
        String::from_utf8_lossy(&lq.stdout).trim(),
        format!("{}\t{}", present[0].to_dna_string(k), map[&present[0]])
    );

    // `dump -o file` round-trip sanity.
    let dump_file: PathBuf = dir.path().join("dump.tsv");
    assert_ok(
        &run_rk(&[
            "dump",
            union_db.to_str().unwrap(),
            "-o",
            dump_file.to_str().unwrap(),
        ]),
        "dump to file",
    );
    let dump_text = std::fs::read_to_string(&dump_file).unwrap();
    assert_eq!(
        dump_text.lines().filter(|l| !l.starts_with('#')).count(),
        pairs.len()
    );
}
