import gzip
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from report import compare, percentile, read, render, summarize


class Metrics(unittest.TestCase):
    def test_tail_support_and_nearest_rank(self):
        self.assertIsNone(percentile(range(9999), .999))
        self.assertEqual(percentile(range(1, 10001), .999), 9.99)
        self.assertIsNone(percentile(range(999), .99))
        self.assertEqual(percentile(range(1, 1001), .99), .99)

    def test_timeout_and_expiration_are_distinct_and_both_fail_the_budget(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            row = dict(file="raw.gz", seconds=1, rate=1004, elapsed_us=2_000_000)
            with gzip.open(root / row["file"], "wt") as stream:
                stream.write("1500,0\n" * 1000)
                stream.write("250000,-1\n250100,-2\n4000,404\n2000,-4\n")
            metrics = summarize(root, row)
            self.assertEqual(metrics["ok_per_s"], 500)
            self.assertEqual(metrics["p99_ms"], 1.5)
            self.assertEqual(metrics["timeouts"], 1)
            self.assertEqual(metrics["expired"], 1)
            self.assertEqual(metrics["errors"], 4)
            self.assertFalse(metrics["passes"])
            with self.assertRaisesRegex(ValueError, "accounting"):
                summarize(root, {**row, "rate": 1005})

    def test_contract_and_run_matrix_are_required(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            meta = root / "environment.json"
            meta.write_text(json.dumps({"contracts": {"tinox": "passed"}}))
            with self.assertRaisesRegex(ValueError, "contracts"):
                read(root)
            meta.write_text(json.dumps({"contracts": {"tinox": "passed", "go": "passed"}}))
            (root / "runs.jsonl").write_text("")
            with self.assertRaisesRegex(ValueError, "matrix"):
                read(root)
            # A run that declares its stacks (#823) needs every declared contract, Rust included.
            meta.write_text(json.dumps({"stacks": ["tinox", "go", "rust"],
                                        "contracts": {"tinox": "passed", "go": "passed"}}))
            with self.assertRaisesRegex(ValueError, "contracts"):
                read(root)

    def test_committed_measurement_matrix_and_metrics(self):
        root = Path(__file__).resolve().parent
        for directory, outcomes in [("results", 6), ("pilot", 6), ("peak", 2), ("three-stack", 9)]:
            with self.subTest(directory=directory):
                rows = read(root / directory)
                self.assertEqual(len(list(compare(rows))), outcomes)
                self.assertEqual(render(rows), (root / directory / "metrics.csv").read_text())
        with self.assertRaisesRegex(ValueError, "matrix"):
            read(root / "interrupted")
