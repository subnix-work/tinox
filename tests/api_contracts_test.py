"""Synthetic fixtures for scripts/api_contracts.py (#805); no compiler needed."""
import importlib.util
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("api_contracts", ROOT / "scripts/api_contracts.py")
ac = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ac)

DEFAULTS = {"mutation": "none", "ownership": "n/a", "thread_safety": "not synchronized", "blocking": "no",
            "cancellation": "not a cancellation point"}
GUIDE = "\n".join(f"### Migration: {f}\n" for f in sorted(ac.MIGRATED))


def inventory(*members):
    return {"class": [{"symbol": "a.B", "source": "x", "defaults": DEFAULTS, "members": list(members)}]}


def member(name="get", signature="package fn get() -> Int64", contract=("infallible",), **extra):
    return {"name": name, "signature": signature, "contract": list(contract), **extra}


class Inventory(unittest.TestCase):
    def check(self, inv, exported, guide=GUIDE):
        return ac.check_inventory(inv, {"a.B": exported}, guide)

    def test_matching_inventory_passes(self):
        self.assertEqual(self.check(inventory(member()), {"get": "package fn get() -> Int64"}), [])

    def test_changed_signature_is_reported(self):
        problems = self.check(inventory(member()), {"get": "package fn get() -> Int32"})
        self.assertIn("signature changed", problems[0])

    def test_new_export_must_be_classified(self):
        problems = self.check(inventory(member()), {"get": "package fn get() -> Int64", "put": "package fn put() -> Nothing"})
        self.assertEqual(problems, ["a.B.put: exported but not classified (package fn put() -> Nothing)"])

    def test_removed_export_is_reported(self):
        problems = self.check(inventory(member(), member(name="old")), {"get": "package fn get() -> Int64"})
        self.assertEqual(problems, ["a.B.old: classified but no longer exported"])

    def test_unknown_family_and_missing_fields(self):
        inv = inventory(member(contract=("maybe",)))
        inv["class"][0]["defaults"] = {}
        problems = self.check(inv, {"get": "package fn get() -> Int64"})
        self.assertTrue(any("unknown contract family 'maybe'" in p for p in problems))
        self.assertTrue(any("missing thread_safety" in p for p in problems))

    def test_unknown_behavior_needs_a_follow_up(self):
        exported = {"get": "package fn get() -> Int64"}
        self.assertIn("needs a follow_up", self.check(inventory(member(contract=("unknown",))), exported)[0])
        self.assertIn("needs a follow_up", self.check(inventory(member(blocking="unknown")), exported)[0])
        self.assertEqual(self.check(inventory(member(blocking="unknown", follow_up="#1")), exported), [])

    def test_family_without_migration_example_is_reported(self):
        problems = self.check(inventory(member(contract=("sentinel",))), {"get": "package fn get() -> Int64"}, guide="")
        self.assertEqual(problems, ["docs/api-contracts.md: no '### Migration: sentinel' example"])

    def test_migration_examples_are_extracted_with_expectations(self):
        guide = "### Migration: absence\n\ntext\n\n```tinox\nclass Main {}\n// expect: a\n// expect: b\n```\n\n## Next\n```tinox\nignored\n```\n"
        self.assertEqual(ac.migration_examples(guide), [("absence", "class Main {}\n// expect: a\n// expect: b\n", ["a", "b"])])

    def test_repository_inventory_is_well_formed(self):
        inv = tomllib.loads((ROOT / "docs/api-contracts.toml").read_text())
        exported = {c["symbol"]: {m["name"]: m["signature"] for m in c["members"]} for c in inv["class"]}
        self.assertEqual(ac.check_inventory(inv, exported, (ROOT / "docs/api-contracts.md").read_text()), [])
        families = {m["name"]: m["contract"] for c in inv["class"] for m in c["members"] if c["symbol"].endswith(".Fs")}
        self.assertEqual(families["readFile"], ["sentinel"])
        self.assertEqual(families["tryReadFile"], ["recoverable"])


if __name__ == "__main__":
    unittest.main()
