"""Controlled tests for fuzz/run.py (#817): fake targets whose "fuzzer" is a shell script that behaves like
libFuzzer in one specific way, so every status the runner can report is exercised without clang."""
import json
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import run  # noqa: E402

# Replay mode (file arguments): print one "Executed" line per input, like libFuzzer.
REPLAY = r'''
files=()
for a in "$@"; do case "$a" in -*) ;; *) [ -f "$a" ] && files+=("$a");; esac; done
fuzzing=0
for a in "$@"; do case "$a" in -max_total_time=*) fuzzing=1;; esac; done
art=""
for a in "$@"; do case "$a" in -artifact_prefix=*) art="${a#-artifact_prefix=}";; esac; done
if [ $fuzzing = 0 ]; then
  for f in "${files[@]}"; do echo "Running: $f" >&2; echo "Executed $f in 0 ms" >&2; done
  exit 0
fi
'''


class Fake:
    def __init__(self, root):
        self.root = Path(root)

    def target(self, name, fuzz_body, *, seeds=1, build="ok", replay=REPLAY):
        d = self.root / name
        (d / "seeds").mkdir(parents=True)
        for i in range(seeds):
            (d / "seeds" / f"s{i}").write_bytes(b"seed%d" % i)
        script = "#!/usr/bin/env bash\n" + replay + fuzz_body + "\n"
        if build == "ok":
            body = f"cat > {name}_fuzzer <<'FUZZ'\n{script}FUZZ\nchmod +x {name}_fuzzer\n"
        elif build == "fail":
            body = "echo boom >&2; exit 3\n"
        else:  # succeeds but produces nothing
            body = "exit 0\n"
        (d / "build.sh").write_text(f"set -e\ncd \"$(dirname \"$0\")\"\n{body}")
        return d

    def manifest(self, *names, optional=()):
        m = self.root / "targets.json"
        m.write_text(json.dumps({"targets": [{"name": n, "mandatory": n not in optional} for n in names]}))
        return m


CLEAN = 'printf "#1000\tpulse  cov: 1\n" >&2; echo "Done 1234 runs in 1 second(s)" >&2; exit 0'
ZERO = 'echo "Done 0 runs in 1 second(s)" >&2; exit 0'
CRASH = 'echo x > "${art}crash-abc"; echo "==1==ERROR: AddressSanitizer" >&2; exit 1'
TIMEOUT = 'echo x > "${art}timeout-abc"; exit 1'
UNEXPLAINED = 'echo "segfault in the driver" >&2; exit 1'
HANG = 'sleep 30'
# First process hits the rss limit, the restarted one runs clean.
OOM_THEN_CLEAN = ('if [ ! -f "${art}oom-1" ]; then echo x > "${art}oom-1"; '
                  'printf "#50\\tpulse\\n" >&2; echo "==1== ERROR: libFuzzer: out-of-memory" >&2; exit 71; fi; '
                  + CLEAN)


class RunnerTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.fake = Fake(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def campaign(self, *names, seconds=2, **kw):
        return run.campaign(self.tmp.name, self.fake.manifest(*names, **kw), seconds, parallel=2)

    def status(self, report, name):
        return next(r for r in report["targets"] if r["target"] == name)["status"]

    def test_clean_target_passes_and_counts_runs(self):
        self.fake.target("a", CLEAN, seeds=3)
        r = self.campaign("a")
        self.assertTrue(r["ok"])
        t = r["targets"][0]
        self.assertEqual(t["status"], "clean")
        self.assertGreaterEqual(t["runs"], 1234)
        self.assertEqual(t["seeds"], 3)
        self.assertEqual(len(t["seed_version"]), 64)

    def test_zero_executions_is_not_clean(self):
        self.fake.target("a", ZERO)
        r = self.campaign("a")
        self.assertFalse(r["ok"])
        self.assertEqual(self.status(r, "a"), "not-executed")
        self.assertEqual(r["failed_mandatory"], ["a"])

    def test_unexplained_termination_is_not_clean(self):
        self.fake.target("a", UNEXPLAINED)
        r = self.campaign("a")
        self.assertEqual(self.status(r, "a"), "unexplained")
        self.assertFalse(r["ok"])

    def test_findings_are_classified(self):
        self.fake.target("c", CRASH)
        self.fake.target("t", TIMEOUT)
        r = self.campaign("c", "t")
        self.assertEqual(self.status(r, "c"), "crash")
        self.assertEqual(self.status(r, "t"), "timeout")
        names = [a["name"] for a in r["targets"][0]["artifacts"]]
        self.assertEqual(names, ["crash-abc"])
        self.assertFalse(r["ok"])

    def test_resource_limit_restarts_and_passes(self):
        self.fake.target("a", OOM_THEN_CLEAN)
        r = self.campaign("a")
        t = r["targets"][0]
        self.assertEqual(t["status"], "resource-limit")
        self.assertGreaterEqual(len(t["processes"]), 2)
        self.assertEqual(t["processes"][0]["runs"], 50)  # counted from the progress line, no Done line
        self.assertTrue(r["ok"])

    def test_build_failures_are_infrastructure_failures(self):
        self.fake.target("a", CLEAN, build="fail")
        self.fake.target("b", CLEAN, build="empty")
        r = self.campaign("a", "b")
        self.assertEqual(self.status(r, "a"), "build-failed")
        self.assertEqual(self.status(r, "b"), "build-failed")
        self.assertEqual(sorted(r["failed_mandatory"]), ["a", "b"])

    def test_missing_target_directory_fails(self):
        r = self.campaign("absent")
        self.assertEqual(self.status(r, "absent"), "build-failed")
        self.assertFalse(r["ok"])

    def test_regression_case_that_crashes_fails_before_fuzzing(self):
        replay = REPLAY.replace('for f in "${files[@]}"; do',
                                'for f in "${files[@]}"; do case "$f" in *regressions*) exit 1;; esac;')
        d = self.fake.target("a", CLEAN, replay=replay)
        (d / "regressions").mkdir()
        (d / "regressions" / "r1").write_bytes(b"bad")
        r = self.campaign("a")
        self.assertEqual(self.status(r, "a"), "regression-failed")
        self.assertEqual(r["targets"][0]["regressions"], 1)
        self.assertEqual(r["targets"][0]["runs"], 0)

    def test_replay_that_skips_an_input_fails(self):
        replay = REPLAY.replace('for f in "${files[@]}"; do', 'for f in "${files[@]:1}"; do')
        self.fake.target("a", CLEAN, seeds=2, replay=replay)
        self.assertEqual(self.status(self.campaign("a"), "a"), "regression-failed")

    def test_hanging_process_is_killed_and_reported(self):
        self.fake.target("a", HANG)
        old = run.GRACE_SECONDS
        run.GRACE_SECONDS = 1
        try:
            r = self.campaign("a", seconds=1)
        finally:
            run.GRACE_SECONDS = old
        self.assertEqual(self.status(r, "a"), "did-not-terminate")

    def test_optional_target_failure_does_not_fail_campaign(self):
        self.fake.target("a", CLEAN)
        self.fake.target("b", ZERO)
        r = self.campaign("a", "b", optional=("b",))
        self.assertEqual(self.status(r, "b"), "not-executed")
        self.assertTrue(r["ok"])

    def test_replay_only_mode_does_not_fuzz(self):
        self.fake.target("a", UNEXPLAINED)
        r = run.campaign(self.tmp.name, self.fake.manifest("a"), 2, replay_only=True)
        self.assertEqual(self.status(r, "a"), "clean")
        self.assertEqual(r["mode"], "replay")

    def test_seed_version_changes_with_content(self):
        d = self.fake.target("a", CLEAN)
        before = run.digest(run.files(d / "seeds"))
        (d / "seeds" / "s0").write_bytes(b"changed")
        self.assertNotEqual(before, run.digest(run.files(d / "seeds")))

    def test_owned_target_list_matches_directories(self):
        here = Path(run.HERE)
        listed = {t["name"] for t in json.loads((here / "targets.json").read_text())["targets"]}
        present = {p.name for p in here.iterdir() if (p / "build.sh").is_file()}
        self.assertEqual(listed, present)


if __name__ == "__main__":
    unittest.main()
