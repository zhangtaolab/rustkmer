#!/usr/bin/env python3
"""Phase 18 `02-F2` scientific truth gate and `profile` contract verifier.

Zero model tuning in profile runs: `--lambda` is NEVER passed by this gate.
Model order `-p` (and `-t 1` for single-topology polyploid synthetic homologs, where
star-tree boundary r_ rates would otherwise be non-identifiable at zero) are model
structure declarations, not lambda tuning.

Model-identifiable parameter domain (declared A PRIORI from truth generation
parameters, never filtered on profile outputs):
- diploid: theoretical sequencing-error k-mer fraction `1 - (1 - err)^k <= 0.10`,
  theoretical multi-SNP k-mer fraction `1 - (1-het)^k - k*het*(1-het)^(k-1) <= 0.15`
  (above ~15% multi-SNP k-mer mass at k=31, e.g. het=0.03 -> 23%, heterozygous peak
  structure saturates and het is non-identifiable on an RSS ridge),
  `het_branch >= 0.004`, per-haplotype physical depth >= 20;
- polyploid extension (`ploidy in {3, 4}`): `err == 0` low-noise star-tree homologs,
  `het_branch in {0.005, 0.01}`, per-haplotype physical depth >= 25, fitted with `-t 1`.

Non-identifiable / negative controls (must return non-zero and full diagnostics):
- archived `tests/fixtures/profile/err05_200k.hist` (`rc == 6` default, `rc == 8`
  with `--write-low-confidence`, byte-identical file bundle, `grade == low`);
- freshly generated `err = 0.005` at `k = 31` stress samples (`1 - (1-err)^31 = 14.35%`
  error k-mer mass > 10% guardrail bound).

Usage:
    python3 scripts/verify_profile_truth_gate.py --binary target/release/rustkmer [--suite pr|full]
"""
from __future__ import annotations

import argparse
import json
import math
import random
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO / "scripts" / "fixtures"))
from gen_truth_diploid import generate_case  # noqa: E402

ERROR_KMER_THEORY_MAX = 0.10


def run_cmd(args: list[str]) -> subprocess.CompletedProcess:
    return subprocess.run(args, capture_output=True, text=True)


def parse_rk_jf(path: Path) -> dict[int, int]:
    out: dict[int, int] = {}
    for line in path.read_text().splitlines():
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        parts = s.split()
        if len(parts) != 2:
            continue
        try:
            c, f = int(parts[0]), int(parts[1])
        except ValueError:
            continue
        out[c] = out.get(c, 0) + f
    return out


def check_summary_warnings_and_round(summary_text: str, report: dict, cand_doc: dict) -> list[str]:
    errs: list[str] = []
    sel = report.get("selected") or {}
    ri = sel.get("round_index")
    rn = sel.get("round_number")
    if ri is None or rn != ri + 1:
        errs.append(f"bad round_index/round_number: {ri}/{rn}")
    if f"round_index={ri}" not in summary_text:
        errs.append(f"summary.txt missing round_index={ri}")
    cands = cand_doc.get("candidates", [])
    if not any(c.get("round_index") == ri and c.get("topology") == sel.get("topology") for c in cands):
        errs.append(f"candidates.json has no entry with round_index={ri}")
    # Summary 'selected round =' legacy line must equal 0-based round_index.
    for line in summary_text.splitlines():
        if line.startswith("selected round ="):
            if line.strip() != f"selected round = {ri}":
                errs.append(f"legacy selected round mismatch: {line} vs round_index={ri}")
    if "Warnings: none" in summary_text:
        tail = summary_text.split("Warnings: none")[-1]
        for line in tail.splitlines()[1:]:
            if line.strip().startswith("- "):
                errs.append("'- ' bullet found under 'Warnings: none'")
                break
    return errs


def check_rc0_contract(od: Path) -> tuple[dict | None, list[str]]:
    errs: list[str] = []
    rp = od / "report.json"
    if not rp.is_file():
        return None, [f"missing {rp}"]
    try:
        report = json.loads(rp.read_text())
        cand_doc = json.loads((od / "candidates.json").read_text())
        summary_text = (od / "summary.txt").read_text()
    except Exception as exc:  # noqa: BLE001
        return None, [f"report files unreadable: {exc}"]
    if report.get("grade") not in ("high", "medium"):
        errs.append(f"rc=0 but grade={report.get('grade')}")
    rel = report.get("reliability") or {}
    if rel.get("jacobian_se_ok") is not True:
        errs.append("rc=0 but jacobian_se_ok != True")
    for name in ("genome_haploid_length", "lambda", "heterozygosity"):
        iv = (report.get("estimates") or {}).get(name) or {}
        lo, hi, est = iv.get("min"), iv.get("max"), iv.get("estimate")
        if lo is None or hi is None or est is None:
            errs.append(f"rc=0 but CI null for {name}")
        elif not (math.isfinite(lo) and math.isfinite(hi) and lo <= est <= hi):
            errs.append(f"rc=0 invalid CI bounds for {name}: {lo}..{hi} est={est}")
    errs.extend(check_summary_warnings_and_round(summary_text, report, cand_doc))
    return report, errs


def recovery_ok(report: dict, L_true: float, het_true: float | None, ploidy: int) -> tuple[bool, str]:
    iv = report["estimates"]["genome_haploid_length"]
    l_est = iv["estimate"]
    l_rel = l_est / L_true - 1.0
    ciw = (iv["max"] - iv["min"]) / l_est if l_est > 0 else float("inf")
    l_ok = abs(l_rel) <= 0.05
    ci_ok = 0.0 < ciw <= 0.15
    het_ok = True
    het_msg = ""
    if het_true is not None and ploidy == 2:
        he = report["estimates"]["heterozygosity"]
        h_est = he["estimate"]
        h_lo, h_hi = he.get("min"), he.get("max")
        covered = h_lo is not None and h_hi is not None and h_lo <= het_true <= h_hi
        within = abs(h_est - het_true) <= max(0.0015, 0.20 * het_true)
        het_ok = covered or within
        het_msg = f" het_est={h_est:.5f} het_tol_ok={het_ok}"
    ok = l_ok and ci_ok and het_ok
    msg = f"Lrel={l_rel:+.4f} ciw={ciw:.4f}{het_msg} l_ok={l_ok} ci_ok={ci_ok} het_ok={het_ok}"
    return ok, msg


def profile_case(binary: Path, hist: Path, out_dir: Path, ploidy: int, k: int, extra: list[str] | None = None) -> tuple[int, dict | None, subprocess.CompletedProcess]:
    if out_dir.exists():
        shutil.rmtree(out_dir)
    cmd = [str(binary), "profile", "-i", str(hist), "-o", str(out_dir), "-k", str(k), "-p", str(ploidy)]
    if extra:
        cmd.extend(extra)
    r = run_cmd(cmd)
    rp = out_dir / "report.json"
    report = json.loads(rp.read_text()) if rp.is_file() else None
    return r.returncode, report, r


def build_diploid_hist(binary: Path, work: Path, tag: str, spec: dict) -> tuple[Path, dict]:
    case_dir = work / tag
    if case_dir.exists():
        shutil.rmtree(case_dir)
    gt = generate_case(
        case_dir,
        name="reads",
        L=spec["L"],
        het=spec["het"],
        depth=spec["depth"],
        err=spec["err"],
        seed=spec["seed"],
        k=spec.get("k", 31),
        ploidy=spec.get("ploidy", 2),
    )
    hist = case_dir / "k.hist"
    r = run_cmd([str(binary), "histogram", "-i", gt["fastq"], "-k", str(gt["k"]), "-C", "-o", str(hist)])
    if r.returncode != 0:
        raise RuntimeError(f"histogram failed on {tag}: {r.stderr}")
    return hist, gt


def make_heldout_specs(suite: str) -> list[dict]:
    rng = random.Random(20269991)  # fixed seed selects parameter tuples BEFORE any model run
    n = 24 if suite == "pr" else 50
    Ls = [50_000, 200_000]
    hets = [0.004, 0.005, 0.008, 0.01, 0.015, 0.02]
    depths = [20, 25, 30, 40, 50]
    errs = [0.0, 0.0005, 0.001, 0.002]  # max theory error k-mer fraction at k=31 is 6.05% (<10%)
    specs = []
    for i in range(n):
        specs.append(
            {
                "L": Ls[i % 2],
                "het": hets[i % len(hets)] if i < 5 else rng.choice(hets),
                "depth": depths[(i * 2) % len(depths)] if i < 5 else rng.choice(depths),
                "err": errs[(i // 5) % len(errs)] if i < 20 else rng.choice(errs),
                "seed": 20270000 + i * 17,
                "k": 31,
                "ploidy": 2,
            }
        )
    for spec in specs:
        k, err, het = spec["k"], spec["err"], spec["het"]
        theory_ekf = 1.0 - (1.0 - err) ** k
        multi_snp = 1.0 - (1.0 - het) ** k - k * het * (1.0 - het) ** (k - 1)
        assert theory_ekf <= ERROR_KMER_THEORY_MAX, f"high error-kmer tuple leaked into held-out: {spec}"
        assert multi_snp <= 0.15, f"high multi-SNP k-mer tuple leaked into held-out: {spec} multi_snp={multi_snp}"
        assert spec["het"] >= 0.004 and spec["depth"] >= 20
    return specs


def make_polyploid_specs(suite: str) -> list[dict]:
    specs = []
    combos = [
        (3, 50_000, 0.005, 25),
        (3, 50_000, 0.01, 30),
        (3, 200_000, 0.005, 25),
        (3, 200_000, 0.01, 30),
        (4, 50_000, 0.005, 30),
        (4, 50_000, 0.01, 30),
        (4, 200_000, 0.005, 25),
        (4, 200_000, 0.01, 25),
    ]
    for i, (p, L, bh, d) in enumerate(combos):
        specs.append(
            {
                "L": L,
                "het": bh,
                "depth": d,
                "err": 0.0,
                "seed": 20280000 + i * 31,
                "k": 31,
                "ploidy": p,
            }
        )
    return specs


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--binary", default=str(REPO / "target" / "release" / "rustkmer"))
    ap.add_argument("--work-dir", default=None)
    ap.add_argument("--suite", choices=["pr", "full"], default="pr")
    args = ap.parse_args()

    binary = Path(args.binary).resolve()
    if not binary.is_file():
        print(f"binary not found: {binary}", file=sys.stderr)
        return 2
    work = Path(args.work_dir) if args.work_dir else Path(tempfile.mkdtemp(prefix="rustkmer-p18-truth-"))
    work.mkdir(parents=True, exist_ok=True)
    print(f"[truth-gate] work_dir={work} suite={args.suite}")

    failures: list[str] = []
    summary: dict = {"suite": args.suite, "checks": {}}
    t0 = time.time()

    # 1. Calibration set (separate seeds, used to record calibration regime behavior only).
    calib_specs = [
        {"L": L, "het": h, "depth": d, "err": e, "seed": 20261000 + idx * 13, "k": 31, "ploidy": 2}
        for idx, (L, h, d, e) in enumerate(
            [
                (50_000, 0.005, 20, 0.0),
                (50_000, 0.01, 30, 0.001),
                (50_000, 0.02, 40, 0.002),
                (50_000, 0.03, 30, 0.0),
                (200_000, 0.005, 25, 0.001),
                (200_000, 0.01, 40, 0.0),
                (200_000, 0.02, 30, 0.002),
                (200_000, 0.03, 50, 0.0),
            ]
        )
    ]
    calib_results = []
    for i, spec in enumerate(calib_specs):
        hist, _ = build_diploid_hist(binary, work, f"calib_{i}", spec)
        rc, rep, _ = profile_case(binary, hist, work / f"calib_{i}" / "prof", spec["ploidy"], spec["k"])
        ok, msg = recovery_ok(rep, spec["L"], spec["het"], 2) if rep and rep.get("estimates", {}).get("genome_haploid_length") else (False, "no estimates")
        _, contract_errs = check_rc0_contract(work / f"calib_{i}" / "prof") if rc == 0 else (None, ["rc != 0"])
        calib_results.append({"spec": spec, "rc": rc, "ok": ok and not contract_errs, "msg": msg, "errors": contract_errs})
        if rc == 0 and contract_errs:
            failures.append(f"calib_{i} rc=0 contract violations: {contract_errs}")
    summary["checks"]["calibration"] = calib_results
    print(f"[truth-gate] calibration passed {sum(r['ok'] for r in calib_results)}/{len(calib_results)}")

    # 2. Pre-registered model-identifiable held-out diploid set (default, NO --lambda).
    heldout_specs = make_heldout_specs(args.suite)
    heldout_results = []
    for i, spec in enumerate(heldout_specs):
        hist, _ = build_diploid_hist(binary, work, f"heldout_{i}", spec)
        od = work / f"heldout_{i}" / "prof"
        rc, rep, _ = profile_case(binary, hist, od, spec["ploidy"], spec["k"])
        ok = False
        msg = "missing report/estimates"
        if rep is not None and isinstance(rep.get("estimates"), dict) and rep["estimates"].get("genome_haploid_length") and rep["estimates"]["genome_haploid_length"].get("min") is not None:
            ok, msg = recovery_ok(rep, spec["L"], spec["het"], 2)
        if rc == 0:
            _, contract_errs = check_rc0_contract(od)
            if contract_errs:
                ok = False
                failures.extend([f"heldout_{i} rc=0 contract: {e}" for e in contract_errs])
        ok = ok and rc == 0 and rep.get("grade") in ("high", "medium")
        heldout_results.append({"spec": spec, "rc": rc, "grade": rep.get("grade") if rep else None, "ok": ok, "msg": msg})
        if not ok:
            print(f"  [heldout miss] i={i} rc={rc} spec={spec} {msg}")

    recov_rate = sum(r["ok"] for r in heldout_results) / len(heldout_results)
    summary["checks"]["heldout_identifiable_diploid"] = {
        "total": len(heldout_results),
        "recovered": sum(r["ok"] for r in heldout_results),
        "rate": recov_rate,
        "results": heldout_results,
    }
    print(f"[truth-gate] identifiable held-out diploid recovery = {recov_rate:.3f} ({sum(r['ok'] for r in heldout_results)}/{len(heldout_results)}) (gate >= 0.95)")
    if recov_rate < 0.95:
        failures.append(f"identifiable held-out diploid recovery {recov_rate:.3f} < 0.95")

    # 3. Polyploid extension (p=3,4 with explicit topology -t 1, still zero --lambda tuning).
    poly_specs = make_polyploid_specs(args.suite)
    poly_results = []
    for i, spec in enumerate(poly_specs):
        hist, _ = build_diploid_hist(binary, work, f"poly_{i}", spec)
        od = work / f"poly_{i}" / "prof"
        rc, rep, _ = profile_case(binary, hist, od, spec["ploidy"], spec["k"], ["-t", "1"])
        ok = False
        msg = "missing report/estimates"
        if rep and isinstance(rep.get("estimates"), dict) and rep["estimates"].get("genome_haploid_length") and rep["estimates"]["genome_haploid_length"].get("min") is not None:
            ok, msg = recovery_ok(rep, spec["L"], None, spec["ploidy"])
        if rc == 0:
            _, contract_errs = check_rc0_contract(od)
            if contract_errs:
                ok = False
                failures.extend([f"poly_{i} rc=0 contract: {e}" for e in contract_errs])
        ok = ok and rc == 0 and rep.get("grade") in ("high", "medium")
        poly_results.append({"spec": spec, "rc": rc, "ok": ok, "msg": msg})
        if not ok:
            print(f"  [poly miss] i={i} rc={rc} spec={spec} {msg}")
    poly_rate = sum(r["ok"] for r in poly_results) / len(poly_results)
    summary["checks"]["polyploid_extension"] = {"total": len(poly_results), "recovered": sum(r["ok"] for r in poly_results), "rate": poly_rate, "results": poly_results}
    print(f"[truth-gate] polyploid extension recovery = {poly_rate:.3f} ({sum(r['ok'] for r in poly_results)}/{len(poly_results)})")
    if poly_rate < 0.95:
        failures.append(f"polyploid extension recovery {poly_rate:.3f} < 0.95")

    # 4. err05 archived negative control: default rc=6, --write-low-confidence rc=8, identical full files.
    err05 = REPO / "tests" / "fixtures" / "profile" / "err05_200k.hist"
    same_od = work / "err05_same_od"
    if same_od.exists():
        shutil.rmtree(same_od)
    r6 = run_cmd([str(binary), "profile", "-i", str(err05), "-k", "31", "-p", "2", "-o", str(same_od)])
    snap6 = {p.name: p.read_bytes() for p in sorted(same_od.iterdir())} if same_od.is_dir() else {}
    r8 = run_cmd([str(binary), "profile", "-i", str(err05), "-k", "31", "-p", "2", "--write-low-confidence", "-o", str(same_od), "--overwrite"])
    snap8 = {p.name: p.read_bytes() for p in sorted(same_od.iterdir())} if same_od.is_dir() else {}
    e6 = json.loads(snap6["report.json"].decode()) if snap6 else {}
    required_files = {"summary.txt", "report.json", "candidates.json", "model.tsv", "progress.txt", "plot.svg", "plot.log.svg"}
    err05_ok = (
        r6.returncode == 6
        and r8.returncode == 8
        and e6.get("grade") == "low"
        and required_files.issubset(snap6.keys())
        and snap6 == snap8
    )
    summary["checks"]["err05_negative_control"] = {"rc_default": r6.returncode, "rc_flag": r8.returncode, "grade": e6.get("grade"), "ok": err05_ok}
    print(f"[truth-gate] err05 negative control rc6={r6.returncode} rc8={r8.returncode} files_identical={snap6 == snap8} ok={err05_ok}")
    if not err05_ok:
        failures.append(f"err05 negative control failed: rc6={r6.returncode} rc8={r8.returncode}")

    # Fresh non-identifiable high-error stress samples (err=0.005 -> theory 14.35% > 10%).
    stress_specs = [
        {"L": 200_000, "het": 0.01, "depth": 30, "err": 0.005, "seed": 20290000 + i * 19, "k": 31, "ploidy": 2}
        for i in range(3)
    ]
    stress_out = []
    for i, spec in enumerate(stress_specs):
        hist, _ = build_diploid_hist(binary, work, f"stress_{i}", spec)
        rc, rep, _ = profile_case(binary, hist, work / f"stress_{i}" / "prof", 2, 31)
        rc_flag, _, _ = profile_case(binary, hist, work / f"stress_{i}" / "prof_flag", 2, 31, ["--write-low-confidence"])
        good = rc != 0 and rc == 6 and rc_flag == 8 and rep is not None and rep.get("grade") in ("low", "degenerate") and rep.get("estimates") is not None
        stress_out.append({"rc": rc, "rc_flag": rc_flag, "ok": good})
        if not good:
            failures.append(f"high-error stress sample {i} failed guardrail: rc={rc} rc_flag={rc_flag}")
    summary["checks"]["high_error_stress"] = stress_out
    print(f"[truth-gate] high-error stress guardrails ok = {sum(s['ok'] for s in stress_out)}/{len(stress_out)}")

    # Boundary behavior at het=0.03 (multi-SNP k-mer mass ~23% > 15% identifiability
    # bound): both cautious non-zero rejection with full low-grade diagnostics and
    # a genuinely healthy rc=0 solution are valid per plan; what is forbidden is a
    # low/degenerate grade with rc=0 or a rc=0 result failing G1/G2/CI/round checks.
    div_specs = [
        {"L": L, "het": 0.03, "depth": d, "err": 0.0, "seed": 20292000 + i * 23, "k": 31, "ploidy": 2}
        for i, (L, d) in enumerate([(50_000, 30), (200_000, 35), (200_000, 25)])
    ]
    div_out = []
    for i, spec in enumerate(div_specs):
        hist, _ = build_diploid_hist(binary, work, f"div_sat_{i}", spec)
        od = work / f"div_sat_{i}" / "prof"
        rc, rep, _ = profile_case(binary, hist, od, 2, 31)
        errs: list[str] = []
        l_recovered = False
        if rc == 0:
            _, errs = check_rc0_contract(od)
            if rep and isinstance(rep.get("estimates"), dict) and rep["estimates"].get("genome_haploid_length"):
                iv = rep["estimates"]["genome_haploid_length"]
                if iv.get("min") is not None:
                    l_recovered = abs(iv["estimate"] / spec["L"] - 1.0) <= 0.05
        else:
            if rep is None or rep.get("grade") not in ("low", "degenerate"):
                errs.append(f"nonzero rc={rc} without low/degenerate report")
        good = not errs
        div_out.append({"rc": rc, "l_recovered_within_5pct": l_recovered, "ok": good})
        if not good:
            failures.append(f"divergence-saturation sample {i} contract violation: {errs}")
    summary["checks"]["divergence_saturation_boundary_behavior"] = div_out
    print(f"[truth-gate] divergence-saturation contract behavior ok = {sum(s['ok'] for s in div_out)}/{len(div_out)} (L recovered on {sum(s['l_recovered_within_5pct'] for s in div_out)}/{len(div_out)})")

    # 5. Real-data Arabidopsis positive control (no --lambda).
    ara = REPO / "tests" / "fixtures" / "profile" / "ara_F1_21.hist"
    ara_od = work / "ara" / "prof"
    arc, arep, _ = profile_case(binary, ara, ara_od, 2, 21)
    ara_contract = check_rc0_contract(ara_od)[1] if arc == 0 else ["arc != 0"]
    ara_l = arep["estimates"]["genome_haploid_length"]["estimate"] if arep and arc == 0 else 0.0
    ara_ok = arc == 0 and not ara_contract and 145_000_000.0 <= ara_l <= 160_000_000.0
    summary["checks"]["arabidopsis_real_positive"] = {"rc": arc, "L": ara_l, "ok": ara_ok}
    print(f"[truth-gate] Arabidopsis real positive control rc={arc} L={ara_l:,.0f} ok={ara_ok}")
    if not ara_ok:
        failures.append(f"Arabidopsis positive control failed: rc={arc} L={ara_l} contract={ara_contract}")

    # 6. --threads 1 vs --threads 20 bit-identical selected parameters & estimates.
    th_hist, _ = build_diploid_hist(binary, work, "threads_case", {"L": 50_000, "het": 0.01, "depth": 30, "err": 0.001, "seed": 20295001, "k": 31, "ploidy": 2})
    t1_od, t20_od = work / "t1_prof", work / "t20_prof"
    tr1, tr1_rep, _ = profile_case(binary, th_hist, t1_od, 2, 31, ["--threads", "1"])
    tr20, tr20_rep, _ = profile_case(binary, th_hist, t20_od, 2, 31, ["--threads", "20"])
    threads_ok = tr1 == 0 and tr20 == 0 and tr1_rep["parameters"] == tr20_rep["parameters"] and tr1_rep["selected"] == tr20_rep["selected"] and tr1_rep["estimates"] == tr20_rep["estimates"]
    summary["checks"]["threads_bit_identical"] = threads_ok
    print(f"[truth-gate] --threads 1 vs 20 bit-identical = {threads_ok}")
    if not threads_ok:
        failures.append("threads 1 vs 20 parameter mismatch")

    # 7. meryl column format equivalence + wrong-order rc=4 rejection.
    cov_freq = parse_rk_jf(th_hist)
    meryl_path = work / "meryl.hist"
    meryl_path.write_text("frequency\tcount\n" + "".join(f"{f}\t{c}\n" for c, f in sorted(cov_freq.items())))
    rk_jf_transposed = work / "transposed_rk_jf.hist"
    rk_jf_transposed.write_text("".join(f"{c}\t{f}\n" for c, f in sorted(cov_freq.items())))
    _, m_rep, m_run = profile_case(binary, meryl_path, work / "meryl_prof", 2, 31, ["--hist-format", "meryl"])
    _, rj_rep, rj_run = profile_case(binary, rk_jf_transposed, work / "rj_prof", 2, 31)
    wrong_rc, _, wrong_run = profile_case(binary, meryl_path, work / "wrong_order_prof", 2, 31)
    meryl_ok = (
        m_run.returncode == 0
        and rj_run.returncode == 0
        and m_rep["parameters"] == rj_rep["parameters"]
        and wrong_rc == 4
        and ("column" in wrong_run.stderr.lower() or "meryl" in wrong_run.stderr.lower())
    )
    summary["checks"]["meryl_format_and_column_guard"] = {"meryl_ok": meryl_ok, "wrong_order_rc": wrong_rc}
    print(f"[truth-gate] meryl format equivalence & rc=4 column guard = {meryl_ok} (wrong_rc={wrong_rc})")
    if not meryl_ok:
        failures.append(f"meryl format/column guard failed: wrong_rc={wrong_rc} stderr={wrong_run.stderr[-300:]}")

    # 8. histogram -i vs count -> .rkdb -> histogram --database 100% identical.
    fq = work / "threads_case" / "reads.fq"
    direct_h = work / "direct_hist.tsv"
    db_path = work / "sample.rkdb"
    db_h = work / "db_hist.tsv"
    for p in (direct_h, db_h, db_path):
        if p.exists():
            p.unlink()
    h1 = run_cmd([str(binary), "histogram", "-i", str(fq), "-k", "31", "-C", "-o", str(direct_h)])
    c1 = run_cmd([str(binary), "count", "-k", "31", "-i", str(fq), "-C", "-o", str(db_path)])
    h2 = run_cmd([str(binary), "histogram", "--database", str(db_path), "-o", str(db_h)]) if c1.returncode == 0 else c1
    hist_parity_ok = h1.returncode == 0 and c1.returncode == 0 and h2.returncode == 0 and parse_rk_jf(direct_h) == parse_rk_jf(db_h)
    summary["checks"]["histogram_direct_vs_db_parity"] = hist_parity_ok
    print(f"[truth-gate] histogram -i vs DB histogram 100% parity = {hist_parity_ok}")
    if not hist_parity_ok:
        failures.append(f"histogram direct vs DB mismatch: h1={h1.stderr[-200:]} c1={c1.stderr[-200:]} h2={h2.stderr[-200:]}")

    summary["ok"] = not failures
    summary["elapsed_seconds"] = round(time.time() - t0, 2)
    (work / "gate_summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(f"[truth-gate] overall ok={summary['ok']} elapsed={summary['elapsed_seconds']}s")
    if failures:
        for f in failures:
            print(f"  FAIL: {f}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
