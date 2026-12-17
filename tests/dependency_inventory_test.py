"""Synthetic policy fixtures for scripts/dependency_inventory.py (#814). No network: advisory data
comes from saved OSV-format responses written by the tests."""
import datetime
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("dependency_inventory", ROOT / "scripts/dependency_inventory.py")
inv = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(inv)

TODAY = datetime.date(2026, 12, 17)
CRITICAL = {"id": "GHSA-crit-0000-0000", "aliases": ["RUSTSEC-2099-0001"], "summary": "synthetic critical",
            "severity": [{"type": "CVSS_V3", "score": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"}]}
MEDIUM = {"id": "GHSA-med-0000-0000", "summary": "synthetic medium",
          "severity": [{"type": "CVSS_V3", "score": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:L/I:N/A:N"}]}
NOTICE = {"id": "RUSTSEC-2099-0002", "summary": "unmaintained",
          "affected": [{"database_specific": {"informational": "unmaintained"}}]}
UNRATED = {"id": "RUSTSEC-2099-0003", "summary": "no severity given"}


def inventory(*crates):
    return {"commit": "c" * 40, "rust": [{"name": n, "version": v, "source": "registry"} for n, v in crates]}


def review(tmp, findings_per_crate, records, exceptions=(), release=False, inventory_present=True):
    crates = [(f"crate{i}", "1.0.0") for i in range(len(findings_per_crate))]
    source = Path(tmp) / "osv.json"
    source.write_text(json.dumps({"results": [{"vulns": [{"id": i} for i in ids]} for ids in findings_per_crate],
                                  "vulns": records}))
    adv = inv.advisories(inventory(*crates), str(source))
    return adv, inv.policy(adv, list(exceptions), TODAY, release, inventory_present)


class Policy(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)

    def test_unresolved_critical_blocks_qualification(self):
        adv, result = review(self.tmp.name, [["GHSA-crit-0000-0000"]], [CRITICAL])
        self.assertEqual(adv["findings"][0]["severity"], "critical")
        self.assertEqual(adv["findings"][0]["score"], 9.8)
        self.assertFalse(result["qualified"])
        self.assertIn("unresolved critical finding GHSA-crit-0000-0000", result["problems"][0])

    def test_owned_unexpired_exception_accepts_it_by_alias(self):
        exc = {"id": "RUSTSEC-2099-0001", "owner": "maintainer", "expires": datetime.date(2027, 1, 31),
               "issue": "#1", "reason": "not reachable"}
        _, result = review(self.tmp.name, [["GHSA-crit-0000-0000"]], [CRITICAL], [exc])
        self.assertTrue(result["qualified"], result["problems"])
        self.assertIn("accepted until 2027-01-31 (owner maintainer, #1)", result["notes"][0])

    def test_expired_exception_blocks(self):
        exc = {"id": "GHSA-crit-0000-0000", "owner": "maintainer", "expires": datetime.date(2026, 12, 1),
               "issue": "#1", "reason": "x"}
        _, result = review(self.tmp.name, [["GHSA-crit-0000-0000"]], [CRITICAL], [exc])
        self.assertFalse(result["qualified"])
        self.assertTrue(any("expired on 2026-12-01" in p for p in result["problems"]))

    def test_exception_without_owner_is_invalid(self):
        exc = {"id": "GHSA-crit-0000-0000", "expires": datetime.date(2027, 1, 1), "issue": "#1", "reason": "x"}
        _, result = review(self.tmp.name, [["GHSA-crit-0000-0000"]], [CRITICAL], [exc])
        self.assertFalse(result["qualified"])
        self.assertTrue(any("lacks owner" in p for p in result["problems"]))

    def test_non_critical_and_notices_do_not_block(self):
        adv, result = review(self.tmp.name, [["GHSA-med-0000-0000"], ["RUSTSEC-2099-0002"]], [MEDIUM, NOTICE],
                             release=True)
        self.assertEqual([f["severity"] for f in adv["findings"]], ["medium", "informational"])
        self.assertTrue(result["qualified"], result["problems"])

    def test_unrated_finding_needs_triage_before_a_release(self):
        _, scheduled = review(self.tmp.name, [["RUSTSEC-2099-0003"]], [UNRATED])
        self.assertTrue(scheduled["qualified"])
        self.assertIn("blocks a release", scheduled["notes"][0])
        _, release = review(self.tmp.name, [["RUSTSEC-2099-0003"]], [UNRATED], release=True)
        self.assertFalse(release["qualified"])

    def test_unavailable_advisory_data_is_visible_and_blocks_a_release(self):
        adv = inv.advisories(inventory(("a", "1.0.0")), str(Path(self.tmp.name) / "missing.json"))
        self.assertEqual(adv["status"], "unavailable")
        self.assertIn("error", adv)
        scheduled = inv.policy(adv, [], TODAY, release=False)
        self.assertTrue(scheduled["qualified"])
        self.assertTrue(any(n.startswith("advisory data unavailable") for n in scheduled["notes"]))
        self.assertFalse(inv.policy(adv, [], TODAY, release=True)["qualified"])

    def test_mismatched_response_is_unavailable_not_clean(self):
        source = Path(self.tmp.name) / "osv.json"
        source.write_text(json.dumps({"results": [], "vulns": []}))
        adv = inv.advisories(inventory(("a", "1.0.0")), str(source))
        self.assertEqual(adv["status"], "unavailable")

    def test_missing_inventory_blocks_a_release(self):
        adv, result = review(self.tmp.name, [[]], [], release=True, inventory_present=False)
        self.assertFalse(result["qualified"])
        self.assertIn("dependency inventory missing", result["problems"])

    def test_repository_exceptions_file_is_valid(self):
        exceptions = inv.load_exceptions(ROOT / "security/advisory-exceptions.toml")
        result = inv.policy({"status": "ok", "findings": []}, exceptions, TODAY)
        self.assertTrue(result["qualified"], result["problems"])


class Inventory(unittest.TestCase):
    def test_cvss_scores_match_the_specification(self):
        self.assertEqual(inv.cvss3_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"), 9.8)
        self.assertEqual(inv.cvss3_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:C/C:H/I:H/A:H"), 10.0)
        self.assertEqual(inv.cvss3_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:H/A:H"), 9.1)
        # 8.22*0.55*0.44*0.27*0.62 = 0.333 + 6.42*0.22 = 1.412 -> 1.745, rounded up to 1.8
        self.assertEqual(inv.cvss3_score("CVSS:3.1/AV:L/AC:H/PR:H/UI:R/S:U/C:L/I:N/A:N"), 1.8)
        self.assertIsNone(inv.cvss3_score("not a vector"))

    def test_rust_inventory_and_diff(self):
        with tempfile.TemporaryDirectory() as tmp:
            lock = Path(tmp) / "Cargo.lock"
            lock.write_text('version = 4\n\n[[package]]\nname = "a"\nversion = "1.0.0"\n'
                            'source = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "ab"\n\n'
                            '[[package]]\nname = "local"\nversion = "0.1.0"\n')
            first = inv.inventory([str(Path(tmp) / "missing-binary")], lock)
            self.assertEqual(first["rust"][0], {"name": "a", "version": "1.0.0", "source": "registry", "checksum": "ab"})
            self.assertEqual(first["rust"][1]["source"], "workspace")
            self.assertEqual(first["build"]["artifacts"][0]["status"], "unavailable")
            self.assertEqual(len(first["build"]["cargo_lock_sha256"]), 64)
            second = json.loads(json.dumps(first))
            second["rust"][0]["version"] = "1.1.0"
            second["rust"].append({"name": "b", "version": "2.0.0", "source": "registry"})
            d = inv.diff(first, second)
            self.assertEqual(d["rust"], {"added": ["b 2.0.0"], "removed": [], "changed": ["a 1.0.0 -> 1.1.0"]})


if __name__ == "__main__":
    unittest.main()
