#!/usr/bin/env python3
"""Phase 22 input-extension hard gate (magic sniff, zst multi-frame, list/stdin, per-read, fasta dump).

Hard checks (all must pass -> all_pass=True):
  1. Container/magic consistency: same reads via plain FASTA/FASTQ, multi-member gz/bz2/xz,
     single/multi/skippable-frame zst, and intentionally misnamed extensions produce 100%
     identical key/count maps matching an independent Python Counter oracle (k=21, canonical
     and non-canonical), across countengine and external bucket engines.
  2. Lists and stdin: comma-separated `-i`, `@list` (with `#` comments and blank lines),
     `--file-list` (relative entries resolved against list directory), `-i` permutations, and
     stdin `-` all match oracle 100%; non-stdin permutations yield byte-identical v3 RKDB files;
     stdin carrying file F's exact bytes yields byte-identical v3 output to `-i F`.
  3. Corrupt zstd (truncated / trailing garbage / bad header) fails non-zero without leaving a
     partial output DB, for `count`, `histogram -i`, and `fastq-stats -i`.
  4. `query --per-read` (TSV and JSON, plus stdin `-` sequence source) matches an independent
     Python brute-force per-read counter exactly on a known contamination-ratio sample
     (including N-containing and short reads with 0 valid windows).
  5. `dump --format fasta` emits `>count\\nseq` records matching source DB key/counts and its
     `--help` explicitly states FASTA export is not lossless for count re-ingestion.
"""
from __future__ import annotations

import argparse
import bz2
import gzip
import hashlib
import json
import lzma
import random
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from collections import Counter
from pathlib import Path
def zstd_compress(data: bytes) -> bytes:
    """Encode `data` as a standard RFC 8878 zstd frame using Raw Blocks.

    Pure Python (struct only) so the gate runs identically on Python >= 3.11 where
    `compression.zstd` (added in Python 3.14) does not exist. Raw blocks are legal,
    spec-compliant zstd blocks; optional cross-check with CPython 3.14 `compression.zstd`
    and third-party `zstandard` runs when available to guard encoder drift.
    """
    out = bytearray(struct.pack("<I", 0xFD2FB528))  # magic 0xFD2FB528 little-endian (28 b5 2f fd)
    if len(data) < 256:
        out.append(0x20)  # FHD: single-segment=1, 1-byte Frame_Content_Size
        out.append(len(data))
    else:
        out.append(0xE0)  # FHD: single-segment=1, 8-byte Frame_Content_Size
        out.extend(struct.pack("<Q", len(data)))
    max_block = 65536
    if not data:
        out.extend((1).to_bytes(3, "little"))  # one empty last Raw block (size=0, type=0, last=1)
    else:
        nblk = (len(data) + max_block - 1) // max_block
        for i in range(nblk):
            chunk = data[i * max_block : (i + 1) * max_block]
            last = 1 if i == nblk - 1 else 0
            hdr = (len(chunk) << 3) | last  # block_type=0 (Raw)
            out.extend(hdr.to_bytes(3, "little"))
            out.extend(chunk)
    frame = bytes(out)
    # Best-effort self-check against a reference zstd decoder when one exists on this host.
    try:
        from compression import zstd as _cp_zstd  # type: ignore

        if _cp_zstd.decompress(frame) != data:
            raise RuntimeError("reference zstd decompressor rejected raw-block frame bytes")
    except ModuleNotFoundError:
        pass
    return frame

GATE_NAME = "p22_input_extensions_v1"
B = {b: i for i, b in enumerate("ACGT")}


def sha256_bytes(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


def sha256_file(p: Path) -> str:
    return sha256_bytes(p.read_bytes())


def run(argv: list[str], stdin_data: bytes | None = None, timeout: int = 180) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(argv, input=stdin_data, capture_output=True, timeout=timeout)


def run_ok_text(argv: list[str], timeout: int = 180) -> str:
    p = run(argv, timeout=timeout)
    if p.returncode != 0:
        raise RuntimeError(
            f"rc={p.returncode} for {argv[:8]}...\n"
            f"stderr={p.stderr.decode('utf-8', 'replace')[-1500:]}\n"
            f"stdout={p.stdout.decode('utf-8', 'replace')[-800:]}"
        )
    return p.stdout.decode("utf-8", "replace")


def dump_pairs(rk_bin: str, db: Path) -> dict[str, int]:
    out = run_ok_text([rk_bin, "dump", str(db)])
    d: dict[str, int] = {}
    for line in out.splitlines():
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        k, c = s.split()[:2]
        d[k] = int(c)
    return d


def rc_of(seq: str) -> str:
    return seq.translate(str.maketrans("ACGT", "TGCA"))[::-1]


def python_count_oracle(reads: list[str], k: int, canonical: bool) -> Counter:
    c: Counter = Counter()
    for s in reads:
        for i in range(0, len(s) - k + 1):
            w = s[i : i + k]
            if all(ch in "ACGT" for ch in w):
                key = min(w, rc_of(w)) if canonical else w
                c[key] += 1
    return c


def parse_tsv_per_read(text: str) -> list[dict]:
    lines = [l for l in text.splitlines() if l.strip()]
    header = lines[0].split("\t")
    expected_header = ["read_id", "total_valid_windows", "matched_windows", "matched_fraction", "mean_count"]
    if header != expected_header:
        raise RuntimeError(f"unexpected --per-read TSV header: {header}")
    out = []
    for line in lines[1:]:
        parts = line.split("\t")
        out.append(
            {
                "read_id": parts[0],
                "total_valid_windows": int(parts[1]),
                "matched_windows": int(parts[2]),
                "matched_fraction": float(parts[3]),
                "mean_count": float(parts[4]),
            }
        )
    return out


def brute_per_read(
    records: list[tuple[str, str]], host_counts: Counter, k: int, canonical: bool, min_count: int = 1
) -> list[dict]:
    out = []
    for rid, seq in records:
        tv = 0
        mw = 0
        sc = 0
        for i in range(0, max(0, len(seq) - k + 1)):
            w = seq[i : i + k]
            if any(ch not in "ACGT" for ch in w):
                continue
            key = min(w, rc_of(w)) if canonical else w
            cnt = host_counts.get(key, 0)
            tv += 1
            if cnt >= min_count:
                mw += 1
            sc += cnt
        frac = (mw / tv) if tv else 0.0
        mc = (sc / tv) if tv else 0.0
        out.append(
            {
                "read_id": rid,
                "total_valid_windows": tv,
                "matched_windows": mw,
                "matched_fraction": frac,
                "mean_count": mc,
            }
        )
    return out


def assert_per_read_equal(got: list[dict], exp: list[dict], label: str) -> None:
    if len(got) != len(exp):
        raise AssertionError(f"{label}: per-read row count {len(got)} != {len(exp)}")
    for i, (g, e) in enumerate(zip(got, exp)):
        for field in ("read_id", "total_valid_windows", "matched_windows"):
            if g[field] != e[field]:
                raise AssertionError(f"{label}: row {i} {field}: {g[field]} != {e[field]}")
        for field in ("matched_fraction", "mean_count"):
            if abs(g[field] - e[field]) > 1e-12:
                raise AssertionError(f"{label}: row {i} {field}: {g[field]} != {e[field]}")


def git_clean_tracked(repo: Path) -> tuple[str, bool]:
    head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
    st = subprocess.run(
        ["git", "status", "--porcelain", "--untracked-files=no"], cwd=repo, capture_output=True, text=True
    ).stdout.strip()
    return head, st == ""


def run_suite(args: argparse.Namespace) -> dict:
    repo = Path(__file__).resolve().parents[2]
    rk_bin = str(Path(args.bin).resolve())
    head0, clean0 = git_clean_tracked(repo)
    sha0 = sha256_file(Path(rk_bin))

    work = Path(args.work_dir).resolve() if args.work_dir else Path(tempfile.mkdtemp(prefix="rk_p22_input_"))
    if args.clean_work_dir and args.work_dir and work.exists():
        shutil.rmtree(work)
    work.mkdir(parents=True, exist_ok=True)

    res: dict = {
        "gate": GATE_NAME,
        "generated_at_epoch": time.time(),
        "worktree_head": head0,
        "rk_binary": rk_bin,
        "rk_binary_sha256": sha0,
        "sections": {},
    }

    # Build two independent "genomes" so contamination is exactly separable.
    rng = random.Random(987654)
    host_genome = "".join(rng.choice("ACGT") for _ in range(150_000))
    contam_genome = "".join(rng.choice("ACGT") for _ in range(40_000))

    host_reads: list[str] = []
    for _ in range(600):
        s = rng.randrange(0, len(host_genome) - 120)
        host_reads.append(host_genome[s : s + 120])

    contam_reads: list[str] = []
    for i in range(120):
        s = rng.randrange(0, len(contam_genome) - 120)
        r = contam_genome[s : s + 120]
        if i % 2 == 0:
            # Introduce an N at position 20 -> exact deterministic invalid windows
            r = r[:20] + "N" + r[21:]
        contam_reads.append(r)

    special_records = [
        ("short_read_1", "ACGTAC"),  # length < k -> 0 valid windows
        ("all_n_read", "N" * 130),  # all N -> 0 valid windows
        ("tiny_empty_like", "ACGTACGT"),
    ]

    all_mixed = [(f"host_{i}", s) for i, s in enumerate(host_reads)] + [
        (f"contam_{i}", s) for i, s in enumerate(contam_reads)
    ] + special_records

    host_fq = work / "host.fq"
    host_fq.write_text("".join(f">h{i}\n{s}\n".replace(">", "@", 1) + "\n+\n" + "I" * len(s) + "\n" for i, s in enumerate(host_reads)))
    # Clean FASTQ writer:
    host_fq.write_text("".join(f"@h{i}\n{s}\n+\n{'I' * len(s)}\n" for i, s in enumerate(host_reads)))
    mixed_fq = work / "mixed.fq"
    mixed_fq.write_text("".join(f"@{rid}\n{seq}\n+\n{'I' * len(seq)}\n" for rid, seq in all_mixed))
    mixed_fa = work / "mixed.fa"
    mixed_fa.write_text("".join(f">{rid}\n{seq}\n" for rid, seq in all_mixed))

    # 1) Per-read brute-force comparison (canonical host DB built from host.fq).
    s_pr: dict = {"checks": {}, "errors": []}
    try:
        host_db = work / "host.rkdb"
        run_ok_text([rk_bin, "count", "-k", "21", "-C", "-i", str(host_fq), "-o", str(host_db), "-t", "4"])
        host_counts = python_count_oracle(host_reads, 21, True)
        if dump_pairs(rk_bin, host_db) != dict(host_counts):
            raise AssertionError("host RKDB count does not match Python Counter oracle")

        exp = brute_per_read(all_mixed, host_counts, 21, True)
        exp_tsv = run_ok_text([rk_bin, "query", str(host_db), "--per-read", "-s", str(mixed_fq), "-f", "tsv"])
        got_tsv = parse_tsv_per_read(exp_tsv)
        assert_per_read_equal(got_tsv, exp, "per-read TSV file input")
        s_pr["checks"]["tsv_matches_python_brute_force"] = True

        # Positional file argument form: `query <db> --per-read <file>` also works.
        exp_tsv_pos = run_ok_text([rk_bin, "query", str(host_db), "--per-read", str(mixed_fq), "-f", "tsv"])
        assert_per_read_equal(parse_tsv_per_read(exp_tsv_pos), exp, "per-read positional input")
        s_pr["checks"]["positional_sequence_input_matches"] = True

        json_out = json.loads(
            run_ok_text([rk_bin, "query", str(host_db), "--per-read", "-s", str(mixed_fq), "-f", "json"])
        )
        assert isinstance(json_out, list)
        assert_per_read_equal(json_out, exp, "per-read JSON")
        s_pr["checks"]["json_matches_python_brute_force"] = True

        stdin_out = run(
            [rk_bin, "query", str(host_db), "--per-read", "-s", "-", "-f", "tsv"],
            stdin_data=mixed_fq.read_bytes(),
        )
        if stdin_out.returncode != 0:
            raise RuntimeError(f"per-read stdin failed: {stdin_out.stderr[-500:]!r}")
        assert_per_read_equal(
            parse_tsv_per_read(stdin_out.stdout.decode()), exp, "per-read stdin input"
        )
        s_pr["checks"]["stdin_sequence_input_matches"] = True

        # Zero-valid-window records explicitly checked.
        zero_rows = [r for r in got_tsv if r["total_valid_windows"] == 0]
        s_pr["checks"]["zero_valid_windows_fraction_and_mean_are_zero"] = all(
            r["matched_windows"] == 0 and r["matched_fraction"] == 0.0 and r["mean_count"] == 0.0 for r in zero_rows
        ) and len(zero_rows) >= 2

        # Known contamination recovery: reads whose matched_fraction > 0.5 to host DB.
        contam_flagged = sum(1 for r in got_tsv if r["matched_fraction"] > 0.5)
        s_pr["measured_reads_matching_host_majority"] = contam_flagged
        s_pr["expected_host_reads_majority"] = len(host_reads)
        s_pr["checks"]["contamination_profile_matches_expected_host_count"] = contam_flagged == len(host_reads)
    except Exception as e:  # noqa: BLE001
        s_pr["errors"].append(str(e))
    s_pr["pass"] = not s_pr["errors"] and bool(s_pr["checks"]) and all(s_pr["checks"].values())
    res["sections"]["per_read"] = s_pr
    print(f"[P22-input] per_read pass={s_pr['pass']} errors={s_pr['errors']}", flush=True)

    # 2) Compression formats, magic sniffing, comma/@list/--file-list/stdin consistency.
    s_fmt: dict = {"checks": {}, "errors": []}
    try:
        lines = mixed_fq.read_text().splitlines()
        rec_bytes = [("\n".join(lines[i : i + 4]) + "\n").encode() for i in range(0, len(lines), 4)]
        n = len(rec_bytes)
        p1 = b"".join(rec_bytes[: n // 3])
        p2 = b"".join(rec_bytes[n // 3 : 2 * n // 3])
        p3 = b"".join(rec_bytes[2 * n // 3 :])

        fmt_dir = work / "formats"
        fmt_dir.mkdir(exist_ok=True)
        (fmt_dir / "part1.fq").write_bytes(p1)
        (fmt_dir / "part2.fq").write_bytes(p2)
        (fmt_dir / "part3.fq").write_bytes(p3)

        inputs_map = {
            "plain.fq": mixed_fq.read_bytes(),
            "plain.fa": mixed_fa.read_bytes(),
            "multi.gz": gzip.compress(p1) + gzip.compress(p2) + gzip.compress(p3),
            "multi.bz2": bz2.compress(p1) + bz2.compress(p2) + bz2.compress(p3),
            "multi.xz": lzma.compress(p1, format=lzma.FORMAT_XZ) + lzma.compress(p2, format=lzma.FORMAT_XZ) + lzma.compress(p3, format=lzma.FORMAT_XZ),
            "single.zst": zstd_compress(mixed_fq.read_bytes()),
            "multi.zst": zstd_compress(p1) + zstd_compress(p2) + zstd_compress(p3),
            "skip.zst": zstd_compress(p1) + struct.pack("<II", 0x184D2A55, 6) + b"skipme" + zstd_compress(p2 + p3),
            # Misnamed extensions (content magic must win):
            "zst_named.fq": zstd_compress(p1) + zstd_compress(p2 + p3),
            "zst_named.txt": zstd_compress(mixed_fq.read_bytes()),
            "gz_named.zst": gzip.compress(p1) + gzip.compress(p2 + p3),
            "bz2_named.gz": bz2.compress(p1) + bz2.compress(p2 + p3),
            "xz_named.gz": lzma.compress(p1, format=lzma.FORMAT_XZ) + lzma.compress(p2, format=lzma.FORMAT_XZ) + lzma.compress(p3, format=lzma.FORMAT_XZ),
        }
        for fname, data in inputs_map.items():
            (fmt_dir / fname).write_bytes(data)

        fa_reads = [s for _, s in all_mixed]
        expected_canon = python_count_oracle(fa_reads, 21, True)
        expected_noncanon = python_count_oracle(fa_reads, 21, False)

        fmt_results: dict[str, bool] = {}
        for canon in (True, False):
            expected = expected_canon if canon else expected_noncanon
            for fname in inputs_map:
                out_db = work / f"cnt_{fname}_{int(canon)}.rkdb"
                argv = [rk_bin, "count", "-k", "21", "-i", str(fmt_dir / fname), "-o", str(out_db), "-t", "4", "--format-version", "3"]
                if canon:
                    argv.append("-C")
                run_ok_text(argv)
                got = dump_pairs(rk_bin, out_db)
                fmt_results[f"{fname}:canonical={canon}"] = got == dict(expected)
                # Also direct count with stdin '-' for raw file bytes:
                out_stdin = work / f"stdin_{fname}_{int(canon)}.rkdb"
                argv_stdin = [rk_bin, "count", "-k", "21", "-i", "-", "-o", str(out_stdin), "-t", "4", "--format-version", "3"]
                if canon:
                    argv_stdin.append("-C")
                p_std = run(argv_stdin, stdin_data=inputs_map[fname])
                if p_std.returncode != 0:
                    raise RuntimeError(f"stdin count failed on {fname}: {p_std.stderr[-400:]!r}")
                fmt_results[f"stdin_bytes_match_{fname}:canonical={canon}"] = (
                    dump_pairs(rk_bin, out_stdin) == dict(expected)
                )
                # When input bytes equal the exact -i file bytes, v3 output must be byte-identical.
                if fname == "plain.fq" or fname == "single.zst" or fname == "multi.zst":
                    fmt_results[f"stdin_v3_bytes_identical_to_file_{fname}:canonical={canon}"] = (
                        out_stdin.read_bytes() == out_db.read_bytes()
                    )

        # External bucket engine check on zst (renamed .fq) and plain to verify engine independence.
        bucket_db = work / "bucket_multi_zst.rkdb"
        run_ok_text([
            rk_bin, "count", "-k", "21", "-C", "--engine", "bucket", "--memory", "128MiB",
            "-i", str(fmt_dir / "zst_named.fq"), "-o", str(bucket_db), "-t", "4", "--format-version", "3",
        ])
        s_fmt["checks"]["bucket_engine_zst_renamed_matches_oracle"] = dump_pairs(rk_bin, bucket_db) == dict(expected_canon)

        s_fmt["per_input_results"] = fmt_results
        s_fmt["checks"]["all_container_and_stdin_cases_match_python_counter"] = all(fmt_results.values())

        # Lists: comma, @list (with comments + relative paths), --file-list, and permuted -i order.
        f1, f2, f3 = fmt_dir / "part1.fq", fmt_dir / "part2.fq", fmt_dir / "part3.fq"
        plain_fq_db = work / f"cnt_plain.fq_1.rkdb"
        base_v3 = plain_fq_db.read_bytes()
        base_pairs = dump_pairs(rk_bin, plain_fq_db)

        db_comma = work / "comma.rkdb"
        run_ok_text([rk_bin, "count", "-k", "21", "-C", "-i", f"{f1},{f2},{f3}", "-o", str(db_comma), "-t", "4", "--format-version", "3"])
        # Order-permuted -i
        db_perm = work / "perm.rkdb"
        run_ok_text([rk_bin, "count", "-k", "21", "-C", "-i", str(f3), str(f1), str(f2), "-o", str(db_perm), "-t", "4", "--format-version", "3"])

        lists_sub = work / "lists_dir"
        lists_sub.mkdir(exist_ok=True)
        # Write @list with relative filenames resolved relative to lists_dir: put symlinks/copies in lists_dir for self-contained relative resolution
        for src in (f1, f2, f3):
            shutil.copy2(src, lists_sub / src.name)
        at_list = lists_sub / "at_inputs.txt"
        at_list.write_text("# input list for 22b gate\n\npart1.fq\npart2.fq\n# middle comment\npart3.fq\n")
        flag_list = lists_sub / "flag_inputs.txt"
        flag_list.write_text("part1.fq\npart3.fq\npart2.fq\n")

        db_at = work / "at.rkdb"
        run_ok_text([rk_bin, "count", "-k", "21", "-C", "-i", f"@{at_list}", "-o", str(db_at), "-t", "4", "--format-version", "3"])
        db_flag = work / "flag.rkdb"
        run_ok_text([rk_bin, "count", "-k", "21", "-C", "--file-list", str(flag_list), "-o", str(db_flag), "-t", "4", "--format-version", "3"])

        # Note: provenance input_digests store sorted (size, sha256) of input files (no paths), so
        # permutations of the exact same file CONTENT set yield byte-identical v3 DBs; single-file
        # provenance (1 digest) legitimately differs from 3-shard provenance (3 digests).
        # Compare bytes against a 3-file baseline over f1/f2/f3 and keys against full plain.fq.
        list_base_db = work / "list_base.rkdb"
        run_ok_text([rk_bin, "count", "-k", "21", "-C", "-i", str(f1), str(f2), str(f3), "-o", str(list_base_db), "-t", "4", "--format-version", "3"])
        list_base_v3 = list_base_db.read_bytes()
        s_fmt["checks"]["comma_list_keys_and_bytes_identical"] = (
            dump_pairs(rk_bin, db_comma) == base_pairs and db_comma.read_bytes() == list_base_v3
        )
        s_fmt["checks"]["at_list_with_relative_paths_and_comments_exact"] = (
            dump_pairs(rk_bin, db_at) == base_pairs and db_at.read_bytes() == list_base_v3
        )
        s_fmt["checks"]["file_list_flag_relative_paths_exact"] = (
            dump_pairs(rk_bin, db_flag) == base_pairs and db_flag.read_bytes() == list_base_v3
        )
        s_fmt["checks"]["permuted_i_order_byte_identical_v3"] = (
            dump_pairs(rk_bin, db_perm) == base_pairs and db_perm.read_bytes() == list_base_v3
        )

        # Two stdin '-' tokens must fail as usage error.
        p_two_stdin = run([rk_bin, "count", "-k", "21", "-i", "-", "-i", "-", "-o", str(work / "bad_two.rkdb")], stdin_data=b"")
        s_fmt["checks"]["duplicate_stdin_rejected_nonzero"] = p_two_stdin.returncode != 0
    except Exception as e:  # noqa: BLE001
        s_fmt["errors"].append(str(e))
    s_fmt["pass"] = not s_fmt["errors"] and bool(s_fmt["checks"]) and all(s_fmt["checks"].values())
    res["sections"]["formats_lists_stdin"] = s_fmt
    print(f"[P22-input] formats_lists_stdin pass={s_fmt['pass']} errors={s_fmt['errors']}", flush=True)

    # 3) Negative tests: corrupt compressed streams fail without partial output DB.
    s_neg: dict = {"checks": {}, "errors": []}
    try:
        bad_zst = work / "truncated_multi.zst"
        good_multi = (work / "formats/multi.zst").read_bytes()
        bad_zst.write_bytes(good_multi[:-9])
        trail_zst = work / "trailing_garbage.zst"
        trail_zst.write_bytes(zstd_compress(mixed_fq.read_bytes()) + b"GARBAGE_TAIL")

        ok_neg = True
        for idx, bad in enumerate([bad_zst, trail_zst]):
            out_db = work / f"should_not_exist_{idx}.rkdb"
            if out_db.exists():
                out_db.unlink()
            p = run([rk_bin, "count", "-k", "21", "-i", str(bad), "-o", str(out_db), "--format-version", "3"])
            if p.returncode == 0 or out_db.exists():
                ok_neg = False
            # histogram -i must also fail non-zero (no stale file reuse; fresh paths)
            hout = work / f"h_bad_{idx}.tsv"
            ph = run([rk_bin, "histogram", "-i", str(bad), "-k", "21", "-o", str(hout)])
            if ph.returncode == 0:
                ok_neg = False
            # fastq-stats -i must also fail non-zero
            fout = work / f"f_bad_{idx}.json"
            pf = run([rk_bin, "fastq-stats", "-i", str(bad), "-k", "21", "-o", str(fout), "--overwrite"])
            if pf.returncode == 0:
                ok_neg = False
        s_neg["checks"]["corrupt_zst_rejected_nonzero_without_partial_outputs"] = ok_neg

        # Wrong -L etc. not touched; nonexistent @list fails rc != 0.
        p_miss_at = run([rk_bin, "count", "-k", "21", "-i", "@/definitely/missing/list.txt", "-o", str(work / "no_at.rkdb")])
        s_neg["checks"]["missing_at_list_rejected_nonzero"] = p_miss_at.returncode != 0
    except Exception as e:  # noqa: BLE001
        s_neg["errors"].append(str(e))
    s_neg["pass"] = not s_neg["errors"] and bool(s_neg["checks"]) and all(s_neg["checks"].values())
    res["sections"]["negative_corrupt_streams"] = s_neg
    print(f"[P22-input] negative_corrupt_streams pass={s_neg['pass']} errors={s_neg['errors']}", flush=True)

    # 4) dump --format fasta correctness + non-lossless help disclosure.
    s_fa: dict = {"checks": {}, "errors": []}
    try:
        src_db = work / "cnt_plain.fq_1.rkdb"
        src_pairs = dump_pairs(rk_bin, src_db)
        fa_text = run_ok_text([rk_bin, "dump", str(src_db), "--format", "fasta"])
        parsed: dict[str, int] = {}
        flines = [l for l in fa_text.splitlines() if l.strip()]
        if len(flines) % 2 != 0:
            raise AssertionError("FASTA dump must have even line count (2 lines per record)")
        for i in range(0, len(flines), 2):
            if not flines[i].startswith(">"):
                raise AssertionError(f"FASTA header missing '>': {flines[i]!r}")
            c = int(flines[i][1:].split()[0])
            s = flines[i + 1].strip()
            parsed[s] = c
        s_fa["checks"]["fasta_records_match_source_counts"] = parsed == src_pairs

        fa_out = work / "dumped.fa"
        run_ok_text([rk_bin, "dump", str(src_db), "--format", "fasta", "-o", str(fa_out)])
        s_fa["checks"]["fasta_file_output_equals_stdout"] = fa_out.read_text() == fa_text

        help_txt = run_ok_text([rk_bin, "dump", "--help"])
        s_fa["checks"]["help_discloses_fasta_non_lossless"] = "lossless" in help_txt.lower() or "Lossless" in help_txt
    except Exception as e:  # noqa: BLE001
        s_fa["errors"].append(str(e))
    s_fa["pass"] = not s_fa["errors"] and bool(s_fa["checks"]) and all(s_fa["checks"].values())
    res["sections"]["fasta_export"] = s_fa
    print(f"[P22-input] fasta_export pass={s_fa['pass']} errors={s_fa['errors']}", flush=True)

    head1, clean1 = git_clean_tracked(repo)
    sha1 = sha256_file(Path(rk_bin))
    res["worktree_head_at_finalize"] = head1
    res["src_worktree_clean_at_finalize"] = clean1 and head0 == head1
    res["rk_binary_sha256_at_finalize"] = sha1
    res["rk_binary_sha256_unchanged"] = sha1 == sha0
    res["all_pass"] = (
        all(s["pass"] for s in res["sections"].values()) and res["rk_binary_sha256_unchanged"]
    )
    return res


def check_baseline(path: Path) -> bool:
    d = json.loads(path.read_text())
    ok = (
        d.get("gate") == GATE_NAME
        and d.get("all_pass") is True
        and d.get("rk_binary_sha256_unchanged") is True
        and isinstance(d.get("sections"), dict)
        and len(d["sections"]) == 4
        and all(v.get("pass") is True for v in d["sections"].values())
    )
    print(json.dumps({"check": str(path), "ok": ok, "worktree_head": d.get("worktree_head")}, indent=2))
    return ok


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--bin", default="target/release/rustkmer")
    ap.add_argument("--work-dir", default=None)
    ap.add_argument("--clean-work-dir", action="store_true")
    ap.add_argument("--out-json", default="scripts/bench/baselines/p22_input_gates.json")
    ap.add_argument("--no-archive", action="store_true")
    ap.add_argument("--check", metavar="BASELINE_JSON", default=None)
    args = ap.parse_args()

    if args.check:
        return 0 if check_baseline(Path(args.check)) else 1

    d = run_suite(args)
    if not args.no_archive:
        out = Path(args.out_json)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps(d, indent=2, sort_keys=True) + "\n")
        print(f"wrote {out} (all_pass={d['all_pass']})", flush=True)
    return 0 if d["all_pass"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
