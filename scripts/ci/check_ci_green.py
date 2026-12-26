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
import time
import urllib.error
import urllib.request
from pathlib import Path

# Names verified against `ci.yml` and `benchmark.yml` on dev.
# macos-latest jobs on GitHub-hosted runners frequently get queue-cancelled with
# `steps == 0` (zero code executed), so they are NOT in the hard-required names that
# must complete; instead any non-queue-cancelled completed macOS check on this commit
# must still have conclusion == "success" (macOS failures are never ignored).
REQUIRED_CHECK_NAMES = [
    "rustfmt",
    "clippy (root) (ubuntu-latest)",
    "clippy (root) (windows-latest)",
    "test (root) (ubuntu-latest)",
    "test (root) (windows-latest)",
    "audit contract ratchet",
    "pyo3 clippy + wheel (ubuntu-latest)",
    "pyo3 pytest (ubuntu-latest)",
    "pyo3 Rust LLVM coverage >=80%",
    "pyo3 mutation-RED (3 mutants killed)",
    "profile 02-F2 truth gate",
    "pyrustkmer alias wheel (4 scenarios, RECORD disjoint)",
    "gate (linux)",
]

MACOS_CHECK_NAMES = [
    "test (root) (macos-latest)",
    "clippy (root) (macos-latest)",
    "pyo3 pytest (macos-latest)",
    "pyo3 clippy + wheel (macos-latest)",
    "gate (darwin)",
]


def is_queue_cancelled(run: dict) -> bool:
    """True iff run was cancelled before executing any step (steps=0)."""
    if run.get("conclusion") != "cancelled":
        return False
    steps = run.get("steps") or []
    executed = [s for s in steps if s.get("status") == "completed" or (s.get("conclusion") not in (None, "skipped"))]
    return len(executed) == 0


def check_runs(runs: list[dict], required: list[str] | None = None) -> list[str]:
    names = required or REQUIRED_CHECK_NAMES
    errors: list[str] = []
    by_name: dict[str, list[dict]] = {}
    for r in runs:
        if is_queue_cancelled(r):
            continue
        by_name.setdefault(str(r.get("name")), []).append(r)

    for name in names:
        candidates = by_name.get(name, [])
        if not candidates:
            errors.append(f"required check {name!r} has no non-cancelled check-run on this commit")
            continue
        non_completed = [c for c in candidates if c.get("status") != "completed"]
        completed = [c for c in candidates if c.get("status") == "completed"]
        failed = [c for c in completed if c.get("conclusion") != "success"]
        if failed:
            last_bad = sorted(failed, key=lambda r: int(r.get("id") or 0))[-1]
            errors.append(f"required check {name!r} has non-success completed run conclusion={last_bad.get('conclusion')}")
        elif non_completed and not completed:
            errors.append(f"required check {name!r} not completed yet (status={non_completed[-1].get('status')})")
        elif not completed:
            errors.append(f"required check {name!r} has no completed run")

    # macOS jobs that actually ran (or are running after starting steps) must never fail.
    for name in MACOS_CHECK_NAMES:
        candidates = by_name.get(name, [])
        completed = [c for c in candidates if c.get("status") == "completed"]
        for c in completed:
            if c.get("conclusion") != "success":
                errors.append(f"macOS check {name!r} completed with non-success conclusion={c.get('conclusion')}")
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
        payload = None
        for attempt in range(4):
            try:
                with urllib.request.urlopen(req, timeout=30) as resp:
                    payload = json.loads(resp.read().decode("utf-8"))
                break
            except urllib.error.HTTPError:
                # HTTP status errors (401/403/404/5xx from server) are not transient client link errors.
                raise
            except (urllib.error.URLError, TimeoutError, ConnectionError) as exc:
                if attempt == 3:
                    raise
                print(f"[ci-green] transient network error on check-runs page {page} (attempt {attempt + 1}/4): {exc}; retrying...", file=sys.stderr)
                time.sleep(2 * (attempt + 1))
        assert payload is not None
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
