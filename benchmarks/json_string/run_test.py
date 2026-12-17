"""Tests for the independent oracle of the JSON/string benchmark (#820)."""
import json
import tempfile
import unittest
from pathlib import Path

import run

CATALOG = {"orders": [
    {"id": 7, "customer": "Zoë", "note": "日本 😀", "total": 12.5, "paid": True,
     "lines": [{"sku": "A-1", "qty": 2, "price": 1.25}]},
    {"id": 8, "customer": "", "note": "", "total": 0.0, "paid": False, "lines": []},
]}


class OracleTest(unittest.TestCase):
    def test_sums_count_utf8_bytes_not_code_points(self):
        # 7 + len("Zoë")=4 + len("日本 😀")=11 + paid 1 + qty 2 + len("A-1")=3, then 8 for the empty order
        self.assertEqual(run.catalog_sum(CATALOG), 36)
        self.assertEqual(run.expected("deserialize", CATALOG), "36")

    def test_walk_distinguishes_bool_from_int(self):
        self.assertEqual(run.walk({"a": True, "b": 1, "c": None, "d": 1.5, "e": []}), 1 + 1 + 3 + 1 + 2 + 1 + 1 + 1 + 1 + 1 + 1)

    def test_report_and_utf8_statistics(self):
        self.assertEqual(run.report(CATALOG), "7;Zoë;日本 😀;1\n8;;;0\n")
        text = "Zoë日本 😀A-1"
        self.assertEqual(run.expected("utf8", CATALOG),
                         f"{len(text.encode())} {len(text)} {sum(map(ord, text))} {len(text)}")

    def test_serialize_check_rejects_raw_control_characters_and_lost_precision(self):
        good = json.dumps(CATALOG, ensure_ascii=False).encode()
        self.assertIsNone(run.check("serialize", CATALOG, good))
        raw = good.replace("Zoë".encode(), "Zo\x01".encode())
        self.assertIn("not valid JSON", run.check("serialize", {"orders": []}, raw))
        rounded = json.loads(good)
        rounded["orders"][0]["total"] = 12.4
        self.assertIn("differs", run.check("serialize", CATALOG, json.dumps(rounded).encode()))
        self.assertIn("not UTF-8", run.check("serialize", CATALOG, b"\xff"))

    def test_numbers_compare_by_value_but_bools_by_identity(self):
        self.assertTrue(run.same_json({"x": 0}, {"x": 0.0}))
        self.assertFalse(run.same_json({"x": 1}, {"x": True}))
        self.assertFalse(run.same_json({"x": 48059.14}, {"x": 48059.1}))

    def test_inputs_cover_empty_and_every_script(self):
        with tempfile.TemporaryDirectory() as d:
            paths = run.write_inputs(Path(d))
            self.assertEqual(json.loads(paths["empty"].read_text(encoding="utf-8")), {"orders": []})
            small = json.loads(paths["small"].read_text(encoding="utf-8"))
            for sample in run.TEXT:
                self.assertIn(sample, small["orders"][0]["note"])
            large = json.loads(paths["large"].read_text(encoding="utf-8"))
            self.assertEqual(len(large["orders"]), run.SIZES["large"])
            self.assertTrue(any(o["customer"] == "" for o in large["orders"]))
            # Deterministic: a second generation is byte-identical.
            again = run.write_inputs(Path(d))
            self.assertEqual(paths["large"].read_bytes(), again["large"].read_bytes())

    def test_trim_annotate_keeps_totals_and_top_rows(self):
        text = "--\nIr\n--\n100 (100.0%)  PROGRAM TOTALS\n\n--\nIr  file:function\n--\n60  a\n40  b\n"
        self.assertEqual(run.trim_annotate(text, 1), "100 (100.0%)  PROGRAM TOTALS\nIr  file:function\n60  a\n")


if __name__ == "__main__":
    unittest.main()
