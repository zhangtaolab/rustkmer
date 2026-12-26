#!/usr/bin/env python3
"""`count_pass` verifier for multi-tool k-mer benchmarks.

Never trusts JF's default-truncated `histo` sum as total observations:
- `total_observations` is computed by direct summation over `dump` output (`jellyfish dump -c -t -L 1`,
  `kmc_tools transform <db> dump`, `meryl print`, or direct 20-byte `.rkdb` record iteration).
- `distinct` is the exact number of distinct keys emitted by `dump` (full mode) or verified streaming
  count / header `total_kmers` (sampled mode on very large sets).
- Verifies exact equality with an independent Python Counter oracle (`full` mode, used for the
  mandatory Benchmark A multi-tool gate), plus explicit >=2000 sampled key checks (highest-count
  keys + uniform random keys) and deterministic absent-key probes.
"""
from __future__ import annotations

import bz2
import collections
import gzip
import lzma
import random
import struct
import subprocess
from pathlib import Path
from typing import Iterable, Iterator

COMP_TBL = str.maketrans("ACGT", "TGCA")
BASES = ("A", "C", "G", "T")


def rc(s: str) -> str:
    return s.translate(COMP_TBL)[::-1]


def canonical(s: str) -> str:
    r = rc(s)
    return s if s < r else r


def normalize_canon_dict(d: dict[str, int]) -> dict[str, int]:
    """Normalize any canonical-representative dict to standard ASCII min(k, rc(k)) keys.

    Needed for meryl `count` canonical output (meryl internal canonical alphabet is ACTG rather
    than ASCII ACGT; the canonical equivalence class {k, rc(k)} and its count are identical).
    """
    out: dict[str, int] = {}
    for k, c in d.items():
        nk = canonical(k)
        out[nk] = out.get(nk, 0) + c
    return out


def iter_sequences(path: str | Path) -> Iterator[str]:
    s = str(path).lower()
    if s.endswith(".gz"):
        fh = gzip.open(path, "rt")
    elif s.endswith(".bz2"):
        fh = bz2.open(path, "rt")
    elif s.endswith(".xz"):
        fh = lzma.open(path, "rt")
    else:
        fh = open(path, "r")
    with fh:
        first = fh.readline()
        if not first:
            return
        first_ch = first[0]
        if first_ch == ">":
            seq_parts: list[str] = []
            for line in fh:
                if line.startswith(">"):
                    if seq_parts:
                        yield "".join(seq_parts)
                    seq_parts = []
                else:
                    seq_parts.append(line.strip())
            if seq_parts:
                yield "".join(seq_parts)
        elif first_ch == "@":
            # Standard 4-line FASTQ records: header, seq, '+', qual, then next header.
            header = first
            while header and header.strip():
                seq_line = fh.readline()
                if not seq_line:
                    break
                fh.readline()  # '+'
                qual = fh.readline()
                if not qual:
                    break
                yield seq_line.strip()
                header = fh.readline()
        else:
            raise ValueError(f"cannot sniff FASTA/FASTQ from {path}")


def oracle_counter(paths: list[str | Path], k: int, is_canon: bool,
                   max_windows: int = 50_000_000) -> dict[str, int]:
    """Independent Python Counter oracle with a window cap guard."""
    counts: dict[str, int] = {}
    obs = 0
    for p in paths:
        for seq in iter_sequences(p):
            u = seq.upper()
            n = len(u) - k + 1
            if n <= 0:
                continue
            obs += n
            if obs > max_windows:
                raise ValueError(
                    f"oracle window count exceeded max_windows={max_windows}; use sampled mode"
                )
            for i in range(n):
                w = u[i:i + k]
                if not all(ch in "ACGT" for ch in w):
                    continue
                key = canonical(w) if is_canon else w
                counts[key] = counts.get(key, 0) + 1
    return counts


def decode_u64_key(key: int, k: int) -> str:
    chars = []
    v = key
    for _ in range(k):
        chars.append(BASES[v & 3])
        v >>= 2
    return "".join(reversed(chars))


def iter_rkdb(path: str | Path) -> Iterator[tuple[str, int]]:
    data = Path(path).read_bytes()
    if data[:4] != b"RKDB":
        raise ValueError(f"not an RKDB file: {path}")
    k = data[6]
    total = struct.unpack_from("<Q", data, 10)[0]
    off = struct.unpack_from("<Q", data, 26)[0]
    if len(data) < off + total * 20:
        raise ValueError(f"truncated RKDB file: {path}")
    mv = memoryview(data)
    for i in range(total):
        pos = off + i * 20
        key = int.from_bytes(mv[pos:pos + 16], "little")
        cnt = struct.unpack_from("<I", mv, pos + 16)[0]
        yield decode_u64_key(key, k), cnt


def parse_jf_dump_text(text: str) -> dict[str, int]:
    out: dict[str, int] = {}
    for line in text.splitlines():
        parts = line.split()
        if len(parts) >= 2:
            out[parts[0]] = int(parts[1])
    return out


def build_sample_keys(reference: dict[str, int], sample_n: int, top_n: int, absent_n: int,
                      seed: int) -> tuple[list[str], list[str]]:
    """Deterministic sample: top-N highest-count keys + uniform random sample + absent probes."""
    rng = random.Random(seed)
    top_keys = [k for k, _ in sorted(reference.items(), key=lambda kv: (-kv[1], kv[0]))[:top_n]]
    remaining_n = max(0, sample_n - len(top_keys))
    all_keys = sorted(reference.keys())
    rand_keys = rng.sample(all_keys, min(remaining_n, len(all_keys))) if all_keys else []
    sampled = sorted(set(top_keys) | set(rand_keys))

    alphabet = "ACGT"
    absent: list[str] = []
    k_guess = len(all_keys[0]) if all_keys else 21
    # Probe synthetic keys outside reference (deterministic strings with distinctive pattern).
    candidates = []
    for i in range(absent_n * 4):
        # Construct valid DNA strings deterministically from a counter.
        v = i * 2654435761 + 17
        s = []
        for _ in range(k_guess):
            s.append(alphabet[v & 3])
            v >>= 2
        candidates.append("".join(s))
    ref_set = set(reference.keys())
    for c in candidates:
        if c not in ref_set:
            absent.append(c)
            if len(absent) >= absent_n:
                break
    return sampled, absent


def verify_full_against_oracle(oracle: dict[str, int],
                               tool_counts: dict[str, dict[str, int]],
                               sample_n: int = 2000, top_n: int = 64,
                               absent_n: int = 64, seed: int = 20261226) -> dict:
    """Exact full-dictionary verification + explicit >=2000 sampled-key report per tool."""
    oracle_total = sum(oracle.values())
    oracle_distinct = len(oracle)
    oracle_max = max(oracle.values()) if oracle else 0
    oracle_min = min(oracle.values()) if oracle else 0
    sampled, absent = build_sample_keys(oracle, sample_n, top_n, absent_n, seed)

    tools_report = {}
    overall_pass = True
    for name, d in sorted(tool_counts.items()):
        total_obs = sum(d.values())  # direct sum over emitted counts, never histo
        distinct = len(d)
        mismatch_count = 0
        # Full dict equality check (all keys & counts).
        for k, v in oracle.items():
            if d.get(k) != v:
                mismatch_count += 1
                if mismatch_count > 20:
                    break
        extra_keys = 0
        if distinct != oracle_distinct:
            ref_keys = set(oracle)
            extra_keys = sum(1 for kk in d if kk not in ref_keys)
        sample_mismatches = sum(1 for k in sampled if d.get(k) != oracle[k])
        absent_false_positives = sum(1 for k in absent if d.get(k, 0) != 0)
        singletons_kept = (oracle_min != 1) or any(v == 1 for v in d.values())
        max_count_exact = (max(d.values()) if d else 0) == oracle_max

        min_sample_req = min(sample_n, oracle_distinct) if oracle_distinct > 0 else 0
        passed = (
            distinct == oracle_distinct
            and total_obs == oracle_total
            and mismatch_count == 0
            and extra_keys == 0
            and sample_mismatches == 0
            and absent_false_positives == 0
            and singletons_kept
            and max_count_exact
            and len(sampled) >= min_sample_req
        )
        overall_pass = overall_pass and passed
        tools_report[name] = {
            "distinct": distinct,
            "total_observations": total_obs,
            "total_obs_method": "direct sum over dump counts (no histo)",
            "mismatch_keys_found": mismatch_count,
            "extra_keys": extra_keys,
            "sampled_keys_checked": len(sampled),
            "sampled_key_mismatches": sample_mismatches,
            "absent_probes_checked": len(absent),
            "absent_false_positives": absent_false_positives,
            "singletons_kept": singletons_kept,
            "max_count_observed": max(d.values()) if d else 0,
            "max_count_exact": max_count_exact,
            "full_dict_exact_match": distinct == oracle_distinct and mismatch_count == 0 and extra_keys == 0,
            "count_pass": bool(passed),
        }
    return {
        "mode": "full",
        "count_pass": bool(overall_pass),
        "oracle_distinct": oracle_distinct,
        "oracle_total_observations": oracle_total,
        "oracle_max_count": oracle_max,
        "tools": tools_report,
    }


# awk program that streams `<key> <count>` lines (space or tab separated) and computes exact
# distinct line count + total observation sum + records matches for keys in a sample file.
# Used for `sampled` mode on huge inputs (e.g. Benchmark B 261M keys) with O(sample_size) RAM.
STREAM_AWK_SUMMARY = r"""
NR==FNR { want[$1] = 1; next }
{
  n += 1;
  s += $NF;
  if ($1 in want) {
    print $1 "\t" $NF >> found_file;
  }
}
END {
  printf "%d\t%.0f\n", n, s;
}
"""


AWK_STREAM_CANON_STDIN = r"""
NR==FNR { want[$1]=1; next }
/^#/ { next }
NF>=2 {
  n += 1;
  s += $NF;
  if ($1 in want) print $1 "\t" $NF >> found_file;
}
END { printf "%d\t%.0f\n", n, s }
"""


def sample_keys_seek_rkdb(rkdb_path: str | Path, n_sample: int = 4000) -> dict[str, int]:
    """Deterministic evenly-strided sample of (key_str -> count) from a sorted .rkdb via file seeks.

    Uses O(sample_size) memory (reads only 20-byte records at strided positions), never loads the
    whole database into memory. Includes both ends of the sorted range.
    """
    with open(rkdb_path, "rb") as f:
        hdr = f.read(42)
        assert hdr[:4] == b"RKDB", "not an RKDB file"
        k = hdr[6]
        total = struct.unpack_from("<Q", hdr, 10)[0]
        off = struct.unpack_from("<Q", hdr, 26)[0]
        if total == 0:
            return {}
        m = min(n_sample, total)
        indices = sorted(set(int(round(i * (total - 1) / max(1, m - 1))) for i in range(m)))
        out: dict[str, int] = {}
        for idx in indices:
            f.seek(off + idx * 20)
            rec = f.read(20)
            key_int = int.from_bytes(rec[:16], "little")
            cnt = struct.unpack_from("<I", rec, 16)[0]
            out[decode_u64_key(key_int, k)] = cnt
        return out


def validate_dump_stream_against_expected(
    dump_argv: list[str],
    sample_keys_file: str,
    found_file: str,
    sample_expected: dict[str, int],
    absent_canon_set: set[str],
    expected_distinct: int | None,
    expected_total_obs: int | None,
    tool_label: str = "",
    timeout_s: int = 3600,
) -> dict:
    """Stream one tool's full native `dump` through awk to compute exact line count (distinct),
    direct sum of counts (total_observations, never JF histo), and matched sample key counts.

    `sample_keys_file` should contain all candidate raw forms (for canonical tools we pass both
    `q` and `rc(q)` so meryl's ACTG representative also matches). Found raw keys are normalized via
    standard ASCII `canonical()` in Python and compared to `sample_expected` and absent probes.
    """
    import tempfile
    Path(found_file).unlink(missing_ok=True)
    with tempfile.TemporaryFile() as err_f:
        # stderr goes to an unlinked temp FILE, never PIPE (prevents 64 KiB pipe-buffer deadlock
        # when a tool writes diagnostics to stderr during a long full dump).
        dump_p = subprocess.Popen(dump_argv, stdout=subprocess.PIPE, stderr=err_f)
        try:
            awk_p = subprocess.run(
                ["awk", "-v", f"found_file={found_file}", AWK_STREAM_CANON_STDIN, sample_keys_file, "-"],
                stdin=dump_p.stdout, capture_output=True, text=True, check=False, timeout=timeout_s,
            )
        except Exception:
            dump_p.kill()
            raise
        finally:
            dump_p.stdout.close()
            dump_p.wait(timeout=300)
        if dump_p.returncode != 0 or awk_p.returncode != 0:
            err_f.seek(0)
            dump_err = err_f.read().decode("utf-8", errors="replace")
            raise RuntimeError(
                f"dump stream failed for {tool_label or dump_argv[0]}: dump_rc={dump_p.returncode} awk_rc={awk_p.returncode} "
                f"dump_err={dump_err[-500:]} awk_err={awk_p.stderr[-400:]}"
            )

    parts = awk_p.stdout.strip().split()
    n_dumped = int(parts[0]) if parts else 0
    total_obs_sum = int(parts[1]) if len(parts) > 1 else 0

    found_std: dict[str, int] = {}
    dup_canon = False
    for line in Path(found_file).read_text().splitlines() if Path(found_file).exists() else []:
        kv = line.split()
        if len(kv) >= 2:
            sk = canonical(kv[0])
            if sk in found_std:
                dup_canon = True
            found_std[sk] = int(kv[1])

    sample_mismatches = sum(1 for k, exp in sample_expected.items() if found_std.get(k, 0) != exp)
    absent_fp = sum(1 for ak in absent_canon_set if found_std.get(ak, 0) != 0)
    distinct_ok = (expected_distinct is None) or (n_dumped == expected_distinct)
    total_ok = (expected_total_obs is None) or (total_obs_sum == expected_total_obs)
    passed = bool(
        distinct_ok and total_ok and not dup_canon
        and sample_mismatches == 0 and absent_fp == 0
    )
    return {
        "distinct_from_full_dump_line_count": n_dumped,
        "total_observations_from_full_dump_sum": total_obs_sum,
        "total_obs_method": "direct awk sum over full native dump stream (never default-truncated histo)",
        "expected_distinct": expected_distinct,
        "expected_total_observations": expected_total_obs,
        "distinct_exact": distinct_ok,
        "total_observations_exact": total_ok,
        "sampled_keys_checked": len(sample_expected),
        "sampled_key_mismatches": sample_mismatches,
        "absent_probes_checked": len(absent_canon_set),
        "absent_false_positives": absent_fp,
        "duplicate_keys_after_canonical_normalization": dup_canon,
        "count_pass": passed,
    }


def build_canon_want_and_expected(sample_expected: dict[str, int], absent_keys: list[str]) -> tuple[list[str], dict[str, int], set[str]]:
    """Return (want_raw_keys list, sample_expected_std dict, absent_canon set).

    Adds both `q` and `rc(q)` to want_raw_keys (for meryl ACTG canonical representatives).
    Absent probes keep neither `q` nor `rc(q)` in canonical databases -> expected 0.
    """
    want = set()
    for q in sample_expected:
        want.add(q)
        want.add(rc(q))
    absent_canon = set()
    for a in absent_keys:
        ca = canonical(a)
        absent_canon.add(ca)
        want.add(a)
        want.add(rc(a))
    return sorted(want), dict(sample_expected), absent_canon


def awk_stream_summary(dump_file: str, sample_keys_file: str, found_file: str) -> tuple[int, int, dict[str, int]]:
    """Run exact direct-dump sum + sampled-key extraction in one O(sample) pass via awk."""
    p = subprocess.run(
        ["awk", "-v", f"found_file={found_file}", STREAM_AWK_SUMMARY, sample_keys_file, dump_file],
        capture_output=True, text=True, check=True,
    )
    parts = p.stdout.strip().split()
    n_lines = int(parts[0]) if parts else 0
    total_obs = int(parts[1]) if len(parts) > 1 else 0
    found: dict[str, int] = {}
    for line in Path(found_file).read_text().splitlines() if Path(found_file).exists() else []:
        kv = line.split()
        if len(kv) >= 2:
            found[kv[0]] = int(kv[1])
    return n_lines, total_obs, found


def verify_sampled(
    reference_pairs: dict[str, int] | None,
    reference_distinct: int,
    reference_total_obs: int,
    sample_expected: dict[str, int],
    tool_summaries: dict[str, dict],
    absent_keys: list[str] | None = None,
) -> dict:
    """Verify per-tool streaming summary dicts produced from direct dumps / header checks.

    Each entry in `tool_summaries` must contain:
      distinct, total_observations, found_sample_counts (dict of key->count from dump).
    `reference_pairs` maps sample keys (plus absent probes with expected 0) to expected counts.
    """
    expected_sample = dict(sample_expected)
    absent_keys = absent_keys or []
    for ak in absent_keys:
        expected_sample[ak] = 0

    out_tools = {}
    all_ok = True
    for name, s in sorted(tool_summaries.items()):
        found = s.get("found_sample_counts", {})
        sample_mismatches = sum(1 for k, exp in expected_sample.items() if found.get(k, 0) != exp)
        distinct_ok = int(s["distinct"]) == int(reference_distinct)
        total_ok = int(s["total_observations"]) == int(reference_total_obs)
        passed = distinct_ok and total_ok and sample_mismatches == 0
        all_ok = all_ok and passed
        out_tools[name] = {
            "distinct": s["distinct"],
            "total_observations": s["total_observations"],
            "total_obs_method": s.get("total_obs_method", "direct sum over dump / verified stats"),
            "distinct_exact": distinct_ok,
            "total_observations_exact": total_ok,
            "sampled_keys_checked": len(expected_sample),
            "sampled_key_mismatches": sample_mismatches,
            "count_pass": bool(passed),
        }
    return {
        "mode": "sampled",
        "count_pass": bool(all_ok),
        "reference_distinct": reference_distinct,
        "reference_total_observations": reference_total_obs,
        "tools": out_tools,
        "reference_pairs_used": reference_pairs is not None,
    }
