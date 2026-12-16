"""The GC benchmark must preserve prior samples and propagate failures."""
import gzip
import json
import tempfile
import unittest
from pathlib import Path

import compare


class RunLogTest(unittest.TestCase):
    def test_failed_attempt_is_recorded_and_propagates(self):
        for suffix in (".json", ".json.gz"):
            with self.subTest(suffix=suffix), tempfile.TemporaryDirectory() as tmp:
                path = Path(tmp) / ("result" + suffix)
                previous = [{"collector": "boehm", "trial": 0}]
                results = dict(status="incomplete", runs=previous)
                identity = dict(stage="measure", workload="service", collector="tinox", trial=0)
                with self.assertRaisesRegex(ValueError, "incorrect report"):
                    with compare.attempt(path, results, **identity):
                        raise ValueError("incorrect report")
                data = path.read_bytes()
                log = json.loads(gzip.decompress(data) if suffix.endswith(".gz") else data)
                self.assertEqual(log["runs"], previous)
                self.assertEqual(log["status"], "failed")
                self.assertEqual(log["failure"], dict(**identity, exception="ValueError", detail="incorrect report"))
