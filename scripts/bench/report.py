#!/usr/bin/env python3
"""Report serialization for the rustkmer benchmark harness (BENCH-03).

RESEARCH Pattern 2: schema_version 1 JSON (machine-readable, consumed by
scripts/check_performance_regression.py) + Markdown renderer. Every workload
row carries wall_clock_s AND peak_rss_kb SIDE BY SIDE (BENCH-03 reporting
rule), plus optional per-workload notes.

This module is part of the STABLE measurement core (04-01 architecture
decision): later plans import it without editing.
"""

import json
from datetime import datetime, timezone
from pathlib import Path

SCHEMA_VERSION = 1


def build_report(workloads, threads, git_sha, rustc_version, host,
                 build_profile="release"):
    """Assemble the schema_version 1 report dict."""
    return {
        "schema_version": SCHEMA_VERSION,
        "git_sha": git_sha,
        "build_profile": build_profile,
        "rustc_version": rustc_version,
        "host": host,
        "threads": threads,
        "generated_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "workloads": workloads,
    }


def render_markdown(report):
    """Markdown report: wall-clock and Peak RSS (KB) side by side per workload."""
    host = report.get("host", {})
    lines = [
        "# rustkmer benchmark report",
        "",
        f"- **git SHA:** `{report.get('git_sha', '?')}`",
        f"- **build profile:** {report.get('build_profile', '?')}",
        f"- **rustc:** {report.get('rustc_version', '?')}",
        f"- **host:** {host.get('os', '?')}, {host.get('nproc', '?')} cores, "
        f"{host.get('ram_gb', '?')} GB RAM",
        f"- **threads:** {report.get('threads', '?')}",
        f"- **generated (UTC):** {report.get('generated_utc', '?')}",
        f"- **schema_version:** {report.get('schema_version', '?')}",
        "",
        "Wall-clock and peak RSS are measured end-to-end with GNU "
        "`/usr/bin/time -f 'elapsed_s=%e maxrss_kb=%M exit=%x'` on the "
        "freshly rebuilt release binary; cold-cache eviction precedes each "
        "repeat; the gate statistic is the median of N repeats.",
        "",
        "| Workload | Repeats | Wall-clock median (s) | Wall-clock min (s) "
        "| Wall-clock max (s) | Peak RSS (KB) median | Peak RSS (KB) max "
        "| Exit | total_kmers | unique_kmers |",
        "|---|---|---|---|---|---|---|---|---|---|",
    ]
    for w in report.get("workloads", []):
        wall = w.get("wall_clock_s", {})
        rss = w.get("peak_rss_kb", {})
        val = w.get("output_validation") or {}
        lines.append(
            f"| {w.get('name', '?')} | {w.get('repeats', '?')} "
            f"| {wall.get('median', '?')} | {wall.get('min', '?')} "
            f"| {wall.get('max', '?')} | {rss.get('median', '?')} "
            f"| {rss.get('max', '?')} | {w.get('exit_status', '?')} "
            f"| {val.get('total_kmers', '-')} | {val.get('unique_kmers', '-')} |")
    notes_sections = []
    for w in report.get("workloads", []):
        notes = w.get("notes") or []
        if notes:
            notes_sections.append(f"### {w.get('name', '?')}")
            notes_sections.extend(f"- {n}" for n in notes)
            notes_sections.append("")
    if notes_sections:
        lines.extend(["", "## Notes", ""])
        lines.extend(notes_sections)
    return "\n".join(lines) + "\n"


def write_reports(report, out_dir):
    """Write report.json + report.md under out_dir; return both paths."""
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    json_path = out_dir / "report.json"
    md_path = out_dir / "report.md"
    json_path.write_text(json.dumps(report, indent=2) + "\n")
    md_path.write_text(render_markdown(report))
    return json_path, md_path