#!/usr/bin/env python3
"""Unit tests for scripts/audit_gate/run_gate.py (stdlib unittest, fast)."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

GATE_DIR = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(GATE_DIR))

import run_gate  # noqa: E402


def make_audit_report(reproduced_defect_ids: set[str], control_ok: bool = True) -> dict:
    manifest = run_gate.load_manifest(GATE_DIR)
    checks = []
    for cid in manifest["audit"]["defect_ids"]:
        checks.append({"id": cid, "kind": "defect", "reproduced": cid in reproduced_defect_ids})
    for cid in manifest["audit"]["control_ids"]:
        checks.append({"id": cid, "kind": "control", "reproduced": control_ok})
    defects_confirmed = sum(1 for c in checks if c["kind"] == "defect" and c["reproduced"])
    controls_passed = sum(1 for c in checks if c["kind"] == "control" and c["reproduced"])
    return {
        "summary": {
            "total_checks": len(checks),
            "reproduced_true": defects_confirmed + controls_passed,
            "reproduced_false_ids": [c["id"] for c in checks if not c["reproduced"]],
            "defect_checks_total": len(manifest["audit"]["defect_ids"]),
            "defects_confirmed": defects_confirmed,
            "control_checks_total": len(manifest["audit"]["control_ids"]),
            "controls_passed": controls_passed,
        },
        "checks": checks,
    }


def make_addendum_report(mode: str, fixed_ids: set[str]) -> tuple[dict, int]:
    manifest = run_gate.load_manifest(GATE_DIR)
    checks = []
    for pid in manifest["addendum"]["positive_control_ids"]:
        checks.append({"id": pid, "pass": True})
    for cid in manifest["addendum"]["defect_ids"]:
        ok = (cid in fixed_ids) if mode == "expected" else (cid not in fixed_ids)
        checks.append({"id": cid, "pass": ok})
    passed = sum(1 for c in checks if c["pass"])
    failed = len(checks) - passed
    report = {
        "mode": mode,
        "passed": passed,
        "failed": failed,
        "total_checks": len(checks),
        "checks": checks,
        "artifacts": {"pyo3_probe_rc": 0},
    }
    return report, (0 if failed == 0 else 1)


class TestIntegrityAndPatch(unittest.TestCase):
    def setUp(self):
        self.manifest = run_gate.load_manifest(GATE_DIR)

    def test_upstream_sha256_verify_passes(self):
        run_gate.verify_upstream_integrity(GATE_DIR, self.manifest)

    def test_sha_mismatch_detected(self):
        with tempfile.TemporaryDirectory() as td:
            fake_gate = Path(td)
            shutil_copy = GATE_DIR / "manifest.json"
            (fake_gate / "manifest.json").write_bytes(shutil_copy.read_bytes())
            for rel in self.manifest["sha256"]:
                dst = fake_gate / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                dst.write_bytes((GATE_DIR / rel).read_bytes())
            tampered = fake_gate / "upstream" / "reproduce_audit.py"
            tampered.write_bytes(tampered.read_bytes() + b"\n# tampered\n")
            with self.assertRaises(run_gate.GateSetupError):
                run_gate.verify_upstream_integrity(fake_gate, self.manifest)

    def test_patch_applies_cleanly_once_and_preserves_upstream(self):
        before_sha = run_gate.sha256_file(GATE_DIR / "upstream" / "reproduce_addendum_bugs.py")
        with tempfile.TemporaryDirectory() as td:
            patched = run_gate.apply_c11_patch(GATE_DIR, Path(td))
            txt = patched.read_text(encoding="utf-8")
            self.assertIn('if all(ch in "ACGT" for ch in h):', txt)
            # hex strings still decode via int(h, 16)
            self.assertIn("v = int(h, 16)", txt)
            # applying again must fail (not idempotent double-insert)
            r = subprocess.run(
                ["git", "apply", str((GATE_DIR / "c11_dna_decode.patch").resolve())],
                cwd=str(patched.parent),
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(r.returncode, 0)
        after_sha = run_gate.sha256_file(GATE_DIR / "upstream" / "reproduce_addendum_bugs.py")
        self.assertEqual(before_sha, after_sha)


class TestGateWrapper(unittest.TestCase):
    def test_passthrough_wrapper_no_injection(self):
        with tempfile.TemporaryDirectory() as td:
            fake_bin = Path(td) / "fake_rk"
            fake_bin.write_text('#!/usr/bin/env bash\nprintf "%s\\n" "$@"\n', encoding="utf-8")
            fake_bin.chmod(0o755)
            wrapper = run_gate.write_gate_wrapper(fake_bin, Path(td) / "w", inject_version=None)
            r = subprocess.run([str(wrapper), "count", "-k", "5"], capture_output=True, text=True)
            self.assertEqual(r.stdout.splitlines(), ["count", "-k", "5"])

    def test_v2_wrapper_only_injects_on_count_merge_without_existing_flag(self):
        with tempfile.TemporaryDirectory() as td:
            fake_bin = Path(td) / "fake_rk"
            fake_bin.write_text('#!/usr/bin/env bash\nprintf "%s\\n" "$@"\n', encoding="utf-8")
            fake_bin.chmod(0o755)
            wrapper = run_gate.write_gate_wrapper(fake_bin, Path(td) / "w", inject_version="2")
            for args, expected in [
                (["count", "-k", "5"], ["count", "-k", "5", "--format-version", "2"]),
                (["merge", "-i", "a"], ["merge", "-i", "a", "--format-version", "2"]),
                (["count", "--format-version", "3"], ["count", "--format-version", "3"]),
                (["count", "--format-version=3"], ["count", "--format-version=3"]),
                (["query", "db", "ACGTA"], ["query", "db", "ACGTA"]),
            ]:
                r = subprocess.run([str(wrapper), *args], capture_output=True, text=True, check=True)
                self.assertEqual(r.stdout.splitlines(), expected, f"args={args}")

    def test_default_gate_wrapper_pins_v2_with_gate_bin_v2_names(self):
        parser = run_gate.build_arg_parser()
        ns = parser.parse_args([])
        self.assertEqual(ns.inject_format_version, "2")
        with tempfile.TemporaryDirectory() as td:
            rel_w, dbg_w = run_gate.gate_wrapper_paths(Path(td), "2")
            self.assertEqual(rel_w.name, "gate_bin_v2")
            self.assertEqual(dbg_w.name, "gate_bin_v2_dbg")
            rel_w_none, _ = run_gate.gate_wrapper_paths(Path(td), "none")
            self.assertNotEqual(rel_w_none.name, "gate_bin_v2")

    def test_v2_wrapper_exec_preserves_exit_code_stdout_and_stderr(self):
        with tempfile.TemporaryDirectory() as td:
            fake_bin = Path(td) / "fake_rk"
            fake_bin.write_text(
                '#!/usr/bin/env bash\n'
                'echo "OUT:$1"\n'
                'echo "ERR:$1" >&2\n'
                'exit 7\n',
                encoding="utf-8",
            )
            fake_bin.chmod(0o755)
            wrapper = run_gate.write_gate_wrapper(fake_bin, Path(td) / "gate_bin_v2", inject_version="2")
            for sub in ("count", "merge", "query", "fuzzy-query"):
                r = subprocess.run([str(wrapper), sub, "--format-version", "3"], capture_output=True, text=True)
                self.assertEqual(r.returncode, 7)
                self.assertEqual(r.stdout, f"OUT:{sub}\n")
                self.assertTrue(r.stderr.endswith(f"ERR:{sub}\n"), r.stderr)


class TestEvaluation(unittest.TestCase):
    def setUp(self):
        self.m = run_gate.load_manifest(GATE_DIR)
        self.all_defects = set(self.m["audit"]["defect_ids"])
        self.all_c = set(self.m["addendum"]["defect_ids"])
        self.p15_c = set(self.m["phases"]["P15"]["addendum_expected_required_pass"])
        self.p15_d = set(self.m["phases"]["P15"]["audit_required_false"])

    def test_baseline_exact_green(self):
        a_errs, _ = run_gate.evaluate_audit_report(make_audit_report(self.all_defects), self.m, "baseline")
        e, erc = make_addendum_report("expected", set())
        b, brc = make_addendum_report("buggy", set())
        b_errs, _ = run_gate.evaluate_addendum_report(e, erc, b, brc, self.m, "baseline")
        self.assertEqual(a_errs + b_errs, [])

    def test_baseline_rejects_accidental_fix(self):
        a_errs, _ = run_gate.evaluate_audit_report(make_audit_report(self.all_defects - {"D01_count_without_o"}), self.m, "baseline")
        self.assertTrue(any("D01_count_without_o" in x for x in a_errs))

    def test_p15_ratchet_and_controls(self):
        a_rep = make_audit_report(self.all_defects - self.p15_d)
        ratchet = {"min_audit_fixed": 7, "min_addendum_fixed": 5, "locked_fixed_audit_ids": list(self.p15_d), "locked_fixed_addendum_ids": list(self.p15_c)}
        a_errs, _ = run_gate.evaluate_audit_report(a_rep, self.m, "P15", ratchet)
        e, erc = make_addendum_report("expected", self.p15_c)
        b, brc = make_addendum_report("buggy", self.p15_c)
        b_errs, _ = run_gate.evaluate_addendum_report(e, erc, b, brc, self.m, "P15", ratchet)
        self.assertEqual(a_errs + b_errs, [])

        # Regression: one locked bug comes back
        a_bad = make_audit_report(self.all_defects - self.p15_d | {"D02_format_text_orphan"})
        r_errs, _ = run_gate.evaluate_audit_report(a_bad, self.m, "P15", ratchet)
        self.assertTrue(any("D02_format_text_orphan" in x for x in r_errs))

        # Regression: positive control broken
        c_bad = make_audit_report(self.all_defects - self.p15_d, control_ok=False)
        c_errs, _ = run_gate.evaluate_audit_report(c_bad, self.m, "P15", ratchet)
        self.assertTrue(any("positive control failed" in x for x in c_errs))

    def test_all_green_exact_and_exit_codes(self):
        a_errs, _ = run_gate.evaluate_audit_report(make_audit_report(set()), self.m, "P17")
        e, erc = make_addendum_report("expected", self.all_c)
        b, brc = make_addendum_report("buggy", self.all_c)
        b_errs, _ = run_gate.evaluate_addendum_report(e, erc, b, brc, self.m, "P17")
        self.assertEqual(a_errs + b_errs, [])
        self.assertEqual((erc, brc), (0, 1))

        # Exit code mismatch must fail even when JSON says pass
        b_errs2, _ = run_gate.evaluate_addendum_report(e, 1, b, brc, self.m, "P17")
        self.assertTrue(any("exit 1 inconsistent" in x for x in b_errs2))

    def test_pyo3_probe_skip_cannot_fake_green(self):
        # Simulate probe early-return: only 22 checks, pyo3_probe_rc != 0
        e, erc = make_addendum_report("expected", self.all_c)
        e["checks"] = [c for c in e["checks"] if not c["id"].startswith("C7")][:21] + [
            {"id": "PYO3_PROBE_EXECUTED", "pass": False}
        ]
        e["total_checks"] = len(e["checks"])
        e["passed"] = sum(1 for c in e["checks"] if c["pass"])
        e["failed"] = e["total_checks"] - e["passed"]
        e["artifacts"]["pyo3_probe_rc"] = 1
        erc = 1
        b, brc = make_addendum_report("buggy", self.all_c)
        b_errs, _ = run_gate.evaluate_addendum_report(e, erc, b, brc, self.m, "P17")
        self.assertTrue(any("unhealthy check count" in x for x in b_errs))
        self.assertTrue(any("PyO3 probe failed" in x for x in b_errs))

    def test_summary_tamper_detected(self):
        rep = make_audit_report(set())
        rep["summary"]["defects_confirmed"] = 5
        errs, _ = run_gate.evaluate_audit_report(rep, self.m, "P17")
        self.assertTrue(any("disagrees" in x for x in errs))

    def test_wheel_dir_install_without_pip(self):
        import zipfile
        with tempfile.TemporaryDirectory() as td:
            wdir = Path(td) / "wheels"
            wdir.mkdir()
            whl = wdir / "pyrustkmer-0.5.0-cp311-cp311-linux_x86_64.whl"
            with zipfile.ZipFile(whl, "w") as zf:
                zf.writestr("pyrustkmer.py", "VALUE = 42\n")
                zf.writestr("pyrustkmer-0.5.0.dist-info/METADATA", "Metadata-Version: 2.1\nName: pyrustkmer\nVersion: 0.5.0\n")
            repo_root = Path(td)
            venv_py, env = run_gate.build_pyo3_venv(
                repo_root, sys.executable, Path(td) / "work", pyo3_wheel_dir=wdir
            )
            r = subprocess.run(
                [str(venv_py), "-c", "import pyrustkmer; assert pyrustkmer.VALUE == 42"],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(r.returncode, 0, r.stderr)

    def test_resolve_venv_python_preserves_symlink(self):
        with tempfile.TemporaryDirectory() as td:
            venv = Path(td) / "venv"
            (venv / "bin").mkdir(parents=True)
            (venv / "pyvenv.cfg").write_text("home = /usr\n", encoding="utf-8")
            link = venv / "bin" / "python"
            os.symlink(sys.executable, link)
            resolved = run_gate.resolve_venv_python(link)
            self.assertEqual(resolved, link)
            r = subprocess.run([str(resolved), "-c", "import sys; print(sys.prefix)"], capture_output=True, text=True)
            self.assertEqual(r.stdout.strip(), str(venv))

    def test_manifest_id_lists_disjoint_and_sized(self):
        self.assertEqual(len(self.m["audit"]["defect_ids"]), 16)
        self.assertEqual(len(self.m["audit"]["control_ids"]), 3)
        self.assertEqual(len(self.m["addendum"]["defect_ids"]), 20)
        self.assertEqual(len(self.m["addendum"]["positive_control_ids"]), 8)
        self.assertFalse(set(self.m["addendum"]["defect_ids"]) & set(self.m["addendum"]["positive_control_ids"]))


if __name__ == "__main__":
    unittest.main()
