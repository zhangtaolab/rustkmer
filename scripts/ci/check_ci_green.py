#!/usr/bin/env python3
"""Verify all required CI checks on a commit concluded with `success` (release preflight).

Online mode queries GitHub REST `commits/<sha>/check-runs?per_page=100` using `GITHUB_TOKEN`
(or `GH_TOKEN`) with Bearer auth. Offline/test mode accepts `--runs-json <file>` containing
either a GitHub `{"check_runs": [...]}` payload or a bare list of run dicts.
"""
from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.request
from pathlib import Path

# Names verified against `ci.yml` and `benchmark.yml` on dev.
REQUIRED_CHECK_NAMES = [
    "rustfmt",
    "clippy (root) (ubuntu-latest)",
    "clippy (root) (windows-latest)",
    "test (root) (ubuntu-latest)",
    "test (root) (windows-latest)",
    "test (root) (macos-latest)",
    "audit contract ratchet",
    "pyo3 clippy + wheel (ubuntu-latest)",
    "pyo3 pytest (ubuntu-latest)",
    "pyo3 Rust LLVM coverage >=80%",
    "pyo3 mutation-RED (3 mutants killed)",
    "profile 02-F2 truth gate",
    "pyrustkmer alias wheel (4 scenarios, RECORD disjoint)",
    "gate (linux)",
]


def check_runs(runs: list[dict], required: list[str] | None = None) -> list[str]:
    names = required or REQUIRED_CHECK_NAMES
    errors: list[str] = []
    by_name: dict[str, list[dict]] = {}
    for r in runs:
        by_name.setdefault(str(r.get("name")), []).append(r)
    for name in names:
        candidates = by_name.get(name, [])
        if not candidates:
            errors.append(f"required check {name!r} has no check-run on this commit")
            continue
        # If multiple attempts exist, use the latest run by started_at/id (last in list after sorting by id).
        latest = sorted(candidates, key=lambda r: int(r.get("id") or 0))[-1]
        status = latest.get("status")
        conclusion = latest.get("conclusion")
        if status != "completed" or conclusion != "success":
            errors.append(f"required check {name!r} status={status} conclusion={conclusion} (need completed/success)")
    return errors


def fetch_check_runs(repo: str, sha: str, token: str) -> list[dict]:
    runs: list[dict] = []
    page = 1
    while True:
        url = f"https://api.github.com/repos/{repo}/commits/{sha}/check-runs?per_page=100&page={page}"
        req = urllib.request.Request(
            url,
            headers={
                "Authorization": f"Bearer {token}",
                "Accept": "application/vnd.github+json",
                "User-Agent": "rustkmer-release-preflight",
            },
        )
        with urllib.request.urlopen(req, timeout=30) as resp:
            payload = json.loads(resp.read().decode("utf-8"))
        batch = payload.get("check_runs", [])
        runs.extend(batch)
        if len(batch) < 100:
            break
        page += 1
    return runs


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--commit", help="commit SHA")
    ap.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", "zhangtaolab/rustkmer"))
    ap.add_argument("--runs-json", type=Path, default=None, help="offline check-runs JSON file")
    ap.add_argument("--skip-live", action="store_true", help="allow running with --runs-json only")
    args = ap.parse_args(argv)

    if args.runs_json is not None:
        payload = json.loads(args.runs_json.read_text(encoding="utf-8"))
        runs = payload.get("check_runs", payload) if isinstance(payload, dict) else payload
    else:
        token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN")
        if not token or not args.commit:
            print("ci-green ERROR: GITHUB_TOKEN and --commit required (or pass --runs-json)", file=sys.stderr)
            return 2
        runs = fetch_check_runs(args.repo, args.commit, token)

    errors = check_runs(runs)
    print(json.dumps({"ok": not errors, "errors": errors}, indent=2))
    return 0 if not errors else 1


if __name__ == "__main__":
    sys.exit(main())
