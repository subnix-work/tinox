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
        env = dict(os.environ, TINOX_HOME=str(self.root / "home"))
        if args[0] == "docker":
            # Invalid settings must fail before Docker discovery or image creation.
            env["PATH"] = str(self.root / "no-docker")
        return subprocess.run(
            [TINOX, *args], cwd=self.root, timeout=30, text=True,
            env=env,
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

    def test_invalid_build_settings(self):
        for setting, key in [
            ("docker.ports = [8080, 0]", "ports"),
            ("docker.uid = 'root'", "uid"),
            ("docker.ports = [80]\ndocker.ports = [81]", "ports"),
            ("native.sources = 'file.c'", "sources"),
            ("native.test.libs = [1]", "libs"),
        ]:
            self.write(PIN, None)
            self.manifest.write_text(setting + "\n" + self.manifest.read_text())
            for args in [("check",), ("build",), ("docker", "--source-build")]:
                with self.subTest(setting=setting, args=args):
                    result = self.invoke(*args)
                    self.assertNotEqual(result.returncode, 0, result.stdout)
                    self.assertIn("tinox.toml", result.stdout)
                    self.assertIn(key, result.stdout)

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
[docker] # image settings
ports = [8080] # expose
[native]
libs = [] # no dependencies
[[repositories]] # registry
id = 'internal'
url = 'https://example.invalid' # unchanged
[[overrides]]
group = 'tinox.core'
artifactId = 'localdemo'
path = 'local'
[[dependencies]] # keep this header
group = 'tinox.core'
artifactId = 'localdemo' # coordinate
version = '0.9.0' # pin the release
""")
        before = tomllib.loads(self.manifest.read_text())
        before.pop("dependencies")
        for _ in range(2):
            result = self.invoke("add", "tinox.core", "localdemo", "1.0.0", "http://127.0.0.1:1/unreachable")
            self.assertEqual(result.returncode, 0, result.stdout)
            self.assertIn("local override", result.stdout)
            after = tomllib.loads(self.manifest.read_text())
            deps = after.pop("dependencies")
            self.assertEqual([(d["artifactId"], d["version"]) for d in deps], [("localdemo", "1.0.0")])
            for marker in ["# image settings", "# expose", "# no dependencies", "# registry",
                           "# unchanged", "# keep this header", "# coordinate", "# pin the release"]:
                self.assertEqual(self.manifest.read_text().count(marker), 1, marker)
            self.assertEqual(after, before)


if __name__ == "__main__":
    unittest.main(argv=sys.argv[:1])
