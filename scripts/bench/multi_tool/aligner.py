#!/usr/bin/env python3
"""CLI parameter aligner for multi-tool fair k-mer benchmarking.

Every builder is pure (argv construction only, no subprocess execution), uses explicit canonical
alignment (canonical `-C` / default canonical with noncanonical `-b` for KMC, `count` vs
`count-forward` for meryl), enforces KMC `-ci1` and a non-truncating `-cs` cap (>= 1,000,000 by
default, checked against required minimum so 30,732 / 100,000 max counts are never truncated),
and uses a fixed JF `-s` grid from config.
"""
from __future__ import annotations

import json
import shlex
from pathlib import Path

DEFAULT_CONFIG_PATH = Path(__file__).resolve().parent / "config.json"


def load_config(path: str | Path | None = None) -> dict:
    p = Path(path) if path is not None else DEFAULT_CONFIG_PATH
    return json.loads(p.read_text())


def is_compressed(path: str | Path) -> bool:
    s = str(path).lower()
    return s.endswith((".gz", ".bz2", ".xz"))


def decompressor_cmd(cfg: dict, input_path: str | Path) -> str:
    s = str(input_path).lower()
    for suffix, cmd in cfg["alignment"]["jf_decompressors"].items():
        if s.endswith(suffix):
            return cmd
    raise ValueError(f"unsupported compressed input extension for JF generator: {input_path}")


def rustkmer_count_argv(rk_bin: str, input_paths: list[str] | str, out_path: str, k: int,
                        canonical: bool, threads: int, extra: list[str] | None = None) -> list[str]:
    inputs = [input_paths] if isinstance(input_paths, (str, Path)) else list(input_paths)
    argv = [rk_bin, "count", "-k", str(k), "-i", *inputs, "-o", out_path, "-t", str(threads)]
    if canonical:
        argv.append("-C")
    if extra:
        argv.extend(extra)
    return argv


def jellyfish_count_argv(cfg: dict, jf_bin: str, input_path: str, out_path: str, k: int,
                         canonical: bool, threads: int, s_size: str,
                         timing_path: str | None = None, gen_file: str | None = None) -> list[str]:
    s_grid = cfg["alignment"]["jf_size_grid"]
    if s_size not in s_grid:
        raise ValueError(f"JF size {s_size!r} not in pinned grid {s_grid}")
    argv = [jf_bin, "count", "-m", str(k), "-s", s_size, "-t", str(threads), "-o", out_path]
    if timing_path is not None:
        argv += ["--timing", timing_path]
    if canonical:
        argv.append("-C")
    if is_compressed(input_path):
        if gen_file is None:
            raise ValueError("JF on compressed input requires -g generator file (gen_file=...)")
        argv += ["-g", gen_file, "-G", "1"]
    else:
        argv.append(input_path)
    return argv


def write_jf_generator_file(cfg: dict, input_path: str, gen_file: str) -> str:
    """Write a JF -g generator command file running an external decompressor to stdout.

    JF 2.3.1's native `-g` generator mechanism executes each command line and reads its stdout
    stream (verified in verify_install.py and locally). Quoting via shlex.quote prevents path
    whitespace/injection issues.
    """
    cmd = decompressor_cmd(cfg, input_path)
    Path(gen_file).write_text(f"{cmd} {shlex.quote(str(Path(input_path).resolve()))}\n")
    return gen_file


def jellyfish_pipe_argv(cfg: dict, jf_bin: str, input_path: str, out_path: str, k: int,
                        canonical: bool, threads: int, s_size: str,
                        timing_path: str | None = None) -> list[str]:
    """Shell pipeline `decompressor | jellyfish count ... /dev/stdin` argv for bash -c.

    Alternative JF compressed-input method measured side-by-side with `-g` so JF gets its best
    observed pipeline wall (both include decompression inside the timed command).
    """
    s_grid = cfg["alignment"]["jf_size_grid"]
    if s_size not in s_grid:
        raise ValueError(f"JF size {s_size!r} not in pinned grid {s_grid}")
    dec = decompressor_cmd(cfg, input_path)
    q_in = shlex.quote(str(Path(input_path).resolve()))
    q_jf = shlex.quote(str(jf_bin))
    canon_flag = "-C" if canonical else ""
    tflag = f"--timing {shlex.quote(timing_path)}" if timing_path else ""
    script = (
        f"set -o pipefail; {dec} {q_in} | {q_jf} count -m {k} -s {shlex.quote(s_size)} "
        f"-t {threads} -o {shlex.quote(out_path)} {canon_flag} {tflag} /dev/stdin"
    )
    return ["bash", "-c", script]


def kmc_format_flag(input_path: str | Path) -> str:
    """KMC requires explicit `-fa` for FASTA or `-fq` for FASTQ (default mode is FASTQ)."""
    s = str(input_path).lower()
    for ext in (".gz", ".bz2", ".xz"):
        if s.endswith(ext):
            s = s[: -len(ext)]
            break
    if s.endswith((".fa", ".fasta", ".fna", ".fas")):
        return "-fa"
    return "-fq"


def kmc_count_argv(cfg: dict, kmc_bin: str, input_path: str, out_prefix: str, k: int,
                   canonical: bool, threads: int, tmp_dir: str) -> list[str]:
    a = cfg["alignment"]
    cs_val = int(a["kmc_max_count_cap"])
    cs_min = int(a.get("kmc_cs_min_required", 100000))
    if cs_val < cs_min:
        raise ValueError(f"KMC -cs cap {cs_val} below required {cs_min} (would risk count truncation)")
    if a["kmc_min_count_flag"] != "-ci1":
        raise ValueError("KMC min count flag must be -ci1 (singletons must not be filtered)")
    argv = [kmc_bin, f"-k{k}", a["kmc_min_count_flag"], a["kmc_max_count_cap_flag"],
            f"-t{threads}", kmc_format_flag(input_path)]
    if not canonical:
        argv.append(a["kmc_noncanonical_flag"])
    argv += [input_path, out_prefix, tmp_dir]
    return argv


def kmc_dump_argv(cfg: dict, kmc_tools_bin: str, out_prefix: str, dump_path: str) -> list[str]:
    return [kmc_tools_bin, "transform", out_prefix, "dump", dump_path]


def meryl_count_argv(cfg: dict, meryl_bin: str, input_path: str, out_dir: str, k: int,
                     canonical: bool, threads: int) -> list[str]:
    a = cfg["alignment"]
    cmd = a["meryl_canonical_command"] if canonical else a["meryl_noncanonical_command"]
    return [meryl_bin, cmd, f"k={k}", f"threads={threads}", input_path, "output", out_dir]


def meryl_print_argv(cfg: dict, meryl_bin: str, out_dir: str) -> list[str]:
    return [meryl_bin, "print", out_dir]


def dsk_count_argv(dsk_bin: str, input_path: str, out_path: str, k: int, canonical: bool,
                   threads: int) -> list[str]:
    # DSK canonical is default; -b switches to non-canonical? DSK uses `-b` for non-canonical in
    # DSK 2.3 (`-b` boolean false by default = canonical). Keep DSK optional/secondary (not in hard gate).
    argv = [dsk_bin, "-file", input_path, "-kmer-size", str(k), "-out", out_path, "-nb-cores", str(threads)]
    if not canonical:
        argv += ["-b"]
    return argv


def aligner_description(cfg: dict, canonical: bool) -> dict:
    a = cfg["alignment"]
    return {
        "k_canonical": canonical,
        "jellyfish": f"-C (canonical), -s in fixed grid {a['jf_size_grid']}, --timing segment file; gz via -g external generator and/or stdin pipe",
        "kmc": f"{a['kmc_min_count_flag']} (keep singletons), {a['kmc_max_count_cap_flag']} (no truncation), canonical default / {a['kmc_noncanonical_flag']} for non-canonical",
        "meryl": f"{a['meryl_canonical_command']} / {a['meryl_noncanonical_command']}, k=<k>, threads=<t>",
    }
