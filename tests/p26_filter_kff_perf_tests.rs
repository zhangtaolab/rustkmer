//! Self-contained offline tests for P26-2 `filter-reads` and KFF writer optimizations.
//!
//! Compares `execute_filter_reads` byte-for-byte against a naive, non-short-circuiting
//! reference implementation written directly from the documented semantics, and checks
//! `write_kff_file` (fast path, slow merge path, canonicalization, wide counters, empty input)
//! through `read_kff_pairs` and byte-identity between fast/slow paths.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use rustkmer::cli::commands::filter_reads::{execute_filter_reads, FilterReadsArgs};
use rustkmer::database::kff_format::{read_kff_pairs, write_kff_file};
use rustkmer::database::pairs_io::read_db_pairs_u64;
use rustkmer::database::text_reader::DbFormatArg;
use rustkmer::io::atomic::OverwritePolicy;

fn naive_encode_2bit(b: u8) -> Option<u128> {
    match b {
        b'A' | b'a' => Some(0),
        b'C' | b'c' => Some(1),
        b'G' | b'g' => Some(2),
        b'T' | b't' => Some(3),
        _ => None,
    }
}

fn naive_window_key(win: &[u8]) -> Option<u128> {
    let mut k = 0u128;
    for &b in win {
        k = (k << 2) | naive_encode_2bit(b)?;
    }
    Some(k)
}

fn naive_canon(key: u128, k: usize) -> u128 {
    let mut rc = 0u128;
    let mut x = key;
    for _ in 0..k {
        rc = (rc << 2) | (3 - (x & 3));
        x >>= 2;
    }
    key.min(rc)
}

fn naive_threshold(cutoff: f64, n_windows: usize) -> u64 {
    if cutoff < 1.0 {
        (n_windows as f64 * cutoff).floor() as u64
    } else {
        cutoff.floor() as u64
    }
}

struct NaiveRead {
    id: String,
    desc: Option<String>,
    seq: Vec<u8>,
    qual: Vec<u8>,
}

fn push_naive_record(
    out: &mut Vec<u8>,
    is_fasta: bool,
    id: &str,
    desc: Option<&str>,
    seq: &[u8],
    qual: &[u8],
) {
    out.push(if is_fasta { b'>' } else { b'@' });
    out.extend_from_slice(id.as_bytes());
    if let Some(d) = desc.filter(|s| !s.is_empty()) {
        out.push(b' ');
        out.extend_from_slice(d.as_bytes());
    }
    out.push(b'\n');
    out.extend_from_slice(seq);
    out.push(b'\n');
    if !is_fasta {
        out.extend_from_slice(b"+\n");
        if qual.len() == seq.len() {
            out.extend_from_slice(qual);
        } else {
            out.resize(out.len() + seq.len(), b'I');
        }
        out.push(b'\n');
    }
}

/// Straightforward oracle: compute per-window validity Vec, then apply drop/trim/hard-mask.
#[allow(clippy::too_many_arguments)]
fn naive_filter_bytes(
    reads: &[NaiveRead],
    k: usize,
    query_canonical: bool,
    db_path: &Path,
    db_min: u64,
    db_max: u64,
    min_cut: f64,
    max_cut: f64,
    mode_idx: usize, // 0 = drop, 1 = trim, 2 = hard-mask
    output_fasta: bool,
) -> Vec<u8> {
    let mut ref_keys: HashSet<u128> = HashSet::new();
    for (key, count) in read_db_pairs_u64(db_path).unwrap() {
        if count < db_min || count > db_max {
            continue;
        }
        let stored = if query_canonical {
            naive_canon(key, k)
        } else {
            key
        };
        ref_keys.insert(stored);
    }

    let mut out = Vec::new();
    for r in reads {
        let seq = &r.seq;
        let n_win = seq.len().saturating_sub(k - 1);
        let mut valid = vec![false; n_win];
        for (i, slot) in valid.iter_mut().enumerate() {
            if let Some(mut key) = naive_window_key(&seq[i..i + k]) {
                if query_canonical {
                    key = naive_canon(key, k);
                }
                *slot = ref_keys.contains(&key);
            }
        }
        let n_valid = valid.iter().filter(|&&v| v).count() as u64;
        let passes = n_valid >= naive_threshold(min_cut, n_win)
            && n_valid <= naive_threshold(max_cut, n_win);
        if mode_idx == 2 {
            let mut masked = seq.clone();
            for (i, &ok) in valid.iter().enumerate() {
                if !ok {
                    masked[i..i + k].fill(b'N');
                }
            }
            push_naive_record(
                &mut out,
                output_fasta,
                &r.id,
                r.desc.as_deref(),
                &masked,
                &r.qual,
            );
        } else if mode_idx == 1 {
            let first_inv = valid.iter().position(|&ok| !ok);
            let trim_len = match first_inv {
                Some(0) => 0,
                Some(i) => (i + k - 1).min(seq.len()),
                None => seq.len(),
            };
            let stub_drop = n_win > 0 && trim_len == 0;
            if !stub_drop && passes && trim_len > 0 {
                push_naive_record(
                    &mut out,
                    output_fasta,
                    &r.id,
                    r.desc.as_deref(),
                    &seq[..trim_len],
                    &r.qual[..r.qual.len().min(trim_len)],
                );
            }
        } else if passes {
            push_naive_record(
                &mut out,
                output_fasta,
                &r.id,
                r.desc.as_deref(),
                seq,
                &r.qual,
            );
        }
    }
    out
}

struct XorShift(u64);
impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn base(&mut self) -> u8 {
        b"ACGT"[(self.next() % 4) as usize]
    }
    fn seq(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.base()).collect()
    }
}

fn build_test_reads(k: usize, ref_keys: &[(u128, u64)], rng: &mut XorShift) -> Vec<NaiveRead> {
    let mut seqs: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![b'A'; k.saturating_sub(1)],
        vec![b'A'; k],
        vec![b'A'; k + 1],
        vec![b'A'; 3 * k + 5],
        vec![b'N'; 2 * k + 3],
        vec![b'a'; 2 * k + 2],
        b"ACGTNACGTNNNACGTACGTN".repeat(4),
        b"ACGTacgtNNacgtTGCA".repeat(5),
    ];
    // Planted valid windows separated by invalid stretches, N interruptions, etc.
    let keys: Vec<u128> = ref_keys.iter().map(|&(key, _)| key).collect();
    if !keys.is_empty() {
        for i in 0..8 {
            let mut s = Vec::new();
            for j in 0..30 {
                let key = keys[(i * 7 + j * 3) % keys.len()];
                if j % (i + 2) == 1 {
                    s.extend_from_slice(b"NCG");
                }
                for shift in (0..k).rev() {
                    let base = b"ACGT"[((key >> (2 * shift)) & 3) as usize];
                    s.push(base);
                }
            }
            seqs.push(s);
        }
    }
    for &len in &[k, k + 5, 4 * k, 6 * k] {
        seqs.push(rng.seq(len));
        let mut with_n = rng.seq(len + 7);
        for pos in (0..with_n.len()).step_by(k / 2 + 1) {
            with_n[pos] = b'N';
        }
        seqs.push(with_n);
    }

    seqs.into_iter()
        .enumerate()
        .map(|(i, seq)| {
            let qual: Vec<u8> = seq
                .iter()
                .map(|&b| if b == b'N' { b'#' } else { b'I' })
                .collect();
            NaiveRead {
                id: format!("r{i}"),
                desc: if i % 3 == 0 {
                    Some(format!("sample desc {i}"))
                } else {
                    None
                },
                seq,
                qual,
            }
        })
        .collect()
}

fn write_reads_fastx(dir: &Path, reads: &[NaiveRead], fasta: bool) -> PathBuf {
    let mut bytes = Vec::new();
    for r in reads {
        push_naive_record(&mut bytes, fasta, &r.id, r.desc.as_deref(), &r.seq, &r.qual);
    }
    let p = dir.join(if fasta { "in.fa" } else { "in.fq" });
    std::fs::write(&p, bytes).unwrap();
    p
}

fn sample_ref_keys(k: usize, rng: &mut XorShift) -> Vec<(u128, u64)> {
    let mask: u128 = if 2 * k >= 128 {
        u128::MAX
    } else {
        (1u128 << (2 * k)) - 1
    };
    let mut map: BTreeMap<u128, u64> = BTreeMap::new();
    for i in 0..300u64 {
        let key = rng.next() as u128 & mask;
        let count = [0u64, 1, 1, 2, 3, 5, 17, 100][(i % 8) as usize];
        map.insert(key, count);
    }
    map.into_iter().collect()
}

fn base_filter_args(db: &Path, input: &Path, output: &Path) -> FilterReadsArgs {
    FilterReadsArgs {
        database: db.to_path_buf(),
        input: input.to_path_buf(),
        output: output.to_path_buf(),
        kmer_length: None,
        canonical: false,
        no_canonical: false,
        db_min_count: 1,
        db_max_count: u64::MAX,
        min_kmers: 2.0,
        max_kmers: 1e9,
        trim: false,
        hard_mask: false,
        output_format: None,
        no_clobber: false,
        quiet: true,
        db_format: DbFormatArg::Auto,
    }
}

#[test]
fn filter_reads_matches_naive_reference_across_modes_and_thresholds() {
    let tmp = tempfile::tempdir().unwrap();
    let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
    let thresholds: [(f64, f64); 14] = [
        (0.0, 1e9),
        (2.0, 1e9),
        (0.5, 0.8),
        (0.1, 0.5),
        (0.8, 0.8),
        (0.0, 0.0),
        (0.5, 2.0),
        (1.0, 4.0),
        (3.0, 6.0),
        (2.0, 0.5),
        (0.0, 0.25),
        (1.0, 1.0),
        (0.75, 0.75),
        (5.0, 100.0),
    ];

    // (k, db_canonical, query_flag: 0=default, 1=canonical, 2=no_canonical, db_min, db_max, output_fasta, input_fasta)
    let configs: [(usize, bool, u8, u64, u64, bool, bool); 7] = [
        (7, true, 0, 1, u64::MAX, false, false),
        (7, false, 0, 2, 100, false, false),
        (7, false, 1, 1, u64::MAX, true, true), // non-canonical DB, canonical query -> load-side canon
        (7, true, 2, 1, 5, false, false),       // canonical DB, forced non-canonical query
        (32, true, 0, 1, u64::MAX, false, false), // u64 boundary mask k=32
        (33, true, 0, 2, 50, false, false),     // u128 path
        (64, false, 1, 1, 100, true, false),    // u128 full-width mask k=64, FASTA in -> FASTQ out
    ];

    for (cfg_idx, &(k, db_canonical, qflag, db_min, db_max, out_fasta, in_fasta)) in
        configs.iter().enumerate()
    {
        let sub = tmp.path().join(format!("cfg{cfg_idx}"));
        std::fs::create_dir_all(&sub).unwrap();
        let db_path = sub.join("ref.kff");
        let raw_ref = sample_ref_keys(k, &mut rng);
        write_kff_file(
            &db_path,
            k as u16,
            db_canonical,
            &raw_ref,
            OverwritePolicy::AllowOverwrite,
        )
        .unwrap();
        let (_, stored_pairs) = read_kff_pairs(&db_path).unwrap();
        let reads = build_test_reads(k, &stored_pairs, &mut rng);
        let input_path = write_reads_fastx(&sub, &reads, in_fasta);

        for (ti, &(mn, mx)) in thresholds.iter().enumerate() {
            for mode_idx in 0..3usize {
                let out_path = sub.join(format!("out_{ti}_{mode_idx}.fq"));
                let mut args = base_filter_args(&db_path, &input_path, &out_path);
                args.kmer_length = Some(k);
                args.db_min_count = db_min;
                args.db_max_count = db_max;
                args.min_kmers = mn;
                args.max_kmers = mx;
                args.canonical = qflag == 1;
                args.no_canonical = qflag == 2;
                args.trim = mode_idx == 1;
                args.hard_mask = mode_idx == 2;
                args.output_format = Some(if out_fasta { "fasta" } else { "fastq" }.to_string());
                execute_filter_reads(&args).unwrap();

                let query_canonical = if qflag == 1 {
                    true
                } else if qflag == 2 {
                    false
                } else {
                    db_canonical
                };
                let expected = naive_filter_bytes(
                    &reads,
                    k,
                    query_canonical,
                    &db_path,
                    db_min,
                    db_max,
                    mn,
                    mx,
                    mode_idx,
                    out_fasta,
                );
                let actual = std::fs::read(&out_path).unwrap();
                assert_eq!(
                    actual, expected,
                    "mismatch cfg {cfg_idx} k={k} thr=({mn},{mx}) mode={mode_idx}"
                );
            }
        }
    }
}

#[test]
fn kff_write_fast_slow_paths_and_wide_counters() {
    let tmp = tempfile::tempdir().unwrap();
    let mut rng = XorShift(0x1234_5678_9ABC_DEF1);

    // 1) Already-sorted canonical unique pairs (fast path), k=21.
    let k = 21usize;
    let mask = (1u128 << (2 * k)) - 1;
    let mut canon_map: BTreeMap<u128, u64> = BTreeMap::new();
    for i in 0..500u64 {
        let raw = rng.next() as u128 & mask;
        canon_map.insert(naive_canon(raw, k), i + 1);
    }
    let fast_in: Vec<(u128, u64)> = canon_map.into_iter().collect();
    let p_fast = tmp.path().join("fast.kff");
    write_kff_file(
        &p_fast,
        k as u16,
        true,
        &fast_in,
        OverwritePolicy::AllowOverwrite,
    )
    .unwrap();
    let (hdr_fast, got_fast) = read_kff_pairs(&p_fast).unwrap();
    assert_eq!(got_fast, fast_in);
    assert!(hdr_fast.canonical && hdr_fast.unique && hdr_fast.ordered);
    assert_eq!(hdr_fast.min_count, Some(1));
    assert_eq!(hdr_fast.max_count, Some(500));
    assert_eq!(hdr_fast.counter_size, 4);

    // Byte-identity: same data shuffled with zero-count entries and unsorted goes down slow path
    // and must produce byte-identical file when counts do not change.
    let mut shuffled: Vec<(u128, u64)> = fast_in.clone();
    for i in (1..shuffled.len()).rev() {
        let j = (rng.next() as usize) % (i + 1);
        shuffled.swap(i, j);
    }
    shuffled.push((12345, 0));
    let p_slow_same = tmp.path().join("slow_same.kff");
    write_kff_file(
        &p_slow_same,
        k as u16,
        true,
        &shuffled,
        OverwritePolicy::AllowOverwrite,
    )
    .unwrap();
    assert_eq!(
        std::fs::read(&p_fast).unwrap(),
        std::fs::read(&p_slow_same).unwrap(),
        "fast and slow paths must emit identical bytes for the same final set"
    );

    // 2) Duplicates requiring checked count sums + zero-count entries omitted.
    let dup_in = vec![
        (30u128, 0u64),
        (10, 3),
        (30, 7),
        (20, 5),
        (10, 4),
        (5, 0),
        (30, 1),
    ];
    let p_dup = tmp.path().join("dup.kff");
    write_kff_file(
        &p_dup,
        k as u16,
        false,
        &dup_in,
        OverwritePolicy::AllowOverwrite,
    )
    .unwrap();
    let (_, got_dup) = read_kff_pairs(&p_dup).unwrap();
    assert_eq!(got_dup, vec![(10, 7), (20, 5), (30, 8)]);

    // Overflow protection on duplicate merge.
    let ovf_in = vec![(7u128, u64::MAX), (7u128, 1u64)];
    let p_ovf = tmp.path().join("ovf.kff");
    assert!(write_kff_file(
        &p_ovf,
        k as u16,
        false,
        &ovf_in,
        OverwritePolicy::AllowOverwrite
    )
    .is_err());

    // 3) Non-canonical keys converted to canonical KFF (both strands merge together).
    let noncanon: Vec<(u128, u64)> = vec![
        (0b10_10_10_10, 4),
        (0b01_01_01_01, 6), // reverse complement of above -> same canonical k-mer
        (0b00_00_00_01, 9), // AAAA..T canonicalizes with its RC
    ];
    let p_nc = tmp.path().join("noncanon_out.kff");
    write_kff_file(&p_nc, 4, true, &noncanon, OverwritePolicy::AllowOverwrite).unwrap();
    let (hdr_nc, got_nc) = read_kff_pairs(&p_nc).unwrap();
    assert!(hdr_nc.canonical);
    let mut expect_nc: BTreeMap<u128, u64> = BTreeMap::new();
    for &(key, c) in &noncanon {
        *expect_nc.entry(naive_canon(key, 4)).or_insert(0) += c;
    }
    let expect_nc_vec: Vec<_> = expect_nc.into_iter().collect();
    assert_eq!(got_nc, expect_nc_vec);

    // 4) Wide counter path (> u32::MAX => counter_size 8).
    let wide_in = vec![
        (1u128, 3u64),
        (2u128, u64::from(u32::MAX) + 77),
        (9u128, 1u64 << 40),
    ];
    let p_wide = tmp.path().join("wide.kff");
    write_kff_file(
        &p_wide,
        k as u16,
        false,
        &wide_in,
        OverwritePolicy::AllowOverwrite,
    )
    .unwrap();
    let (hdr_wide, got_wide) = read_kff_pairs(&p_wide).unwrap();
    assert_eq!(hdr_wide.counter_size, 8);
    assert_eq!(hdr_wide.min_count, Some(3));
    assert_eq!(hdr_wide.max_count, Some(1u64 << 40));
    assert_eq!(got_wide, wide_in);

    // 5) Empty input -> min_count=1, max_count=u32::MAX footer defaults, zero records.
    let p_empty = tmp.path().join("empty.kff");
    write_kff_file(
        &p_empty,
        k as u16,
        false,
        &[],
        OverwritePolicy::AllowOverwrite,
    )
    .unwrap();
    let (hdr_empty, got_empty) = read_kff_pairs(&p_empty).unwrap();
    assert!(got_empty.is_empty());
    assert_eq!(hdr_empty.total_kmers, 0);
    assert_eq!(hdr_empty.min_count, Some(1));
    assert_eq!(hdr_empty.max_count, Some(u64::from(u32::MAX)));
}

#[test]
fn read_db_pairs_u64_kff_preserves_sorted_unique_nonzero_contract() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("pairs.kff");
    // Duplicate keys + zero counts on input; writer merges, and pair reader returns strict order.
    let input = vec![(50u128, 2u64), (10, 1), (50, 3), (99, 0), (2, 8)];
    write_kff_file(&p, 5, false, &input, OverwritePolicy::AllowOverwrite).unwrap();
    let pairs = read_db_pairs_u64(&p).unwrap();
    assert_eq!(pairs, vec![(2, 8), (10, 1), (50, 5)]);
}
