//! Phase 20d contract tests: v3 embedded build parameters / input SHA-256 TLV provenance,
//! `lineage-audit` embedded SHA-256 first-check with sampling fallback, and round-trip invariants.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use rustkmer::database::format_v3::{write_v3_from_pairs, V3FileReader, TAG_BUILD_PARAMS};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn rk(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustkmer"))
        .args(args)
        .output()
        .expect("spawn rustkmer")
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn s_json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout not valid JSON ({e}); rc={:?}\nstdout={}\nstderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn make_fastq(path: &Path, seed: u64, n_reads: usize, len: usize) {
    let mut state = seed | 1;
    let mut next_u64 = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let bases = b"ACGT";
    // Draw from a finite motif pool so k-mers recur ~n_reads/200 times (well above T=max(2,m_db)),
    // giving non-vacuous KMV content-sampling power on cross-sample swaps.
    let templates: Vec<Vec<u8>> = (0..200)
        .map(|_| {
            (0..len)
                .map(|_| bases[(next_u64() % 4) as usize])
                .collect::<Vec<u8>>()
        })
        .collect();
    let mut out = String::new();
    for r in 0..n_reads {
        let tpl = &templates[(next_u64() as usize) % templates.len()];
        out.push_str(&format!("@read_{r}\n"));
        for &b in tpl {
            out.push(b as char);
        }
        out.push_str("\n+\n");
        for _ in 0..len {
            out.push('I');
        }
        out.push('\n');
    }
    fs::write(path, out).unwrap();
}

fn run_pipeline(
    fq: &Path,
    v3_db: &Path,
    k: usize,
    canonical: bool,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = v3_db.parent().unwrap();
    let k_s = k.to_string();
    let mut cargs = vec![
        "count",
        "-k",
        k_s.as_str(),
        "-i",
        s(fq),
        "-o",
        s(v3_db),
        "--format-version",
        "3",
        "-t",
        "2",
    ];
    if canonical {
        cargs.push("-C");
    }
    let co = rk(&cargs);
    assert!(
        co.status.success(),
        "count v3 failed: {}",
        String::from_utf8_lossy(&co.stderr)
    );

    let hist = dir.join(format!(
        "{}.hist.txt",
        v3_db.file_name().unwrap().to_string_lossy()
    ));
    let ho = rk(&["histogram", "--database", s(v3_db), "-o", s(&hist)]);
    assert!(
        ho.status.success(),
        "histogram failed: {}",
        String::from_utf8_lossy(&ho.stderr)
    );

    let stats = dir.join(format!(
        "{}.stats.json",
        v3_db.file_name().unwrap().to_string_lossy()
    ));
    let fs_args = vec![
        "fastq-stats",
        "-k",
        k_s.as_str(),
        "-i",
        s(fq),
        "-o",
        s(&stats),
    ];
    let so = rk(&fs_args);
    assert!(
        so.status.success(),
        "fastq-stats failed: {}",
        String::from_utf8_lossy(&so.stderr)
    );
    (stats, hist)
}

fn run_lineage(stats: &Path, db: &Path, hist: &Path, out: &Path, extra: &[&str]) -> Output {
    let mut args = vec![
        "lineage-audit",
        "--fastq-stats",
        s(stats),
        "--database",
        s(db),
        "--histogram",
        s(hist),
        "-o",
        s(out),
    ];
    args.extend_from_slice(extra);
    rk(&args)
}

fn sha256_file_hex(path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}

fn hex32(b: &[u8; 32]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn v3_build_params_tlv_records_input_sha256_and_all_content_params() {
    let tmp = tempfile::tempdir().unwrap();
    let fq = tmp.path().join("sample_a.fq");
    make_fastq(&fq, 42, 600, 60);
    let db = tmp.path().join("a_v3.rkdb");
    let k_s = "19";
    let co = rk(&[
        "count",
        "-k",
        k_s,
        "-i",
        s(&fq),
        "-o",
        s(&db),
        "--format-version",
        "3",
        "-L",
        "2",
        "-t",
        "3",
        "-C",
    ]);
    assert!(
        co.status.success(),
        "count failed: {}",
        String::from_utf8_lossy(&co.stderr)
    );

    let reader = V3FileReader::open(&db).expect("open v3");
    let meta = reader.metadata();
    assert_eq!(meta.kmer_size, 19);
    assert!(meta.canonical);
    assert_eq!(meta.min_count, Some(2));
    assert_eq!(
        meta.producer, "count",
        "count-produced v3 must tag producer=count"
    );

    let expected_sha = sha256_file_hex(&fq);
    let got_shas: Vec<String> = meta
        .input_digests
        .iter()
        .map(|d| hex32(&d.sha256))
        .collect();
    assert!(
        got_shas.contains(&expected_sha),
        "embedded digests {got_shas:?} must contain input sha {expected_sha}"
    );
    assert_eq!(meta.input_digests[0].size, fs::metadata(&fq).unwrap().len());

    // TAG_BUILD_PARAMS (0x0019) must be encoded in the on-disk RKMT section and validate header consistency.
    let raw = fs::read(&db).unwrap();
    let meta_off = u64::from_le_bytes(raw[32..40].try_into().unwrap()) as usize;
    assert_eq!(&raw[meta_off..meta_off + 4], b"RKMT");
    let n_tags = u16::from_le_bytes(raw[meta_off + 6..meta_off + 8].try_into().unwrap()) as usize;
    let mut pos = meta_off + 12;
    let mut found_bp: Option<Vec<u8>> = None;
    let mut bp_pos = None;
    for _ in 0..n_tags {
        let tag = u16::from_le_bytes(raw[pos..pos + 2].try_into().unwrap());
        let vlen = u32::from_le_bytes(raw[pos + 2..pos + 6].try_into().unwrap()) as usize;
        if tag == TAG_BUILD_PARAMS {
            assert_eq!(TAG_BUILD_PARAMS, 0x0019);
            found_bp = Some(raw[pos + 6..pos + 6 + vlen].to_vec());
            bp_pos = Some((pos + 6, vlen));
        }
        pos += 6 + vlen;
    }
    let bp_bytes = found_bp.expect("TAG_BUILD_PARAMS 0x0019 present in RKMT TLV");
    let bp: Value = serde_json::from_slice(&bp_bytes).unwrap();
    assert_eq!(bp["kmer_size"], 19);
    assert_eq!(bp["canonical"], true);
    assert_eq!(bp["min_count"], 2);
    assert_eq!(bp["max_count"], Value::Null);
    assert_eq!(bp["producer"], "count");

    // info JSON surfaces build_params and producer.
    let info = rk(&["info", s(&db), "--format", "json"]);
    assert!(
        info.status.success(),
        "info failed: {}",
        String::from_utf8_lossy(&info.stderr)
    );
    let ij = s_json(&info);
    assert_eq!(ij["build_params"]["kmer_size"], 19);
    assert_eq!(ij["producer"], "count");

    // Corrupting TAG_BUILD_PARAMS kmer_size in place must be rejected on open.
    let (bp_val_off, bp_len) = bp_pos.unwrap();
    let mut corrupt = raw.clone();
    let slot = &mut corrupt[bp_val_off..bp_val_off + bp_len];
    // Replace producer string with a shorter/different value keeping byte length? Instead tamper kmer_size digits:
    let needle = b"\"kmer_size\":19";
    let idx = slot
        .windows(needle.len())
        .position(|w| w == needle)
        .expect("kmer_size field in tag");
    slot[idx + needle.len() - 1] = b'8';
    let bad = tmp.path().join("bad_bp.rkdb");
    fs::write(&bad, &corrupt).unwrap();
    assert!(
        V3FileReader::open(&bad).is_err(),
        "V3FileReader::open must reject TAG_BUILD_PARAMS kmer_size disagreeing with header"
    );
    let io = rk(&["info", s(&bad)]);
    assert_ne!(io.status.code(), Some(0));
}

#[test]
fn lineage_audit_prefers_embedded_sha256_and_keeps_sampling_fallback() {
    for canonical in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let fa = tmp.path().join("A.fq");
        let fb = tmp.path().join("B.fq");
        make_fastq(&fa, 1111, 2000, 60);
        make_fastq(&fb, 9999, 2000, 60);
        let db_a_v3 = tmp.path().join(format!("a_v3_{canonical}.rkdb"));
        let db_a_v2 = tmp.path().join(format!("a_v2_{canonical}.rkdb"));
        let (sa, ha) = run_pipeline(&fa, &db_a_v3, 19, canonical);

        let c2 = if canonical { vec!["-C"] } else { vec![] };
        let mut v2_args = vec![
            "count",
            "--format-version",
            "2",
            "-k",
            "19",
            "-i",
            s(&fa),
            "-o",
            s(&db_a_v2),
        ];
        v2_args.extend(c2.clone());
        assert!(rk(&v2_args).status.success());

        // 1) Positive lineage on v3: embedded sha256 checked and matches.
        let out1 = tmp.path().join("pos1.json");
        let o1 = run_lineage(&sa, &db_a_v3, &ha, &out1, &["--expected-reads", "2000"]);
        assert!(
            o1.status.success(),
            "positive v3 lineage failed: {}",
            String::from_utf8_lossy(&o1.stderr)
        );
        let j1: Value = serde_json::from_slice(&fs::read(&out1).unwrap()).unwrap();
        assert_eq!(j1["status"], "pass");
        assert_eq!(j1["provenance"]["decision_source"], "embedded_sha256");
        assert_eq!(j1["provenance"]["sha256_match"], true);
        assert_eq!(j1["checks"]["content_sample_identity_matches"], true);
        assert!(j1["content_identity"]["indistinguishability_boundary"]
            .as_str()
            .unwrap()
            .contains("SAME genome"));

        // 2) Same file renamed/copied in another directory: byte content identical -> sha256 matches.
        let copy_dir = tmp.path().join("renamed_copy_dir");
        fs::create_dir_all(&copy_dir).unwrap();
        let renamed = copy_dir.join("totally_different_name_reads.fastq");
        fs::copy(&fa, &renamed).unwrap();
        let sc = tmp.path().join("copy_stats.json");
        assert!(
            rk(&["fastq-stats", "-k", "19", "-i", s(&renamed), "-o", s(&sc)])
                .status
                .success()
        );
        let out2 = tmp.path().join("pos_copy.json");
        let o2 = run_lineage(&sc, &db_a_v3, &ha, &out2, &["--expected-reads", "2000"]);
        assert!(
            o2.status.success(),
            "renamed/copied same file must pass via sha256: {}",
            String::from_utf8_lossy(&o2.stderr)
        );
        let j2: Value = serde_json::from_slice(&fs::read(&out2).unwrap()).unwrap();
        assert_eq!(j2["provenance"]["decision_source"], "embedded_sha256");
        assert_eq!(j2["provenance"]["sha256_match"], true);

        // 3) Foreign input_file_sha256 (from B) with FORGED A sample keys: pure sampling would pass 100%,
        // but embedded SHA-256 first-check must reject with rc=4!
        let sa_json: Value = serde_json::from_slice(&fs::read(&sa).unwrap()).unwrap();
        let sb_p = tmp.path().join("b_stats.json");
        assert!(
            rk(&["fastq-stats", "-k", "19", "-i", s(&fb), "-o", s(&sb_p)])
                .status
                .success()
        );
        let sb_json: Value = serde_json::from_slice(&fs::read(&sb_p).unwrap()).unwrap();
        let mut forged = sa_json.clone();
        forged["input_file_sha256"] = sb_json["input_file_sha256"].clone();
        if let Some(pf) = forged.get_mut("per_file").and_then(Value::as_array_mut) {
            for entry in pf {
                entry["input_file_sha256"] = sb_json["input_file_sha256"].clone();
            }
        }
        let forged_path = tmp.path().join("forged_foreign_sha.json");
        fs::write(&forged_path, serde_json::to_vec_pretty(&forged).unwrap()).unwrap();
        let out3 = tmp.path().join("forged_res.json");
        let o3 = run_lineage(
            &forged_path,
            &db_a_v3,
            &ha,
            &out3,
            &["--expected-reads", "2000"],
        );
        assert_eq!(
            o3.status.code(),
            Some(4),
            "foreign sha256 must fail rc=4 even with valid sampling keys: {}",
            String::from_utf8_lossy(&o3.stderr)
        );
        let j3: Value = serde_json::from_slice(&fs::read(&out3).unwrap()).unwrap();
        assert_eq!(j3["status"], "fail");
        assert_eq!(j3["provenance"]["sha256_match"], false);
        assert_eq!(j3["provenance"]["decision_source"], "embedded_sha256");
        assert_eq!(j3["checks"]["content_sample_identity_matches"], false);
        assert!(!j3["diagnostics"].as_array().unwrap().is_empty());

        // Also strip per_file and test top-level-only legacy stats JSON without sha256 -> sampling fallback passes.
        let mut legacy_json = sa_json.clone();
        legacy_json
            .as_object_mut()
            .unwrap()
            .remove("input_file_sha256");
        legacy_json.as_object_mut().unwrap().remove("per_file");
        let legacy_p = tmp.path().join("legacy_stats.json");
        fs::write(&legacy_p, serde_json::to_vec(&legacy_json).unwrap()).unwrap();
        let out4 = tmp.path().join("legacy_res.json");
        let o4 = run_lineage(
            &legacy_p,
            &db_a_v3,
            &ha,
            &out4,
            &["--expected-reads", "2000"],
        );
        assert!(
            o4.status.success(),
            "missing sha256 falls back to sampling: {}",
            String::from_utf8_lossy(&o4.stderr)
        );
        let j4: Value = serde_json::from_slice(&fs::read(&out4).unwrap()).unwrap();
        assert_eq!(j4["provenance"]["decision_source"], "sampling_fallback");
        assert!(j4["provenance"]["sha256_match"].is_null());

        // 4) v2 database always uses sampling fallback even when fastq-stats has input_file_sha256.
        let out5 = tmp.path().join("v2_res.json");
        let o5 = run_lineage(&sa, &db_a_v2, &ha, &out5, &["--expected-reads", "2000"]);
        assert!(
            o5.status.success(),
            "v2 fallback lineage failed: {}",
            String::from_utf8_lossy(&o5.stderr)
        );
        let j5: Value = serde_json::from_slice(&fs::read(&out5).unwrap()).unwrap();
        assert_eq!(j5["provenance"]["decision_source"], "sampling_fallback");
        assert!(j5["provenance"]["sha256_match"].is_null());

        // 5) convert v2->v3 (producer="convert", digests are of .rkdb input, not FASTQ) falls back to sampling.
        let db_conv = tmp.path().join(format!("conv_{canonical}.v3.rkdb"));
        let cv = rk(&[
            "convert",
            "-i",
            s(&db_a_v2),
            "-o",
            s(&db_conv),
            "--format-version",
            "3",
        ]);
        assert!(
            cv.status.success(),
            "convert v2->v3 failed: {}",
            String::from_utf8_lossy(&cv.stderr)
        );
        let out6 = tmp.path().join("conv_res.json");
        let o6 = run_lineage(&sa, &db_conv, &ha, &out6, &["--expected-reads", "2000"]);
        assert!(
            o6.status.success(),
            "convert-produced v3 falls back to sampling and passes: {}",
            String::from_utf8_lossy(&o6.stderr)
        );
        let j6: Value = serde_json::from_slice(&fs::read(&out6).unwrap()).unwrap();
        assert_eq!(j6["provenance"]["decision_source"], "sampling_fallback");

        // Fallback on cross-sample content swap must still reject rc=4.
        let sb_p = tmp.path().join("b_stats2.json");
        assert!(
            rk(&["fastq-stats", "-k", "19", "-i", s(&fb), "-o", s(&sb_p)])
                .status
                .success()
        );
        let mut cross_legacy = serde_json::from_slice::<Value>(&fs::read(&sb_p).unwrap()).unwrap();
        cross_legacy
            .as_object_mut()
            .unwrap()
            .remove("input_file_sha256");
        cross_legacy.as_object_mut().unwrap().remove("per_file");
        let cross_p = tmp.path().join("cross_legacy.json");
        fs::write(&cross_p, serde_json::to_vec(&cross_legacy).unwrap()).unwrap();
        let out7 = tmp.path().join("cross_res.json");
        let o7 = run_lineage(
            &cross_p,
            &db_a_v3,
            &ha,
            &out7,
            &["--expected-reads", "2000"],
        );
        assert_eq!(
            o7.status.code(),
            Some(4),
            "cross-sample swap must still fail in sampling fallback"
        );
    }
}

#[test]
fn convert_fixed_point_and_cross_thread_identity_hold_with_build_params_tlv() {
    let tmp = tempfile::tempdir().unwrap();
    let mut inputs = Vec::new();
    for i in 0..3 {
        let f = tmp.path().join(format!("in_{i}.fa"));
        let mut text = String::new();
        for r in 0..300 {
            let seq: String = (0..45)
                .map(|j| b"ACGT"[(i * 131 + r * 17 + j * 7) % 4] as char)
                .collect();
            text.push_str(&format!(">s{r}\n{seq}\n"));
        }
        fs::write(&f, text).unwrap();
        inputs.push(f);
    }
    let mut outs = Vec::new();
    for (idx, t) in ["1", "4", "8"].iter().enumerate() {
        let out = tmp.path().join(format!("o_{idx}.rkdb"));
        let mut args = vec!["count", "-k", "17", "-C", "-L", "2", "-U", "50"];
        for p in &inputs {
            args.push("-i");
            args.push(s(p));
        }
        args.extend(["-o", s(&out), "--format-version", "3", "-t", t]);
        assert!(rk(&args).status.success());
        outs.push(out);
    }
    assert_eq!(fs::read(&outs[0]).unwrap(), fs::read(&outs[1]).unwrap());
    assert_eq!(fs::read(&outs[0]).unwrap(), fs::read(&outs[2]).unwrap());

    // v3 -> v3 convert fixed point keeps exact bytes including TAG_BUILD_PARAMS and producer.
    let conv = tmp.path().join("fixed_point.rkdb");
    let cv = rk(&["convert", "-i", s(&outs[0]), "-o", s(&conv)]);
    assert!(
        cv.status.success(),
        "convert v3->v3 failed: {}",
        String::from_utf8_lossy(&cv.stderr)
    );
    assert_eq!(fs::read(&outs[0]).unwrap(), fs::read(&conv).unwrap());

    // v3 -> v3 -> v3 again still byte-identical.
    let conv2 = tmp.path().join("fixed_point_2.rkdb");
    assert!(rk(&["convert", "-i", s(&conv), "-o", s(&conv2)])
        .status
        .success());
    assert_eq!(fs::read(&conv).unwrap(), fs::read(&conv2).unwrap());

    // Library write_v3_from_pairs with default meta (empty input digests) is rejected gracefully -> sampling fallback in lineage-audit.
    let synth = tmp.path().join("synth_v3.rkdb");
    write_v3_from_pairs(&synth, &[(1u128, 5), (9u128, 6)], 5, false).unwrap();
    let r = V3FileReader::open(&synth).unwrap();
    assert!(r.metadata().input_digests.is_empty());
}
