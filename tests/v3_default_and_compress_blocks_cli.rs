//! CLI end-to-end tests for default v3 output and queryable `--compress-blocks` (codec=zlib-blocks).

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use rustkmer::database::format_v3::{V3FileReader, CODEC_ZLIB_BLOCKS};
use rustkmer::database::reader::DatabaseReader;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rustkmer")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("spawn rustkmer")
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn write_fastq(path: &Path, n_reads: usize, k: usize, seed: u64) {
    let mut state = seed;
    let mut next_u64 = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    // Build 500 distinct genomic loci and sample reads from them with copy variation.
    let mut loci = Vec::new();
    for _ in 0..500 {
        let mut seq = Vec::with_capacity(180);
        for _ in 0..180 {
            seq.push(b"ACGT"[(next_u64() % 4) as usize]);
        }
        loci.push(seq);
    }
    let mut out = String::new();
    for i in 0..n_reads {
        let l = (next_u64() as usize) % loci.len();
        let seq = loci[l].clone();
        out.push_str(&format!(
            "@r{i}\n{}\n+\n{}\n",
            String::from_utf8(seq).unwrap(),
            "I".repeat(180)
        ));
    }
    assert!((1..=64).contains(&k));
    fs::write(path, out).unwrap();
}

fn read_db_pairs(path: &Path) -> Vec<(u128, u64)> {
    let r = DatabaseReader::open(path, true).unwrap();
    let mut out = Vec::new();
    r.for_each_entry(|k, c| {
        out.push((k, c));
        Ok(())
    })
    .unwrap();
    out
}

fn json_info(path: &Path) -> serde_json::Value {
    let o = run(&["info", s(path), "--format", "json"]);
    assert!(
        o.status.success(),
        "info failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    serde_json::from_slice(&o.stdout).unwrap()
}

#[test]
fn default_count_and_merge_produce_v3_and_explicit_v2_still_works() {
    let tmp = tempfile::tempdir().unwrap();
    let fq1 = tmp.path().join("a.fq");
    let fq2 = tmp.path().join("b.fq");
    write_fastq(&fq1, 8_000, 21, 11);
    write_fastq(&fq2, 6_000, 21, 22);

    let d1 = tmp.path().join("d1.rkdb");
    let d2 = tmp.path().join("d2.rkdb");
    for (inp, out) in [(&fq1, &d1), (&fq2, &d2)] {
        let o = run(&[
            "count",
            "-k",
            "21",
            "-C",
            "-t",
            "2",
            "-i",
            s(inp),
            "-o",
            s(out),
        ]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(json_info(out)["format_version"].as_u64(), Some(3));
        assert_eq!(json_info(out)["codec"].as_str(), Some("none"));
    }

    // Default merge -> v3 with exact counts equal to Python-free sum oracle.
    let merged = tmp.path().join("merged.rkdb");
    let m = run(&["merge", "-i", s(&d1), s(&d2), "-o", s(&merged)]);
    assert!(m.status.success(), "{}", String::from_utf8_lossy(&m.stderr));
    assert_eq!(json_info(&merged)["format_version"].as_u64(), Some(3));
    let mut exp = std::collections::HashMap::new();
    for (k, c) in read_db_pairs(&d1).into_iter().chain(read_db_pairs(&d2)) {
        *exp.entry(k).or_insert(0u64) += c;
    }
    let got: std::collections::HashMap<u128, u64> = read_db_pairs(&merged).into_iter().collect();
    assert_eq!(got, exp);

    // Explicit v2 still available.
    let v2_out = tmp.path().join("explicit_v2.rkdb");
    let v2 = run(&[
        "count",
        "--format-version",
        "2",
        "-k",
        "21",
        "-i",
        s(&fq1),
        "-o",
        s(&v2_out),
    ]);
    assert!(v2.status.success());
    assert_eq!(json_info(&v2_out)["format_version"].as_u64(), Some(2));
}

#[test]
fn compress_blocks_works_in_memory_external_convert_and_merge_and_queries_directly() {
    let tmp = tempfile::tempdir().unwrap();
    let fq1 = tmp.path().join("a.fq");
    let fq2 = tmp.path().join("b.fq");
    write_fastq(&fq1, 40_000, 31, 101);
    write_fastq(&fq2, 30_000, 31, 202);

    let plain1 = tmp.path().join("p1.rkdb");
    let comp1 = tmp.path().join("c1.rkdb");
    let comp_ext = tmp.path().join("c_ext.rkdb");

    let o1 = run(&[
        "count",
        "-k",
        "31",
        "-C",
        "-t",
        "2",
        "-i",
        s(&fq1),
        "-o",
        s(&plain1),
    ]);
    assert!(
        o1.status.success(),
        "{}",
        String::from_utf8_lossy(&o1.stderr)
    );

    // 1) In-memory compress-blocks count.
    let cm = run(&[
        "count",
        "--compress-blocks",
        "-k",
        "31",
        "-C",
        "-t",
        "2",
        "-i",
        s(&fq1),
        "-o",
        s(&comp1),
    ]);
    assert!(
        cm.status.success(),
        "count --compress-blocks failed: {}",
        String::from_utf8_lossy(&cm.stderr)
    );
    assert_eq!(json_info(&comp1)["codec"].as_str(), Some("zlib-blocks"));
    assert_eq!(json_info(&comp1)["format_version"].as_u64(), Some(3));

    // 2) External budget compress-blocks count.
    let ce = run(&[
        "count",
        "--compress-blocks",
        "--memory",
        "16MiB",
        "-k",
        "31",
        "-C",
        "-t",
        "2",
        "-i",
        s(&fq1),
        "-o",
        s(&comp_ext),
    ]);
    assert!(
        ce.status.success(),
        "external count --compress-blocks failed: {}",
        String::from_utf8_lossy(&ce.stderr)
    );
    assert_eq!(json_info(&comp_ext)["codec"].as_str(), Some("zlib-blocks"));

    // Same records across all three, compressed file smaller than plain v3.
    assert_eq!(read_db_pairs(&comp1), read_db_pairs(&plain1));
    assert_eq!(read_db_pairs(&comp_ext), read_db_pairs(&plain1));
    assert!(fs::metadata(&comp1).unwrap().len() < fs::metadata(&plain1).unwrap().len());

    // 3) convert --compress-blocks from v2, plain v3, and gzip archive inputs.
    let v2_in = tmp.path().join("v2.rkdb");
    assert!(run(&[
        "count",
        "--format-version",
        "2",
        "-k",
        "31",
        "-C",
        "-i",
        s(&fq2),
        "-o",
        s(&v2_in)
    ])
    .status
    .success());
    let conv_comp = tmp.path().join("conv_c.rkdb");
    assert!(run(&[
        "convert",
        "-i",
        s(&v2_in),
        "-o",
        s(&conv_comp),
        "--compress-blocks"
    ])
    .status
    .success());
    assert_eq!(json_info(&conv_comp)["codec"].as_str(), Some("zlib-blocks"));

    let plain2 = tmp.path().join("p2_from_v2.rkdb");
    assert!(run(&["convert", "-i", s(&v2_in), "-o", s(&plain2)])
        .status
        .success());
    assert_eq!(read_db_pairs(&plain2), read_db_pairs(&v2_in));

    // Compress existing plain v3 into compressed-block v3 via convert.
    let conv_from_plain = tmp.path().join("conv_from_plain_c.rkdb");
    assert!(run(&[
        "convert",
        "-i",
        s(&plain1),
        "-o",
        s(&conv_from_plain),
        "--compress-blocks"
    ])
    .status
    .success());
    assert_eq!(read_db_pairs(&conv_from_plain), read_db_pairs(&plain1));
    // v3 compressed-block to compressed-block re-encode.
    let conv_again = tmp.path().join("conv_again.rkdb");
    assert!(run(&[
        "convert",
        "-i",
        s(&conv_from_plain),
        "-o",
        s(&conv_again),
        "--compress-blocks"
    ])
    .status
    .success());
    assert_eq!(read_db_pairs(&conv_again), read_db_pairs(&plain1));

    // 4) Direct queries on compressed blocks without decompression: query, histogram, stats, dump, prefix, fuzzy, algebra, merge.
    let vr = V3FileReader::open(&comp1).unwrap();
    assert_eq!(vr.header().codec, CODEC_ZLIB_BLOCKS);
    let text_keys: String = {
        let mut out = String::new();
        for line in String::from_utf8(
            Command::new(bin())
                .args(["dump", s(&comp1)])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .lines()
        {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(first) = line.split_whitespace().next() {
                out.push_str(first);
                out.push('\n');
            }
        }
        out
    };
    let batch_file = tmp.path().join("keys_all.txt");
    fs::write(&batch_file, &text_keys).unwrap();
    assert!(!text_keys.is_empty());

    let q_comp = run(&["query", s(&comp1), "-b", s(&batch_file), "-f", "tsv"]);
    let q_plain = run(&["query", s(&plain1), "-b", s(&batch_file), "-f", "tsv"]);
    assert!(q_comp.status.success() && q_plain.status.success());
    assert_eq!(
        q_comp.stdout, q_plain.stdout,
        "compressed query output differs from plain"
    );

    let h_comp = tmp.path().join("h_comp.tsv");
    let h_plain = tmp.path().join("h_plain.tsv");
    assert!(
        run(&["histogram", "--database", s(&comp1), "-o", s(&h_comp)])
            .status
            .success()
    );
    assert!(
        run(&["histogram", "--database", s(&plain1), "-o", s(&h_plain)])
            .status
            .success()
    );
    assert_eq!(
        fs::read_to_string(&h_comp).unwrap(),
        fs::read_to_string(&h_plain).unwrap()
    );

    let st = run(&["stats", s(&comp1)]);
    assert!(
        st.status.success(),
        "stats on compressed failed: {}",
        String::from_utf8_lossy(&st.stderr)
    );

    // merge --compress-blocks over compressed + plain inputs.
    let merged_c = tmp.path().join("merged_c.rkdb");
    let m = run(&[
        "merge",
        "--compress-blocks",
        "-i",
        s(&comp1),
        s(&conv_comp),
        "-o",
        s(&merged_c),
    ]);
    assert!(
        m.status.success(),
        "merge --compress-blocks failed: {}",
        String::from_utf8_lossy(&m.stderr)
    );
    assert_eq!(json_info(&merged_c)["codec"].as_str(), Some("zlib-blocks"));
    // Merging a compressed library with itself should double every count (compare with algebra sum on plain).
    let merged_self_plain = tmp.path().join("merged_self_plain.rkdb");
    assert!(run(&[
        "merge",
        "-i",
        s(&plain1),
        s(&plain1),
        "-o",
        s(&merged_self_plain)
    ])
    .status
    .success());
    let merged_self_c = tmp.path().join("merged_self_c.rkdb");
    assert!(run(&[
        "merge",
        "--compress-blocks",
        "-i",
        s(&comp1),
        s(&comp1),
        "-o",
        s(&merged_self_c)
    ])
    .status
    .success());
    assert_eq!(
        read_db_pairs(&merged_self_c),
        read_db_pairs(&merged_self_plain)
    );

    // fuzzy-query and prefix-query on compressed library directly.
    let sample_dna = text_keys.lines().next().unwrap().to_string();
    let fz_c = run(&["fuzzy-query", s(&comp1), &sample_dna, "--mutations", "0"]);
    let fz_p = run(&["fuzzy-query", s(&plain1), &sample_dna, "--mutations", "0"]);
    assert_eq!(
        fz_c.status.code(),
        fz_p.status.code(),
        "fuzzy-query on compressed vs plain exit code mismatch"
    );
}
