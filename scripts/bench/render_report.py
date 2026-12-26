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
