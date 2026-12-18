"""Tests for scripts/concurrency_lane.py (#802) with a fake compiler and fake fixtures."""
import importlib.util
import json
import os
import stat
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("concurrency_lane", ROOT / "scripts" / "concurrency_lane.py")
lane = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lane)

# "Builds" Main.tnx by turning its `// app:` lines into a shell script named app.
FAKE_TINOX = textwrap.dedent("""\
    #!/bin/sh
    set -e
    out=$(grep '^// app:' Main.tnx | sed 's|^// app: ||')
    printf '#!/bin/sh\\n%s\\n' "$out" > app
    chmod +x app
""")


class Lane(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp())
        self.tinox = self.dir / "tinox"
        self.tinox.write_text(FAKE_TINOX)
        self.tinox.chmod(self.tinox.stat().st_mode | stat.S_IEXEC)
        self.e2e = self.dir / "e2e"
        self.fixtures = []

    def fixture(self, name, body, expect="ok"):
        d = self.e2e / name
        d.mkdir(parents=True)
        lines = [f"// expect: {expect}"] + [f"// app: {line}" for line in body.splitlines()]
        (d / "Main.tnx").write_text("\n".join(lines) + "\n")
        self.fixtures.append({"name": name, "category": "test"})

    def run_lane(self, *extra):
        config = self.dir / "lane.json"
        config.write_text(json.dumps({"runs": 3, "run_timeout_s": 2, "build_timeout_s": 30, "fixtures": self.fixtures}))
        out = self.dir / "out"
        code = lane.main(["run", "--tinox", str(self.tinox), "--config", str(config), "--e2e-dir", str(self.e2e),
                          "--out", str(out), "--seed", "1", *extra])
        return code, json.loads((out / "results.json").read_text()), out

    def test_all_pass_records_every_run(self):
        self.fixture("good", "echo ok")
        code, report, _ = self.run_lane()
        self.assertEqual(code, 0)
        self.assertEqual(report["verdict"], "pass")
        self.assertEqual(len(report["runs"]), 3)
        self.assertEqual(report["seed"], 1)
        self.assertIn("rlimit_nofile", report["resources"])
        self.assertTrue(all(r["duration_ms"] >= 0 for r in report["runs"]))

    def test_retry_pass_cannot_turn_the_initial_failure_into_a_pass(self):
        counter = self.dir / "count"
        # Fails on the first invocation only; every later run passes.
        self.fixture("flaky", f'if [ -e {counter} ]; then echo ok; else touch {counter}; echo bad; fi')
        code, report, out = self.run_lane("--retries", "2")
        self.assertEqual(code, 1)
        self.assertEqual(report["verdict"], "fail")
        stats = report["fixtures"]["flaky"]
        self.assertEqual((stats["passed"], stats["failed"], stats["retried_passes"]), (2, 1, 1))
        retry = [r for r in report["runs"] if r["attempt"] == 1]
        self.assertEqual([r["outcome"] for r in retry], ["pass"])
        failed = [r for r in report["runs"] if r["outcome"] == "fail"][0]
        self.assertIn("bad", (out / failed["diagnostics"]).read_text())

    def test_injected_failure_fails_the_lane_and_keeps_diagnostics(self):
        self.fixture("good", "echo ok")
        code, report, out = self.run_lane("--inject-failure", "good")
        self.assertEqual(code, 1)
        self.assertEqual(report["injected_failure"], "good")
        self.assertEqual(len(list((out / "diagnostics").iterdir())), 3)

    def test_timeout_kills_and_reaps_the_process_group(self):
        marker = self.dir / "child"
        # A background grandchild keeps running after the app is killed unless the group is killed.
        self.fixture("hang", f"(sleep 30; touch {marker}) &\nsleep 30")
        code, report, _ = self.run_lane("--runs", "1")
        self.assertEqual(code, 1)
        self.assertEqual(report["runs"][0]["errors"], ["timeout"])
        self.assertLess(report["runs"][0]["duration_ms"], 10000)

    def test_surviving_child_is_a_failure(self):
        self.fixture("leak", "sleep 30 &\necho ok")
        code, report, _ = self.run_lane("--runs", "1", "--timeout", "5")
        self.assertEqual(code, 1)
        self.assertIn("process group survived the run", report["runs"][0]["errors"])

    def test_unknown_selection_is_rejected(self):
        self.fixture("good", "echo ok")
        config = self.dir / "lane.json"
        config.write_text(json.dumps({"runs": 1, "run_timeout_s": 2, "build_timeout_s": 30, "fixtures": self.fixtures}))
        code = lane.main(["run", "--tinox", str(self.tinox), "--config", str(config), "--e2e-dir", str(self.e2e),
                          "--out", str(self.dir / "o"), "--select", "missing"])
        self.assertEqual(code, 2)

    def test_parse_rejects_unsupported_directives(self):
        with self.assertRaises(lane.LaneError):
            lane.parse_expectations("// args: x\n// expect: ok\n")


if __name__ == "__main__":
    unittest.main()
