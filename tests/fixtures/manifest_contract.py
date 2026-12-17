"""Cross-check the shared manifest reader and package edits with Python 3.11+."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest


TINOX = Path(sys.argv[1]).resolve()
VERSION = sys.argv[2]
PIN = f"compiler = '{VERSION}' # pin"
SOURCE = """class Main
{
    fnc main() -> Int32
    {
        throw "unchecked"
    }
}
"""


class ManifestContract(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.manifest = self.root / "tinox.toml"
        entry = self.root / "src" / "hash#dir" / "Main.tnx"
        entry.parent.mkdir(parents=True)
        entry.write_text(SOURCE)

    def invoke(self, *args):
        return subprocess.run(
            [TINOX, *args], cwd=self.root, timeout=30, text=True,
            env=dict(os.environ, TINOX_HOME=str(self.root / "home")),
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )

    def write(self, pin, mode):
        policy = "" if mode is None else f"checked_exceptions = {mode}"
        self.manifest.write_text(f"""[package] # root
name = 'contract'
version = '1.0.0'
description = "C# = code"
entry = 'src/hash#dir/Main.tnx' # only entry
{pin}
[language] # policy
{policy}
[custom.one]
tags = ['#', 'a=b']
""")

    def test_commands(self):
        # Even a valid TOML value may be an invalid Tinox setting.
        for pin, mode in [
            (PIN, '"error" # enforce'), (PIN, "'warn' # log"),
            (PIN, "true"), (PIN, "false"), (PIN, None),
            (f'"compiler" = "{VERSION}"', "'off'"),
            (PIN, "'error#suffix'"), (PIN, "1"), (PIN, "'unterminated"),
            ("", "'error'"), ("compiler = 42", None),
            (f"compiler = '{VERSION}#suffix'", None),
        ]:
            self.write(pin, mode)
            key = None
            try:
                doc = tomllib.loads(self.manifest.read_text())
                setting = doc["language"].get("checked_exceptions")
                if doc["package"].get("compiler") != VERSION:
                    key = "compiler"
                elif not isinstance(setting, bool) and setting not in (None, "off", "warn", "error"):
                    key = "checked_exceptions"
            except tomllib.TOMLDecodeError:
                self.assertEqual(mode, "'unterminated")
                key = "checked_exceptions"
            for args in [("install",), ("check",), ("build", "--force")]:
                with self.subTest(pin=pin, mode=mode, command=args):
                    result = self.invoke(*args)
                    out = result.stdout
                    if key:
                        self.assertNotEqual(result.returncode, 0, out)
                        self.assertIn("tinox.toml", out)
                        self.assertIn(key, out)
                        continue
                    check = args[0] != "install"
                    self.assertEqual(result.returncode != 0, check and setting == "error", out)
                    self.assertEqual("throw of plain text" in out, check and setting in ("error", "warn", True), out)
                    self.assertEqual("warning:" in out, check and setting in ("warn", True), out)

    def test_add_preserves_unrelated_tables(self):
        self.write(PIN, "'error' # enforce")
        local = self.root / "local"
        src = local / "tinox/core/localdemo"
        src.mkdir(parents=True)
        (src / "Greeter.tnx").write_text("class Greeter {}\n")
        (local / "tinox.toml").write_text(
            f"[package]\n{PIN}\nname='localdemo'\nversion='1.0.0'\ngroup='tinox.core'\n"
        )
        with self.manifest.open("a") as f:
            f.write("""
[[overrides]]
group = 'tinox.core'
artifactId = 'localdemo'
path = 'local'
""")
        before = tomllib.loads(self.manifest.read_text())
        for _ in range(2):
            result = self.invoke("add", "tinox.core", "localdemo", "1.0.0", "http://127.0.0.1:1/unreachable")
            self.assertEqual(result.returncode, 0, result.stdout)
            self.assertIn("local override", result.stdout)
            after = tomllib.loads(self.manifest.read_text())
            self.assertEqual([d["artifactId"] for d in after.pop("dependencies")], ["localdemo"])
            self.assertEqual(after, before)


if __name__ == "__main__":
    unittest.main(argv=sys.argv[:1])
