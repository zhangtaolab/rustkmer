# multi_tool — Phase 19 Multi-Tool Fair k-mer Benchmark

## Overview
Pinned multi-tool k-mer counting benchmark framework (Phase 19 plan item 5). It compares
rustkmer against Jellyfish, KMC, and meryl under explicitly aligned CLI semantics (DSK aligner support exists but the driver runs JF/KMC/meryl/rustkmer only; DSK is optional/secondary)
(canonical mode, singleton retention, non-truncating count caps), verifies every tool's
counts against an independent Python oracle (`count_pass`), and can re-execute itself
inside a pinned Docker image for environment-identical runs. Tool versions and alignment
flags are pinned in `config.json`; the container build is gated by `verify_install.py`.
Package docstring: "Phase 19 multi-tool fair k-mer benchmark framework (pinned containers,
aligned CLI, count_pass)" [scripts/bench/multi_tool/__init__.py:__doc__].

## Interface

### aligner.py — pure CLI argv builders (no subprocess execution)
- `DEFAULT_CONFIG_PATH`, `load_config(path=None)` — load the packaged alignment config [scripts/bench/multi_tool/aligner.py:DEFAULT_CONFIG_PATH] [scripts/bench/multi_tool/aligner.py:load_config]
- `is_compressed(path)`, `decompressor_cmd(cfg, input_path)` — suffix detection and configured external decompressor resolution [scripts/bench/multi_tool/aligner.py:is_compressed] [scripts/bench/multi_tool/aligner.py:decompressor_cmd]
- `rustkmer_count_argv(...)` — rustkmer count argv with optional `-C` [scripts/bench/multi_tool/aligner.py:rustkmer_count_argv]
- `jellyfish_count_argv(...)`, `jellyfish_pipe_argv(...)`, `write_jf_generator_file(...)` — JF count argv from the pinned `-s` grid, `bash -c` decompressor pipeline, and `-g` generator file [scripts/bench/multi_tool/aligner.py:jellyfish_count_argv] [scripts/bench/multi_tool/aligner.py:jellyfish_pipe_argv] [scripts/bench/multi_tool/aligner.py:write_jf_generator_file]
- `kmc_format_flag(path)`, `kmc_count_argv(...)`, `kmc_dump_argv(...)` — KMC `-fa`/`-fq` selection, validated count argv, and `kmc_tools transform ... dump` argv [scripts/bench/multi_tool/aligner.py:kmc_format_flag] [scripts/bench/multi_tool/aligner.py:kmc_count_argv] [scripts/bench/multi_tool/aligner.py:kmc_dump_argv]
- `meryl_count_argv(...)`, `meryl_print_argv(...)` — meryl `count`/`count-forward` and `print` argv [scripts/bench/multi_tool/aligner.py:meryl_count_argv] [scripts/bench/multi_tool/aligner.py:meryl_print_argv]
- `dsk_count_argv(...)` — DSK argv (`-b` for non-canonical) [scripts/bench/multi_tool/aligner.py:dsk_count_argv]
- `aligner_description(cfg, canonical)` — dict describing the alignment conventions [scripts/bench/multi_tool/aligner.py:aligner_description]

### count_pass.py — count verification against an independent oracle
- `rc`, `canonical`, `normalize_canon_dict`, `COMP_TBL`, `BASES` — canonical-representative helpers [scripts/bench/multi_tool/count_pass.py:rc] [scripts/bench/multi_tool/count_pass.py:canonical] [scripts/bench/multi_tool/count_pass.py:normalize_canon_dict]
- `iter_sequences(path)` — stream FASTA/FASTQ (plain or gz/bz2/xz) sequences [scripts/bench/multi_tool/count_pass.py:iter_sequences]
- `oracle_counter(paths, k, is_canon, max_windows=50_000_000)` — independent Python Counter oracle iterating input file paths (via `iter_sequences`) with a window cap; the sequences-taking oracle is `verify_install.py:oracle_counts(seqs, …)` [scripts/bench/multi_tool/count_pass.py:oracle_counter]
- `decode_u64_key`, `iter_rkdb(path)` — packed-key decode and RKDB record iteration [scripts/bench/multi_tool/count_pass.py:decode_u64_key] [scripts/bench/multi_tool/count_pass.py:iter_rkdb]
- `parse_jf_dump_text(text)` — Jellyfish dump text parser [scripts/bench/multi_tool/count_pass.py:parse_jf_dump_text]
- `build_sample_keys(...)` — deterministic top-N + uniform-random sample and absent probes (seed 20261226) [scripts/bench/multi_tool/count_pass.py:build_sample_keys]
- `verify_full_against_oracle(...)` — exact full-dictionary plus sampled-key verification per tool [scripts/bench/multi_tool/count_pass.py:verify_full_against_oracle]
- `STREAM_AWK_SUMMARY`, `AWK_STREAM_CANON_STDIN`, `awk_stream_summary(...)`, `validate_dump_stream_against_expected(...)`, `verify_sampled(...)` — streamed dump verification via awk [scripts/bench/multi_tool/count_pass.py:STREAM_AWK_SUMMARY] [scripts/bench/multi_tool/count_pass.py:validate_dump_stream_against_expected] [scripts/bench/multi_tool/count_pass.py:verify_sampled]
- `sample_keys_seek_rkdb(...)` — evenly-strided RKDB sample via file seeks [scripts/bench/multi_tool/count_pass.py:sample_keys_seek_rkdb]
- `build_canon_want_and_expected(...)` — raw want keys, expected sample dict, absent canonical set [scripts/bench/multi_tool/count_pass.py:build_canon_want_and_expected]

### run_benchmark.py — benchmark driver CLI
- `main()` — entry point; required `--input` (repeatable), `--work-dir`, `--out`; options `--config`, `--k` (default 31), `--threads` (default 20), `--canonical/--no-canonical`, `--tools` (default jellyfish,kmc,meryl,rustkmer), `--jf-sizes`, `--blocks` (default 3), `--count-pass-mode` (stream/full, default stream), `--expected-distinct`, `--expected-total-obs`, `--max-oracle-windows` (default 50,000,000), `--label`, `--mode` (default native), `--docker-image`, `--platform`, `--rk-bin`, `--jf-bin`, `--kmc-bin`, `--kmc-tools-bin`, `--meryl-bin` [scripts/bench/multi_tool/run_benchmark.py:main]
- `run_timed(argv, ...)` — run under `/usr/bin/time -v` with process-tree RSS sampling [scripts/bench/multi_tool/run_benchmark.py:run_timed]
- `TreeRssSampler`, `_proc_rss_kib`, `_children_map`, `_tree_rss_kib` — /proc-based RSS measurement [scripts/bench/multi_tool/run_benchmark.py:TreeRssSampler]
- `parse_gnu_time(text)`, `parse_jf_timing(path)` — GNU time and JF timing-file parsers [scripts/bench/multi_tool/run_benchmark.py:parse_gnu_time] [scripts/bench/multi_tool/run_benchmark.py:parse_jf_timing]
- `summarize_reps(reps)` — aggregate wall/RSS/CPU repetitions and `count_pass_all` [scripts/bench/multi_tool/run_benchmark.py:summarize_reps]
- `run_inside_container(...)`, `docker_arch()`, `build_passthrough_args(...)`, `script_root_dir()` — pinned-image re-execution [scripts/bench/multi_tool/run_benchmark.py:run_inside_container] [scripts/bench/multi_tool/run_benchmark.py:docker_arch] [scripts/bench/multi_tool/run_benchmark.py:build_passthrough_args]
- `extract_full_counts(...)` — full key/count extraction per arm kind (jf dump, kmc_tools dump, meryl print) [scripts/bench/multi_tool/run_benchmark.py:extract_full_counts]

### verify_install.py — build-time environment gate CLI
- `main()` — required `--config` and `--out`; writes a provenance JSON manifest after empirical checks [scripts/bench/multi_tool/verify_install.py:main]
- `rc`, `canonical`, `normalize_canon_dict`, `oracle_counts(seqs, k, is_canon)` — independent oracle helpers [scripts/bench/multi_tool/verify_install.py:oracle_counts]
- `sha256_file(path)`, `run_checked(argv, timeout=120)` — hashing and checked subprocess helper [scripts/bench/multi_tool/verify_install.py:sha256_file] [scripts/bench/multi_tool/verify_install.py:run_checked]
- `read_jf_dump`, `read_kmc_dump`, `read_meryl_print` — tool dump readers/parsers [scripts/bench/multi_tool/verify_install.py:read_jf_dump] [scripts/bench/multi_tool/verify_install.py:read_kmc_dump] [scripts/bench/multi_tool/verify_install.py:read_meryl_print]

### Build manifests
- `config.json` — pins Jellyfish 2.3.1 source tarball (sha256), micromamba 2.10.0-1 (sha256 per arch), bioconda kmc=3.2.4 / meryl=1.4.2 / dsk=2.3.3 / fastk=1.2 / ntcard=1.2.2, alignment flags (`-ci1`, `-cs1000000`, JF `-s` grid 80M/160M/320M), count-pass sampling parameters [scripts/bench/multi_tool/config.json:jellyfish_source] [scripts/bench/multi_tool/config.json:bioconda_packages] [scripts/bench/multi_tool/config.json:alignment]
- `Dockerfile` — debian:bookworm-slim image; sha256-verified micromamba and JF tarball; runs `verify_install.py` as a build-time gate writing `/usr/local/share/multi_tool_verified.json` [scripts/bench/multi_tool/Dockerfile:RUN]
- `build_container.sh` — `docker build` wrapper; tag default `rustkmer-p19-multitool:pinned`, optional `linux/<arch>` platform argument [scripts/bench/multi_tool/build_container.sh:TAG]
- `conda-explicit.aarch64.lock`, `verified_environment.aarch64.json` — committed record artifacts only; the verification flow reads the image-generated `/usr/local/share/conda-explicit.lock`, not these repo files [scripts/bench/multi_tool/verify_install.py:main]

## Invariants
- Every aligner builder is pure argv construction; no subprocess execution in aligner.py [scripts/bench/multi_tool/aligner.py:__doc__]
- `decompressor_cmd` raises `ValueError` for a compressed suffix absent from `cfg.alignment.jf_decompressors` [scripts/bench/multi_tool/aligner.py:decompressor_cmd]
- JF argv builders reject `s_size` outside the pinned `jf_size_grid`; compressed JF input requires a `-g` generator file in `jellyfish_count_argv` (the `jellyfish_pipe_argv` builder instead pipes decompressor output to `/dev/stdin`, no `-g`) [scripts/bench/multi_tool/aligner.py:jellyfish_count_argv] [scripts/bench/multi_tool/aligner.py:jellyfish_pipe_argv]
- KMC argv requires `kmc_min_count_flag == "-ci1"` (singletons retained) and `-cs` cap >= `kmc_cs_min_required` (default 100000) to prevent count truncation [scripts/bench/multi_tool/aligner.py:kmc_count_argv]
- `iter_sequences` raises `ValueError` when input sniffs as neither FASTA (`>`) nor FASTQ (`@`); `oracle_counter` raises when window observations exceed `max_windows` [scripts/bench/multi_tool/count_pass.py:iter_sequences] [scripts/bench/multi_tool/count_pass.py:oracle_counter]
- `iter_rkdb` requires the `RKDB` magic and raises `ValueError` on truncation; `sample_keys_seek_rkdb` asserts the same magic [scripts/bench/multi_tool/count_pass.py:iter_rkdb] [scripts/bench/multi_tool/count_pass.py:sample_keys_seek_rkdb]
- Full count-pass requires per-tool equality of distinct, total observations (direct sum, never histogram), mismatches, extras, sample counts, absent probes, singletons, and max count [scripts/bench/multi_tool/count_pass.py:verify_full_against_oracle]
- Canonical expectations include both `q` and `rc(q)` for every expected and absent key [scripts/bench/multi_tool/count_pass.py:build_canon_want_and_expected]
- Stream validation raises `RuntimeError` on non-zero dump/awk return codes; dump stderr goes to an unlinked TemporaryFile, never a PIPE [scripts/bench/multi_tool/count_pass.py:validate_dump_stream_against_expected]
- `run_timed` records `maxrss_kib = max(GNU time maxrss, sampled process-tree VmRSS)` [scripts/bench/multi_tool/run_benchmark.py:run_timed]
- Arms run in symmetric ABBA blocks (A..Z then Z..A), each arm exactly `2*blocks` times [scripts/bench/multi_tool/run_benchmark.py:main]
- Stream mode requires a rustkmer arm for the reference sample; stream count-pass is forced false when `jf_query_sample_mismatches != 0` [scripts/bench/multi_tool/run_benchmark.py:main]
- `main` exits 0 only when overall `count_pass` is true, else 2; `run_inside_container` returns 3 when the container exits 0 but `container_result.json` is missing [scripts/bench/multi_tool/run_benchmark.py:main] [scripts/bench/multi_tool/run_benchmark.py:run_inside_container]
- Container re-exec mounts the repository root and input parents read-only and the work dir writable at identical absolute paths; passthrough forces `--mode container` [scripts/bench/multi_tool/run_benchmark.py:run_inside_container] [scripts/bench/multi_tool/run_benchmark.py:build_passthrough_args]
- `verify_install.main` asserts: required binaries on PATH; no `forbid_conda_packages` entry in the conda explicit lock; exact JF version; KMC help exposes `-ci`/`-cs`; KMC/meryl dumps equal the independent oracle (canonical and forward), JF verified canonical-only; JF timing file contains Counting and Writing segments [scripts/bench/multi_tool/verify_install.py:main]
- `run_checked` raises `RuntimeError` on any non-zero subprocess return code [scripts/bench/multi_tool/verify_install.py:run_checked]

## Side Effects
- `write_jf_generator_file` writes the decompressor command line (shell-quoted absolute input path) to the generator file [scripts/bench/multi_tool/aligner.py:write_jf_generator_file]
- `verify_install.main` creates a `tempfile.mkdtemp` work dir (removed in `finally`), writes synthetic FASTA/FASTQ/generator fixtures, executes installed tool binaries via `subprocess.run`, writes the provenance manifest to `--out`, prints a JSON summary to stdout [scripts/bench/multi_tool/verify_install.py:main]
- `read_kmc_dump` unlinks a stale dump file before re-dumping [scripts/bench/multi_tool/verify_install.py:read_kmc_dump]
- count-pass executes dump tools and awk as subprocesses; writes/unlinks found-sample and dump temp files [scripts/bench/multi_tool/count_pass.py:validate_dump_stream_against_expected] [scripts/bench/multi_tool/count_pass.py:awk_stream_summary]
- `TreeRssSampler` spawns a daemon thread reading `/proc/<pid>/status` and `/proc` process trees until context exit [scripts/bench/multi_tool/run_benchmark.py:TreeRssSampler] [scripts/bench/multi_tool/run_benchmark.py:_proc_rss_kib] [scripts/bench/multi_tool/run_benchmark.py:_children_map]
- `run_timed` executes `/usr/bin/time -v` and writes `{label}.time` files [scripts/bench/multi_tool/run_benchmark.py:run_timed]
- `run_inside_container` executes `docker run`, creates the work dir, copies `container_result.json` to `--out` [scripts/bench/multi_tool/run_benchmark.py:run_inside_container]
- `main` creates work/rep directories, writes generator/sample/dump files, executes jellyfish/kmc/meryl/rustkmer arms and `jellyfish query` batches, removes rep/validation directories via `shutil.rmtree`, reads `/usr/local/share/multi_tool_verified.json` when present, writes the result JSON to `--out`, prints a JSON summary, exits 0/2 [scripts/bench/multi_tool/run_benchmark.py:main]
- `extract_full_counts` executes `jf dump` / `kmc_tools dump` / `meryl print`; writes and unlinks a KMC dump temp file [scripts/bench/multi_tool/run_benchmark.py:extract_full_counts]
- `build_container.sh` invokes `docker build` (network/image side effects belong to Docker) [scripts/bench/multi_tool/build_container.sh:docker]

## Verification
- Run: `python3 -m unittest discover -s scripts/bench/tests` (record only; repo convention)