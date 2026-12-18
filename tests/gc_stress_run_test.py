"""Unit tests for the pure parts of benchmarks/gc_stress/run.py (#797)."""
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SPEC = importlib.util.spec_from_file_location("gc_stress_run", ROOT / "benchmarks/gc_stress/run.py")
run = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(run)


class LimitTest(unittest.TestCase):
    def test_sizes(self):
        self.assertIsNone(run.limit_bytes("none"))
        self.assertEqual(run.limit_bytes("512M"), 512 << 20)
        self.assertEqual(run.limit_bytes("1G"), 1 << 30)
        self.assertEqual(run.limit_bytes("4096"), 4096)

    def test_invalid_size_exits(self):
        for bad in ("512MB", "-1M", "", "1.5G"):
            with self.assertRaises(SystemExit):
                run.limit_bytes(bad)

    def test_config_name(self):
        self.assertEqual(run.config_name("churn", "none"), "churn")
        self.assertEqual(run.config_name("churn", "512M"), "churn@512M")


class MedianTest(unittest.TestCase):
    def test_failed_runs_are_kept_but_not_averaged(self):
        rs = [{"wall_ms": 10}, {"wall_ms": 30}, {"error": "timeout"}, {"wall_ms": 20}]
        self.assertEqual(run.med(rs, "wall_ms"), 20)
        self.assertEqual(len(run.ok_runs(rs)), 3)
        self.assertIsNone(run.med([{"error": "x"}], "wall_ms"))

    def test_table_reports_failed_runs(self):
        table = run.table({"liveheap-2M@512M": {
            "tinox": [{"error": "killed"}], "boehm": [{"wall_ms": 5}]}})
        self.assertIn("| liveheap-2M@512M | failed runs | 1 | 0 | n/a |", table)


class SummaryTest(unittest.TestCase):
    def test_worst_ignores_failed_runs(self):
        rs = [{"pause_max_us": 5}, {"pause_max_us": 9}, {"error": "killed", "pause_max_us": 99}]
        self.assertEqual(run.worst(rs, "pause_max_us"), 9)
        self.assertEqual(run.summary({"c": {"tinox": rs}}, run.worst)["c"]["tinox"]["pause_max_us"], 9)


class GrowthTest(unittest.TestCase):
    def check(self, now, explained=None, worst=None):
        base = {"medians": {"churn": {"tinox": {"rss_mib": 100, "wall_ms": None}}},
                "worst": {"churn": {"tinox": {"rss_mib": worst}}},
                "explained": explained or {}}
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
            json.dump(base, f)
        try:
            return run.growth_flags({"churn": {"tinox": {"rss_mib": now, "wall_ms": 7}}},
                                    f.name, 0.25)
        finally:
            Path(f.name).unlink()

    def test_within_threshold(self):
        self.assertEqual(self.check(125), [])

    def test_unexplained_growth_is_flagged(self):
        flags = self.check(126)
        self.assertEqual(len(flags), 1)
        self.assertIn("churn/tinox/rss_mib: 100 -> 126", flags[0])

    def test_explained_growth_is_not_flagged(self):
        self.assertEqual(self.check(200, {"churn/tinox/rss_mib": "bigger nodes"}), [])

    def test_noise_seen_in_the_baseline_runs_is_not_flagged(self):
        self.assertEqual(self.check(180, worst=190), [])
        self.assertEqual(len(self.check(200, worst=190)), 1)

    def test_missing_baseline_value_is_ignored(self):
        self.assertEqual(self.check(50), [])


if __name__ == "__main__":
    unittest.main()
