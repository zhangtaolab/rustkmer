#!/usr/bin/env python3
"""Zenodo post-release DOI verification and supplementary deposit script (Phase 22, A3).

Design contract (plan Phase 22 — Zenodo archiving & DOI post-verification):
- **Never a pre-release gate**: run only AFTER the GitHub Release exists (`needs: [github-release]`
  with `continue-on-error: true` in `release.yml`).
- Waits (polls Zenodo REST API) for the Zenodo-GitHub integration to mint the release DOI
  and concept DOI, then asserts BOTH resolve over `https://doi.org/<doi>` with HTTP 200.
- Builds a local snapshot bundle (`methodology-and-benchmarks.md`, `species-consistency-report.md`
  when present, `CITATION.cff`, and `snapshot_manifest.json` carrying file SHA-256s and release metadata).
- Checks that the methodology and species-consistency documents are archived on the Zenodo record;
  when `ZENODO_TOKEN` is set and documents are missing, uploads them onto the existing published
  version draft (edit -> files -> publish, which **preserves the release DOI** and concept DOI)
  and verifies they appear on the record.
- `supplement` subcommand is also exposed as a standalone retry tool triggered by the workflow's
  failure-handling step or by a maintainer manually (`python3 scripts/ci/zenodo_post_release.py supplement ...`).

Pure Python stdlib (Python >= 3.11). All network I/O is funneled through `request_json` and
`http_status` so tests can mock them with zero network access.
"""
from __future__ import annotations

import argparse
import datetime as _dt
import hashlib
import json
import mimetypes
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_ZENODO = "https://zenodo.org"
USER_AGENT = "rustkmer-zenodo-post-release/1.0"


class ZenodoApiError(RuntimeError):
    """Raised on an HTTP or JSON error from Zenodo."""


def request_json(method: str, url: str, token: str | None = None, body: dict | None = None, raw_bytes: bytes | None = None, content_type: str | None = None, timeout: int = 30):
    headers = {"Accept": "application/json", "User-Agent": USER_AGENT}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    data = None
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    elif raw_bytes is not None:
        data = raw_bytes
        headers["Content-Type"] = content_type or "application/octet-stream"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            payload = resp.read()
            if not payload:
                return {}
            return json.loads(payload.decode("utf-8"))
    except urllib.error.HTTPError as exc:
        detail = exc.read()[:400].decode("utf-8", errors="replace")
        raise ZenodoApiError(f"{method} {url} -> HTTP {exc.code}: {detail}") from exc
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as exc:
        raise ZenodoApiError(f"{method} {url} failed: {exc}") from exc


def http_status(url: str, timeout: int = 25) -> int:
    """Return HTTP status code of a GET request (follows redirects; returns 0 on connection failure)."""
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT}, method="GET")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return int(getattr(resp, "status", 200) or 200)
    except urllib.error.HTTPError as exc:
        return int(exc.code)
    except (urllib.error.URLError, TimeoutError):
        return 0


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def build_snapshot(repo: str, tag: str, version: str, commit: str, out_dir: Path, repo_root: Path = REPO_ROOT) -> dict:
    out_dir.mkdir(parents=True, exist_ok=True)
    candidates = [
        repo_root / "docs" / "methodology-and-benchmarks.md",
        repo_root / "docs" / "species-consistency-report.md",
        repo_root / "docs" / "benchmark-report.md",
        repo_root / "CITATION.cff",
    ]
    copied = []
    for src in candidates:
        if src.is_file():
            dst = out_dir / src.name
            if src.resolve() != dst.resolve():
                dst.write_bytes(src.read_bytes())
            copied.append(dst)

    manifest = {
        "repository": repo,
        "release_tag": tag,
        "version": version,
        "commit_sha": commit or None,
        "generated_at_utc": _dt.datetime.now(_dt.timezone.utc).isoformat(),
        "files": {p.name: sha256_file(p) for p in copied},
    }
    mpath = out_dir / "snapshot_manifest.json"
    mpath.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    copied.append(mpath)
    return {"dir": str(out_dir), "manifest": manifest, "files": [str(p) for p in copied]}


def _record_matches(record: dict, repo: str, tag: str, version: str) -> bool:
    md = record.get("metadata") or {}
    related = md.get("related_identifiers") or []
    tag_suffix = f"/releases/tag/{tag}"
    for rel in related:
        ident = str(rel.get("identifier") or "")
        if tag_suffix in ident and repo in ident:
            return True
    # Fallback: metadata version or title matches requested release version and repository slug.
    title = str(md.get("title") or "")
    md_ver = str(md.get("version") or "").lstrip("v")
    if (md_ver == version.lstrip("v") or tag in title or f"v{version.lstrip('v')}" in title) and repo.split("/")[-1] in title.lower():
        return True
    return False


def find_release_record(repo: str, tag: str, version: str, zenodo_base: str, token: str | None = None) -> dict | None:
    q = urllib.parse.quote(f"{repo} {tag}")
    url = f"{zenodo_base.rstrip('/')}/api/records?q={q}&size=25"
    data = request_json("GET", url, token=token)
    hits = ((data.get("hits") or {}).get("hits")) or []
    for rec in hits:
        if _record_matches(rec, repo, tag, version):
            return rec
    return None


def extract_dois(record: dict) -> tuple[str | None, str | None]:
    md = record.get("metadata") or {}
    release_doi = md.get("doi") or record.get("doi")
    concept_doi = md.get("conceptdoi") or record.get("conceptdoi")
    return (str(release_doi) if release_doi else None, str(concept_doi) if concept_doi else None)


def record_file_names(record: dict) -> set[str]:
    names = set()
    for f in record.get("files") or []:
        key = f.get("key") or f.get("filename")
        if key:
            names.add(str(key).split("/")[-1])
    return names


def _multipart_body(file_path: Path) -> tuple[bytes, str]:
    boundary = f"----rustkmer{uuid.uuid4().hex}"
    ctype = mimetypes.guess_type(file_path.name)[0] or "application/octet-stream"
    content = file_path.read_bytes()
    parts = [
        f"--{boundary}\r\n".encode(),
        f'Content-Disposition: form-data; name="file"; filename="{file_path.name}"\r\n'.encode(),
        f"Content-Type: {ctype}\r\n\r\n".encode(),
        content,
        f"\r\n--{boundary}--\r\n".encode(),
    ]
    return b"".join(parts), f"multipart/form-data; boundary={boundary}"


def _upload_files_to_draft(draft: dict, files: list[Path], token: str, zenodo_base: str, report: dict) -> None:
    """Upload files to an editable draft (tries InvenioRDM files API, falls back to legacy deposit files endpoint)."""
    links = draft.get("links") or {}
    files_url = links.get("files")
    if files_url:
        # InvenioRDM REST files flow: POST <files_url> [{"key": name}] -> PUT content -> POST commit
        init_resp = request_json("POST", files_url, token=token, body=[{"key": p.name} for p in files])
        entries = init_resp.get("entries") or []
        by_key = {str(e.get("key")): e for e in entries}
        for p in files:
            entry = by_key.get(p.name)
            if not entry:
                # Legacy-shaped links may expect form upload directly to links.self
                raise ZenodoApiError(f"init files response missing entry for {p.name}: {list(by_key)}")
            elinks = entry.get("links") or {}
            content_url = elinks.get("content")
            commit_url = elinks.get("commit")
            if content_url:
                body_bytes = p.read_bytes()
                req = urllib.request.Request(
                    content_url,
                    data=body_bytes,
                    headers={"Authorization": f"Bearer {token}", "Content-Type": "application/octet-stream", "User-Agent": USER_AGENT},
                    method="PUT",
                )
                with urllib.request.urlopen(req, timeout=120) as resp:
                    if resp.status >= 300:
                        raise ZenodoApiError(f"PUT file {p.name} returned HTTP {resp.status}")
            if commit_url:
                request_json("POST", commit_url, token=token)
            report["uploaded_files"].append(p.name)
        return

    # Fallback: legacy /api/deposit/depositions endpoints
    dep_id = draft.get("id")
    upload_url = f"{zenodo_base.rstrip('/')}/api/deposit/depositions/{dep_id}/files"
    existing = draft.get("files") or []
    existing_by_name = {(f.get("filename") or f.get("key")): f for f in existing}
    for p in files:
        if p.name in existing_by_name and existing_by_name[p.name].get("id"):
            fid = existing_by_name[p.name]["id"]
            try:
                request_json("DELETE", f"{upload_url}/{fid}", token=token)
            except ZenodoApiError as exc:
                report["warnings"].append(f"could not delete existing file {p.name} before replace: {exc}")
        raw, ctype = _multipart_body(p)
        request_json("POST", upload_url, token=token, raw_bytes=raw, content_type=ctype, timeout=120)
        report["uploaded_files"].append(p.name)


def run_supplement(
    repo: str,
    tag: str,
    version: str,
    zenodo_base: str,
    snapshot_files: list[Path],
    token: str | None,
) -> dict:
    report = {
        "mode": "supplement",
        "ok": False,
        "token_present": bool(token),
        "uploaded_files": [],
        "warnings": [],
        "errors": [],
        "release_doi": None,
        "concept_doi": None,
    }
    if not token:
        msg = "ZENODO_TOKEN is not set; supplementary snapshot upload cannot be performed. A maintainer with Zenodo OAuth must run `zenodo_post_release.py supplement` with ZENODO_TOKEN set."
        report["warnings"].append(msg)
        report["errors"].append("token_missing")
        print(f"::warning::{msg}", flush=True)
        return report

    try:
        record = find_release_record(repo, tag, version, zenodo_base, token=token)
        if not record:
            report["errors"].append(f"zenodo record not found for {repo} {tag}")
            return report
        rec_id = record.get("id")
        rdoi, cdoi = extract_dois(record)
        report["release_doi"] = rdoi
        report["concept_doi"] = cdoi

        # Try modern InvenioRDM draft flow first; fall back to legacy edit/publish actions.
        draft = None
        try:
            draft = request_json("POST", f"{zenodo_base.rstrip('/')}/api/records/{rec_id}/draft", token=token, body={})
        except ZenodoApiError as exc:
            report["warnings"].append(f"modern /draft endpoint unavailable ({exc}); trying legacy actions/edit")
            draft = request_json("POST", f"{zenodo_base.rstrip('/')}/api/deposit/depositions/{rec_id}/actions/edit", token=token)

        _upload_files_to_draft(draft, snapshot_files, token, zenodo_base, report)

        dlinks = draft.get("links") or {}
        pub_url = dlinks.get("publish") or f"{zenodo_base.rstrip('/')}/api/deposit/depositions/{rec_id}/actions/publish"
        try:
            request_json("POST", pub_url, token=token, body={} if "publish" in dlinks else None)
        except ZenodoApiError as exc:
            # If nothing changed on publish or legacy action already published, record warning and verify via API.
            report["warnings"].append(f"publish action returned warning/error (verifying record files next): {exc}")

        refreshed = request_json("GET", f"{zenodo_base.rstrip('/')}/api/records/{rec_id}", token=token)
        names = record_file_names(refreshed)
        missing = [p.name for p in snapshot_files if p.name.endswith((".md", ".json")) and p.name not in names]
        report["record_files_after"] = sorted(names)
        report["missing_after_supplement"] = missing
        report["ok"] = not missing
    except (ZenodoApiError, urllib.error.URLError, TimeoutError) as exc:
        report["errors"].append(str(exc))
    return report


def run_verify(args: argparse.Namespace) -> dict:
    token = args.token or os.environ.get("ZENODO_TOKEN")
    repo_root = Path(args.repo_root).resolve() if args.repo_root else REPO_ROOT
    snapshot = build_snapshot(args.repo, args.tag, args.version, args.commit or "", Path(args.snapshot_dir), repo_root=repo_root)
    snap_files = [Path(p) for p in snapshot["files"]]

    report: dict = {
        "mode": "verify",
        "ok": False,
        "repository": args.repo,
        "tag": args.tag,
        "version": args.version,
        "zenodo_base": args.zenodo_base,
        "token_present": bool(token),
        "snapshot_dir": snapshot["dir"],
        "snapshot_files": [p.name for p in snap_files],
        "release_doi": None,
        "concept_doi": None,
        "release_doi_http_status": None,
        "concept_doi_http_status": None,
        "docs_archive_status": "pending",
        "supplement": None,
        "warnings": [],
        "errors": [],
    }

    # 1) Repository preconditions required by plan: LICENSE and CITATION.cff exist.
    for required in ("LICENSE", "CITATION.cff"):
        if not (repo_root / required).is_file():
            report["errors"].append(f"missing required repository file {required}")
            if args.report_json:
                Path(args.report_json).write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
            return report

    deadline = time.time() + args.timeout_minutes * 60
    record = None
    attempt = 0
    while True:
        attempt += 1
        try:
            record = find_release_record(args.repo, args.tag, args.version, args.zenodo_base, token=token)
        except ZenodoApiError as exc:
            report["warnings"].append(f"poll #{attempt} Zenodo API transient error: {exc}")
            record = None
        if record:
            break
        if time.time() >= deadline:
            break
        time.sleep(max(1, args.poll_interval_s))

    if not record:
        report["errors"].append(f"timed out after {args.timeout_minutes} minutes waiting for Zenodo record of {args.repo} {args.tag}")
        print(f"::warning::{report['errors'][-1]}", flush=True)
        if args.report_json:
            Path(args.report_json).write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        return report

    rdoi, cdoi = extract_dois(record)
    report["release_doi"] = rdoi
    report["concept_doi"] = cdoi
    if not rdoi or not cdoi:
        report["errors"].append(f"record {record.get('id')} missing release DOI ({rdoi}) or concept DOI ({cdoi})")
    else:
        report["release_doi_http_status"] = http_status(f"https://doi.org/{rdoi}")
        report["concept_doi_http_status"] = http_status(f"https://doi.org/{cdoi}")
        if report["release_doi_http_status"] != 200:
            report["errors"].append(f"release DOI {rdoi} resolved with HTTP {report['release_doi_http_status']} (expected 200)")
        if report["concept_doi_http_status"] != 200:
            report["errors"].append(f"concept DOI {cdoi} resolved with HTTP {report['concept_doi_http_status']} (expected 200)")

    # 2) Snapshot archive check (methodology & species report if present, CITATION.cff).
    names = record_file_names(record)
    required_names = {p.name for p in snap_files if p.suffix in (".md", ".cff")}
    if required_names and required_names.issubset(names):
        report["docs_archive_status"] = "verified_present"
    else:
        report["warnings"].append(f"record files currently {sorted(names)}; expected snapshot docs {sorted(required_names)} not all present")
        if token and not args.no_auto_supplement:
            sup = run_supplement(args.repo, args.tag, args.version, args.zenodo_base, snap_files, token)
            report["supplement"] = sup
            report["docs_archive_status"] = "uploaded_and_verified" if sup["ok"] else "supplement_failed"
            if not sup["ok"]:
                report["warnings"].append("supplementary upload did not verify all snapshot files on the record")
        else:
            report["docs_archive_status"] = "pending_token_required"
            msg = "Zenodo record does not yet list the methodology/consistency documents and ZENODO_TOKEN is absent (or --no-auto-supplement set). Release DOI verification continues; run the `supplement` subcommand with ZENODO_TOKEN to attach snapshots."
            report["warnings"].append(msg)
            print(f"::warning::{msg}", flush=True)

    dois_ok = report["release_doi_http_status"] == 200 and report["concept_doi_http_status"] == 200
    docs_ok = report["docs_archive_status"] in ("verified_present", "uploaded_and_verified")
    report["ok"] = dois_ok and (docs_ok if args.strict_docs else True)

    if args.report_json:
        Path(args.report_json).write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return report


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    sub = ap.add_subparsers(dest="cmd", required=True)

    common = argparse.ArgumentParser(add_help=False)
    common.add_argument("--repo", required=True, help="GitHub owner/repo, e.g. zhangtaolab/rustkmer")
    common.add_argument("--tag", default=None, help="Release tag (default v<version>)")
    common.add_argument("--version", required=True, help="Release version without leading v, e.g. 1.0.0")
    common.add_argument("--zenodo-base", default=os.environ.get("ZENODO_BASE_URL", DEFAULT_ZENODO))
    common.add_argument("--token", default=None, help="Zenodo API token (defaults to ZENODO_TOKEN env)")
    common.add_argument("--report-json", default=None)

    p_v = sub.add_parser("verify", parents=[common], help="Poll for minted DOIs, verify HTTP 200, archive doc snapshot")
    p_v.add_argument("--commit", default=None)
    p_v.add_argument("--repo-root", default=None)
    p_v.add_argument("--snapshot-dir", default="zenodo_snapshot")
    p_v.add_argument("--timeout-minutes", type=float, default=30.0)
    p_v.add_argument("--poll-interval-s", type=float, default=60.0)
    p_v.add_argument("--strict-docs", action="store_true", help="Return non-zero if doc snapshots are not archived on Zenodo (workflow uses continue-on-error)")
    p_v.add_argument("--no-auto-supplement", action="store_true")

    p_s = sub.add_parser("supplement", parents=[common], help="Upload methodology/consistency snapshot files to an existing Zenodo record")
    p_s.add_argument("--files", nargs="*", default=None, help="Explicit files to upload (default snapshot from docs/)")
    p_s.add_argument("--repo-root", default=None)

    args = ap.parse_args(argv)
    if not args.tag:
        args.tag = f"v{args.version.lstrip('v')}"

    if args.cmd == "verify":
        rep = run_verify(args)
    else:
        repo_root = Path(args.repo_root).resolve() if args.repo_root else REPO_ROOT
        if args.files:
            files = [Path(f) for f in args.files]
        else:
            snap_dir = Path("zenodo_supplement_snapshot")
            snap = build_snapshot(args.repo, args.tag, args.version, "", snap_dir, repo_root=repo_root)
            files = [Path(p) for p in snap["files"]]
        token = args.token or os.environ.get("ZENODO_TOKEN")
        rep = run_supplement(args.repo, args.tag, args.version, args.zenodo_base, files, token)
        if args.report_json:
            Path(args.report_json).write_text(json.dumps(rep, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    print(json.dumps({k: v for k, v in rep.items() if k in ("mode", "ok", "release_doi", "concept_doi", "release_doi_http_status", "concept_doi_http_status", "docs_archive_status", "errors", "warnings")}, indent=2, ensure_ascii=False), flush=True)
    return 0 if rep.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
