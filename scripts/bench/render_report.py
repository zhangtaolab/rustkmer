#!/usr/bin/env python3
"""Deterministically render `docs/benchmark-report.md` from committed benchmark JSONs.

Pure function of committed inputs (no clock at render time, no measurement literals):
- Multi-tool fair benchmark JSONs under `scripts/bench/baselines/multi_tool/*.json`
- Phase 19 formal Benchmark B ABBA JSON `benchmark_p19_n5.json` and S1/S2 spike `p19_s1_s2_spike.json`
- Historical Phase 15 / SoA baseline JSONs
- Appendix: verbatim Phase-12 mechanical merge-verdict report stored at
  `scripts/bench/baselines/phase12_merge_mechanical_report.md` (copied verbatim from the Phase-12
  mechanical report so CI never needs `.planning/`).

CI sync gate:
  python3 scripts/bench/render_report.py && git diff --exit-code docs/benchmark-report.md
Also supports `--check` (pure byte comparison without writing).
"""
from __future__ import annotations

import argparse
import json
import re
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_BASELINES = REPO_ROOT / "scripts/bench/baselines"
DEFAULT_OUT = REPO_ROOT / "docs/benchmark-report.md"


def _s(v) -> str:
    if v is None:
        return "n/a"
    if isinstance(v, float):
        return f"{v:.4f}".rstrip("0").rstrip(".")
    return str(v).replace("|", "\\|").replace("\n", " ")


def _table(headers: list[str], rows: list[list]) -> list[str]:
    out = ["| " + " | ".join(headers) + " |", "| " + " | ".join("---" for _ in headers) + " |"]
    for r in rows:
        out.append("| " + " | ".join(_s(c) for c in r) + " |")
    out.append("")
    return out


def render_multi_tool_section(paths: list[Path]) -> list[str]:
    lines = ["## 1. 多工具公平基准（pinned 容器，count_pass 准入）", ""]
    if not paths:
        lines += ["*未找到 `scripts/bench/baselines/multi_tool/*.json`。*", ""]
        return lines
    for p in paths:
        d = json.loads(p.read_text())
        plat = d.get("platform", {})
        params = d.get("params", {})
        lines += [
            f"### {p.name} — {d.get('label', '')}",
            "",
            f"- 测量日期（记录于基准执行时）：`{_s(d.get('date'))}`；模式：`{_s(d.get('mode'))}`；架构：`{_s(plat.get('machine'))}`；k=`{_s(params.get('k'))}`，canonical=`{_s(params.get('canonical'))}`，threads=`{_s(params.get('threads'))}`。",
            f"- 参数对齐：KMC `-ci1 -cs1000000`（保留 singleton 且不截断 30,732）、canonical 默认（非 canonical 用 `-b`）；meryl `count`/`count-forward`；JF `-s` 固定网格 `{_s(params.get('jf_size_grid'))}`（取 wall 中位数最优档作为 JF 基线）。",
            f"- `count_pass`（distinct、直接 dump 求和 total_observations、≥2000 抽样键精确比对，禁止 JF 默认截断 histo 求和）：**{_s(d.get('count_pass'))}**；本表最佳 JF 臂：`{_s(d.get('best_jf_arm'))}`。",
            "",
        ]
        rows = []
        for arm_name, s in sorted(d.get("arms", {}).items()):
            detail = s.get("count_pass_detail", {}) or {}
            rows.append([
                arm_name,
                s.get("n"),
                s.get("wall_median_s"),
                f"{_s(s.get('wall_min_s'))}–{_s(s.get('wall_max_s'))}",
                s.get("maxrss_median_gib"),
                s.get("cpu_over_wall_median"),
                s.get("count_pass"),
                detail.get("distinct", detail.get("distinct_from_full_dump_line_count", "见报告 JSON")),
                detail.get("total_observations", detail.get("total_observations_from_full_dump_sum", "见报告 JSON")),
                detail.get("sampled_keys_checked", "见报告 JSON"),
            ])
        lines += _table(
            ["臂", "n", "wall 中位 (s)", "wall min–max (s)", "maxrss 中位 (GiB)", "CPU/wall", "count_pass", "distinct", "total_obs", "抽样键数"],
            rows,
        )
        # Best JF vs RK summary if both present.
        rk_s = d.get("arms", {}).get("rustkmer")
        bjf = d.get("best_jf_arm")
        if rk_s and bjf and bjf in d.get("arms", {}):
            jf_s = d["arms"][bjf]
            lines += [
                f"- rustkmer 相对最佳 JF（`{bjf}`）wall 中位比值：**{_s(round(rk_s['wall_median_s'] / jf_s['wall_median_s'], 4) if rk_s.get('wall_median_s') and jf_s.get('wall_median_s') else None)}**；maxrss 中位比值：**{_s(round(rk_s['maxrss_median_gib'] / jf_s['maxrss_median_gib'], 4) if rk_s.get('maxrss_median_gib') and jf_s.get('maxrss_median_gib') else None)}**。",
                "",
            ]
        # Inputs provenance
        for inp in d.get("inputs", []):
            lines.append(f"- 输入：`{inp.get('path')}`（{inp.get('bytes')} bytes，compressed={inp.get('compressed')}）。")
        lines.append("")
    return lines


def render_p19_section(p19_path: Path, spike_path: Path) -> list[str]:
    lines = ["## 2. Phase 19 Benchmark B 门禁（k=31 -C t20，n≥5 ABBA，spill_bytes==0）", ""]
    if p19_path.exists():
        d = json.loads(p19_path.read_text())
        lines += [
            f"- 基准 JSON：`{p19_path.name}`；测量日期：`{_s(d.get('date'))}`；输入：`{d.get('input', {}).get('path')}`（sha256 `{_s(d.get('input', {}).get('sha256'))[:16]}…`）；JF 最优 `-s` 臂：`{_s(d.get('best_jf_arm'))}`。",
            f"- **P19 硬门禁总判定**：`{_s(d.get('hard_gate_all_pass'))}`；`count_pass`：`{_s(d.get('count_pass'))}`（全量 dump 直接求和 + 4000 抽样键，不用 histo 求和）。",
            "",
        ]
        gates = d.get("gates", {})
        lines += _table(["门禁项", "结果"], [[k, ("PASS" if v else "FAIL")] for k, v in sorted(gates.items())])
        ratios = d.get("ratios_vs_best_jf", {})
        lines += [
            f"- 端到端 wall 中位比值（RK/JF 最优网格）：**{_s(ratios.get('end_to_end_wall_median'))}×**（硬目标 ≤1.0×，过渡线 ≤1.05×）；maxrss 中位比值：**{_s(ratios.get('maxrss_median'))}×**（硬门 ≤1.05×，stretch ≤1.0×：{_s(gates.get('maxrss_le_1_0x_jf_stretch'))}）；计数段 wall 比值：**{_s(ratios.get('count_segment_wall_median_vs_best_jf'))}×**（门 ≤0.8×）。",
            "",
        ]
        rows = []
        for aid, s in sorted(d.get("arms", {}).items()):
            rows.append([
                aid,
                s.get("n"),
                s.get("wall_median_s"),
                s.get("maxrss_median_gib"),
                s.get("count_segment_wall_median_s"),
                s.get("count_cpu_over_wall_median", s.get("cpu_over_wall_median")),
                s.get("serial_write_over_total_wall_median"),
                s.get("serial_write_conservative_over_total_wall_median"),
                s.get("spill_bytes_max", 0),
            ])
        lines += _table(
            ["臂", "n", "端到端 wall 中位 (s)", "maxrss 中位 (GiB)", "计数段 wall 中位 (s)", "计数 CPU/wall", "串行写占比 (中位)", "保守串行占比 (中位)", "spill_bytes max"],
            rows,
        )
        cg = d.get("compressed_gz")
        if cg:
            lines += [
                "### `.fq.gz` 压缩输入单列采集（本阶段记录比值，不设硬门）",
                "",
                f"- RK `wall/median` vs JF 最优管道/generator 比值：**{_s(cg.get('rk_over_jf_best_wall_ratio'))}×**；RSS 比值：**{_s(cg.get('rk_over_jf_best_maxrss_ratio'))}×**（JF `-s {cg.get('jf_size_used')}`，解压开销计入计时）。",
                "",
            ]
            grows = [[arm, s.get("n"), s.get("wall_median_s"), s.get("maxrss_median_gib")] for arm, s in sorted(cg.get("arms", {}).items())]
            lines += _table(["压缩输入臂", "n", "wall 中位 (s)", "maxrss 中位 (GiB)"], grows)
    else:
        lines += ["*未找到 `benchmark_p19_n5.json`。*", ""]

    lines += ["## 3. S1 vs S2 预注册 spike（plan §3.2-A-3）", ""]
    if spike_path.exists():
        d = json.loads(spike_path.read_text())
        lines += [
            f"- 预注册假设：{_s(d.get('preregistered_hypothesis'))}",
            f"- 自适应路由说明：{_s(d.get('adaptive_threshold_note'))}",
            f"- **spike 总判定**：`{_s(d.get('overall_pass'))}`。",
            "",
        ]
        rows = []
        for name, ds in sorted(d.get("datasets", {}).items()):
            m = ds.get("dataset_metrics", {})
            rows.append([
                name,
                m.get("obs_over_distinct"),
                ds.get("s1", {}).get("count_wall_median_s"),
                ds.get("s2", {}).get("count_wall_median_s"),
                ds.get("auto_no_override", {}).get("count_wall_median_s"),
                ds.get("pre_registered_expected_winner"),
                ds.get("pre_registered_direction_confirmed"),
                ds.get("cross_strategy_sha256_identical"),
            ])
        lines += _table(
            ["数据集", "obs/distinct", "S1 计数 wall (s)", "S2 计数 wall (s)", "auto 无覆盖计数 wall (s)", "预注册胜方", "方向成立", "跨策略字节一致"],
            rows,
        )
    else:
        lines += ["*未找到 `p19_s1_s2_spike.json`。*", ""]
    return lines


def render_baseline_summary(path: Path, title: str) -> list[str]:
    if not path.exists():
        return []
    d = json.loads(path.read_text())
    lines = [f"## {title}", "", f"- 来源：`{path.name}`；日期：`{_s(d.get('date'))}`；commit：`{_s(d.get('worktree_head'))}`。", ""]
    rows = []
    for gname, g in sorted(d.get("groups", {}).items()):
        rows.append([gname, g.get("n"), g.get("wall_median_s"), g.get("maxrss_median_gib"), g.get("count_pass_all")])
    lines += _table(["组", "n", "wall 中位 (s)", "maxrss 中位 (GiB)", "count_pass_all"], rows)
    comp = d.get("comparison", {})
    if comp:
        lines.append("- 记录的对比指标：`" + json.dumps(comp, ensure_ascii=False, sort_keys=True)[:600] + "`")
        lines.append("")
    return lines


def render_correctness_section(base: Path) -> list[str]:
    p = base / "p19_correctness_matrix.json"
    if not p.exists():
        return []
    d = json.loads(p.read_text())
    return [
        "## 3b. Phase 19 正确性矩阵（暴力 Python oracle / P15 行为一致 + 跨线程逐字节一致）",
        "",
        f"- 来源：`{p.name}`；结果：**{_s(d.get('status'))}**（`all_pass={_s(d.get('all_pass'))}`）；覆盖组断言数：**{_s(d.get('group_count'))}**；执行耗时：`{_s(d.get('elapsed_s'))}s`；二进制 sha256 `{_s(d.get('rk_binary_sha256'))[:16]}…`。",
        f"- 覆盖范围：k∈{{5,21,31,32,33,63,64}}、canonical/非 canonical、threads∈{{1,2,3,4,8,20,64}}、多文件、4 成员拼接 gz/bz2/xz 与无扩展 magic 多成员、多行 FASTA、含 N/小写/短读/空窗口/0 字节输入、`count=100,000` u16 溢出侧表、S1/S2 跨策略字节一致、`-L/-U` 过滤。完整逐组列表见 JSON。",
        "",
    ]


def render_l2_section(base: Path) -> list[str]:
    lp = base / "p19_l2_micro.json"
    pp = base / "p19_per_core_baseline.json"
    lines: list[str] = []
    if lp.exists():
        d = json.loads(lp.read_text())
        ins = d.get("insert_plus_2bit_encode_m_windows_per_s", {})
        lines += [
            "## 2b. L2 组件微基准门禁（16,000 固定键，α≈0.9099，单线程，冻结 SPEC）",
            "",
            f"- 归档：`{lp.name}`；**硬门禁结果 `gate_pass={_s(d.get('gate_pass'))}`**（插入 + 2-bit 编解码吞吐中位 **{_s(ins.get('median'))} M windows/s/core**，门线 ≥20 M/s/core）；槽宽 **{_s(d.get('amortized_slot_bytes'))} B/slot**（≤10.5），α=`{_s(d.get('alpha'))}`（∈[0.90,0.93)），probe avg≤4 / P99≤16 由单测 `soa_table` 断言。",
            "",
        ]
    if pp.exists():
        d = json.loads(pp.read_text())
        m = d.get("metric", {})
        lines += [
            "## 2c. 端到端每核吞吐 P19 标定基线与 >5% 回退红灯规则",
            "",
            f"- 归档：`{pp.name}`；标定值：**{_s(m.get('per_core_throughput_m_windows_per_cpu_s'))} M windows/CPU-s**（口径 `{_s(m.get('scope'))}`，n=`{_s(m.get('n_runs'))}` 中位）；冻结回退容忍 **{_s(d.get('frozen_tolerance'))}**（`current < 0.95 * baseline` 即 `p19_per_core_gate.py check` 退出 1）。",
            "",
        ]
    return lines


def render_p20_exit_section(path: Path) -> list[str]:
    if not path.exists():
        return []
    d = json.loads(path.read_text())
    sections = d.get("sections", {})
    hgs = d.get("hard_gate_summary", {})
    hgs_pass = sum(1 for v in hgs.values() if v is True)
    lines = [
        "## 6. Phase 20 退出硬门禁（`benchmark_p20_exit.json`）",
        "",
        f"- 归档：`{path.name}`；测量平台：{_s(d.get('arch_measured'))}；记录时间：`{_s(d.get('date'))}`；`rk_binary_sha256`：`{_s(d.get('rk_binary_sha256'))[:16]}…`。",
        f"- `hard_gate_summary` 通过项：**{_s(hgs_pass)}/{_s(len(hgs))}**；全部标志：`{_s(all(hgs.values()) if hgs else None)}`。",
        "",
    ]
    sec_rows = []
    for name in sorted(sections):
        sec = sections[name] or {}
        gates = sec.get("gates") or {}
        g_pass = sum(1 for v in gates.values() if v is True)
        pass_val = sec.get("all_pass") if "all_pass" in sec else sec.get("hard_gate_pass")
        sec_rows.append([
            name,
            pass_val,
            f"{g_pass}/{len(gates)}" if gates else "—",
            sec.get("elapsed_s"),
        ])
    lines += ["### 6.1 全部 section 门禁汇总", ""]
    lines += _table(["section", "all_pass / hard_gate_pass", "gates 通过数", "elapsed_s (s)"], sec_rows)
    lines.append("")

    g7 = sections.get("g7")
    if g7:
        sbb = g7.get("sections_by_budget", {})
        g7_rows = []
        for b in sorted(sbb):
            sb = sbb[b] or {}
            arms = sb.get("arms") or {}
            rk = arms.get("rk_bucket") or {}
            km = arms.get("kmc_sm") or {}
            ratios = sb.get("ratios") or {}
            cp = sb.get("count_pass_by_arm") or {}
            g7_rows.append([
                b,
                rk.get("wall_median_s"),
                km.get("wall_median_s"),
                ratios.get("rk_over_kmc_wall_median"),
                sb.get("hard_gate_pass"),
                sb.get("challenge_pass"),
                f"rk={_s(cp.get('rk_bucket'))}, kmc={_s(cp.get('kmc_sm'))}",
            ])
        osum = g7.get("overall_summary") or {}
        lines += [
            "### 6.2 G7 外存 `--memory` 墙钟比（对标 KMC `-m -sm`）",
            "",
            f"- G7 `all_pass={_s(g7.get('all_pass'))}`，`overall_summary`：`any_budget_hard_floor_le_1_05x_kmc={_s(osum.get('any_budget_hard_floor_le_1_05x_kmc'))}`，`best_rk_over_best_kmc_ratio={_s(osum.get('best_rk_over_best_kmc_ratio'))}`。G7 正式判定取两预算档任一档硬底达标（`any_budget_hard_floor_le_1_05x_kmc`）；上表逐档如实列出各档比值与单档 `hard_gate_pass`/`challenge_pass`。",
            "",
        ]
        lines += _table(
            ["budget", "rk wall 中位 (s)", "KMC wall 中位 (s)", "rk/KMC 中位比", "hard_gate_pass (≤1.05x)", "challenge_pass (≤1.0x)", "count_pass_by_arm"],
            g7_rows,
        )
        lines.append("")

    g8 = sections.get("g8-size")
    if g8:
        k_rows = []
        for r in g8.get("k_rows") or []:
            k_rows.append([
                r.get("k"),
                r.get("v3_bytes"),
                r.get("v3_b_per_key"),
                r.get("jf_min_valid_b_per_key"),
                r.get("jf_le_v3_b_per_key"),
                r.get("k31_le_9_5_and_2_5gb"),
            ])
        lines += ["### 6.3 G8 文件体积 B/key 与压缩归档", ""]
        lines += _table(
            ["k", "v3_bytes", "v3_b_per_key", "jf_min_valid_b_per_key", "jf_le_v3_b_per_key", "k31_le_9_5_and_2_5gb"],
            k_rows,
        )
        lines.append("")
        arch = g8.get("archive") or {}
        hints = arch.get("hints") or {}
        sha_match = (
            arch.get("uncompressed_sha256") == arch.get("decompressed_sha256")
            if arch.get("uncompressed_sha256") and arch.get("decompressed_sha256")
            else None
        )
        if arch:
            hint_rc_parts = []
            for cmd in ("query", "dump", "stats"):
                rc_val = (hints.get(cmd) or {}).get("rc")
                hint_rc_parts.append(f"{cmd} rc={_s(rc_val)}")
            hint_rc_txt = ", ".join(hint_rc_parts)
            lines += [
                f"- 压缩归档：`archive_bytes={_s(arch.get('archive_bytes'))}`，`uncompressed_bytes={_s(arch.get('uncompressed_bytes'))}`，`archive_bytes_per_key={_s(arch.get('archive_bytes_per_key'))}`，`size_ratio_vs_uncompressed={_s(arch.get('size_ratio_vs_uncompressed'))}`；解压 SHA-256 与原库相等：`{_s(sha_match)}`；`query`/`dump`/`stats` 对归档返回码：`{hint_rc_txt}`。",
                "",
            ]

    g34 = sections.get("g3-g4")
    if g34:
        r = g34.get("ratios_vs_best_jf") or {}
        lines += [
            "### 6.4 其他核心性能与点查门禁比值",
            "",
            f"- G3/G4 内存充足（`spill_bytes==0`，`best_jf_arm={_s(g34.get('best_jf_arm'))}`）：`wall_median={_s(r.get('wall_median'))}`，`maxrss_median={_s(r.get('maxrss_median'))}`，`hard_gate_pass={_s(g34.get('hard_gate_pass'))}`，`stretch_1_0x_rss_pass={_s(g34.get('stretch_1_0x_rss_pass'))}`。",
        ]
    g5 = sections.get("g5-gz")
    if g5:
        r5 = g5.get("ratios") or {}
        lines.append(
            f"- G5 `.fq.gz` 压缩输入：`wall={_s(r5.get('wall'))}`，`maxrss={_s(r5.get('maxrss'))}`，`all_pass={_s(g5.get('all_pass'))}`。"
        )
    g9 = sections.get("g9")
    if g9:
        cold = g9.get("cold_record") or {}
        lines.append(
            f"- G9 点查（`n_keys={_s(g9.get('n_keys'))}`）：RK 中位 `{_s(g9.get('rk_median_wall_s'))}s` vs JF `{_s(g9.get('jf_median_wall_s'))}s`（比值 `{_s(g9.get('rk_over_jf_ratio'))}`），`all_pass={_s(g9.get('all_pass'))}`；冷盘单列：RK `{_s(cold.get('rk_cold_wall_s'))}s` vs JF `{_s(cold.get('jf_cold_wall_s'))}s`。"
        )
    lines.append("")
    return lines


def render_p21_section(path: Path) -> list[str]:
    if not path.exists():
        return []
    d = json.loads(path.read_text())
    env = d.get("environment", {}) or {}
    scale = d.get("library_scale_summary", {}) or {}
    thr = d.get("thresholds", {}) or {}
    lines = [
        "## 7. Phase 21 集合代数 G10 性能与标签门禁（`p21_algebra_g10.json`）",
        "",
        f"- 归档：`{path.name}`；`worktree_head`：`{_s(d.get('worktree_head'))[:12]}`；`rk_binary_sha256`：`{_s(env.get('rustkmer_binary_sha256'))[:16]}…`；meryl 版本：`{_s(env.get('meryl_version'))}`。",
        f"- 测量计时器：`{_s(env.get('timer'))}`；ABBA 每块模式 `R M M R`，`blocks={_s(d.get('blocks'))}`（每臂 `n={_s(d.get('n_per_arm'))}`，另各含 1 次不计入统计的 warm-up）。",
        f"- 库规模口径：每库 `{_s((env.get('benchmark_a_library_spec') or {}).get('total_reads_per_library'))}` 条 `{_s((env.get('benchmark_a_library_spec') or {}).get('read_len_bp'))} bp` reads（`k={_s((env.get('benchmark_a_library_spec') or {}).get('k'))}`，canonical），实测 50 库 distinct 最小/中位/最大 = `{_s(scale.get('distinct_min_over_50'))}` / `{_s(scale.get('distinct_median_over_50'))}` / `{_s(scale.get('distinct_max_over_50'))}`（Benchmark A 参考 distinct `{_s(scale.get('benchmark_a_reference_distinct'))}`）。",
        f"- meryl 调用口径：`{_s(env.get('meryl_cli_note'))}`；门限：wall 中位比 `≤ {_s(thr.get('wall_rk_over_meryl_max'))}`，峰值 RSS 中位比 `≤ {_s(thr.get('rss_rk_over_meryl_max'))}`。",
        f"- **总门禁 `all_pass`：{_s(d.get('all_pass'))}**（`g10_pass={_s(d.get('g10_pass'))}`、`composite_pass={_s(d.get('composite_pass'))}`、`label_spotcheck_pass={_s(d.get('label_spotcheck_pass'))}`、跨单元二进制一致 `{_s(d.get('binary_consistent_across_units'))}`、finalize 时源码树干净 `{_s(d.get('src_worktree_clean_at_finalize'))}`）。",
        "",
        "### 7.1 G10 10 / 50 库 `sum` / `intersect` / `difference` 对 meryl 中位数比",
        "",
    ]
    rows = []
    for key in sorted(d.get("units", {})):
        u = d["units"][key]
        rw = u.get("wall_rk_s") or {}
        mw = u.get("wall_meryl_s") or {}
        rr = u.get("maxrss_rk_kib") or {}
        mr = u.get("maxrss_meryl_kib") or {}
        c = u.get("correctness") or {}
        rows.append([
            key,
            u.get("n_rk"),
            f"{_s(rw.get('median'))} / {_s(mw.get('median'))}",
            u.get("wall_ratio_rk_over_meryl"),
            u.get("wall_le_0_7x_meryl"),
            f"{round((rr.get('median') or 0) / (1024 * 1024), 3)} / {round((mr.get('median') or 0) / (1024 * 1024), 3)}",
            u.get("rss_ratio_rk_over_meryl"),
            u.get("rss_le_0_5x_meryl"),
            f"{_s(c.get('exact_100pct_match'))} (distinct={_s(c.get('rk_distinct'))}, mismatch={_s(c.get('mismatches'))})",
            u.get("pass"),
        ])
    lines += _table(
        ["单元 (库数:算子)", "n/臂", "wall 中位 RK / meryl (s)", "wall 比", "wall ≤0.7×", "RSS 中位 RK / meryl (GiB)", "RSS 比", "RSS ≤0.5×", "全量逐键精确一致", "pass"],
        rows,
    )
    comp = d.get("composite_vs_stepwise", {}) or {}
    lbl = d.get("label_spotcheck", {}) or {}
    lines += ["### 7.2 免中间文件复合 AST vs 分步物化与标签位集抽验", ""]
    lines += _table(
        ["检查项", "指标 1", "指标 2", "结果"],
        [
            [
                "复合 AST (`algebra`) vs 4 步分步 `merge`/`filter`",
                f"wall 中位：复合 {_s(comp.get('wall_composite_median_s'))}s / 分步 {_s(comp.get('wall_stepwise_median_s'))}s（加速 {_s(comp.get('speedup_step_over_composite'))}×）",
                f"键值 100% 相同：{_s(comp.get('key_count_output_100pct_identical'))}（distinct={_s(comp.get('composite_distinct'))}）",
                _s(comp.get("pass")),
            ],
            [
                "50 库 `popcount(40, sum(...))` 标签位集抽验",
                f"匹配核心键数：{_s(lbl.get('total_matching_core_keys_popcount_ge_40'))}；抽样逐位核验 `{_s(lbl.get('sampled_keys_checked_against_query'))}` 键",
                f"与逐库 `rustkmer query` 标签不一致数：{_s(lbl.get('mismatches'))}",
                _s(lbl.get("pass")),
            ],
        ],
    )
    return lines


def _fmt_fastk_ver(raw) -> str:
    s = _s(raw)
    if s.startswith("Usage:"):
        return "FastK（CLI 无 `--version` 参数，探测输出 Usage 首行；版本以采集环境 pin 记录为准）"
    return f"FastK `{s}`"


def render_p22_a4_section(base: Path) -> list[str]:
    paths = [
        (p := base / f"p22_a4_modes_{arch}.json")
        for arch in ("x86_64", "aarch64")
    ]
    existing = [(arch, p) for arch, p in zip(("x86_64", "aarch64"), paths) if p.exists()]
    lines = ["## 8. Phase 22 A4 跨架构与双内存模式并列报告（x86_64 / aarch64 分表）", ""]
    lines += [
        "本节由 `scripts/bench/render_report.py` 从 `scripts/bench/baselines/p22_a4_modes_<arch>.json` 机械生成；"
        "基准脚本为 `scripts/bench/p22_a4_modes_bench.py`（两端各自在原生 CPU 上执行，同一随机种子确定性生成输入 FASTQ、统一 ABBA 顺序和计数正确性准入门 `count_pass`）。",
        "",
        "工具与模式适用场景并列说明（`estimate` 估算模式按规划推迟至 1.2 补入）：",
        "",
    ]
    lines += _table(
        ["工具 / 模式", "适用场景与参数口径"],
        [
            ["RK 内存充足（默认 `countengine`）", "内存预算充足（≥ 物理可用 RAM 一半以上）时的最快精确计数；输出 RKDB v3，支持后续 query/代数/互导"],
            ["RK `--memory <B>`（严格预算外存桶模式）", "内存受限主机或严格 cgroup 限制环境；给定硬预算（最小 4 MiB），递归叶分治保持峰值 RSS 受控；自动路由外存预算执行器并强制排序"],
            ["Jellyfish 2.3.x", "经典 k-mer 计数基线；需显式 `-s` 槽数网格寻优，`-s` 为哈希槽数预分配而非内存上限；`-m` 指定 k"],
            ["KMC 3.2.4", "大基因组快速磁盘/内存计数；参数 `-ci1 -cs1000000` 保留 singleton 且避免 30,732 截断，磁盘外存参数 `-sm`"],
            ["meryl 1.4.2", "Merqury 生态与计数/集合代数；`memory=<GB>` 控制预算，`count` 为 canonical（内部代表元字母序为 ACTG，脚本已归一到标准 ASCII canonical 比对）"],
            ["FastK 1.2", "FastK 生态与 Smudgeplot 上游 k-mer 表/覆盖对提取；`-k` 指定 k 长"],
        ],
    )
    if len(existing) < 2:
        present = [arch for arch, _ in existing]
        missing = [arch for arch in ("x86_64", "aarch64") if arch not in present]
        lines += [f"*当前已归档架构：{present if present else '无'}；待补齐原生测量归档：{missing}（绝不使用 QEMU 模拟计时填充原生架构数据）。*", ""]

    shas = {arch: json.loads(p.read_text()).get("input", {}).get("sha256") for arch, p in existing}
    if len(shas) == 2:
        same = shas["x86_64"] == shas["aarch64"] and shas["x86_64"]
        lines += [
            f"- 跨架构输入 SHA-256：x86_64 `{_s(shas['x86_64'])[:16]}…`，aarch64 `{_s(shas['aarch64'])[:16]}…`；两端输入字节完全一致：`{_s(bool(same))}`。",
            "",
        ]

    for idx, (arch, p) in enumerate(existing, start=1):
        d = json.loads(p.read_text())
        host = d.get("host", {})
        params = d.get("params", {})
        tools = d.get("tools", {})
        best_jf = d.get("best_jf_arm")
        lines += [
            f"### 8.{idx} `{arch}` 分表（原生 `{_s(host.get('machine'))}`，threads=`{_s(params.get('threads'))}`）",
            "",
            f"- 输入：`{_s(d.get('input', {}).get('n_reads'))}` 条 `{_s(d.get('input', {}).get('read_len'))}` bp reads（基因组长度 `{_s(d.get('input', {}).get('genome_bp'))}` bp，seed=`{_s(d.get('input', {}).get('seed'))}`），`k={_s(params.get('k'))}`，canonical=`{_s(params.get('canonical'))}`，ABBA `blocks={_s(params.get('blocks'))}`（每臂 `n={_s(params.get('n_reps_per_arm'))}`）。",
            f"- 工具版本：RK `{_s(tools.get('rustkmer'))}`；JF `{_s(tools.get('jellyfish'))}`；KMC `{_s(tools.get('kmc'))}`；meryl `{_s(tools.get('meryl'))}`；{_fmt_fastk_ver(tools.get('fastk'))}。",
            f"- **`count_pass_all`（全臂 distinct 与总观测数相等 + ≥4,000 抽样键精确核对）：`{_s(d.get('count_pass_all'))}`**；最优 JF 臂：`{_s(best_jf)}`。",
            "",
        ]
        arms = d.get("arms", {})
        rk_base = (arms.get("rk_in_memory") or {}).get("wall_median_s")
        rk_base_rss = (arms.get("rk_in_memory") or {}).get("maxrss_median_gib")

        def order_key(name: str) -> tuple[int, str]:
            if name == "rk_in_memory":
                return (0, name)
            if name.startswith("rk_memory_"):
                return (1, name)
            return (2, name)

        rows = []
        for name in sorted(arms, key=order_key):
            s = arms[name]
            if name == "rk_in_memory":
                kind_label = "RK 内存充足"
            elif name.startswith("rk_memory_"):
                b = next((x for x in (params.get("memory_budgets_rk") or []) if re.sub(r"[^A-Za-z0-9]", "", x) == name[len("rk_memory_"):]), name[len("rk_memory_"):])
                kind_label = f"RK `--memory {b}` 严格预算"
            else:
                kind_label = "对标工具"
            wr = (s.get("wall_median_s") / rk_base) if (s.get("wall_median_s") is not None and rk_base) else None
            rr = (s.get("maxrss_median_gib") / rk_base_rss) if (s.get("maxrss_median_gib") is not None and rk_base_rss) else None
            rows.append([
                name,
                kind_label,
                s.get("n"),
                s.get("wall_median_s"),
                f"{_s(s.get('wall_min_s'))}–{_s(s.get('wall_max_s'))}",
                s.get("maxrss_median_gib"),
                round(wr, 3) if wr is not None else "n/a",
                round(rr, 3) if rr is not None else "n/a",
                s.get("count_pass"),
            ])
        lines += _table(
            ["臂", "模式类别", "n", "wall 中位 (s)", "wall min–max (s)", "maxrss 中位 (GiB)", "wall 比 vs RK 内存充足", "RSS 比 vs RK 内存充足", "count_pass"],
            rows,
        )
    return lines


def render_p22_l1_section(path: Path) -> list[str]:
    if not path.exists():
        return []
    d = json.loads(path.read_text())
    hgs = d.get("hard_gate_summary") or {}
    hard_keys = [k for k in hgs if "stretch" not in k]
    hard_pass = sum(1 for k in hard_keys if hgs[k] is True)
    sections = d.get("sections") or {}
    lines = [
        "## 9. Phase 22 `1.0.0` L1 全量终验（同机同口径重跑 P20 退出门禁）",
        "",
        f"*本节由 `scripts/bench/render_report.py` 从 `{path.name}` 机械生成。22d 收官阶段在干净 `1.0.0` release 二进制与安静独占机器上，使用未修改的 `scripts/bench/p20_exit_gates.py` 完整重跑全部 10 个 section（G2–G9 与 cgroup/u64 全部硬门禁），测量平台：`{_s(d.get('arch_measured'))}`。*",
        "",
        f"- 归档：`{path.name}`；测量时 git commit：`{_s(d.get('git_commit'))}`；记录时间：`{_s(d.get('date'))}`。",
        f"- `rk_binary_sha256`：`{_s(d.get('rk_binary_sha256'))}`；`jellyfish`：`{_s(d.get('jellyfish_version'))}`。",
        f"- **10/10 section 全部通过**：`{_s(d.get('all_10_sections_pass'))}`；**13 项硬门禁通过**：**{hard_pass}/{len(hard_keys)}**（`stretch` 加分项单列、不计入硬门禁）。",
        "",
        "### 9.1 L1 硬门禁标志汇总（与 §5.2 G2–G9 及补充项一一对应）",
        "",
    ]
    h_rows = [[k, hgs[k], "stretch 加分项（非硬线）" if "stretch" in k else "硬门禁"] for k in sorted(hgs.keys())]
    lines += _table(["hard_gate_summary 键", "实测值", "性质"], h_rows)
    lines += ["", "### 9.2 全部 10 个 section 终验结果", ""]
    s_rows = []
    for name in sorted(sections):
        sec = sections[name] or {}
        gates = sec.get("gates") or {}
        g_pass = sum(1 for v in gates.values() if v is True)
        pass_val = sec.get("all_pass") if "all_pass" in sec else sec.get("hard_gate_pass")
        s_rows.append([name, pass_val, f"{g_pass}/{len(gates)}" if gates else "见 overall_summary", sec.get("elapsed_s")])
    lines += _table(["section", "all_pass / hard_gate_pass", "gates 通过数", "elapsed_s (s)"], s_rows)
    lines += [""]
    return lines


def render_text(baselines_dir: Path | None = None) -> str:
    base = Path(baselines_dir) if baselines_dir is not None else DEFAULT_BASELINES
    mt_paths = sorted((base / "multi_tool").glob("*.json")) if (base / "multi_tool").exists() else []
    lines = [
        "# rustkmer 基准与门禁报告（机械生成）",
        "",
        "*本文件由 `python3 scripts/bench/render_report.py` 从已提交的基准 JSON 确定性机械渲染，渲染时不读取时钟、不含任何写死的测量数值。CI 通过 `python3 scripts/bench/render_report.py && git diff --exit-code docs/benchmark-report.md` 强制文档与 JSON 同步（清偿历史手改文档技术债）。*",
        "",
    ]
    lines += render_multi_tool_section(mt_paths)
    lines += render_p19_section(base / "benchmark_p19_n5.json", base / "p19_s1_s2_spike.json")
    lines += render_l2_section(base)
    lines += render_correctness_section(base)
    lines += render_baseline_summary(base / "benchmark_p15_n5.json", "4. Phase 15 干净基线（benchmark_p15_n5.json）")
    lines += render_baseline_summary(base / "benchmark_soa_table_n6.json", "5. SoA 紧凑表基线（benchmark_soa_table_n6.json）")
    lines += render_p20_exit_section(base / "benchmark_p20_exit.json")
    lines += render_p21_section(base / "p21_algebra_g10.json")
    lines += render_p22_a4_section(base)
    lines += render_p22_l1_section(base / "p22_l1_final_gates.json")

    mech = base / "phase12_merge_mechanical_report.md"
    if mech.exists():
        lines += [
            "---",
            "",
            "## 附录：Phase-12 合并验证机械报告（原文保留）",
            "",
            "*以下为 `scripts/bench/baselines/phase12_merge_mechanical_report.md` 的逐字节内嵌（该文件为 Phase-12 机械渲染器输出的归档副本，用于 CI 无需 `.planning/` 目录即可完整保留历史 merge 裁决证据）。*",
            "",
            mech.read_text().rstrip("\n"),
            "",
        ]
    return "\n".join(lines).rstrip("\n") + "\n"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--baselines-dir", default=str(DEFAULT_BASELINES))
    ap.add_argument("--out", default=str(DEFAULT_OUT))
    ap.add_argument("--check", action="store_true", help="Do not write; exit 1 if file differs from generated text")
    args = ap.parse_args()

    text = render_text(Path(args.baselines_dir))
    out = Path(args.out)
    if args.check:
        existing = out.read_text() if out.exists() else ""
        if existing != text:
            print(f"STALE: {out} is not synchronized with benchmark JSONs. Run `python3 scripts/bench/render_report.py`.")
            return 1
        print(f"OK: {out} matches generated benchmark report byte-for-byte")
        return 0
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(text.encode("utf-8"))
    print(f"report written to {out} ({len(text)} chars)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
