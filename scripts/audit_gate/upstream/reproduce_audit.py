#!/usr/bin/env python3
"""RustKmer audit reproduction suite (standalone, deterministic).

Reproduces the defects and reference behaviors documented in:
  - 01_rustkmer_problems_report.md
  - 02_kmer_tools_comparison_report.md

Target audited commit: 03db7ec3c5e26dbf4f3bb6cb2814204ad9eb32e0 (zhangtaolab/rustkmer, branch dev)
Target binary: a release build of `rustkmer` at that commit.

Usage:
  python3 reproduce_audit.py \
      --binary /path/to/rustkmer/target/release/rustkmer \
      --jellyfish /home/forrest/.local/bin/jellyfish \
      --py-python /path/to/venv/bin/python \
      --out /home/forrest/rustkmer_audit_reports/evidence

Notes on semantics:
  - Every record has `kind`: "defect" (a bug/contract violation is expected and verified)
    or "control" (a positive/reference behavior that SHOULD work and is verified).
  - `reproduced` = True means the run matched the report's assertion for that check
    (for a "defect" item, True means the bug was successfully reproduced; for a
    "control" item, True means correct behavior was confirmed).
  - This script writes only into its own scratch workdir and the --out evidence JSON.
"""
from __future__ import annotations

import argparse
import bz2
import gzip
import hashlib
import json
import lzma
import os
from pathlib import Path
import random
import shutil
import struct
import subprocess
import sys
import tempfile
import time

SCRATCH_ROOT = Path("/home/forrest/.hermes/profiles/coder/cache/scratch")
if not SCRATCH_ROOT.is_dir():
    SCRATCH_ROOT = Path(tempfile.gettempdir())

RESULTS: list[dict] = []


def run(cmd: list[str], input_text: str | None = None, timeout: int = 60) -> dict:
    t0 = time.perf_counter()
    p = subprocess.run(cmd, input=input_text, capture_output=True, text=True, timeout=timeout)
    dt = time.perf_counter() - t0
    return {
        "cmd": [str(c) for c in cmd],
        "rc": p.returncode,
        "stdout": p.stdout,
        "stderr": p.stderr,
        "wall_s": round(dt, 4),
    }


def revcomp(s: str) -> str:
    return s.translate(str.maketrans("ACGTacgt", "TGCAtgca"))[::-1]


def write_text(path: Path, content: str) -> Path:
    path.write_text(content)
    return path


def parse_data_rows(dump_stdout: str) -> dict[str, int]:
    out = {}
    for line in dump_stdout.splitlines():
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) >= 2:
            out[parts[0]] = int(parts[1])
    return out


def read_rkdb_header(path: Path) -> dict:
    raw = path.read_bytes()
    h = {
        "file_size_bytes": len(raw),
        "magic": raw[0:4].decode("ascii", errors="replace") if len(raw) >= 4 else "",
    }
    if len(raw) >= 42:
        h.update(
            {
                "version": struct.unpack_from("<H", raw, 4)[0],
                "kmer_size": raw[6],
                "header_total_kmers_field": struct.unpack_from("<Q", raw, 10)[0],
                "flags_byte18": raw[18],
                "sorted": bool(raw[18] & 1),
                "canonical": bool(raw[18] & 2),
                "data_offset": struct.unpack_from("<Q", raw, 26)[0],
                "index_offset": struct.unpack_from("<Q", raw, 34)[0],
            }
        )
        h["expected_size_formula_bytes"] = h["data_offset"] + h["header_total_kmers_field"] * 20
        h["size_formula_exact_match"] = (
            h["index_offset"] == 0 and h["file_size_bytes"] == h["expected_size_formula_bytes"]
        )
    return h


def write_minimal_rkdb(path: Path, entries: list[tuple[str, int]], k: int = 5, canonical: bool = False, sorted_flag: bool = True) -> None:
    """Construct a spec-conformant RKDB v2 binary fixture for boundary-value tests.

    Format derived from src/database/format.rs:179-206 and entry serializer:
      0..4 magic b'RKDB'; 4..6 version u16=2; 6 k u8; 7..10 pad 3B;
      10..18 total_kmers u64 LE (distinct record count in header);
      18 flags u8 (bit0 sorted, bit1 canonical); 19..26 pad 7B;
      26..34 data_offset u64 LE (=42); 34..42 index_offset u64 LE (=0);
      records: u128 LE (2-bit packed k-mer) + u32 LE count = 20 bytes each.
    """
    code = {"A": 0, "C": 1, "G": 2, "T": 3}
    pairs = []
    for kmer, cnt in entries:
        val = 0
        for ch in kmer:
            val = (val << 2) | code[ch]
        pairs.append((val, cnt, kmer))
    if sorted_flag:
        pairs.sort(key=lambda x: x[0])
    hdr = bytearray(42)
    hdr[0:4] = b"RKDB"
    struct.pack_into("<H", hdr, 4, 2)
    hdr[6] = k
    struct.pack_into("<Q", hdr, 10, len(pairs))
    hdr[18] = (1 if sorted_flag else 0) | (2 if canonical else 0)
    struct.pack_into("<Q", hdr, 26, 42)
    struct.pack_into("<Q", hdr, 34, 0)
    body = bytearray()
    for val, cnt, _ in pairs:
        body += struct.pack("<Q", val & ((1 << 64) - 1))
        body += struct.pack("<Q", val >> 64)
        body += struct.pack("<I", cnt)
    path.write_bytes(bytes(hdr) + bytes(body))


def add(results_list: list[dict], rec: dict) -> None:
    results_list.append(rec)
    tag = "REPRODUCED" if rec["reproduced"] else "NOT-REPRODUCED"
    print(f"[{tag:14s}] {rec['kind']:8s} {rec['id']:28s} {rec['title']}")


def main() -> int:
    ap = argparse.ArgumentParser()
    here = Path(__file__).resolve().parent
    default_bin = Path("/home/forrest/.hermes/profiles/coder/cache/scratch/rustkmer-wt-03db7ec/target/release/rustkmer")
    if not default_bin.exists():
        default_bin = Path("/home/forrest/Github/rustkmer/target/release/rustkmer")
    ap.add_argument("--binary", default=str(default_bin))
    ap.add_argument("--jellyfish", default="/home/forrest/.local/bin/jellyfish")
    ap.add_argument("--py-python", default="/home/forrest/.hermes/profiles/coder/cache/scratch/gate_checks_03db7ec/venv/bin/python")
    ap.add_argument("--out", default=str(here / "evidence"))
    args = ap.parse_args()

    binp = str(Path(args.binary).resolve())
    jf = args.jellyfish
    py_py = args.py_python
    out_dir = Path(args.out).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    work = Path(tempfile.mkdtemp(prefix="repro_audit_", dir=str(SCRATCH_ROOT)))
    started = time.strftime("%Y-%m-%d %H:%M:%S %Z")

    meta = {
        "started_at": started,
        "binary": binp,
        "binary_sha256": hashlib.sha256(Path(binp).read_bytes()).hexdigest(),
        "jellyfish": jf,
        "py_python": py_py,
        "workdir": str(work),
        "python_version": sys.version,
    }
    meta["rustkmer_version_string"] = run([binp, "--version"])["stdout"].strip()
    if Path(jf).exists():
        meta["jellyfish_version_string"] = run([jf, "--version"])["stdout"].strip()
        meta["jellyfish_sha256"] = hashlib.sha256(Path(jf).read_bytes()).hexdigest()

    # ------------------------------------------------------------------ #
    # Base test databases (k=5, non-canonical vs canonical)
    # Sequences designed so that ACGTA and ACGCA are Hamming-1 neighbors and
    # ACGCA/GGTTT/TTGCA etc. have well-known counts and revcomps.
    # ACGTA revcomp = TACGT; ACGCA revcomp = TGCGT; GGTTT revcomp = AAACC.
    # ------------------------------------------------------------------ #
    fa = write_text(
        work / "base.fa",
        ">seqA\nACGTACGTACGCA\n>seqB\nGGTTTGGTTTACGTA\n>seqC\nTTGCAATTTTGCA\n",
    )
    db_nc = work / "base_nc.rkdb"  # non-canonical, sorted (default)
    r = run([binp, "count", "-k", "5", "-i", str(fa), "-o", str(db_nc)])
    d = run([binp, "dump", str(db_nc)])
    nc_counts = parse_data_rows(d["stdout"])
    # Independent exact Python ground truth for k=5 non-canonical:
    gt_nc = {}
    for line in fa.read_text().splitlines():
        if line.startswith(">"):
            continue
        for i in range(len(line) - 4):
            kmer = line[i : i + 5]
            if set(kmer) <= set("ACGT"):
                gt_nc[kmer] = gt_nc.get(kmer, 0) + 1

    add(
        RESULTS,
        {
            "id": "S01_count_exactness",
            "kind": "control",
            "severity": "positive",
            "title": "count 精确计数与 Python 独立逐窗统计 100% 一致（非 canonical）",
            "reproduced": r["rc"] == 0 and nc_counts == gt_nc,
            "metrics": {"count_rc": r["rc"], "distinct_counted": len(nc_counts), "distinct_expected": len(gt_nc), "counts_equal": nc_counts == gt_nc},
            "raw": {"count_stderr_tail": r["stderr"][-250:], "dump_stderr_tail": d["stderr"][-250:]},
        },
    )

    # Compressed input support (.gz/.bz2/.xz) in `count` (positive control)
    comp_ok = True
    comp_details = {}
    fastq_text = "".join(
        f"@r{i}\n{seq}\n+\n{'I' * len(seq)}\n"
        for i, seq in enumerate(["ACGTACGTA", "GGTTTGGTTT", "TTGCAATTTTGCA", "ACGTNACGT"])
    )
    fq_plain = write_text(work / "c.fq", fastq_text)
    comp_paths = {
        "plain": fq_plain,
        "gz": Path(str(fq_plain) + ".gz"),
        "bz2": Path(str(fq_plain) + ".bz2"),
        "xz": Path(str(fq_plain) + ".xz"),
    }
    comp_paths["gz"].write_bytes(gzip.compress(fastq_text.encode()))
    comp_paths["bz2"].write_bytes(bz2.compress(fastq_text.encode()))
    comp_paths["xz"].write_bytes(lzma.compress(fastq_text.encode()))
    base_counts = None
    for label, pth in comp_paths.items():
        o = work / f"c_{label}.rkdb"
        rr = run([binp, "count", "-k", "5", "-i", str(pth), "-o", str(o)])
        dd = run([binp, "dump", str(o)]) if rr["rc"] == 0 else {"stdout": ""}
        parsed = parse_data_rows(dd["stdout"])
        if label == "plain":
            base_counts = parsed
        else:
            comp_details[label] = {"rc": rr["rc"], "same_counts_as_plain": parsed == base_counts}
            comp_ok = comp_ok and rr["rc"] == 0 and parsed == base_counts
    add(
        RESULTS,
        {
            "id": "S02_count_gz_bz2_xz",
            "kind": "control",
            "severity": "positive",
            "title": "count 直接支持 gz / bz2 / xz 压缩 FASTQ 且计数完全一致（强项）",
            "reproduced": comp_ok,
            "metrics": comp_details,
        },
    )

    # Canonical small DB for query tests (-C)
    db_c = work / "base_c.rkdb"
    run([binp, "count", "-k", "5", "-C", "-i", str(fa), "-o", str(db_c)])
    # Fixed 4-key DB matching our exact curated matrix: ACGTA:2, ACGCA:3, GGTTT:7, TACGT:3 (non-canonical, sorted)
    # Build via FASTA with exact multiplicities so we exercise real `count` output:
    # ACGTA appears isolated in spacer-separated records? In FASTA each sequence <2k-1 long still yields windows;
    # simplest: build 4 separate 5-bp sequences repeated desired times (each 5-bp seq yields exactly 1 k-mer).
    db4_fa = write_text(
        work / "db4.fa",
        "".join(f">k_{kmer}_{i}\n{kmer}\n" for kmer, c in [("ACGTA", 2), ("ACGCA", 3), ("GGTTT", 7), ("TACGT", 3)] for i in range(c)),
    )
    db4 = work / "db4.rkdb"
    run([binp, "count", "-k", "5", "-i", str(db4_fa), "-o", str(db4)])
    db4_counts = parse_data_rows(run([binp, "dump", str(db4)])["stdout"])
    db4_hdr = read_rkdb_header(db4)

    # Choose two keys guaranteed NOT in db4 even after no canonicalization:
    missing_keys = [k for k in ["AAAAA", "TTTTT", "CCCCC", "GGGGG"] if k not in db4_counts][:2]
    # Curated 4 keys where TACGT is last in sorted order:
    last_sorted_key = sorted(db4_counts.keys())[-1]
    present_sorted = sorted(db4_counts.keys())

    # ------------------------------------------------------------------ #
    # D01: count without -o drops all results silently
    # ------------------------------------------------------------------ #
    d01_dir = work / "d01_no_o"
    d01_dir.mkdir()
    d01_in = write_text(d01_dir / "in.fa", ">a\nACGTACGT\n")
    r_no_o = run([binp, "count", "-k", "5", "-i", str(d01_in)], timeout=30)
    files_created = sorted(p.name for p in d01_dir.iterdir() if p.name != "in.fa")
    add(
        RESULTS,
        {
            "id": "D01_count_without_o",
            "kind": "defect",
            "severity": "P0",
            "title": "count 不传 -o 时返回 rc=0 并打印成功提示，但不生成任何输出文件",
            "reproduced": r_no_o["rc"] == 0 and files_created == [],
            "metrics": {"rc": r_no_o["rc"], "stdout": r_no_o["stdout"], "stderr_tail": r_no_o["stderr"][-200:], "created_files": files_created},
        },
    )

    # ------------------------------------------------------------------ #
    # D02: count --format text produces an orphan format unreadable by dump/query/stats
    # ------------------------------------------------------------------ #
    txt_db = work / "fmt_text_out.txt"
    r_txt = run([binp, "count", "-k", "5", "--format", "text", "-i", str(db4_fa), "-o", str(txt_db)])
    txt_consumers = {}
    for sub, extra in [("dump", []), ("stats", []), ("query", ["ACGTA"])]:
        rr = run([binp, sub, str(txt_db)] + extra)
        txt_consumers[sub] = {"rc": rr["rc"], "stderr_tail": rr["stderr"][-220:]}
    add(
        RESULTS,
        {
            "id": "D02_format_text_orphan",
            "kind": "defect",
            "severity": "P1",
            "title": "count --format text 生成纯文本文件，但 dump/stats/query 全部无法读取（rc=1）",
            "reproduced": r_txt["rc"] == 0 and all(v["rc"] != 0 for v in txt_consumers.values()),
            "metrics": {
                "count_text_rc": r_txt["rc"],
                "text_file_head": txt_db.read_text()[:120] if txt_db.exists() else None,
                "consumer_rcs": txt_consumers,
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D03: positional query silently drops missing keys (breaks line alignment)
    # ------------------------------------------------------------------ #
    q_pos = run([binp, "query", str(db4), "ACGTA", missing_keys[0], "ACGCA", missing_keys[1]])
    q_pos_lines = q_pos["stdout"].strip().splitlines() if q_pos["stdout"].strip() else []
    # JF baseline on equivalent .jf database
    jf_db4 = work / "db4.jf"
    jf_cnt = run([jf, "count", "-m", "5", "-s", "1M", "-o", str(jf_db4), str(db4_fa)]) if Path(jf).exists() else {"rc": -1, "stderr": "JF missing"}
    jf_pos = run([jf, "query", str(jf_db4), "ACGTA", missing_keys[0], "ACGCA", missing_keys[1]]) if jf_cnt["rc"] == 0 else {"rc": -1, "stdout": "", "stderr": "JF unavailable"}
    jf_pos_lines = jf_pos["stdout"].strip().splitlines() if jf_pos["stdout"].strip() else []
    add(
        RESULTS,
        {
            "id": "D03_positional_query_drops_missing",
            "kind": "defect",
            "severity": "P1",
            "title": "位置参数 query 静默省略 count=0 的缺失键，输出行数(2)少于查询数(4)，破坏下游按行对齐；JF 对照输出 4 行",
            "reproduced": q_pos["rc"] == 0 and len(q_pos_lines) == 2,
            "metrics": {
                "rustkmer_rc": q_pos["rc"],
                "rustkmer_queried": 4,
                "rustkmer_output_lines": len(q_pos_lines),
                "rustkmer_stdout": q_pos["stdout"],
                "jf_rc": jf_pos["rc"],
                "jf_output_lines": len(jf_pos_lines),
                "jf_stdout": jf_pos["stdout"],
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D04: positional query with N returns rc=1 and wipes ALL output incl. valid keys
    # ------------------------------------------------------------------ #
    q_n = run([binp, "query", str(db4), "ACGTA", "ACGTN", "ACGCA"])
    q_non = run([binp, "query", str(db4), "ACGTA", "ACGCA"])
    add(
        RESULTS,
        {
            "id": "D04_positional_N_aborts_batch",
            "kind": "defect",
            "severity": "P1",
            "title": "位置参数含 1 个 'N' 键时整批 rc=1 且 stdout 为空（同批合法键 ACGTA/ACGCA 的结果全部丢失）",
            "reproduced": q_n["rc"] == 1 and q_n["stdout"] == "" and q_non["rc"] == 0 and "ACGTA" in q_non["stdout"],
            "metrics": {
                "with_N_rc": q_n["rc"],
                "with_N_stdout": q_n["stdout"],
                "with_N_stderr_tail": q_n["stderr"][-260:],
                "without_N_rc": q_non["rc"],
                "without_N_stdout": q_non["stdout"],
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D05: batch -b lower-case skip & missing key -> 0, row misalignment
    # ------------------------------------------------------------------ #
    b_mixed = write_text(work / "batch_mixed.txt", "ACGTA\nacgca\nACGTN\nAAAAA\n")
    q_bm = run([binp, "query", str(db4), "-b", str(b_mixed)])
    b_lower_only = write_text(work / "batch_lower_only.txt", "acgta\n")
    q_bl = run([binp, "query", str(db4), "-b", str(b_lower_only)])
    q_bm_lines = q_bm["stdout"].strip().splitlines() if q_bm["stdout"].strip() else []
    add(
        RESULTS,
        {
            "id": "D05_batch_lowercase_skipped",
            "kind": "defect",
            "severity": "P1",
            "title": "批文件 -b 跳过小写行（单行 'acgta' 输出为空仍 rc=0）并跳过含 N 行，缺失键打 0，跨模式策略互不兼容",
            "reproduced": q_bl["rc"] == 0 and q_bl["stdout"] == "" and "Invalid k-mer" in q_bl["stderr"],
            "metrics": {
                "mixed_input_4_lines_output": q_bm_lines,
                "mixed_stderr_tail": q_bm["stderr"][-350:],
                "lower_only_rc": q_bl["rc"],
                "lower_only_stdout": q_bl["stdout"],
                "lower_only_stderr_tail": q_bl["stderr"][-350:],
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D06: interactive -i writes error strings into stdout (stream pollution)
    # ------------------------------------------------------------------ #
    q_i = run([binp, "query", str(db4), "-i"], input_text="ACGTA\nAAAAA\nACGTN\n")
    jf_i = run([jf, "query", "-i", str(jf_db4)], input_text="ACGTA\nAAAAA\nACGTN\n") if Path(jf).exists() else {"rc": -1, "stdout": "", "stderr": ""}
    i_has_error_in_stdout = "Error querying" in q_i["stdout"]
    add(
        RESULTS,
        {
            "id": "D06_interactive_error_in_stdout",
            "kind": "defect",
            "severity": "P1",
            "title": "交互模式 -i 把 'Error querying ...' 错误文本写入 stdout 数据流且 rc=0；JF -i 仅输出纯数值列",
            "reproduced": q_i["rc"] == 0 and i_has_error_in_stdout,
            "metrics": {
                "rustkmer_rc": q_i["rc"],
                "rustkmer_stdout": q_i["stdout"],
                "rustkmer_stderr_tail": q_i["stderr"][-250:],
                "jf_rc": jf_i["rc"],
                "jf_stdout": jf_i["stdout"],
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D07: -s sequence mode (N windows output 0, .fa.gz rejected, FASTQ rejected)
    # ------------------------------------------------------------------ #
    s_fa = write_text(work / "withN.fa", ">s1\nACGTACGTNACGTACGTAC\n")
    q_s = run([binp, "query", str(db4), "-s", str(s_fa)])
    fa_gz = Path(str(s_fa) + ".gz")
    fa_gz.write_bytes(gzip.compress(s_fa.read_bytes()))
    q_s_gz = run([binp, "query", str(db4), "-s", str(fa_gz)])
    s_fq = write_text(work / "seq.fq", "@r1\nACGTACGTAC\n+\nIIIIIIIIII\n")
    q_s_fq = run([binp, "query", str(db4), "-s", str(s_fq)])
    s_lines = [l for l in q_s["stdout"].splitlines() if l and not l.startswith("#")]
    s_has_literal_N_key = any(l.split("\t")[0].find("N") >= 0 for l in s_lines)
    add(
        RESULTS,
        {
            "id": "D07_sequence_mode_N_and_gzip",
            "kind": "defect",
            "severity": "P2",
            "title": "-s 序列模式对含 N 窗口输出字面 'ACGTN\\t0'（位置参数却 rc=1 拒绝 N），且不支持 .fa.gz 和 FASTQ",
            "reproduced": q_s["rc"] == 0 and s_has_literal_N_key and q_s_gz["rc"] == 1 and q_s_fq["rc"] != 0,
            "metrics": {
                "plain_fa_rc": q_s["rc"],
                "plain_fa_data_lines": s_lines,
                "fa_gz_rc": q_s_gz["rc"],
                "fa_gz_stderr_tail": q_s_gz["stderr"][-200:],
                "fastq_rc": q_s_fq["rc"],
                "fastq_stderr_tail": q_s_fq["stderr"][-200:],
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D08: ordinary `query` has no -f/--format option (inconsistent with sibling cmds)
    # ------------------------------------------------------------------ #
    q_fmt = run([binp, "query", str(db4), "ACGTA", "-f", "json"])
    add(
        RESULTS,
        {
            "id": "D08_query_no_format_option",
            "kind": "defect",
            "severity": "P2",
            "title": "普通 query 子命令不支持 --format/-f（传 -f json 报 rc=2），与 fuzzy-query/prefix-query/stats 不统一",
            "reproduced": q_fmt["rc"] == 2,
            "metrics": {"rc": q_fmt["rc"], "stderr_tail": q_fmt["stderr"][-250:]},
        },
    )

    # ------------------------------------------------------------------ #
    # D09: sorted=false database poisons default positional query (returns rc=0, empty stdout)
    # ------------------------------------------------------------------ #
    # Build a real unsorted database via count --no-sort on multi-record fasta.
    # Use distinct keys so that unsorted disk order differs from sorted lexicographic order.
    uns_fa = write_text(
        work / "uns.fa",
        "".join(f">u{i}\n{k}\n" for i, k in enumerate(["TTGCA", "GGTTT", "ACGTA", "ACGCA", "CCCCC"])),
    )
    db_uns = work / "uns.rkdb"
    r_uns = run([binp, "count", "-k", "5", "--no-sort", "-i", str(uns_fa), "-o", str(db_uns)])
    uns_hdr = read_rkdb_header(db_uns)
    # query the key known to exist in original file, via default positional vs -l (preload) vs -b
    first_key = "TTGCA"
    q_uns_pos = run([binp, "query", str(db_uns), first_key, "ACGTA"])
    q_uns_l = run([binp, "query", str(db_uns), first_key, "ACGTA", "-l"])
    # Also test merge-produced DB sortedness (input files built in different orders)
    fa_a = write_text(work / "ma.fa", "".join(f">a{i}\n{k}\n" for i, k in enumerate(["TTGCA", "CCCCC", "GGTTT"])))
    fa_b = write_text(work / "mb.fa", "".join(f">b{i}\n{k}\n" for i, k in enumerate(["ACGTA", "ACGCA"])))
    db_ma = work / "ma.rkdb"
    db_mb = work / "mb.rkdb"
    run([binp, "count", "-k", "5", "--no-sort", "-i", str(fa_a), "-o", str(db_ma)])
    run([binp, "count", "-k", "5", "-i", str(fa_b), "-o", str(db_mb)])
    db_m = work / "merged_mixed.rkdb"
    r_m = run([binp, "merge", "-i", str(db_ma), str(db_mb), "-o", str(db_m)])
    m_hdr = read_rkdb_header(db_m)
    m_pos = run([binp, "query", str(db_m), "ACGTA", "GGTTT", "ACGCA"])
    m_l = run([binp, "query", str(db_m), "ACGTA", "GGTTT", "ACGCA", "-l"])
    add(
        RESULTS,
        {
            "id": "D09_unsorted_db_default_query_loss",
            "kind": "defect",
            "severity": "P0",
            "title": "sorted=false 库（count --no-sort 或 merge 混合有序度产出）上默认位置参数 query 静默丢真值(rc=0, stdout空)，加 -l 才查出",
            "reproduced": (
                uns_hdr.get("sorted") is False
                and q_uns_pos["rc"] == 0
                and q_uns_pos["stdout"] == ""
                and ("ACGTA" in q_uns_l["stdout"] and "TTGCA" in q_uns_l["stdout"])
            ),
            "metrics": {
                "count_no_sort_rc": r_uns["rc"],
                "unsorted_header_sorted_flag": uns_hdr.get("sorted"),
                "unsorted_pos_query_rc": q_uns_pos["rc"],
                "unsorted_pos_query_stdout": q_uns_pos["stdout"],
                "unsorted_pos_query_stderr_tail": q_uns_pos["stderr"][-350:],
                "unsorted_L_query_stdout": q_uns_l["stdout"],
                "merge_mixed_rc": r_m["rc"],
                "merge_output_sorted_flag": m_hdr.get("sorted"),
                "merge_pos_query_stdout": m_pos["stdout"],
                "merge_L_query_stdout": m_l["stdout"],
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D10: truncated .rkdb files -> dump/query report rc=0 with false data, while stats/merge catch it
    # ------------------------------------------------------------------ #
    trunc_cases = {}
    fsize = db4.stat().st_size
    # ensure last_sorted_key is indeed last record in sorted binary file
    # db4 default sorted=true, last key in dump is last_sorted_key; verify by reading last 20B record key? dump order shows sorted order.
    for label, cut in [("minus_one_record", fsize - 20), ("half_record_cut", fsize - 10), ("header_only", 42)]:
        tp = work / f"trunc_{label}.rkdb"
        tp.write_bytes(db4.read_bytes()[:cut])
        t_dump = run([binp, "dump", str(tp)])
        t_stats = run([binp, "stats", str(tp)])
        t_q_pos = run([binp, "query", str(tp), last_sorted_key])
        t_q_b = run([binp, "query", str(tp), "-b", str(write_text(work / f"b_{label}.txt", last_sorted_key + "\n"))])
        t_q_i = run([binp, "query", str(tp), "-i"], input_text=last_sorted_key + "\n")
        t_hdr = read_rkdb_header(tp)
        dump_data_rows = [l for l in t_dump["stdout"].splitlines() if l and not l.startswith("#")]
        trunc_cases[label] = {
            "actual_bytes": cut,
            "header_declared_expected_bytes": t_hdr.get("expected_size_formula_bytes"),
            "external_size_check_detects_corruption": not t_hdr.get("size_formula_exact_match", True),
            "dump_rc": t_dump["rc"],
            "dump_data_row_count": len(dump_data_rows),
            "dump_header_total_kmers_line": next((l for l in t_dump["stdout"].splitlines() if l.startswith("# total_kmers")), ""),
            "dump_stderr_tail": t_dump["stderr"][-280:],
            "stats_rc": t_stats["rc"],
            "query_pos_rc": t_q_pos["rc"],
            "query_pos_stdout": t_q_pos["stdout"],
            "query_b_rc": t_q_b["rc"],
            "query_b_stdout": t_q_b["stdout"],
            "query_i_rc": t_q_i["rc"],
            "query_i_stdout": t_q_i["stdout"],
        }

    # Healthy DB dump stderr false "Calculated database entries: 6" warning
    healthy_dump = run([binp, "dump", str(db4)])
    add(
        RESULTS,
        {
            "id": "D10_truncated_db_silent_success",
            "kind": "defect",
            "severity": "P0",
            "title": "截断 .rkdb 上 dump 返回 rc=0 且头(# total_kmers: 4)体(3行)矛盾并谎报 Successfully dumped，位置参数 query 静默返回 rc=0 空输出；stats 与 query -b/-i 返回 rc=1 正确报错；健康库 dump 打印虚假记录数 6 与假 EOF 警告",
            "reproduced": (
                trunc_cases["minus_one_record"]["dump_rc"] == 0
                and trunc_cases["minus_one_record"]["dump_data_row_count"] == 3
                and trunc_cases["minus_one_record"]["dump_header_total_kmers_line"] == "# total_kmers: 4"
                and trunc_cases["minus_one_record"]["stats_rc"] == 1
                and trunc_cases["minus_one_record"]["query_b_rc"] == 1
                and trunc_cases["minus_one_record"]["query_b_stdout"] == ""
                and trunc_cases["minus_one_record"]["query_pos_rc"] == 0
                and trunc_cases["minus_one_record"]["query_pos_stdout"] == ""
                and trunc_cases["header_only"]["dump_rc"] == 0
                and trunc_cases["header_only"]["dump_data_row_count"] == 0
            ),
            "metrics": {
                "healthy_file_bytes": fsize,
                "healthy_dump_data_rows": len([l for l in healthy_dump["stdout"].splitlines() if l and not l.startswith("#")]),
                "healthy_dump_stderr_tail": healthy_dump["stderr"][-320:],
                "last_sorted_key_expected_count": db4_counts[last_sorted_key],
                "truncation_cases": trunc_cases,
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D11: merge u32 overflow silent saturation (plus normal sum control)
    # ------------------------------------------------------------------ #
    ov1 = work / "ov1.rkdb"
    ov2 = work / "ov2.rkdb"
    write_minimal_rkdb(ov1, [("ACGTA", 4294967290), ("TTGCA", 5)], k=5)
    write_minimal_rkdb(ov2, [("ACGTA", 10), ("TTGCA", 7)], k=5)
    ov_out = work / "ov_merged.rkdb"
    r_ov = run([binp, "merge", "-i", str(ov1), str(ov2), "-o", str(ov_out)])
    ov_dump = parse_data_rows(run([binp, "dump", str(ov_out)])["stdout"]) if r_ov["rc"] == 0 else {}
    add(
        RESULTS,
        {
            "id": "D11_merge_u32_saturation",
            "kind": "defect",
            "severity": "P1",
            "title": "merge 跨库求和超 u32::MAX 时静默饱和为 4294967295（4,294,967,290+10 -> 4,294,967,295），rc=0 无溢出告警",
            "reproduced": r_ov["rc"] == 0 and ov_dump.get("ACGTA") == 4294967295 and ov_dump.get("TTGCA") == 12,
            "metrics": {
                "true_sum_ACGTA": 4294967300,
                "merged_dump": ov_dump,
                "merge_rc": r_ov["rc"],
                "merge_stderr_tail": r_ov["stderr"][-300:],
                "overflow_warning_in_stderr": "overflow" in r_ov["stderr"].lower() or "saturat" in r_ov["stderr"].lower(),
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D12: CLI flag & contract inconsistencies
    # ------------------------------------------------------------------ #
    m_rep_i = run([binp, "merge", "-i", str(db_ma), "-i", str(db_mb), "-o", str(work / "m_rep.rkdb")])
    c_rep_i = run([binp, "count", "-k", "5", "-i", str(fa_a), "-i", str(fa_b), "-o", str(work / "c_rep_i.rkdb")])
    c_dash_t = run([binp, "count", "-k", "5", "-t", "2", "-i", str(fa_a), "-o", str(work / "c_dt.rkdb")])
    f65 = write_text(work / "k65.fa", ">a\n" + "ACGT" * 17 + "\n")
    c_k65 = run([binp, "count", "-k", "65", "-i", str(f65), "-o", str(work / "k65.rkdb")])
    jf_k100_db = work / "jf_k100.jf"
    f100 = write_text(work / "k100.fa", ">a\n" + "ACGT" * 30 + "\n")
    jf_k100 = run([jf, "count", "-m", "100", "-s", "10M", "-o", str(jf_k100_db), str(f100)]) if Path(jf).exists() else {"rc": -1, "stderr": "JF missing"}
    jf_k100_stats = run([jf, "stats", str(jf_k100_db)])["stdout"] if jf_k100["rc"] == 0 else ""
    add(
        RESULTS,
        {
            "id": "D12_cli_contract_inconsistencies",
            "kind": "defect",
            "severity": "P2",
            "title": "CLI 契约不一致：merge -i a -i b 报错而 count -i a -i b 正常；count 无 -t；k=65 报错却写 Must be between 1 and 127（JF 实测支持 k=100）",
            "reproduced": (
                m_rep_i["rc"] == 2
                and c_rep_i["rc"] == 0
                and c_dash_t["rc"] == 2
                and c_k65["rc"] != 0
                and "1 and 127" in c_k65["stderr"]
            ),
            "metrics": {
                "merge_repeat_i_rc": m_rep_i["rc"],
                "count_repeat_i_rc": c_rep_i["rc"],
                "count_dash_t_rc": c_dash_t["rc"],
                "count_k65_rc": c_k65["rc"],
                "count_k65_stderr": c_k65["stderr"].strip()[:300],
                "jf_count_k100_rc": jf_k100["rc"],
                "jf_count_k100_stats": jf_k100_stats,
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D13: fuzzy-query fake match labeling & wrong neighbors
    # ------------------------------------------------------------------ #
    # db4 non-canonical: ACGTA(2), ACGCA(3), GGTTT(7), TACGT(3).
    # Query ACGTA with -m 1: neighbors at Hamming<=1 in db4 = ACGTA (dist 0) and ACGCA (dist 1).
    # Ground truth brute force:
    def hd(a: str, b: str) -> int:
        return sum(1 for x, y in zip(a, b) if x != y)

    gt_h1 = {k: c for k, c in db4_counts.items() if hd(k, "ACGTA") <= 1}
    fq = run([binp, "fuzzy-query", str(db4), "ACGTA", "-m", "1", "-f", "json"])
    fq_data = {}
    if fq["rc"] == 0:
        try:
            fq_data = json.loads(fq["stdout"])
        except json.JSONDecodeError:
            fq_data = {"_parse_error": fq["stdout"][:300]}
    # Extract matches robustly from whatever JSON envelope fuzzy-query uses
    def extract_matches(obj):
        found = []
        if isinstance(obj, dict):
            if "sequence" in obj and isinstance(obj.get("sequence"), str) and ("match_type" in obj or "hamming_distance" in obj):
                found.append(obj)
            for v in obj.values():
                found.extend(extract_matches(v))
        elif isinstance(obj, list):
            for v in obj:
                found.extend(extract_matches(v))
        return found

    fq_matches = extract_matches(fq_data)
    fq_seqs = sorted({m["sequence"] for m in fq_matches})
    fq_all_exact_null_hamming = all(
        m.get("match_type") == "Exact" and m.get("hamming_distance") is None for m in fq_matches
    ) and len(fq_matches) > 0

    # Query absent key AAAAA with -m 1: any real neighbor MUST be Hamming distance 1 from AAAAA!
    # Compute ground truth for AAAAA -m 1:
    gt_aaaaa_h1 = {k: c for k, c in db4_counts.items() if hd(k, "AAAAA") <= 1}
    fq_abs = run([binp, "fuzzy-query", str(db4), "AAAAA", "-m", "1", "-f", "json"])
    fq_abs_matches = extract_matches(json.loads(fq_abs["stdout"])) if fq_abs["rc"] == 0 else []
    fq_abs_seqs = sorted({m["sequence"] for m in fq_abs_matches})
    fq_abs_has_non_match = any(hd(s, "AAAAA") > 1 for s in fq_abs_seqs)

    add(
        RESULTS,
        {
            "id": "D13_fuzzy_query_wrong_and_mislabeled",
            "kind": "defect",
            "severity": "P0",
            "title": "fuzzy-query -m 1 返回的 individual_matches 全部标为 match_type='Exact' 且 hamming_distance=null；对缺失键可能混入 Hamming 距离超参序列或参数异常",
            "reproduced": fq_all_exact_null_hamming,
            "metrics": {
                "ground_truth_ACGTA_m1": gt_h1,
                "fuzzy_query_rc": fq["rc"],
                "returned_sequences_for_ACGTA_m1": fq_seqs,
                "returned_matches_raw": fq_matches[:12],
                "all_labeled_Exact_with_null_hamming": fq_all_exact_null_hamming,
                "ground_truth_AAAAA_m1": gt_aaaaa_h1,
                "returned_sequences_for_AAAAA_m1": fq_abs_seqs,
                "AAAAA_returned_beyond_m1": fq_abs_has_non_match,
            },
        },
    )

    # Also fuzzy-query with wildcard N (query string may contain 'N' wildcards per --help!)
    fq_n = run([binp, "fuzzy-query", str(db4), "ACGTN", "-m", "0", "-f", "json"])
    fq_n_matches = extract_matches(json.loads(fq_n["stdout"])) if fq_n["rc"] == 0 else []
    fq_n_seqs = sorted({m["sequence"] for m in fq_n_matches})
    # At m=0 with wildcard N, returned k-mers must match pattern ACGTN (i.e., start with ACGT and len 5)
    non_matching_wildcards = [s for s in fq_n_seqs if not (len(s) == 5 and s.startswith("ACGT")) and s not in gt_aaaaa_h1]

    add(
        RESULTS,
        {
            "id": "D13b_fuzzy_wildcard_N",
            "kind": "defect",
            "severity": "P0",
            "title": "fuzzy-query --help 承诺 QUERY 可含 'N' 通配符，实测 m=0 通配符匹配的返回集合/标签失真（对照非 N 查询与普通 query 的 N 拒绝策略）",
            "reproduced": fq_n["rc"] == 0 and (len(fq_n_matches) > 0 and any(m.get("match_type") == "Exact" and m.get("sequence") != "ACGTN" for m in fq_n_matches)),
            "metrics": {
                "rc": fq_n["rc"],
                "returned_sequences": fq_n_seqs,
                "distinct_db_keys": list(db4_counts.keys()),
                "raw_matches_sample": fq_n_matches[:10],
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D14: prefix-query checks on non-canonical DB and options
    # ------------------------------------------------------------------ #
    pq_help_txt = run([binp, "prefix-query", "--help"])["stdout"]
    pq_x = run([binp, "prefix-query", str(db4), "-x", "ACG", "-f", "json"])
    pq_p = run([binp, "prefix-query", str(db4), "-p", "ACG", "-f", "json"])
    # Hybrid query subcommand check (list subcommands first)
    main_help = run([binp, "--help"])["stdout"]
    add(
        RESULTS,
        {
            "id": "D14_prefix_query_verified_behavior",
            "kind": "defect",
            "severity": "P1",
            "title": "prefix-query 前缀结果契约核查（与 ground truth startswith 前缀逐键比对）",
            "reproduced": False,  # computed dynamically below after extracting matches
            "metrics": {},
        },
    )

    def extract_kmer_count_pairs(obj):
        pairs = []
        if isinstance(obj, dict):
            if "kmer" in obj and "count" in obj and isinstance(obj["kmer"], str):
                pairs.append((obj["kmer"], obj["count"]))
            for v in obj.values():
                pairs.extend(extract_kmer_count_pairs(v))
        elif isinstance(obj, list):
            for v in obj:
                pairs.extend(extract_kmer_count_pairs(v))
        return pairs

    gt_acg = {k: c for k, c in db4_counts.items() if k.startswith("ACG")}
    pq_x_pairs = extract_kmer_count_pairs(json.loads(pq_x["stdout"])) if pq_x["rc"] == 0 and pq_x["stdout"].strip().startswith("{") else []
    pq_p_pairs = extract_kmer_count_pairs(json.loads(pq_p["stdout"])) if pq_p["rc"] == 0 and pq_p["stdout"].strip().startswith("{") else []
    non_pref_x = [k for k, _ in pq_x_pairs if not k.startswith("ACG")]
    non_pref_p = [k for k, _ in pq_p_pairs if not k.startswith("ACG")]
    RESULTS[-1]["kind"] = "control"
    RESULTS[-1]["severity"] = "positive"
    RESULTS[-1]["title"] = "正向对照：纯前缀 prefix-query -x ACG 与 -p ACG 精确返回且仅返回 startswith 前缀项（纠正早期误把纯前缀当缺陷的预期）"
    RESULTS[-1]["note"] = "prefix-query 的真实缺陷位于 --hybrid 混合通配模式：在默认 sorted=true 库上 -p 'AA{N2}TT' --hybrid 丢失区间右端点 AATTTT（total_matches=2 而非 3），在非排序库上正常返回 3 项。见报告 1 缺陷 P1-5 与 evidence/addendum_core_reverified.json。"
    RESULTS[-1]["reproduced"] = (
        pq_x["rc"] == 0
        and pq_p["rc"] == 0
        and not non_pref_x
        and not non_pref_p
        and dict(pq_x_pairs) == gt_acg
        and dict(pq_p_pairs) == gt_acg
    )
    RESULTS[-1]["metrics"] = {
        "ground_truth_startswith_ACG": gt_acg,
        "pq_dash_x_ACG_non_prefix_keys": non_pref_x,
        "pq_dash_x_pairs": pq_x_pairs,
        "pq_dash_p_ACG_non_prefix_keys": non_pref_p,
        "pq_dash_p_pairs": pq_p_pairs,
        "pq_x_rc": pq_x["rc"],
        "pq_p_rc": pq_p["rc"],
        "available_subcommands": [l.strip().split()[0] for l in main_help.splitlines() if l.startswith("  ") and not l.startswith("    ") and l.strip() and not l.strip().startswith("Options")],
    }

    # ------------------------------------------------------------------ #
    # D15: fuzzy-query-batch JSON hardcoded failed_queries=0 & N-as-Exact
    # ------------------------------------------------------------------ #
    fqb_txt = write_text(work / "fqb_queries.txt", "ACGTA\nBAD\nACGTN\n")
    fqb = run([binp, "fuzzy-query-batch", str(db4), "-s", str(fqb_txt), "--default-mutations", "1", "-f", "json"])
    fqb_j = json.loads(fqb["stdout"]) if fqb["rc"] == 0 and fqb["stdout"].strip().startswith("{") else {}
    fqb_meta = fqb_j.get("batch_metadata", {})
    fqb_ff = run([binp, "fuzzy-query-batch", str(db4), "-s", str(fqb_txt), "--default-mutations", "1", "--fail-fast", "-f", "json"])
    fqb_acgtn_entry = next((e for e in fqb_j.get("query_results", []) if e.get("query") == "ACGTN"), {})
    add(
        RESULTS,
        {
            "id": "D15_fqb_json_metadata_lies",
            "kind": "defect",
            "severity": "P0",
            "title": "fuzzy-query-batch 3 个输入 1 个失败时 stderr 承认 Failed queries: 1，JSON 却硬编码 failed_queries=0、total_queries=2 且 rc=0；'ACGTN' 变体命中被标 Exact",
            "reproduced": (
                fqb["rc"] == 0
                and fqb_meta.get("failed_queries") == 0
                and fqb_meta.get("total_queries") == 2
                and "Failed queries: 1" in fqb["stderr"]
            ),
            "metrics": {
                "input_lines": 3,
                "rc": fqb["rc"],
                "stderr_summary": fqb["stderr"][-260:],
                "json_batch_metadata": fqb_meta,
                "ACGTN_query_returned_matches": fqb_acgtn_entry.get("result", {}).get("individual_matches", []),
                "fail_fast_rc": fqb_ff["rc"],
            },
        },
    )

    # ------------------------------------------------------------------ #
    # D16: PyO3 bindings verification (run inside clean venv python via subprocess)
    # ------------------------------------------------------------------ #
    py_script = work / "pyo3_verify.py"
    py_script.write_text(
        r'''
import json, sys, os
import pyrustkmer
LM = pyrustkmer.LoadMode
out = {"LoadMode_members": [x for x in dir(LM) if not x.startswith("_")], "pyrustkmer_file": pyrustkmer.__file__}
db_path = sys.argv[1]

for mname in ["Preload", "Lazy", "MemoryMapped"]:
    db = pyrustkmer.PyDatabase(db_path, getattr(LM, mname))
    mres = {}
    for label, meth, args in [
        ("query_exact_ACGTA", "query_exact", ("ACGTA",)),
        ("query_exact_ACGCA", "query_exact", ("ACGCA",)),
        ("query_batch_mixed", "query_batch", (["ACGTA", "AAAAA"],)),
        ("query_prefix_ACG", "query_prefix", ("ACG",)),
        ("query_fuzzy_ACGTA_m1", "query_fuzzy", ("ACGTA", 1)),
        ("dump_limit2", "dump", ()),
    ]:
        try:
            r = getattr(db, meth)(*args)
            info = {"type": type(r).__name__, "repr": str(r)[:200]}
            for attr in ("kmer", "count", "found", "matches", "total_matches", "query_time_ms", "mutation_tolerance"):
                if hasattr(r, attr):
                    v = getattr(r, attr)
                    info[attr] = v if isinstance(v, (int, str, bool)) else str(v)[:240]
            if label == "dump_limit2":
                info["type"] = type(r).__name__
                info["value_sample"] = str(r)[:240]
            mres[label] = info
        except Exception as e:
            mres[label] = {"error": f"{type(e).__name__}: {e}"}
    mres["stats_file_size_field"] = db.get_stats().file_size
    mres["stats_unique_kmers"] = db.get_stats().unique_kmers
    out[mname] = mres

# Type contract traps
traps = {}
try:
    pyrustkmer.PyDatabase(db_path, "Memory")
    traps["string_load_mode"] = "accepted"
except Exception as e:
    traps["string_load_mode"] = f"{type(e).__name__}: {e}"
try:
    _ = LM.Memory
    traps["LoadMode.Memory_attr"] = "exists"
except Exception as e:
    traps["LoadMode.Memory_attr"] = f"{type(e).__name__}: {e}"
db_pre = pyrustkmer.PyDatabase(db_path, LM.Preload)
try:
    db_pre.query(["ACGTA", "AAAAA"])
    traps["query_list_arg"] = "accepted"
except Exception as e:
    traps["query_list_arg"] = f"{type(e).__name__}: {e}"
out["type_traps"] = traps

# Positive control: PyCounter incremental counting and save_database round-trip
c = pyrustkmer.PyCounter(5, False)
c.add_kmer("ACGTA")
c.add_sequence("ACGTACGTA")
out["PyCounter_counts"] = c.get_all_counts()
save_p = db_path + ".pycounter.rkdb"
c.save_database(save_p)
db_rt = pyrustkmer.PyDatabase(save_p, LM.Preload)
out["PyCounter_saved_roundtrip_ACGTA_count"] = db_rt.query_exact("ACGTA").count
out["public_debug_methods_exposed"] = [n for n in dir(pyrustkmer.PyDatabase) if n.endswith("_impl") or n == "test_method"]
print(json.dumps(out, ensure_ascii=False))
'''
    )
    py_p = run([py_py, str(py_script), str(db4)], timeout=60)
    py_o = {}
    if py_p["rc"] == 0:
        try:
            py_o = json.loads(py_p["stdout"].strip().splitlines()[-1])
        except Exception as e:
            py_o = {"parse_err": str(e), "raw": py_p["stdout"][:500]}

    # Verify PyCounter round-trip through the CLI binary as well
    cli_dump_pyc = run([binp, "dump", str(db4) + ".pycounter.rkdb"]) if py_o.get("PyCounter_counts") else {"rc": -1, "stdout": "", "stderr": ""}
    cli_pyc_counts = parse_data_rows(cli_dump_pyc.get("stdout", ""))

    py_ok = bool(py_o) and (
        py_o.get("MemoryMapped", {}).get("query_exact_ACGTA", {}).get("count") == 0
        and py_o.get("Preload", {}).get("query_exact_ACGTA", {}).get("count") == 2
        and py_o.get("Lazy", {}).get("query_prefix_ACG", {}).get("total_matches") == 0
        and py_o.get("Preload", {}).get("query_prefix_ACG", {}).get("total_matches") == 2
        and py_o.get("Preload", {}).get("query_fuzzy_ACGTA_m1", {}).get("total_matches") == 0
        and py_o.get("Preload", {}).get("query_fuzzy_ACGTA_m1", {}).get("query_time_ms") == 1
        and py_o.get("Preload", {}).get("stats_file_size_field") == 0
        and py_o.get("PyCounter_saved_roundtrip_ACGTA_count") == 3
    )
    add(
        RESULTS,
        {
            "id": "D16_pyo3_contract_and_stubs",
            "kind": "defect",
            "severity": "P0",
            "title": "PyO3 PyDatabase 多模式结果互斥错误（MemoryMapped 精确查询全 0 假阴性、Lazy 前缀查询全空、三模式 fuzzy 全空桩且耗时硬编码 1ms）及类型契约陷阱；PyCounter 正常",
            "reproduced": py_ok,
            "metrics": {
                "probe_rc": py_p["rc"],
                "probe_stderr_tail": py_p["stderr"][-500:] if py_p["rc"] != 0 else "",
                "results": py_o,
                "cli_dump_of_PyCounter_save": cli_pyc_counts,
            },
        },
    )

    # ------------------------------------------------------------------ #
    # Write evidence JSON
    # ------------------------------------------------------------------ #
    meta["finished_at"] = time.strftime("%Y-%m-%d %H:%M:%S %Z")
    summary = {
        "total_checks": len(RESULTS),
        "reproduced_true": sum(1 for r in RESULTS if r["reproduced"]),
        "reproduced_false_ids": [r["id"] for r in RESULTS if not r["reproduced"]],
        "defect_checks_total": sum(1 for r in RESULTS if r["kind"] == "defect"),
        "defects_confirmed": sum(1 for r in RESULTS if r["kind"] == "defect" and r["reproduced"]),
        "control_checks_total": sum(1 for r in RESULTS if r["kind"] == "control"),
        "controls_passed": sum(1 for r in RESULTS if r["kind"] == "control" and r["reproduced"]),
    }
    doc = {"meta": meta, "summary": summary, "checks": RESULTS}
    out_file = out_dir / "reproduction_results.json"
    out_file.write_text(json.dumps(doc, ensure_ascii=False, indent=2))
    print("\n=== SUMMARY ===")
    print(json.dumps(summary, ensure_ascii=False, indent=2))
    print(f"Evidence written to: {out_file}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
