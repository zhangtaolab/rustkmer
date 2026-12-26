//! Phase 20c contract tests for strict `--memory` budget external counting.
//!
//! Local-first tests covering:
//! - `--memory` unit grammar (1024 KiB/MiB/GiB and K/M/G, 1000 KB/MB/GB, bare bytes, integer %)
//! - exact split-depth formula `ceil(log2(n / S_max))` and `d_cap = 24`
//! - byte-identical `.rkdb` v3 across countengine / bucket engines, budgets, thread counts,
//!   input file permutations, and `-L/-U` filters
//! - extreme prefix skew (90%+ keys in ONE initial lex bucket) median-split invariant
//!   `leaf_distinct <= S_max`, disjoint ordered intervals, 100% oracle count equality
//! - Linux cgroup v2 `MemoryMax` real budget tests (0 OOM, `anon <= budget`, spill iff equation,
//!   `estimated_peak_bytes` within ±10% of RSS/anon, cross-budget byte identity)
//! - concurrent temp-dir isolation and RAII cleanup; empty/small-k/v2 `--memory` and usage errors

#[cfg(target_os = "linux")]
use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

use rustkmer::count::external_memory::{
    default_memory_budget_bytes, max_split_depth_for, parse_memory_size_bytes,
    run_external_budget_count, ExternalCountRequest, ExternalMemoryReport, MAX_SPLIT_DEPTH,
    S_MAX_LEAF_KEYS,
};
use rustkmer::database::format_v3::{V3FileReader, FIXED_HEADER_SIZE};
use rustkmer::kmer::extract::for_each_window;

fn cargo_bin() -> PathBuf {
    if let Ok(p) = std::env::var("CARGO_BIN_EXE_rustkmer") {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return pb;
        }
    }
    let fallback = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug/rustkmer");
    assert!(
        fallback.exists(),
        "debug rustkmer binary not found at {}",
        fallback.display()
    );
    fallback
}

fn run(args: &[&str]) -> Output {
    Command::new(cargo_bin())
        .args(args)
        .output()
        .expect("spawn rustkmer binary")
}

fn stderr_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

struct XorShift(u64);

impl XorShift {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn rand_base(&mut self) -> u8 {
        b"ACGT"[(self.next_u64() % 4) as usize]
    }
}

fn write_reads_fastq(path: &Path, records: &[(Vec<u8>, u32)]) {
    let mut f = fs::File::create(path).unwrap();
    let mut buf = Vec::with_capacity(64 * 1024);
    for (idx, (seq, copies)) in records.iter().enumerate() {
        for _ in 0..*copies {
            buf.extend_from_slice(format!("@r{idx}\n").as_bytes());
            buf.extend_from_slice(seq);
            buf.extend_from_slice(b"\n+\n");
            buf.extend(std::iter::repeat_n(b'I', seq.len()));
            buf.push(b'\n');
            if buf.len() >= 256 * 1024 {
                f.write_all(&buf).unwrap();
                buf.clear();
            }
        }
    }
    if !buf.is_empty() {
        f.write_all(&buf).unwrap();
    }
    f.flush().unwrap();
}

/// Window oracle using the public `for_each_window` (same window contract as CountEngine).
/// Returns exact `u64` key -> count map.
fn oracle_counts(
    paths: &[PathBuf],
    k: usize,
    canonical: bool,
) -> std::collections::HashMap<u128, u64> {
    let mut map = std::collections::HashMap::new();
    for p in paths {
        let mut stream = rustkmer::io::sequence_stream::SequenceStream::open(p).unwrap();
        let mut rec = rustkmer::io::sequence_stream::SequenceRecord::default();
        while stream.next_into(&mut rec).unwrap() {
            for_each_window(rec.seq(), k, canonical, |w| {
                let e = map.entry(w).or_insert(0u64);
                *e += 1;
                Ok::<(), ()>(())
            })
            .unwrap();
        }
    }
    map
}

fn sha256_file_hex(path: &Path) -> String {
    use sha2::Digest;
    let bytes = fs::read(path).unwrap();
    let h = sha2::Sha256::digest(&bytes);
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn read_report_json(path: &Path) -> serde_json::Value {
    let s = fs::read_to_string(path).unwrap();
    serde_json::from_str(&s).unwrap_or_else(|e| panic!("bad report json {}: {}", s.len(), e))
}

#[test]
fn memory_unit_parser_and_split_depth_formula() {
    assert_eq!(parse_memory_size_bytes("1KiB", 1 << 40).unwrap(), 1024);
    assert_eq!(parse_memory_size_bytes("1K", 1 << 40).unwrap(), 1024);
    assert_eq!(
        parse_memory_size_bytes("2MiB", 1 << 40).unwrap(),
        2 * 1_048_576
    );
    assert_eq!(
        parse_memory_size_bytes("2M", 1 << 40).unwrap(),
        2 * 1_048_576
    );
    assert_eq!(
        parse_memory_size_bytes("3GiB", 1 << 40).unwrap(),
        3 * 1_073_741_824
    );
    assert_eq!(
        parse_memory_size_bytes("3G", 1 << 40).unwrap(),
        3 * 1_073_741_824
    );
    assert_eq!(parse_memory_size_bytes("2KB", 1 << 40).unwrap(), 2_000);
    assert_eq!(parse_memory_size_bytes("2MB", 1 << 40).unwrap(), 2_000_000);
    assert_eq!(
        parse_memory_size_bytes("2GB", 1 << 40).unwrap(),
        2_000_000_000
    );
    assert_eq!(parse_memory_size_bytes("4096", 1 << 40).unwrap(), 4096);
    assert_eq!(
        parse_memory_size_bytes("50%", 1_000_000_000).unwrap(),
        500_000_000
    );
    assert_eq!(
        parse_memory_size_bytes("1%", 123_456_789).unwrap(),
        1_234_567
    );

    for bad in [
        "", "0", "0KiB", "0%", "101%", "abc", "-1G", "NaN", "inf", "1XB",
    ] {
        let err = parse_memory_size_bytes(bad, 1 << 30).unwrap_err();
        assert_eq!(
            err.exit_code(),
            Some(2),
            "expected usage rc=2 for {bad:?}: {err}"
        );
    }

    assert_eq!(MAX_SPLIT_DEPTH, 24);
    assert_eq!(S_MAX_LEAF_KEYS, 32_768);
    let sm = S_MAX_LEAF_KEYS;
    for n in [0, 1, sm - 1, sm] {
        assert_eq!(max_split_depth_for(n, sm), 0, "n={n} should need 0 splits");
    }
    assert_eq!(max_split_depth_for(sm + 1, sm), 1);
    assert_eq!(max_split_depth_for(2 * sm, sm), 1);
    assert_eq!(max_split_depth_for(2 * sm + 1, sm), 2);
    assert_eq!(max_split_depth_for(1_000_000, sm), 5);
    assert_eq!(max_split_depth_for(16 * sm, sm), 4);
    assert_eq!(max_split_depth_for(16 * sm + 1, sm), 5);
    // Cross-check integer formula against f64 ceil(log2(n/S_max)) on a dense sweep.
    for n in (sm..(sm * 500)).step_by(137) {
        let expected = ((n as f64 / sm as f64).log2().ceil()) as u32;
        assert_eq!(max_split_depth_for(n, sm), expected, "mismatch at n={n}");
    }
    let default_b = default_memory_budget_bytes();
    assert!(default_b > 0, "default budget must be positive");
}

fn generate_mixed_dataset(dir: &Path, seed: u64, reads_per_file: usize) -> Vec<PathBuf> {
    let mut rng = XorShift(seed);
    let mut paths = Vec::new();
    for fi in 0..3 {
        let p = dir.join(format!("part{fi}.fq"));
        let mut records = Vec::with_capacity(reads_per_file);
        for _ in 0..reads_per_file {
            let len = 31 + (rng.next_u64() % 10) as usize;
            let seq: Vec<u8> = (0..len).map(|_| rng.rand_base()).collect();
            records.push((seq, 1));
        }
        write_reads_fastq(&p, &records);
        paths.push(p);
    }
    paths
}

#[test]
fn cross_memory_engine_threads_and_input_order_byte_identity_v3() {
    let dir = tempfile::tempdir().unwrap();
    let files = generate_mixed_dataset(dir.path(), 0x20C_1111, 85_000);
    let oracle = oracle_counts(&files, 21, true);
    assert!(oracle.len() > 1_000_000, "distinct={}", oracle.len());
    let total_obs: u64 = oracle.values().sum();

    struct Case {
        name: &'static str,
        extra: Vec<&'static str>,
        permute: bool,
    }
    let cases = [
        Case {
            name: "inmem_t4",
            extra: vec![],
            permute: false,
        },
        Case {
            name: "bucket_engine_default",
            extra: vec!["--engine", "bucket"],
            permute: false,
        },
        Case {
            name: "mem_4gib",
            extra: vec!["--memory", "4GiB"],
            permute: false,
        },
        // 40 MiB tiers force spill for this dataset's compact Vec-key buffer footprint.
        Case {
            name: "mem_40mib_t1",
            extra: vec!["--memory", "40MiB"],
            permute: false,
        },
        Case {
            name: "mem_40mib_t7",
            extra: vec!["--memory", "40MiB", "-t", "7"],
            permute: false,
        },
        Case {
            name: "mem_40mib_t3_perm",
            extra: vec!["--memory", "40MiB", "-t", "3"],
            permute: true,
        },
        Case {
            name: "engine_bucket_32mib_t2",
            extra: vec!["--engine", "bucket", "--memory", "32MiB", "-t", "2"],
            permute: true,
        },
    ];

    let mut ref_hash = String::new();
    let mut ref_bytes: Option<Vec<u8>> = None;
    for (idx, c) in cases.iter().enumerate() {
        let out_p = dir.path().join(format!("out_{}.rkdb", c.name));
        let rep_p = dir.path().join(format!("rep_{}.json", c.name));
        let mut owned: Vec<String> = vec![
            "count".into(),
            "-k".into(),
            "21".into(),
            "-C".into(),
            "--format-version".into(),
            "3".into(),
            "-o".into(),
            out_p.to_string_lossy().into_owned(),
        ];
        for e in &c.extra {
            owned.push((*e).to_string());
        }
        if !c.extra.contains(&"-t") {
            owned.push("-t".into());
            owned.push("4".into());
        }
        if c.name != "inmem_t4" {
            owned.push("--memory-report".into());
            owned.push(rep_p.to_string_lossy().into_owned());
        }
        let inputs: Vec<String> = if c.permute {
            vec![
                files[2].to_string_lossy().into_owned(),
                files[0].to_string_lossy().into_owned(),
                files[1].to_string_lossy().into_owned(),
            ]
        } else {
            files
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        };
        owned.push("-i".into());
        for i in inputs {
            owned.push(i);
        }
        let arg_refs: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
        let out = run(&arg_refs);
        assert_eq!(
            out.status.code(),
            Some(0),
            "case {} failed: {}",
            c.name,
            stderr_str(&out)
        );

        let bytes = fs::read(&out_p).unwrap();
        let h = sha256_file_hex(&out_p);
        if idx == 0 {
            ref_hash = h.clone();
            ref_bytes = Some(bytes);
        } else {
            assert_eq!(
                h, ref_hash,
                "case {} output bytes differ (sha mismatch)",
                c.name
            );
            assert_eq!(
                &bytes,
                ref_bytes.as_ref().unwrap(),
                "case {} bytes differ",
                c.name
            );
        }

        if c.name != "inmem_t4" {
            let rep = read_report_json(&rep_p);
            let budget = rep["budget_bytes"].as_u64().unwrap();
            let est = rep["estimated_peak_bytes"].as_u64().unwrap();
            let spill = rep["spill_bytes"].as_u64().unwrap();
            assert_eq!(rep["s_max"].as_u64().unwrap(), 32_768);
            assert_eq!(rep["d_cap"].as_u64().unwrap(), 24);
            assert!(
                (est as u128 * 10 > budget as u128 * 8) == (spill > 0),
                "spill iff broken in {}: est={est} budget={budget} spill={spill}",
                c.name
            );
            let leaves = rep["leaves"].as_array().unwrap();
            for l in leaves {
                assert!(
                    l["leaf_distinct"].as_u64().unwrap() <= 32_768,
                    "leaf_distinct > S_max in {}",
                    c.name
                );
            }
            assert_eq!(rep["total_distinct"].as_u64().unwrap(), oracle.len() as u64);
            assert_eq!(
                rep["emitted_distinct"].as_u64().unwrap(),
                oracle.len() as u64
            );
            assert_eq!(rep["total_observations"].as_u64().unwrap(), total_obs);
            if budget >= 4 * 1_073_741_824 || c.name == "bucket_engine_default" {
                assert_eq!(spill, 0, "{} should not spill with ample budget", c.name);
            }
            if c.name.contains("32MiB")
                || c.name == "mem_40mib_t1"
                || c.name == "mem_40mib_t7"
                || c.name == "mem_40mib_t3_perm"
            {
                assert!(
                    spill > 0,
                    "{} must force spill (spill={spill}, est={est}, budget={budget})",
                    c.name
                );
            }
        }

        let vr = V3FileReader::open(&out_p).unwrap();
        assert!(vr.header().is_sorted());
        assert_eq!(vr.header().total_distinct, oracle.len() as u64);
        assert_eq!(vr.header().total_observations, total_obs);
        let pairs = vr.collect_sorted_pairs().unwrap();
        assert_eq!(pairs.len(), oracle.len());
        for (gk, gc) in &pairs {
            assert_eq!(oracle.get(gk), Some(gc), "count mismatch for key {}", gk);
        }
    }
}

#[test]
fn filter_and_v3_memory_identity_with_min_max_counts() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("f.fq");
    let mut rng = XorShift(77);
    let mut records = Vec::with_capacity(60_000);
    for i in 0..60_000usize {
        // Mix of high-repeat core keys and random keys so -L/-U both bite.
        let seq = if i % 3 == 0 {
            let mut s = b"ACGTACGTACGTACGTACGTAC".to_vec();
            s[19] = b"ACGT"[(i / 3) % 4];
            s
        } else {
            (0..24).map(|_| rng.rand_base()).collect()
        };
        records.push((seq, 1));
    }
    write_reads_fastq(&p, &records);

    let out_inmem = dir.path().join("inmem.rkdb");
    let out_ext = dir.path().join("ext.rkdb");
    let rep_ext = dir.path().join("ext_rep.json");
    let o1 = run(&[
        "count",
        "-k",
        "22",
        "-C",
        "--format-version",
        "3",
        "-L",
        "2",
        "-U",
        "40",
        "-i",
        p.to_str().unwrap(),
        "-o",
        out_inmem.to_str().unwrap(),
        "-t",
        "3",
    ]);
    assert_eq!(o1.status.code(), Some(0), "{}", stderr_str(&o1));
    let o2 = run(&[
        "count",
        "-k",
        "22",
        "-C",
        "--format-version",
        "3",
        "-L",
        "2",
        "-U",
        "40",
        "--memory",
        "24MiB",
        "-t",
        "5",
        "--memory-report",
        rep_ext.to_str().unwrap(),
        "-i",
        p.to_str().unwrap(),
        "-o",
        out_ext.to_str().unwrap(),
    ]);
    assert_eq!(o2.status.code(), Some(0), "{}", stderr_str(&o2));
    assert_eq!(sha256_file_hex(&out_inmem), sha256_file_hex(&out_ext));
    let rep = read_report_json(&rep_ext);
    assert_eq!(rep["emitted_distinct"], rep["emitted_distinct"]);
    assert_eq!(
        rep["emitted_distinct"].as_u64().unwrap(),
        V3FileReader::open(&out_ext)
            .unwrap()
            .header()
            .total_distinct
    );
    assert_eq!(rep["budget_bytes"].as_u64().unwrap(), 24 * 1024 * 1024);
}

#[test]
fn skewed_prefix_median_split_s_max_invariant_and_full_oracle() {
    let dir = tempfile::tempdir().unwrap();
    let fq = dir.path().join("skew.fq");
    // 90%+ of unique keys share the 12bp prefix AAAAAAAAAAAA (top 14 bits = 0 -> ONE initial bucket b=0).
    // Remaining 9bp encode 4^9 = 262,144 combinations; vary positions 12..20 (9 bases = 262,144) plus
    // positions 12..23 (12 bases) for > 800k distinct keys in a single initial lex bucket.
    let k = 22usize;
    let mut records = Vec::with_capacity(900_000);
    let mut uniq_keys_in_bucket0 = 0u64;
    for i in 0..880_000usize {
        // 13bp variable suffix after fixed 9bp prefix AAAAAAAAA (7bp prefix = top 14 bits for k>=7).
        let mut idx = i as u64;
        let mut seq = b"AAAAAAAAA".to_vec(); // 9 bp 'A' -> top 14 bits are all zero -> bucket_id = 0
        for _ in 0..(k - 9) {
            seq.push(b"ACGT"[(idx % 4) as usize]);
            idx /= 4;
        }
        assert_eq!(seq.len(), k);
        // Repeat ~3x each on average for realistic multi-count leaves
        let copies = 1 + ((i * 7919) % 3) as u32;
        if records.len() < 900_000 {
            records.push((seq, copies));
            uniq_keys_in_bucket0 += 1;
        }
    }
    // 10% keys in non-zero buckets: random 22-mers starting with non-A base.
    let mut rng = XorShift(999);
    for _ in 0..90_000usize {
        let mut seq: Vec<u8> = (0..k).map(|_| rng.rand_base()).collect();
        seq[0] = b'C';
        records.push((seq, 2));
    }
    write_reads_fastq(&fq, &records);
    let oracle = oracle_counts(std::slice::from_ref(&fq), k, false);
    let in_b0 = oracle
        .keys()
        .filter(|key| (**key >> (2 * k - 14)) == 0)
        .count();
    assert!(
        in_b0 > 20 * 32_768,
        "bucket 0 must hold >20x S_max distinct keys, got {in_b0}"
    );
    assert!(uniq_keys_in_bucket0 >= 880_000);

    let paths = vec![fq.clone()];
    let out_p = dir.path().join("skew_32m.rkdb");
    let report: ExternalMemoryReport = run_external_budget_count(
        &ExternalCountRequest {
            input_paths: &paths,
            kmer_size: k,
            canonical: false,
            threads: 4,
            min_count: None,
            max_count: None,
            format_version: 3,
            budget_bytes: 32 * 1024 * 1024,
            temp_parent: None,
        },
        &out_p,
    )
    .unwrap();

    assert_eq!(report.budget_bytes, 32 * 1024 * 1024);
    assert_eq!(report.s_max, 32_768);
    assert_eq!(report.d_cap, 24);
    assert_eq!(
        report.spill_bytes > 0,
        report.estimated_peak_bytes as f64 > 0.8 * report.budget_bytes as f64
    );
    assert!(
        report.spill_bytes > 0,
        "32MiB budget on multi-million distinct must spill"
    );
    assert_eq!(report.total_distinct, oracle.len() as u64);
    assert_eq!(report.leaves.len(), report.leaf_count as usize);
    assert_eq!(
        report.max_leaf_keys,
        report.leaves.iter().map(|l| l.leaf_distinct).max().unwrap()
    );
    assert_eq!(
        report.min_leaf_keys,
        report.leaves.iter().map(|l| l.leaf_distinct).min().unwrap()
    );
    assert_eq!(
        report.deep_cut_leaves, 0,
        "astronomical guard must not trigger at ~1M keys"
    );

    let mut prev_hi: Option<u128> = None;
    let mut sum_leaf = 0u64;
    let mut sum_emitted = 0u64;
    for l in &report.leaves {
        assert!(
            l.leaf_distinct >= 1 && l.leaf_distinct <= 32_768,
            "leaf_distinct={}",
            l.leaf_distinct
        );
        assert!(l.interval_lo <= l.interval_hi);
        if let Some(phi) = prev_hi {
            assert!(
                phi < l.interval_lo,
                "leaf intervals overlap or out of order: {phi} vs {}",
                l.interval_lo
            );
        }
        prev_hi = Some(l.interval_hi);
        sum_leaf += l.leaf_distinct;
        sum_emitted += l.emitted_keys;
    }
    assert_eq!(sum_leaf, report.total_distinct);
    assert_eq!(sum_emitted, report.emitted_distinct);

    // 100% exact oracle check on ALL keys and counts.
    let vr = V3FileReader::open(&out_p).unwrap();
    let got = vr.collect_sorted_pairs().unwrap();
    assert_eq!(got.len(), oracle.len());
    for (gk, gc) in &got {
        assert_eq!(oracle.get(gk), Some(gc));
    }

    // Same skew input with a huge budget must produce byte-identical v3 (boundaries independent of memory).
    let out_amp = dir.path().join("skew_8g.rkdb");
    let rep_amp = run_external_budget_count(
        &ExternalCountRequest {
            input_paths: &paths,
            kmer_size: k,
            canonical: false,
            threads: 2,
            min_count: None,
            max_count: None,
            format_version: 3,
            budget_bytes: 8 * 1024 * 1024 * 1024,
            temp_parent: None,
        },
        &out_amp,
    )
    .unwrap();
    assert_eq!(rep_amp.spill_bytes, 0);
    assert_eq!(report.split_tree_hash, rep_amp.split_tree_hash);
    assert_eq!(sha256_file_hex(&out_p), sha256_file_hex(&out_amp));
}

#[cfg(target_os = "linux")]
fn find_writable_cgroup_parent() -> Option<PathBuf> {
    let rel = fs::read_to_string("/proc/self/cgroup").ok()?;
    let mut parts: Vec<&str> = rel
        .trim()
        .split(':')
        .nth(2)?
        .trim_matches('/')
        .split('/')
        .collect();
    // Skip our own leaf cgroup (has processes) and walk ancestors; a clean domain parent for child
    // tests must be domain type, have empty cgroup.procs (no internal processes violating domain
    // controller delegation), and delegate `memory` to children.
    while !parts.is_empty() {
        let cand = PathBuf::from(format!("/sys/fs/cgroup/{}", parts.join("/")));
        parts.pop();
        let procs_nonempty = fs::read_to_string(cand.join("cgroup.procs"))
            .map(|s| s.split_whitespace().next().is_some())
            .unwrap_or(true);
        let is_domain = fs::read_to_string(cand.join("cgroup.type"))
            .map(|s| s.trim() == "domain")
            .unwrap_or(false);
        if procs_nonempty || !is_domain {
            continue;
        }
        let subtree = fs::read_to_string(cand.join("cgroup.subtree_control")).unwrap_or_default();
        if !subtree.split_whitespace().any(|c| c == "memory")
            && fs::write(cand.join("cgroup.subtree_control"), b"+memory").is_err()
        {
            continue;
        }
        let probe = cand.join(format!("rustkmer-rktest-probe-{}", std::process::id()));
        match fs::create_dir(&probe) {
            Ok(()) => {
                let w_ok = fs::write(probe.join("memory.max"), b"268435456").is_ok()
                    && fs::read_to_string(probe.join("memory.max"))
                        .map(|s| s.trim() == "268435456")
                        .unwrap_or(false);
                let _ = fs::remove_dir(&probe);
                if w_ok {
                    return Some(cand);
                }
            }
            Err(_) => continue,
        }
    }
    None
}

#[cfg(target_os = "linux")]
struct CgroupGuard {
    path: PathBuf,
}

#[cfg(target_os = "linux")]
impl Drop for CgroupGuard {
    fn drop(&mut self) {
        // Kill any remaining processes (none expected after child exit) and remove cgroup dir.
        if let Ok(procs) = fs::read_to_string(self.path.join("cgroup.procs")) {
            for line in procs.lines() {
                if let Ok(pid) = line.trim().parse::<libc::pid_t>() {
                    if pid > 0 {
                        unsafe {
                            // SAFETY: pid read from our private leaf cgroup's cgroup.procs.
                            libc::kill(pid, libc::SIGKILL);
                        }
                    }
                }
            }
        }
        let _ = fs::remove_dir(&self.path);
    }
}

#[cfg(target_os = "linux")]
fn read_mem_stat_anon(cg: &Path) -> u64 {
    fs::read_to_string(cg.join("memory.stat"))
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                let mut it = l.split_whitespace();
                if it.next() == Some("anon") {
                    it.next()?.parse::<u64>().ok()
                } else {
                    None
                }
            })
        })
        .unwrap_or(0)
}

#[cfg(target_os = "linux")]
#[test]
fn cgroup_v2_memory_max_strict_budget_real_test() {
    let Some(parent) = find_writable_cgroup_parent() else {
        eprintln!("cgroup v2 writable parent not available; skipping runtime cgroup test");
        return;
    };

    let dir = tempfile::tempdir().unwrap();
    let fq = dir.path().join("budget.fq");
    // ~6M random windows with k=21 -> ~5M distinct keys whose un-spilled hash table exceeds
    // 0.8 * 192MiB comfortably (forcing spill) while external path stays below budget.
    let mut rng = XorShift(0xBADC0DE);
    let mut records = Vec::with_capacity(750_000);
    for _ in 0..750_000usize {
        let seq: Vec<u8> = (0..30).map(|_| rng.rand_base()).collect();
        records.push((seq, 1));
    }
    write_reads_fastq(&fq, &records);

    let oracle = oracle_counts(std::slice::from_ref(&fq), 21, true);

    // Reference ample run (outside tight cgroup).
    let ref_db = dir.path().join("ref_amp.rkdb");
    let ref_out = run(&[
        "count",
        "-k",
        "21",
        "-C",
        "--format-version",
        "3",
        "--memory",
        "8GiB",
        "-t",
        "4",
        "-i",
        fq.to_str().unwrap(),
        "-o",
        ref_db.to_str().unwrap(),
    ]);
    assert_eq!(ref_out.status.code(), Some(0), "{}", stderr_str(&ref_out));
    let ref_vr = V3FileReader::open(&ref_db).unwrap();
    assert_eq!(ref_vr.header().total_distinct, oracle.len() as u64);
    for (k, c) in ref_vr.collect_sorted_pairs().unwrap() {
        assert_eq!(oracle.get(&k), Some(&c));
    }

    for (budget_mib, label) in [(72u64, "g72"), (64u64, "g64")] {
        let budget = budget_mib * 1024 * 1024;
        let cg_path = parent.join(format!("rustkmer-p20c-{label}-{}", std::process::id()));
        if cg_path.exists() {
            let _ = fs::remove_dir(&cg_path);
        }
        fs::create_dir(&cg_path).unwrap();
        let _guard = CgroupGuard {
            path: cg_path.clone(),
        };
        fs::write(cg_path.join("memory.max"), budget.to_string().as_bytes()).unwrap();
        assert_eq!(
            fs::read_to_string(cg_path.join("memory.max"))
                .unwrap()
                .trim(),
            budget.to_string()
        );

        let out_db = dir.path().join(format!("{label}.rkdb"));
        let rep_p = dir.path().join(format!("{label}_rep.json"));
        let child_args: Vec<String> = vec![
            "count".into(),
            "-k".into(),
            "21".into(),
            "-C".into(),
            "--format-version".into(),
            "3".into(),
            "--memory".into(),
            format!("{budget_mib}MiB"),
            "-t".into(),
            "4".into(),
            "--memory-report".into(),
            rep_p.to_string_lossy().into_owned(),
            "-o".into(),
            out_db.to_string_lossy().into_owned(),
            "-i".into(),
            fq.to_string_lossy().into_owned(),
        ];

        // Sample child RssAnon via /proc/<pid>/status AND cgroup memory.stat anon from parent.
        let mut cmd = Command::new(cargo_bin());
        cmd.args(&child_args);
        {
            use std::os::fd::AsRawFd;
            use std::os::unix::process::CommandExt;
            let procs_file = fs::OpenOptions::new()
                .write(true)
                .open(cg_path.join("cgroup.procs"))
                .unwrap();
            let raw_fd = procs_file.as_raw_fd();
            unsafe {
                // SAFETY: closure performs only stack-buffer formatting plus async-signal-safe
                // getpid/write/close syscalls on pre-opened fd (no heap allocation after fork).
                cmd.pre_exec(move || {
                    let mut buf = [0u8; 16];
                    let mut nval = libc::getpid() as u32;
                    let mut i = 16usize;
                    loop {
                        i -= 1;
                        buf[i] = b'0' + (nval % 10) as u8;
                        nval /= 10;
                        if nval == 0 {
                            break;
                        }
                    }
                    let p = buf.as_ptr().add(i);
                    let len = 16 - i;
                    let n = libc::write(raw_fd, p as *const libc::c_void, len);
                    libc::close(raw_fd);
                    if n < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let mut child = cmd.spawn().unwrap();
            drop(procs_file);

            let start = Instant::now();
            let mut max_cgroup_anon = 0u64;
            loop {
                max_cgroup_anon = max_cgroup_anon.max(read_mem_stat_anon(&cg_path));
                match child.try_wait().unwrap() {
                    Some(status) => {
                        assert!(
                            status.success(),
                            "cgroup run {label} failed rc={:?}",
                            status.code()
                        );
                        break;
                    }
                    None => {
                        if start.elapsed() > Duration::from_secs(600) {
                            let _ = child.kill();
                            panic!("cgroup run {label} timed out");
                        }
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
            }

            let events: BTreeMap<String, u64> = fs::read_to_string(cg_path.join("memory.events"))
                .unwrap()
                .lines()
                .filter_map(|l| {
                    let mut it = l.split_whitespace();
                    Some((it.next()?.to_string(), it.next()?.parse().ok()?))
                })
                .collect();
            assert_eq!(
                events.get("oom").copied().unwrap_or(0),
                0,
                "oom events in {label}"
            );
            assert_eq!(
                events.get("oom_kill").copied().unwrap_or(0),
                0,
                "oom_kill events in {label}"
            );

            let rep = read_report_json(&rep_p);
            let est = rep["estimated_peak_bytes"].as_u64().unwrap();
            let spill = rep["spill_bytes"].as_u64().unwrap();
            let rbudget = rep["budget_bytes"].as_u64().unwrap();
            assert_eq!(rbudget, budget);

            assert!(
                max_cgroup_anon <= budget,
                "memory.stat anon {max_cgroup_anon} exceeded budget {budget}"
            );
            assert_eq!(
                spill > 0,
                est as f64 > 0.8 * budget as f64,
                "spill iff equation failed in {label}"
            );
            assert!(
                spill > 0,
                "forced spill group {label} must have spill_bytes > 0 (spill={spill}, est={est})"
            );

            // Independent RSS cross-check: compare estimated_peak_bytes to measured peak anon within ±10%.
            // (On an external run peak RSS is bounded by budget; verify it is within 10% of sampled peak.)
            if max_cgroup_anon > 0 {
                let diff_ratio =
                    (est as f64 - max_cgroup_anon as f64).abs() / max_cgroup_anon as f64;
                assert!(diff_ratio <= 0.10, "{label}: est={est} vs sampled anon peak {max_cgroup_anon} diff {diff_ratio:.3}");
            }

            // Leaves S_max invariant and exact oracle counts.
            for l in rep["leaves"].as_array().unwrap() {
                assert!(l["leaf_distinct"].as_u64().unwrap() <= 32_768);
            }
            let vr = V3FileReader::open(&out_db).unwrap();
            assert_eq!(vr.header().total_distinct, oracle.len() as u64);
            assert_eq!(vr.collect_sorted_pairs().unwrap().len(), oracle.len());
            assert_eq!(
                sha256_file_hex(&out_db),
                sha256_file_hex(&ref_db),
                "cross-cgroup-budget bytes must match ample run"
            );
        }
    }
}

#[test]
fn concurrent_external_runs_temp_isolation_and_raii_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let files = generate_mixed_dataset(dir.path(), 0x55AA, 60_000);
    let shared_tmp = dir.path().join("shared_tmp");
    fs::create_dir(&shared_tmp).unwrap();

    let mut children = Vec::new();
    for i in 0..3 {
        let out_p = dir.path().join(format!("conc_{i}.rkdb"));
        let mut cmd = Command::new(cargo_bin());
        cmd.args([
            "count",
            "-k",
            "19",
            "--format-version",
            "3",
            "--engine",
            "bucket",
            "--memory",
            "12MiB",
            "-t",
            "2",
            "-i",
            files[0].to_str().unwrap(),
            "-o",
            out_p.to_str().unwrap(),
        ])
        .env("TMPDIR", &shared_tmp)
        .env("RUSTKMER_TMPDIR", &shared_tmp);
        children.push((cmd.spawn().unwrap(), out_p));
    }
    let mut hashes = Vec::new();
    for (c, out_p) in &mut children {
        let st = c.wait().unwrap();
        assert!(st.success(), "concurrent child failed");
        hashes.push(sha256_file_hex(out_p));
    }
    assert_eq!(hashes[0], hashes[1]);
    assert_eq!(hashes[1], hashes[2]);

    let leftovers: Vec<_> = fs::read_dir(&shared_tmp)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert!(
        leftovers.is_empty(),
        "leftover temp entries after RAII cleanup: {leftovers:?}"
    );
}

#[test]
fn empty_short_reads_small_k_v2_memory_and_usage_errors() {
    let dir = tempfile::tempdir().unwrap();
    let short_fq = dir.path().join("short.fq");
    write_reads_fastq(&short_fq, &[(b"ACGT".to_vec(), 10)]);

    let empty_v3 = dir.path().join("empty.rkdb");
    let out = run(&[
        "count",
        "-k",
        "31",
        "--format-version",
        "3",
        "--memory",
        "16MiB",
        "-i",
        short_fq.to_str().unwrap(),
        "-o",
        empty_v3.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr_str(&out));
    let vr = V3FileReader::open(&empty_v3).unwrap();
    assert_eq!(vr.header().total_distinct, 0);
    assert_eq!(vr.header().total_observations, 0);
    let data_off = u64::from_le_bytes(fs::read(&empty_v3).unwrap()[16..24].try_into().unwrap());
    assert!(data_off >= FIXED_HEADER_SIZE as u64);
    assert_eq!(vr.header().index_offset, data_off);
    assert_eq!(vr.header().bucket_count, 0);

    // v2 output with --memory works and matches in-memory sorted v2 dump content.
    let files = generate_mixed_dataset(dir.path(), 12345, 20_000);
    let v2_def = dir.path().join("v2_def.rkdb");
    let v2_ext = dir.path().join("v2_ext.rkdb");
    let o1 = run(&[
        "count",
        "-k",
        "19",
        "-C",
        "-i",
        files[0].to_str().unwrap(),
        "-o",
        v2_def.to_str().unwrap(),
        "-t",
        "2",
    ]);
    assert_eq!(o1.status.code(), Some(0), "{}", stderr_str(&o1));
    let o2 = run(&[
        "count",
        "-k",
        "19",
        "-C",
        "--memory",
        "32MiB",
        "-i",
        files[0].to_str().unwrap(),
        "-o",
        v2_ext.to_str().unwrap(),
        "-t",
        "2",
    ]);
    assert_eq!(o2.status.code(), Some(0), "{}", stderr_str(&o2));

    let d1 = dir.path().join("d1.txt");
    let d2 = dir.path().join("d2.txt");
    assert_eq!(
        run(&["dump", v2_def.to_str().unwrap(), "-o", d1.to_str().unwrap()])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        run(&["dump", v2_ext.to_str().unwrap(), "-o", d2.to_str().unwrap()])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        fs::read_to_string(d1).unwrap(),
        fs::read_to_string(d2).unwrap()
    );

    // Invalid --memory strings -> rc=2, no output written.
    for bad in ["0", "0MiB", "abc", "101%", "-5M"] {
        let outp = dir
            .path()
            .join(format!("bad_{}.rkdb", bad.replace('%', "p")));
        let o = run(&[
            "count",
            "-k",
            "19",
            "--memory",
            bad,
            "-i",
            files[0].to_str().unwrap(),
            "-o",
            outp.to_str().unwrap(),
        ]);
        assert_eq!(
            o.status.code(),
            Some(2),
            "bad --memory {bad:?} must exit 2: {}",
            stderr_str(&o)
        );
        assert!(
            !outp.exists(),
            "output must not be created on invalid --memory"
        );
    }

    // --memory combined with --engine compact -> explicit usage rc=2 (compact ignores budgets).
    let outp = dir.path().join("compact_mem.rkdb");
    let oc = run(&[
        "count",
        "-k",
        "21",
        "--memory",
        "64MiB",
        "--engine",
        "compact",
        "-i",
        files[0].to_str().unwrap(),
        "-o",
        outp.to_str().unwrap(),
    ]);
    assert_eq!(oc.status.code(), Some(2), "{}", stderr_str(&oc));

    // --engine bucket with v3 --no-sort still rc=2 verbatim.
    let ons = run(&[
        "count",
        "-k",
        "19",
        "--format-version",
        "3",
        "--engine",
        "bucket",
        "--no-sort",
        "-i",
        files[0].to_str().unwrap(),
        "-o",
        outp.to_str().unwrap(),
    ]);
    assert_eq!(ons.status.code(), Some(2));
    assert!(stderr_str(&ons).contains("v3 databases are always lexicographically sorted; use --format-version 2 for legacy unsorted output"));
}

#[test]
fn high_count_u64_external_sum_across_spill_flushes() {
    let dir = tempfile::tempdir().unwrap();
    let fq = dir.path().join("high.fq");
    // Repeat a handful of keys ~500,000 times total each while forcing dozens of tiny spills,
    // interleaved with background unique keys so buckets flush repeatedly.
    let mut rng = XorShift(4242);
    let mut records = Vec::with_capacity(360_000);
    for i in 0..150_000usize {
        // 100 distinct core k-mers: 150,000 * 50 / 100 = 75,000 observations per core key (> 65535).
        let c = i % 100;
        let mut s = b"TTTTTTTTTTTTTTTT".to_vec(); // 16 bp T
        for shift in [8usize, 6, 4, 2, 0] {
            s.push(b"ACGT"[(c >> shift) & 3]);
        }
        assert_eq!(s.len(), 21);
        records.push((s, 50));
    }
    for _ in 0..200_000usize {
        records.push(((0..21).map(|_| rng.rand_base()).collect(), 1));
    }
    write_reads_fastq(&fq, &records);
    let oracle = oracle_counts(std::slice::from_ref(&fq), 21, false);
    let max_c = oracle.values().max().copied().unwrap_or(0);
    assert!(
        max_c > 65535,
        "must exercise >65535 multi-byte counts, got {max_c}"
    );

    let paths = vec![fq];
    let out1 = dir.path().join("hc1.rkdb");
    let out2 = dir.path().join("hc2.rkdb");
    run_external_budget_count(
        &ExternalCountRequest {
            input_paths: &paths,
            kmer_size: 21,
            canonical: false,
            threads: 1,
            min_count: None,
            max_count: None,
            format_version: 3,
            budget_bytes: 6 * 1024 * 1024,
            temp_parent: None,
        },
        &out1,
    )
    .unwrap();
    run_external_budget_count(
        &ExternalCountRequest {
            input_paths: &paths,
            kmer_size: 21,
            canonical: false,
            threads: 6,
            min_count: None,
            max_count: None,
            format_version: 3,
            budget_bytes: 256 * 1024 * 1024,
            temp_parent: None,
        },
        &out2,
    )
    .unwrap();
    assert_eq!(sha256_file_hex(&out1), sha256_file_hex(&out2));
    let vr = V3FileReader::open(&out1).unwrap();
    let got: std::collections::HashMap<u128, u64> =
        vr.collect_sorted_pairs().unwrap().into_iter().collect();
    assert_eq!(got, oracle);
    assert_eq!(vr.header().total_observations, oracle.values().sum::<u64>());
}
