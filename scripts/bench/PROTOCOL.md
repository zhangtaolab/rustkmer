# rustkmer ↔ Jellyfish2 Fair-Comparison Protocol (BENCH-02)

> **DEFERRED-EXECUTION BANNER (D-01, locked):** this host has NEITHER the
> CRR1936095 dataset NOR Jellyfish2 (both verified ABSENT during 04-04
> planning/execution). This document LOCKS the fair methodology NOW; the full
> CRR1936095 + Jellyfish2 comparison EXECUTES on a data-equipped machine
> (e.g. the user's Mac) per this protocol. Do NOT download the 5.2 GB dataset
> or build Jellyfish2 on this host as part of Phase 4.
> `scripts/bench/compare_jellyfish.py` detects availability and
> skips-with-notice (exit 0) here (D-05/BENCH-04).
> [04-CONTEXT.md D-01/D-05/D-06; 04-RESEARCH.md:386-419]

**Requirements:** BENCH-02 (match/beat Jellyfish2 counting speed on
CRR1936095 under fair methodology — the milestone SC), BENCH-03 (peak memory
reported alongside wall-clock), BENCH-04 (graceful degradation).
All Jellyfish facts below are from the official manual
(`gmarcais.github.io/Jellyfish`, `doc/Readme.md`) and the GitHub releases API,
as verified in 04-RESEARCH.md:318-419. Citations use `[D-NN]` for locked
context decisions and `[RESEARCH:lines]` for the research file.

---

## 1. Fair-settings table (D-03)

Matched settings — any mismatch compares the wrong thing
[RESEARCH:326-338; pitfall 2 RESEARCH:468-471]:

| Setting | rustkmer | Jellyfish2 | Fairness note |
|---|---|---|---|
| k-mer length | `count -k 31` | `count -m 31` | identical k=31 |
| Canonical | `-C` / `--canonical` ON | `-C` ON | both store the lexicographically-first of k-mer/revcomp and count BOTH strands — semantically identical [RESEARCH:331; src/cli/args.rs:250-252] |
| Threads | `--threads 8` | `-t 8` | matched thread count (D-03); rustkmer merge would use `--num-threads 8` (merge has no `--threads` flag) |
| Hash size | `--size 100000000` (yeast; sized for human) | `-s <size>` via `jellyfish mem` | BOTH large enough to avoid spill/regrowth — see §3 [RESEARCH:340] |
| Input | same `.fastq.gz` files, real paths | same files via generators/pipe | identical input bytes |
| Counter width | u32 counts | default 4-byte counter | matched; NO `--out-counter-len` reduction, NO Bloom/count filters (§3) |
| Decompression | in-process, inside timed region | generators/pipe, whole pipeline timed | counted for BOTH tools (§2) |
| Cache state | cold before each repeat | cold before each repeat | `posix_fadvise(DONTNEED)` eviction (§2) |
| Statistic | median of N (default 5) | median of N (default 5) | fresh process per run; min/max recorded |
| Output | `.rkdb` binary (sorted by default) | `.jf` binary (hash-ordered) | compare decoded counts, NEVER bytes (§4/§5) |

Quality-filter parity: both tools default to NO quality filtering; both skip
k-mer windows containing non-ACGT bases. Keep both at defaults so the counted
sets match [RESEARCH:382-384]. For SRR3265401: 8,007 non-ACGT bases →
160,292 invalid windows; 886,083,486 total windows − 160,292 = 885,923,194
valid windows [data/SRR3265401/REPORT.zh-CN.md:108-112].

## 2. Exact reproducible command lines

Both tools wrapped in GNU `/usr/bin/time`; cold-cache evict inputs before
EACH repeat; median of N=5; fresh process per run (both are one-shot CLIs).
Measurement format is the stable 04-01 core's
`elapsed_s=%e maxrss_kb=%M exit=%x` (kernel `ru_maxrss`, end-to-end)
[RESEARCH Pattern 1:175-195; scripts/bench/measure.py].

### 2a. rustkmer (real .gz paths — NEVER a pipe)

rustkmer detects input format BY FILE EXTENSION and decompresses `.gz`
in-process (single-threaded gzip producer feeding rayon workers), so timing
the CLI naturally includes decompression [RESEARCH:346;
src/cli/commands/count.rs:21-30,415-419].

**Pitfall 9 (verified):** piping FASTQ into rustkmer via a stdin pseudo-path
fails ("Expected > at record start") because the unrecognized extension
defaults to FASTA. Pass REAL `.gz` paths; pipes are reserved for Jellyfish
[RESEARCH:357,503-506].

Yeast (SRR3265401, methodology mode — the exact REPORT command,
REPORT.zh-CN.md:63-67):

```bash
/usr/bin/time -f 'elapsed_s=%e maxrss_kb=%M exit=%x' \
  target/release/rustkmer count -k 31 -C --threads 8 --size 100000000 \
  --format binary \
  -i data/SRR3265401/input/SRR3265401_1.fastq.gz \
     data/SRR3265401/input/SRR3265401_2.fastq.gz \
  -o out.rkdb 2> time_rustkmer.log
```

Human-scale (CRR1936095, milestone mode — on the data-equipped machine;
`--size` is the initial DashMap capacity, sized for ~2.5–3B distinct k-mers;
record the chosen size in the report [RESEARCH open question 3, A7]):

```bash
/usr/bin/time -f 'elapsed_s=%e maxrss_kb=%M exit=%x' \
  target/release/rustkmer count -k 31 -C --threads 8 --size 3000000000 \
  --format binary \
  -i <CRR1936095 clean .gz part paths, enumerated in §6b> \
  -o out.rkdb 2> time_rustkmer.log
```

Always `cargo build --release` FIRST and record git SHA + rustc version
(stale/debug-binary pitfall 7 [RESEARCH:493-496]).

### 2b. Jellyfish2 — generators (RECOMMENDED: decompression counted)

Jellyfish reads only uncompressed FASTA/FASTQ. With `-g generators` it
spawns the decompression subprocesses ITSELF, so one time-wrapped command
captures everything (wall-clock AND aggregated RSS of waited descendants)
[RESEARCH:348-354; doc/Readme.md "How to read compressed files" / "How to
read multiple files at once"]:

```bash
# Build the generator list from the CLEAN input files only (§6 integrity gate):
ls data/SRR3265401/input/SRR3265401_1.fastq.gz \
   data/SRR3265401/input/SRR3265401_2.fastq.gz \
  | xargs -n 1 echo gunzip -c > generators

/usr/bin/time -f '%e %M %x' \
  jellyfish count -m 31 -s 1G -t 8 -C -g generators -G 2 -o out.jf \
  2> time_jellyfish.log
```

`-g generators` = command list (one `gunzip -c <file>` per line); `-G 2` =
2 concurrent generators. `-s 1G` is the protocol default sized via
`jellyfish mem` (§3); substitute the computed size at run time.

### 2c. Jellyfish2 — whole-pipeline pipe (alternative)

Wrap the WHOLE pipeline so the `zcat` stage is inside the timed region and
RSS aggregates across stages [RESEARCH:191-195,355]:

```bash
/usr/bin/time -f '%e %M %x' bash -c \
  'zcat reads.fq.gz | jellyfish count -m 31 -s 1G -t 8 -C /dev/fd/0 -o out.jf' \
  2> time_jellyfish.log
```

(`/dev/fd/0` is Jellyfish's pipe input — acceptable ONLY for Jellyfish;
rustkmer always gets real `.gz` paths, §2a.)

### 2d. Cold-cache protocol (per repeat, no root)

- Fresh process per run (natural for both one-shot CLIs).
- Evict input files from the page cache before EACH repeat:
  `os.fsync(fd)` + `os.posix_fadvise(fd, 0, 0, POSIX_FADV_DONTNEED)` —
  implemented by the stable core `scripts/bench/cold_cache.py::evict`,
  proven by its `--self-test` (mincore residency 1024/1024 → 0/1024 pages,
  04-01). Root-only global cache drop is NOT available to this user;
  `posix_fadvise` needs no root [RESEARCH:359-366, A2].
- N=5 repeats, take the MEDIAN; record min/max/samples to expose
  cache/thermal variance; optionally pin CPU affinity (`taskset`).
- Run workloads SEQUENTIALLY (one CLI process at a time) so peak RSS is not
  contaminated [RESEARCH Pattern 3:247-258].

## 3. Hash-size fairness (critical)

Jellyfish `-s` is only an ESTIMATE. Too small → the hash auto-grows OR
partial results spill to disk and are auto-merged INSIDE `count` — extra
wall-clock + I/O that would unfairly penalize Jellyfish (`jellyfish merge`
"should never be necessary"). Size `-s` to hold all distinct k-mers in
memory using the official estimator [RESEARCH:340; doc/Readme.md "How much
memory is needed"]:

```bash
jellyfish mem -m 31 --mem 8g     # official example → 1073741824 (1G)
jellyfish mem -m 31 -s 1G        # inverse: memory a given size needs
```

- Yeast (36,843,075 distinct): `-s 100M` suffices; the protocol default
  `-s 1G` (8 GB budget example above) is safely larger.
- Human-scale (~2.5–3B distinct): choose a RAM budget whose
  `jellyfish mem -m 31 --mem <budget>` result is ≥ the expected distinct
  count; run the estimator at run time — do NOT guess `-s`.
- rustkmer `--size` is the INITIAL DashMap capacity (default 1,000,000 is
  far too small for real data; the REPORT used 100,000,000 for yeast).
  DashMap auto-grows; set it comparably large (yeast 100M; human-scale
  ~3B starting point) and record the chosen sizes for BOTH tools in the
  report [RESEARCH:340, A7; src/cli/args.rs:254-256].
- AVOID modes that change the counted set: rustkmer `--bf-size` /
  `-L`/`-U` count filters; Jellyfish `bc` (Bloom counter), `--bf-size`,
  `--L`/`--U`, reduced `--out-counter-len`. Plain exact counting only
  [RESEARCH:342].

## 4. Terminology mapping + output validation (pitfall 3)

**Terminology trap:** rustkmer `unique_kmers` is DISTINCT CARDINALITY, which
equals Jellyfish **Distinct** — NOT Jellyfish **Unique** (which means
count==1, a different quantity) [RESEARCH:373-379, pitfall 3:473-476]:

```text
rustkmer total_kmers   == Jellyfish Total      (sum of all counts)
rustkmer unique_kmers  == Jellyfish Distinct   (cardinality)
Jellyfish Unique        = k-mers with count==1 (NOT rustkmer unique_kmers)
```

Validation surfaces:

```bash
jellyfish stats out.jf          # Unique / Distinct / Total / Max_count
target/release/rustkmer stats -f json out.rkdb   # total_kmers / unique_kmers
jellyfish histo out.jf          # frequency histogram cross-check
target/release/rustkmer histogram --database out.rkdb --output out.hist
jellyfish info -j out.jf        # JSON header + exact command (reproducibility)
```

For SRR3265401 k=31 canonical expect **Total = 885,923,194** and
**Distinct = 36,843,075** [REPORT.zh-CN.md:111-112; RESEARCH:379].

**Full set equality (pitfall 4):** compare DECODED (k-mer, count) SETS,
never file bytes — Jellyfish dump is hash-ordered ("fairly pseudo-random"),
rustkmer `.rkdb` is sorted by default [RESEARCH:283,368-380,478-481]:

```bash
jellyfish dump -c out.jf > jf.pairs        # column format: "<kmer> <count>"
target/release/rustkmer dump out.rkdb -o rk.pairs   # "# header" + "<kmer>\t<count>"
# compare SORTED (kmer, count) pair sets (skip '#' comment lines);
# byte comparison of the two files is MEANINGLESS (different orders).
```

## 5. Sort-order disclosure (pitfall 4)

rustkmer `.rkdb` is SORTED by default (`--sort` is a retained no-op alias;
`--no-sort` disables sorting) — sorting adds wall-clock that Jellyfish's
hash-ordered `.jf` does not pay [src/cli/args.rs:277-284; RESEARCH:478-481].

- PRIMARY comparison: each tool's DEFAULT count-to-binary (the real CLI
  path users run). Disclose the sort asymmetry in the verdict notes.
- OPTIONAL secondary variant: rustkmer `--no-sort` reported SEPARATELY to
  isolate counting cost from sorting cost. Never mix the two variants.

## 6. Acquisition protocol (deferred execution — D-05/D-06)

### 6a. Jellyfish2 — pinned v2.3.1 release tarball (D-05)

Pin: tag **v2.3.1**, commit **005774a**, published 2023-12-07, asset
`jellyfish-2.3.1.tar.gz` = **1151250 bytes** (verified via GitHub releases
API) [RESEARCH:398-415]. Build ONLY on the data-equipped machine:

```bash
curl -L -o jellyfish-2.3.1.tar.gz \
  https://github.com/gmarcais/Jellyfish/releases/download/v2.3.1/jellyfish-2.3.1.tar.gz
# verify asset size == 1151250 bytes before building
tar xzf jellyfish-2.3.1.tar.gz
cd jellyfish-2.3.1
./configure --prefix=$HOME/.local     # release tarball needs only make + g++ >= 4.4
make -j4
make install
jellyfish --version                   # RECORD this in the comparison report
```

- Use the RELEASE TARBALL: the git tree additionally needs autoconf,
  automake, libtool, gettext, pkg-config, yaggo + `autoreconf -i`.
- Distro packages (`apt install jellyfish`) may differ in version — the
  pinned source build is the reproducible comparator.
- Citation: Marcais & Kingsford, *A fast, lock-free approach for efficient
  parallel counting of occurrences of k-mers*, Bioinformatics 2011
  27(6):764–770, doi:10.1093/bioinformatics/btr011.

### 6b. CRR1936095 — GSA-human controlled access (D-06)

- **Identity:** GSA-human human WGS sample, NovaSeq 150 bp paired-end.
  `CRR` is a GSA run accession (NGDC/CNCB Genome Sequence Archive);
  GSA-human is CONTROLLED ACCESS — NOT open ENA/SRA
  [PROJECT.md:58; RESEARCH:23,390-394].
- **Primary route (user already has it):** the user's Mac holds
  `/Users/forrest/Data/data/illumina/CRR1936095_r1.fq.gz.split/` —
  currently two split parts of read 1 (`part_001`, `part_006`, ~5.2 GB
  gzipped total, valid standard gzip) [PROJECT.md:58,66]. The full
  comparison runs there (or on a Linux machine the data is copied to).
  At run time: enumerate EXACTLY which parts/files are present (files or
  subdirectories), record per-file MD5/SHA-256 + decompressed size, and
  note the input scope — R1-only parts vs full paired-end. The verdict
  must never overstate the measured input scope.
- **New acquisition (if needed):** request access via GSA-human
  (ngdc.cncb.ac.cn/gsa-human), download the run files, and record
  MD5/SHA-256 + decompressed size for each file BEFORE benchmarking.
- **Integrity gate (mirrors the SRR3265401 REPORT hard gate,
  REPORT.zh-CN.md:36-41):** verify publisher bytes + whole-file MD5 before
  counting; use CLEAN files only — NEVER `.part` / `.tail` / `.assembling`
  / `.attempt` / `.prefix` download fragments (T-04-05).
- **Yeast methodology inputs (D-09, local, gitignored — reference by path,
  never commit):** `data/SRR3265401/input/SRR3265401_1.fastq.gz`
  (421,392,234 B, MD5 `184b0c1a30be5270561a1e35ddb3088b`) +
  `SRR3265401_2.fastq.gz` (419,670,791 B, MD5
  `1b505170772b66c6bca6b774734ca069`). Clean published files ONLY; the
  fragment siblings in that directory are bad downloads and MUST NOT be
  used [04-CONTEXT.md D-09; REPORT.zh-CN.md:36-41].

## 7. Verdict-recording template (input_scope guard — D-09/pitfall 8/T-04-10)

Record in the comparison report (JSON + Markdown):

| Field | Content |
|---|---|
| `input_scope` | `CRR1936095` (milestone) vs `SRR3265401` (yeast methodology) |
| input files | exact paths present + per-file checksums + decompressed sizes; R1-only-parts vs full-PE coverage note |
| `jellyfish_version` | recorded `jellyfish --version` output |
| `git_sha`, host | rustkmer HEAD SHA, rustc, build profile, nproc/RAM/OS |
| per-tool metrics | median wall-clock (s) + peak RSS (KB), min/max/samples, raw time logs |
| ratios | rustkmer/Jellyfish wall-clock ratio + peak-RSS ratio |
| count validation | total_kmers==Total, unique_kmers==Distinct, decoded-set equality result |
| `verdict_status` | see guard below |

**Structural verdict guard (implemented in `compare_jellyfish.py`):**

- `match` / `beat` / `slower` (milestone verdicts) are reachable ONLY when
  `input_scope == "CRR1936095"` AND that dataset was ACTUALLY MEASURED
  (both tools ran, exit 0, count validation + set equality passed).
- `--yeast` (SRR3265401) runs → `methodology_validation` — yeast is ~12 Mb,
  NOT human-scale; it validates the harness/methodology and NEVER satisfies
  the BENCH-02 milestone SC [D-09; RESEARCH pitfall 8:498-501].
- Jellyfish2 or dataset absent → `deferred` (skip-with-notice, exit 0).
- NO fabricated numbers. Upstream README prior-benchmark figures are
  deliberately OMITTED (RESEARCH A6: different planning lineage, not
  locally reproducible — expectations only, never a result).

The BENCH-02 CRR1936095 verdict remains a DEFERRED data-equipped-machine
step (D-01/D-06/D-09); this protocol + script are the Phase-4 deliverables.

## 8. References

- `.planning/phases/04-benchmark-validation/04-CONTEXT.md` — D-01:23,
  D-03:34, D-05:24, D-06:25, D-09:26 (locked).
- `.planning/phases/04-benchmark-validation/04-RESEARCH.md` — fair
  methodology :318-384; acquisition :386-419; availability detection
  :417-419; Pattern 5 NOTICE/skip :260-275; pitfalls :460-511; A6 :458.
- `.planning/PROJECT.md:58,66` — CRR1936095 Mac path + scope.
- `data/SRR3265401/REPORT.zh-CN.md:36-41,63-67,108-112` — integrity gate,
  exact count command, conservation figures (gitignored, read-only).
- `src/cli/args.rs:220-307` — rustkmer count flags (k/-C/--threads/--size/
  --format/-i/-o; sort alias :277-284).
- Official Jellyfish manual: gmarcais.github.io/Jellyfish (`doc/Readme.md`);
  GitHub releases API (v2.3.1 pin).
- Stable measurement core (04-01, imported read-only):
  `scripts/bench/measure.py`, `scripts/bench/cold_cache.py`,
  `scripts/bench/report.py`.