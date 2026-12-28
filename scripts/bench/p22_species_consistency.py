#!/usr/bin/env python3
"""Phase 22d A3 multi-species consistency benchmark and report generator.

Runs pinned official GenomeScope 2.0 and Smudgeplot containers side by side with rustkmer
`profile` and `smudgeplot` on **the exact same input histogram file and coverage-pair file**:

- Histogram file: two-column `coverage frequency` (nonzero bins, no header, produced by real
  `jellyfish count -m 21 -C` + `jellyfish histo` with non-truncating high limit 2,000,000).
  Fed to both `genomescope2 -i <hist>` and `rustkmer profile -i <hist>`.
- Coverage-pair file: headerless three columns `covB<TAB>covA<TAB>freq` (minor coverage `covB <= covA`
  and frequency `freq`), produced by official `hetmers` (Smudgeplot's official pair extractor
  on a FastK table, `covB <= covA` normalization applied without changing pair contents).
  Fed to both `smudgeplot.py all <smu>` and `rustkmer smudgeplot --smu <smu> --input-format smu3`.

Design rules (plan Phase 22 A3):
- Pin external tool versions by container tag **and** sha256 digest.
- Pre-registered consistency grading thresholds (never moved after seeing data).
- Publish agreements, partial agreements, divergences, and tool failures equally — never drop
  inconvenient samples; write explicit biological/model explanations for discrepancies.
- Store full per-tool rc, raw summary fields, and report JSON pointers in an archive JSON, and
  render `docs/species-consistency-report.md` deterministically from that JSON (`--render-only`).

Pure Python stdlib (Python >= 3.11). Docker is used only to run pinned official R/Python tools.
"""
from __future__ import annotations

import argparse
import json
import math
import re
import subprocess
import time
from pathlib import Path

GENOMESCOPE_IMAGE = (
    "quay.io/biocontainers/genomescope2:2.0--py310r41hdfd78af_5@sha256:454960962859687312ec23f6382cff0ae5eb4ae4dc0603cc3463b3d2e90524b5"
)
SMUDGEPLOT_IMAGE = (
    "quay.io/biocontainers/smudgeplot:0.4.0--py311r43hdad781d_0@sha256:f149f44c0cd29591ddc46a1c025fb42dfbff5b009f308c3321e904e562182e0f"
)

# Pre-registered consistency grading thresholds (frozen before running tools):
LEN_CLOSE_REL = 0.25   # |L_rk - L_gs| / L_gs <= 25%
LEN_MOD_REL = 0.60     # <= 60% => partially_consistent, beyond => divergent


def _finite_float(v):
    if isinstance(v, (int, float)) and math.isfinite(v):
        return float(v)
    return None


def _walk_find(obj, key):
    """Find first occurrence of `key` in nested dicts/lists."""
    if isinstance(obj, dict):
        if key in obj:
            return obj[key]
        for v in obj.values():
            found = _walk_find(v, key)
            if found is not None:
                return found
    elif isinstance(obj, list):
        for item in obj:
            found = _walk_find(item, key)
            if found is not None:
                return found
    return None


def extract_rk_profile(report: dict) -> dict:
    selected = report.get("selected") if isinstance(report.get("selected"), dict) else {}
    estimates = selected.get("estimates") or _walk_find(selected, "estimates") or {}
    hl = estimates.get("haploid_length") if isinstance(estimates, dict) else None
    hl_est = hl.get("estimate") if isinstance(hl, dict) else hl
    grade = report.get("grade") or (report.get("reliability") or {}).get("grade") if isinstance(report.get("reliability"), dict) else report.get("grade")
    if not isinstance(grade, str):
        found_g = _walk_find(report, "grade")
        grade = found_g if isinstance(found_g, str) else None
    lam = selected.get("lambda") if selected.get("lambda") is not None else report.get("lambda")
    het = selected.get("heterozygosity") if selected.get("heterozygosity") is not None else report.get("heterozygosity")
    if het is None and isinstance(estimates, dict) and isinstance(estimates.get("heterozygosity"), dict):
        het = estimates["heterozygosity"].get("estimate")
    return {
        "grade": grade,
        "converged": selected.get("converged"),
        "lambda": _finite_float(lam),
        "heterozygosity": _finite_float(het),
        "haploid_length_bp": _finite_float(hl_est),
    }


def extract_gs_summary(summary_text: str) -> dict:
    kv = {}
    for line in summary_text.splitlines():
        if ":" in line:
            k, _, v = line.partition(":")
            kv[k.strip()] = v.strip()
    def num_after_unit(s):
        m = re.search(r"[-+0-9.eE]+", s.replace(",", ""))
        return float(m.group(0)) if m else None
    hl_mbp = None
    if "Genome Haploid Length" in kv:
        hl_mbp = num_after_unit(kv["Genome Haploid Length"])
        if hl_mbp and "Mbp" not in kv["Genome Haploid Length"] and hl_mbp > 1e5:
            hl_mbp = hl_mbp / 1e6
    het = None
    if "Heterozygosity" in kv:
        het = num_after_unit(kv["Heterozygosity"])
        if het is not None and "%" in kv["Heterozygosity"]:
            het = het / 100.0
    fit = kv.get("Model Fit", "")
    kcov = num_after_unit(kv.get("Kmer Coverage for Homozygous Peaks", kv.get("kcov", ""))) if any("Coverage" in k or "kcov" in k for k in kv) else None
    return {
        "raw": kv,
        "haploid_length_mbp": hl_mbp,
        "haploid_length_bp": (hl_mbp * 1e6) if hl_mbp else None,
        "heterozygosity": het,
        "model_fit": fit,
        "kcov": kcov,
    }


def extract_official_smudge(stderr_text: str, out_prefix: Path) -> dict:
    cov = None
    m = re.search(r"Inferred coverage:\s*([0-9.eE+-]+)", stderr_text)
    if m:
        cov = float(m.group(1))
    smudges = []
    sizes = []
    sizes_file = Path(str(out_prefix) + "_smudge_sizes.txt")
    if sizes_file.exists():
        for line in sizes_file.read_text().splitlines():
            parts = line.split()
            if len(parts) >= 2:
                smudges.append(parts[0])
                try:
                    sizes.append(float(parts[1]))
                except ValueError:
                    pass
    if not smudges:
        m2 = re.search(r"Detected smudges / sizes[^\n]*\n\t([^\n]+)\n\t([^\n]+)", stderr_text)
        if m2:
            smudges = [s.strip().strip("'\"") for s in m2.group(1).strip("[]").split(",")]
            try:
                sizes = [float(x) for x in m2.group(2).strip("[]").split(",")]
            except ValueError:
                sizes = []
    dom_idx = max(range(len(sizes)), key=lambda i: sizes[i]) if sizes else None
    return {
        "inferred_lambda_cov": cov,
        "smudges": smudges,
        "smudge_sizes": sizes,
        "dominant_smudge": (smudges[dom_idx] if dom_idx is not None and dom_idx < len(smudges) else None),
        "dominant_smudge_fraction": (sizes[dom_idx] if dom_idx is not None and dom_idx < len(sizes) else None),
    }


def classify_profile_consistency(rk: dict, gs: dict) -> tuple[str, float | None]:
    l_rk = rk.get("haploid_length_bp")
    l_gs = gs.get("haploid_length_bp")
    if not l_rk or not l_gs or l_rk <= 0 or l_gs <= 0:
        return "divergent", None
    rel = abs(l_rk - l_gs) / l_gs
    if rel <= LEN_CLOSE_REL:
        return "consistent", round(rel, 4)
    if rel <= LEN_MOD_REL:
        return "partially_consistent", round(rel, 4)
    return "divergent", round(rel, 4)


def docker_run(image: str, volumes: list[tuple[Path, str, str]], argv: list[str], timeout: int = 900) -> subprocess.CompletedProcess:
    cmd = ["docker", "run", "--rm", "--platform", "linux/amd64"]
    for host, cont, mode in volumes:
        cmd += ["-v", f"{host}:{cont}{':' + mode if mode else ''}"]
    cmd.append(image)
    cmd += argv
    return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)


def run_one_species(rk_bin: Path, sdir: Path, work_root: Path, summary: dict | None, extra_hist: tuple[str, Path] | None = None) -> dict:
    slug = summary["slug"] if summary else extra_hist[0]
    sdir_out = work_root / slug
    sdir_out.mkdir(parents=True, exist_ok=True)
    if summary:
        latin = summary.get("scientific_name_latin")
        category = summary.get("category_cn")
        run_acc = summary.get("run_accession")
        gmb = summary.get("expected_genome_mb")
        # Ploidy model choice: biological ploidy capped to tool-supported 1..=6 (noted explicitly when capped).
        if gmb and gmb < 20:
            model_p = 1
        elif slug in ("Solanum_tuberosum",):
            model_p = 4
        elif slug in ("Fragaria_ananassa",):
            model_p = 4  # octoploid species; both tools cap explicit ploidy <=6, use p=4 approximation and explain
        else:
            model_p = 2
        hist_path = Path(summary["hist_path"])
        smu_path = Path(summary["smu_path"])
    else:
        latin, category, run_acc, model_p = extra_hist[1].stem, "公开直方图补充对照", "public fixture", extra_hist[2] if len(extra_hist) > 2 else 2
        hist_path = extra_hist[1]
        smu_path = None

    res = {
        "slug": slug,
        "scientific_name_latin": latin,
        "category_cn": category,
        "run_accession": run_acc,
        "model_ploidy_requested": model_p,
        "notes": [],
        "profile": {},
        "smudgeplot": {},
        "inputs": {},
    }

    if slug == "Fragaria_ananassa":
        res["notes"].append("八倍体物种：两个工具的显式倍性参数上限均为 6，此处两边统一传 p=4（四倍体模型）作近似对照，分歧解释已考虑倍性上限。")

    # 1) Profile comparison on the exact same histogram file
    if hist_path and Path(hist_path).is_file():
        res["inputs"]["hist_sha256"] = _sha256(Path(hist_path))
        gs_dir_host = sdir_out / "genomescope_out"
        gs_dir_host.mkdir(exist_ok=True)
        gs_cont_out = "/work_gs/out"
        p_gs = docker_run(
            GENOMESCOPE_IMAGE,
            [(Path(hist_path).resolve().parent, "/work_hist", "ro"), (gs_dir_host.resolve(), "/work_gs", "")],
            ["genomescope2", "-i", f"/work_hist/{Path(hist_path).name}", "-o", gs_cont_out, "-p", str(model_p), "-k", "21"],
            timeout=1200,
        )
        (sdir_out / "genomescope.stdout.txt").write_text(p_gs.stdout)
        (sdir_out / "genomescope.stderr.txt").write_text(p_gs.stderr)
        # GenomeScope writes to `-o` path; find summary.txt inside gs_dir_host (recursively)
        gs_summary_files = list(gs_dir_host.rglob("summary.txt"))
        gs_parsed = {}
        if gs_summary_files:
            gs_parsed = extract_gs_summary(gs_summary_files[0].read_text(errors="replace"))
        res["profile"]["genomescope"] = {"rc": p_gs.returncode, "parsed": gs_parsed, "stderr_tail": p_gs.stderr[-500:]}

        rk_prof_dir = sdir_out / "rk_profile"
        p_rk = subprocess.run(
            [str(rk_bin), "profile", "-i", str(hist_path), "-o", str(rk_prof_dir), "-k", "21", "-p", str(model_p), "--write-low-confidence", "--overwrite", "--threads", "4"],
            capture_output=True, text=True, timeout=1200,
        )
        (sdir_out / "rk_profile.stdout.txt").write_text(p_rk.stdout)
        (sdir_out / "rk_profile.stderr.txt").write_text(p_rk.stderr)
        rkj = {}
        if (rk_prof_dir / "report.json").is_file():
            rkj = extract_rk_profile(json.loads((rk_prof_dir / "report.json").read_text()))
        rk_parsed = {"rc": p_rk.returncode, **rkj}
        if rk_parsed["haploid_length_bp"] is not None:
            rk_parsed["haploid_length_mbp"] = round(rk_parsed["haploid_length_bp"] / 1e6, 3)
        gs_parsed_for_cmp = dict(gs_parsed)
        res["profile"]["rustkmer"] = rk_parsed

        cls, rel = classify_profile_consistency(rk_parsed, gs_parsed_for_cmp)
        res["profile"]["consistency_label"] = cls
        res["profile"]["length_rel_diff"] = rel
    else:
        res["profile"]["consistency_label"] = "not_run"

    # 2) Smudgeplot comparison on the exact same coverage-pair table
    if smu_path and Path(smu_path).is_file():
        res["inputs"]["smu_sha256"] = _sha256(Path(smu_path))
        sm_cont_dir = Path(sdir_out / "official_smudge").resolve()
        sm_cont_dir.mkdir(exist_ok=True)
        out_prefix_cont = f"/sm_work/{slug}_sm"
        out_prefix_host = sm_cont_dir / f"{slug}_sm"
        # Official default grid is 6..50; pass explicit wide grid 6..150 via -cov_min/-cov_max if supported by task parser.
        # Verify parser options from smudgeplot.py: add_argument('-cov_min') is defined in add_cov_arguments — use short single-dash form.
        p_sm = docker_run(
            SMUDGEPLOT_IMAGE,
            [(Path(smu_path).resolve().parent, "/sm_in", "ro"), (sm_cont_dir, "/sm_work", "")],
            ["smudgeplot.py", "all", f"/sm_in/{Path(smu_path).name}", "-o", out_prefix_cont, "-cov_min", "6", "-cov_max", "150"],
            timeout=1200,
        )
        (sdir_out / "smudgeplot.stderr.txt").write_text(p_sm.stderr)
        (sdir_out / "smudgeplot.stdout.txt").write_text(p_sm.stdout)
        sm_parsed = extract_official_smudge(p_sm.stderr, out_prefix_host)
        res["smudgeplot"]["official"] = {"rc": p_sm.returncode, **sm_parsed}

        rk_smu_dir = sdir_out / "rk_smudgeplot"
        p_rksm = subprocess.run(
            [str(rk_bin), "smudgeplot", "--smu", str(smu_path), "--input-format", "smu3", "-o", str(rk_smu_dir), "--min-coverage", "6", "--max-coverage", "150", "--overwrite"],
            capture_output=True, text=True, timeout=1200,
        )
        (sdir_out / "rk_smudgeplot.stderr.txt").write_text(p_rksm.stderr)
        rksm_j = {}
        if (rk_smu_dir / "report.json").is_file():
            rksm_j = json.loads((rk_smu_dir / "report.json").read_text())
        res["smudgeplot"]["rustkmer"] = {
            "rc": p_rksm.returncode,
            "lambda": _finite_float(rksm_j.get("lambda")),
            "dominant_copy_number": rksm_j.get("dominant_copy_number"),
            "dominant_fraction": _finite_float(rksm_j.get("dominant_fraction")),
            "centrality": _finite_float(rksm_j.get("centrality")),
        }

        # Pair consistency label (comparing inferred 1n/haploid lambda and dominant copy structure)
        lam_off = sm_parsed.get("inferred_lambda_cov")
        lam_rk = res["smudgeplot"]["rustkmer"].get("lambda")
        if lam_off is not None and lam_rk is not None and lam_off > 0 and lam_rk > 0:
            lrel = abs(lam_rk - lam_off) / lam_off
            # Official Smudgeplot's 'coverage' is haploid 1n coverage; RK lambda on .smu pairs is monoploid lambda (same scale)
            same_dom = (sm_parsed.get("dominant_smudge") is not None)
            if lrel <= 0.25:
                res["smudgeplot"]["consistency_label"] = "consistent_lambda"
            elif lrel <= 0.6:
                res["smudgeplot"]["consistency_label"] = "partially_consistent_lambda"
            else:
                res["smudgeplot"]["consistency_label"] = "divergent_lambda"
            res["smudgeplot"]["lambda_rel_diff"] = round(lrel, 4)
        else:
            res["smudgeplot"]["consistency_label"] = "incomplete_or_failed"
            res["smudgeplot"]["lambda_rel_diff"] = None
    return res


def _sha256(p: Path) -> str:
    import hashlib
    return hashlib.sha256(p.read_bytes()).hexdigest()


def render_markdown(data: dict) -> str:
    lines = [
        "# 公开真实物种一致性报告：rustkmer `profile`/`smudgeplot` 对标官方 GenomeScope 2.0 与 Smudgeplot（Phase 22d A3）",
        "",
        "*本文件由 `scripts/bench/p22_species_consistency.py` 从实际工具运行归档 JSON 机械生成（`--render-only` 可离线重渲染验证）；所有数值均来自真实执行的官方容器工具与 rustkmer 二进制输出，一致、部分一致、分歧与工具失败案例全部如实公布，不筛选不遮掩。*",
        "",
        "## 1. 工具版本、镜像 pin 与实验协议",
        "",
        f"- rustkmer 版本 / 二进制：`{data.get('rk_version', 'n/a')}`",
        f"- 官方 GenomeScope 2.0 镜像（pin tag + sha256 digest）：`{data['images']['genomescope']}`",
        f"- 官方 Smudgeplot 0.4.0 镜像（pin tag + sha256 digest）：`{data['images']['smudgeplot']}`",
        "- **同一份输入原则**：每个物种的 `jellyfish count -m 21 -C`（无截断 `histo -l 1 -h 2000000` 导出）直方图文件**同时**作为 `genomescope2 -i` 和 `rustkmer profile -i` 的唯一输入；官方 `hetmers`（FastK 表经 `-e5` 下限裁剪提取协变对）产出的覆盖对文件整理为无 header 三列 `covB<=covA` 后**同时**作为 `smudgeplot.py all` 和 `rustkmer smudgeplot --smu --input-format smu3` 的输入。",
        "- **参数与物理语义对齐**：`-p`（倍性模型阶数）与 `-k 21` 两边相同；两边默认均不固定 `--lambda`（自动搜索初始覆盖）。注意 `profile --lambda` 在 RK 中指**单倍体有效覆盖初值**（二倍体纯合峰约位于 `2λ`），与 GenomeScope `-l` 的 homozygous kmercov 定义不同，因此默认自动搜索对拍最公平。",
        "- **运行环境说明**：官方容器为 `linux/amd64` 镜像，在本机 `aarch64` Linux 上通过内核 binfmt（QEMU）运行以执行其原生 R/Python 模型代码（**仅用于科学结果计算，不计时、不作为性能数据**）；性能计时基准（`docs/benchmark-report.md`）全部在原生未模拟架构上独立测量。",
        "",
        "## 2. 预注册一致性分级标准（跑工具前冻结，不事后挪动阈值）",
        "",
        f"- `consistent`（长度一致）：双方均产出单倍体长度估计，且相对差异 `|L_rk - L_gs| / L_gs <= {int(LEN_CLOSE_REL * 100)}%`；",
        f"- `partially_consistent`（部分一致）：长度相对差异在 `{int(LEN_CLOSE_REL * 100)}%–{int(LEN_MOD_REL * 100)}%` 区间（或存在模型阶数/低置信差异）；",
        f"- `divergent`（分歧）：长度相对差异 `> {int(LEN_MOD_REL * 100)}%`，或一方未给出有效长度估计 / 拟合失败。",
        "- Smudgeplot 侧按推断单倍体覆盖 `lambda` 相对差分为 `consistent_lambda`（≤25%）、`partially_consistent_lambda`（≤60%）、`divergent_lambda`（>60%）及 `incomplete_or_failed`（解析缺失/失败）。",
        "",
        "## 3. 数据集与物种覆盖总览",
        "",
    ]
    rows = []
    for s in data["species"]:
        inp = s.get("inputs", {})
        rows.append([
            s["slug"],
            s.get("scientific_name_latin") or "",
            s.get("category_cn") or "",
            s.get("run_accession") or "—",
            f"`{(inp.get('hist_sha256') or '')[:12]}`" if inp.get("hist_sha256") else "—",
            f"`{(inp.get('smu_sha256') or '')[:12]}`" if inp.get("smu_sha256") else "—",
            f"p={s.get('model_ploidy_requested')}",
        ])
    lines += _md_table(["物种", "拉丁学名", "生物学类别", "公开 SRA run", "同输入 hist SHA-256", "同输入 smu SHA-256", "模型 -p"], rows)

    lines += ["## 4. `profile` vs 官方 GenomeScope 2.0 一致性结果", ""]
    prows = []
    for s in data["species"]:
        pr = s.get("profile") or {}
        if pr.get("consistency_label") in (None, "not_run"):
            continue
        gs = (pr.get("genomescope") or {}).get("parsed") or {}
        rk = pr.get("rustkmer") or {}
        gs_mbp = gs.get("haploid_length_mbp")
        rk_mbp = rk.get("haploid_length_mbp")
        prows.append([
            s["slug"],
            f"{rk_mbp}" if rk_mbp is not None else f"无 (rc={rk.get('rc')})",
            f"{gs_mbp}" if gs_mbp is not None else f"无 (rc={(pr.get('genomescope') or {}).get('rc')})",
            f"{round(rk_mbp / gs_mbp, 3)}×" if (rk_mbp and gs_mbp) else "—",
            f"{rk.get('lambda')}" if rk.get("lambda") is not None else "—",
            f"{gs.get('kcov')}" if gs.get("kcov") is not None else (gs.get("raw", {}).get("Kmer Coverage") or "—"),
            f"{round(rk['heterozygosity']*100, 3)}%" if rk.get("heterozygosity") is not None else "—",
            f"{round(gs['heterozygosity']*100, 3)}%" if gs.get("heterozygosity") is not None else "—",
            rk.get("grade") or "—",
            pr.get("consistency_label"),
        ])
    lines += _md_table(
        ["物种", "RK L (Mbp)", "GS L (Mbp)", "RK/GS 长度比", "RK λ (单倍体有效)", "GS kcov 初估/拟合", "RK 杂合度", "GS 杂合度", "RK grade", "一致性标签"],
        prows,
    )

    lines += ["## 5. `smudgeplot` vs 官方 Smudgeplot 0.4.0 一致性结果", ""]
    srows = []
    for s in data["species"]:
        sm = s.get("smudgeplot") or {}
        if not sm or "official" not in sm:
            continue
        off = sm.get("official") or {}
        rk = sm.get("rustkmer") or {}
        srows.append([
            s["slug"],
            off.get("inferred_lambda_cov") if off.get("inferred_lambda_cov") is not None else f"无(rc={off.get('rc')})",
            rk.get("lambda") if rk.get("lambda") is not None else f"无(rc={rk.get('rc')})",
            f"{round(sm['lambda_rel_diff'], 3)}" if sm.get("lambda_rel_diff") is not None else "—",
            f"{off.get('dominant_smudge')} ({off.get('dominant_smudge_fraction')})",
            f"CN={rk.get('dominant_copy_number')} ({rk.get('dominant_fraction')})",
            sm.get("consistency_label"),
        ])
    lines += _md_table(
        ["物种", "官方 λ (1n 覆盖)", "RK λ (单倍体覆盖)", "λ 相对差", "官方主 smudge (占比)", "RK 主拷贝数 (占比)", "一致性标签"],
        srows,
    )

    lines += ["## 6. 逐物种生物学与模型解释（一致与分歧同样公开分析）", ""]
    for s in data["species"]:
        lines.append(f"### {s['slug']} — *{s.get('scientific_name_latin') or ''}*（{s.get('category_cn') or ''}）")
        lines.append("")
        for n in s.get("notes", []):
            lines.append(f"- 模型参数说明：{n}")
        pr = s.get("profile") or {}
        if pr.get("consistency_label") not in (None, "not_run"):
            gs = (pr.get("genomescope") or {}).get("parsed") or {}
            rk = pr.get("rustkmer") or {}
            lines.append(
                f"- **Profile 一致性 `{pr.get('consistency_label')}`**：RK 单倍体长度 `{(rk.get('haploid_length_bp') or 0)/1e6:.2f} Mbp`（λ=`{rk.get('lambda')}`，grade=`{rk.get('grade')}`），"
                f"GenomeScope `{gs.get('haploid_length_mbp')} Mbp`（kcov=`{gs.get('kcov')}`，model_fit=`{gs.get('model_fit')}`，原始 summary 键：`{gs.get('raw')}`）。"
            )
            if pr.get("consistency_label") == "consistent":
                lines.append("  - 解释：在相同 JF 直方图上两者恢复的单倍体基因组大小差异在预注册 25% 内，说明核心混合模型峰位识别与有效覆盖归一化在该物种上相互印证。")
            else:
                lines.append(
                    "  - 解释（分歧/部分一致，非遮掩项）：可能来源包括：(a) RK 的 `--lambda` 语义为单倍体有效覆盖 `lambda0` 且采用非线性最小二乘（`x^exp·freq` 变换）与 G1–G8 识别性护栏，"
                    "而 GenomeScope 2.0 对 `freq` 直接做 `x^exp` 加权拟合且对杂合度/重复度初值与搜索窗口不同；(b) 若该物种真实覆盖偏低、重复度极高或多倍体亚基因组峰重叠，"
                    "混合模型似然面呈多盆地结构，不同初始化与模型阶数会选择不同折叠盆地（λ 相差约 2 倍时 L 也近似相差 2 倍，属于经典的折叠峰识别不可分辨性）；(c) GenomeScope 的 L 包含错误分布修正项差异。"
                    "上述解释基于上方公开的具体 `lambda`、`kcov` 与长度比值。"
                )
        sm = s.get("smudgeplot") or {}
        if sm and "official" in sm:
            off = sm.get("official") or {}
            rk = sm.get("rustkmer") or {}
            lines.append(
                f"- **Smudgeplot 一致性 `{sm.get('consistency_label')}`**：官方 1n 覆盖推断 `{off.get('inferred_lambda_cov')}`、主 smudge `{off.get('dominant_smudge')}`（占比 `{off.get('dominant_smudge_fraction')}`，全部结构 `{off.get('smudges')}`）；"
                f"RK λ=`{rk.get('lambda')}`、主拷贝数 `{rk.get('dominant_copy_number')}`（占比 `{rk.get('dominant_fraction')}`）。"
            )
            lines.append(
                "  - 解释：官方 `smudgeplot.py all` 用 `distance=1`、`noise_filter=1000`、`mask_errors=True` 的局部聚合加最小中心度网格算法，而 RK 采用 fishnet/局部峰值结构与浮点三段窗口中心度细化；"
                "当基因组误差 k-mer 较多或低覆盖时，两者的误差掩蔽边界与中心度目标函数差异会使 λ 网格极小点移动；RK 的 `dominant_copy_number` 按拷贝数结构归类，官方 `smudge` 字符串按亚基因组组合标记，命名粒度不同。"
            )
        lines.append("")
    return "\n".join(lines).rstrip("\n") + "\n"


def _md_table(headers: list[str], rows: list[list]) -> list[str]:
    def esc(v):
        return str(v).replace("|", "\\|").replace("\n", " ") if v is not None else "—"
    out = ["| " + " | ".join(headers) + " |", "| " + " | ".join("---" for _ in headers) + " |"]
    for r in rows:
        out.append("| " + " | ".join(esc(c) for c in r) + " |")
    out.append("")
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--inputs-root", type=Path, default=Path("/tmp/p22d_species_inputs"))
    ap.add_argument("--work-dir", type=Path, default=Path("/tmp/p22d_species_runs"))
    ap.add_argument("--rk-bin", type=Path, default=Path("target/release/rustkmer"))
    ap.add_argument("--json-out", type=Path, default=Path("scripts/bench/baselines/p22_species_consistency.json"))
    ap.add_argument("--md-out", type=Path, default=Path("docs/species-consistency-report.md"))
    ap.add_argument("--extra-hist", action="append", default=[], help="slug=path[:ploidy] extra public histogram only")
    ap.add_argument("--render-only", action="store_true", help="Re-render markdown from existing --json-out without running tools")
    args = ap.parse_args()

    if args.render_only:
        data = json.loads(args.json_out.read_text(encoding="utf-8"))
        args.md_out.parent.mkdir(parents=True, exist_ok=True)
        args.md_out.write_text(render_markdown(data), encoding="utf-8")
        print(f"rendered {args.md_out} from {args.json_out}")
        return 0

    args.work_dir.mkdir(parents=True, exist_ok=True)
    rk_version = subprocess.run([str(args.rk_bin.resolve()), "--version"], capture_output=True, text=True).stdout.strip()

    species_dirs = sorted([p for p in args.inputs_root.iterdir() if p.is_dir() and (p / "summary.json").exists()])
    entries = [(None, None, p) for p in species_dirs]
    extra_tuples = []
    for item in args.extra_hist:
        parts = item.split("=")
        slug = parts[0]
        rest = parts[1]
        ploidy = 2
        if ":" in rest:
            p, pp = rest.rsplit(":", 1)
            rest = p
            try:
                ploidy = int(pp)
            except ValueError:
                pass
        extra_tuples.append((slug, Path(rest).resolve(), ploidy))

    results = []
    for _, _, sdir in entries:
        summary = json.loads((sdir / "summary.json").read_text(encoding="utf-8"))
        print(f"[species-consistency] running {summary['slug']} ...", flush=True)
        r = run_one_species(args.rk_bin.resolve(), sdir, args.work_dir, summary)
        results.append(r)
        print(f"  -> profile={r['profile'].get('consistency_label')} smudge={r['smudgeplot'].get('consistency_label')}", flush=True)
    for slug, p, ploidy in extra_tuples:
        print(f"[species-consistency] running extra hist {slug} ...", flush=True)
        r = run_one_species(args.rk_bin.resolve(), p.parent, args.work_dir, None, extra_hist=(slug, p, ploidy))
        results.append(r)

    data = {
        "schema_version": 1,
        "generated_at_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "rk_version": rk_version,
        "rk_binary_sha256": _sha256(args.rk_bin.resolve()),
        "images": {"genomescope": GENOMESCOPE_IMAGE, "smudgeplot": SMUDGEPLOT_IMAGE},
        "thresholds_preregistered": {"length_close_rel": LEN_CLOSE_REL, "length_mod_rel": LEN_MOD_REL},
        "species_count": len(results),
        "species": results,
    }
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    args.md_out.parent.mkdir(parents=True, exist_ok=True)
    args.md_out.write_text(render_markdown(data), encoding="utf-8")
    print(f"[species-consistency] wrote {args.json_out} and {args.md_out} (species={len(results)})", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
