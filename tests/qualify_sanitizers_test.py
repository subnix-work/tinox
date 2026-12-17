"""Controlled tests for scripts/qualify_sanitizers.py (#816). Fake lanes run a small Python program
instead of cargo, printing libtest-style output and optionally writing a sanitizer report into
$TINOX_QUALIFICATION_REPORTS, so no sanitizer toolchain is needed."""
import importlib.util
import json
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("qualify_sanitizers", ROOT / "scripts/qualify_sanitizers.py")
qualify = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(qualify)

ASAN_REPORT = "==1==ERROR: AddressSanitizer: heap-buffer-overflow on address 0x1\nSUMMARY: AddressSanitizer: heap-buffer-overflow runtime.c:10 in f\n"


def program(*, suites=("alpha", "beta"), report=None, skip=False, fail=False, skip_text="SKIP: needs a missing tool"):
    lines = []
    for s in suites:
        lines.append(f"print('     Running tests/{s}.rs (target/release/deps/{s}-0123abcd)')")
        lines.append("print('test one ... ok')")
        if skip:
            lines.append(f"print({skip_text!r})")
        if fail:
            lines.append("print('test two ... FAILED')")
    if report:
        lines.append("import os, pathlib")
        lines.append(f"pathlib.Path(os.environ['TINOX_QUALIFICATION_REPORTS'], 'asan.123').write_text({report!r})")
    lines.append(f"raise SystemExit({101 if fail else 0})")
    return [sys.executable, "-c", "\n".join(lines)]


class Qualification(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def lanes(self, known=()):
        path = self.root / "lanes.json"
        path.write_text(json.dumps({
            "lanes": {"fake": {"cflags": "-fsanitize=address -DTINOX_NO_GC", "collector": "none",
                               "options": {"ASAN_OPTIONS": "log_path={reports}/asan"}, "report_prefix": "asan",
                               "allowed_skips": [{"suite": "beta", "pattern": "^HTTP/3", "reason": "needs ngtcp2"}],
                               "suites": {"alpha": "ABI", "beta": "task"}}},
            "unsupported": [{"combination": "x", "reason": "y"}],
            "known_findings": list(known)}))
        return path

    def run_lane(self, cmd, known=()):
        summary, run_dir = qualify.qualify("fake", lanes_file=self.lanes(known), out=self.root / "out", command=cmd)
        self.assertTrue((run_dir / "qualification.json").is_file())
        return summary

    def test_clean_lane_records_attribution(self):
        s = self.run_lane(program())
        self.assertEqual(s["result"], "passed", s["errors"])
        self.assertEqual([x["executed"] for x in s["suites"]], [1, 1])
        self.assertEqual(s["flags"]["TINOX_CFLAGS"], "-fsanitize=address -DTINOX_NO_GC")
        self.assertIn("/reports/asan", s["flags"]["ASAN_OPTIONS"])
        self.assertEqual(s["collector"], "none")
        self.assertIn("sha", s["commit"])
        self.assertIn("clang", s["tools"])
        self.assertEqual(s["unsupported"], [{"combination": "x", "reason": "y"}])

    def test_missing_mandatory_suite_fails(self):
        s = self.run_lane(program(suites=("alpha",)))
        self.assertEqual(s["result"], "failed")
        self.assertIn("mandatory suite beta executed no test", s["errors"])

    def test_unexplained_report_fails_even_when_tests_pass(self):
        s = self.run_lane(program(report=ASAN_REPORT))
        self.assertEqual(s["result"], "failed")
        self.assertEqual(s["findings"][0]["kind"], "AddressSanitizer: heap-buffer-overflow")
        self.assertIsNone(s["findings"][0]["explained_by"])
        self.assertTrue(any("unexplained sanitizer report" in e for e in s["errors"]))

    def test_known_finding_is_explained(self):
        s = self.run_lane(program(report=ASAN_REPORT),
                          known=[{"pattern": "runtime.c:10 in f", "issue": "#1", "reason": "tracked"}])
        self.assertEqual(s["result"], "passed", s["errors"])
        self.assertEqual(s["findings"][0]["explained_by"], "#1")

    def test_skip_is_missing_mandatory_coverage(self):
        s = self.run_lane(program(skip=True))
        self.assertEqual(s["result"], "failed")
        self.assertTrue(s["skipped"])

    def test_allowed_skip_is_recorded_with_its_exception(self):
        s = self.run_lane([sys.executable, "-c", "\n".join([
            "print('     Running tests/alpha.rs (x)')", "print('test one ... ok')",
            "print('     Running tests/beta.rs (x)')", "print('test one ... ok')",
            "print('SKIP HTTP/3 unavailable')"])])
        self.assertEqual(s["result"], "passed", s["errors"])
        self.assertEqual(s["skipped"][0]["exception"], "needs ngtcp2")

    def test_skip_in_another_suite_is_not_allowed(self):
        s = self.run_lane(program(skip=True, skip_text="SKIP HTTP/3 unavailable"))
        self.assertEqual(s["result"], "failed")  # alpha's identical skip has no exception

    def test_failing_test_fails_the_lane(self):
        s = self.run_lane(program(fail=True))
        self.assertEqual(s["result"], "failed")
        self.assertTrue(s["failed"])

    def test_report_text_is_not_in_the_summary(self):
        s = self.run_lane(program(report=ASAN_REPORT))
        self.assertNotIn("0x1", json.dumps(s))

    def test_real_lanes_are_well_formed(self):
        spec = json.loads((ROOT / "scripts/sanitizer_lanes.json").read_text())
        tests = {p.stem for p in (ROOT / "crates/tinox/tests").glob("*.rs")}
        self.assertEqual(set(spec["lanes"]), {"asan", "tsan", "checked"})
        for name, lane in spec["lanes"].items():
            self.assertTrue(set(lane["suites"]) <= tests, name)
            covered = set(lane["suites"].values())
            for area in ("ABI", "task", "service", "shutdown"):
                self.assertIn(area, covered, f"{name} lacks {area}")
        self.assertIn("collection", set(spec["lanes"]["checked"]["suites"].values()))
        self.assertTrue(all(u["reason"] for u in spec["unsupported"]))
        for lane in spec["lanes"].values():
            for rule in lane.get("allowed_skips", []):
                self.assertIn(rule["suite"], lane["suites"])
                self.assertTrue(rule["reason"])


if __name__ == "__main__":
    unittest.main()
