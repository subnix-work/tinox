"""Drift and compiler-contract failures for the current website."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location('website', ROOT / 'scripts/website.py')
website = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(website)


class WebsiteTests(unittest.TestCase):
    def setUp(self):
        self.manifest = json.loads((ROOT / "docs/website/examples.json").read_text())
        self.page = (ROOT / "docs_en.html").read_text()

    def test_inventory_and_sources(self):
        for before, after in [
            ("</main>", "<pre>new listing</pre></main>"),
            ('data-example="type-error"', 'data-example="hello"'),
            ('data-example="type-error"', 'data-example="unknown"'),
            ('data-label="Runnable', 'data-label="Illustrative'),
            ("Hello, ", "Hi, "),
            ('return "wrong"', 'return 1'),
            ("class UserController", "class DifferentController"),
            ("total = first", "total = last"),
            ("Tinox 2.9.11 uses", "Tinox 1.0.0 uses"),
            ("bounded executor", "unbounded executor"),
        ]:
            with self.subTest(before=before):
                self.assertIn(before, self.page)
                with self.assertRaises(ValueError):
                    website.check_page(ROOT, self.page.replace(before, after), "en", self.manifest)

    def test_staged_site_is_checked_without_running_its_content(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(website, "verify_fixtures") as verify:
            stage = Path(tmp)
            (stage / "docs_en.html").write_text(self.page + "<pre>stale</pre>")
            with self.assertRaisesRegex(ValueError, "staged page"):
                website.check_site(ROOT, None, stage, "en")
            verify.assert_not_called()
            (stage / "docs_en.html").write_text(self.page)
            website.check_site(ROOT, None, stage, "en")
            with self.assertRaises(FileNotFoundError):
                website.check_site(ROOT, None, stage)

    def test_success_or_an_unrelated_diagnostic_cannot_satisfy_the_negative_example(self):
        self.manifest["examples"] = {"type-error": self.manifest["examples"]["type-error"]}
        for reply in [{"success": True, "diagnostics": []},
                      {"success": False, "diagnostics": [{"code": "OTHER", "actual": "String",
                       "expected": "Int32", "range": {"start": {"line": 3}}}]}]:
            with self.subTest(reply=reply), patch.object(
                    website, "invoke", side_effect=["tinox " + self.manifest["compiler"], json.dumps(reply)]):
                with self.assertRaisesRegex(ValueError, "diagnostic"):
                    website.verify_fixtures(ROOT, None, self.manifest)
