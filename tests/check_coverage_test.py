"""Contract tests for the CI coverage gate. Do not depend on host tools."""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts/check_coverage.py"
SPEC = importlib.util.spec_from_file_location("check_coverage", SCRIPT)
coverage = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(coverage)


class Gate(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def invoke(self, policy="required", *options, code="print('test run ... ok')"):
        before = set(self.root.glob("*.json"))
        process = subprocess.run(
            [sys.executable, SCRIPT, "--lane", "fixture", "--policy", policy, "--out",
             self.root, *options, "--", sys.executable, "-c", code],
            env={**os.environ, "PATH": str(self.root)}, capture_output=True, text=True,
        )
        path, = set(self.root.glob("*.json")) - before
        return process.returncode, json.loads(path.read_text())

    def test_missing_prerequisite_then_rerun_preserves_both(self):
        rc, first = self.invoke("required", "--require", "sqlite3")
        self.assertNotEqual(rc, 0)
        self.assertIsNone(first["command_status"])
        self.assertIn("sqlite3", first["internally_skipped"][0]["reason"])
        rc, second = self.invoke("optional", "--require", "sqlite3")
        self.assertEqual((rc, second["result"]), (0, "omitted"))
        rc, last = self.invoke()
        self.assertEqual((rc, last["executed"]), (0, {"fixture": 1}))
        self.assertEqual(len(list(self.root.glob("*.json"))), 3)

    def test_successful_process_does_not_hide_omissions(self):
        code = """print('''     Running tests/db.rs (target/db)
test one ... ok
test two ... ignored, long test
---- one stdout ----
SKIP: sqlite3 missing
SKIP another missing tool''')"""
        rc, report = self.invoke(code=code)
        self.assertEqual((rc, report["command_status"]), (1, 0))
        self.assertEqual(report["ignored"][0]["reason"], "long test")
        self.assertEqual([x["test"] for x in report["internally_skipped"]], ["one", "one"])

    def test_optional_does_not_suppress_failures_or_empty_runs(self):
        rc, report = self.invoke("optional", code="print('test real ... FAILED'); exit(17)")
        self.assertEqual((rc, report["failed"][0]["test"]), (17, "real"))
        self.assertNotEqual(self.invoke("optional", code="pass")[0], 0)

    def test_nextest_xml_and_ignored_status_are_distinct(self):
        xml = self.root / "coverage.xml"
        xml.write_text("""<testsuites uuid="abc" tests="3"><testsuite>
            <testcase classname="tinox::h2spec_conformance" name="h2">
              <system-err>SKIP: h2spec (and curl) are required</system-err></testcase>
            <testcase classname="tinox::service_lifecycle" name="startup">
              <system-out>SKIP missing curl</system-out></testcase>
            <testcase classname="tinox::e2e" name="bad"><failure type="exit 101"/></testcase>
            </testsuite></testsuites>""")
        run = coverage.Coverage("workspace")
        run.line(" Nextest run ID old with nextest profile: coverage")
        with self.assertRaises(ValueError):
            run.read_nextest(xml)
        run.line(" Nextest run ID abc with nextest profile: coverage")
        run.line(" SKIP [    ] (───) tinox-lsp::navigation large_workspace_timings")
        run.read_nextest(xml)
        self.assertEqual(sum(run.executed.values()), 3)
        self.assertEqual(run.failed[0]["test"], "bad")
        self.assertTrue(run.ignored[0]["exception"])
        self.assertTrue(run.skipped[0]["exception"])
        self.assertIsNone(run.skipped[1]["exception"])

    def test_dedicated_job_does_not_inherit_workspace_exceptions(self):
        run = coverage.Coverage("required")
        run.suite = "tinox::h2spec_conformance"
        run.line("SKIP: h2spec (and curl) are required")
        run.line("== Dogfood: jgrep-tinox ==")
        run.line("  skipped (../jgrep-tinox not found)")
        self.assertEqual([None, None], [x["exception"] for x in run.skipped])
