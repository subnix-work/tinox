#!/usr/bin/env python3
"""Check current bilingual website listings against trusted repository fixtures."""
import argparse
import hashlib
from html.parser import HTMLParser
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
PAGES = {"de": "docs.html", "en": "docs_en.html"}


def digest(text):
    return hashlib.sha256(text.strip().encode()).hexdigest()


class Listings(HTMLParser):
    def __init__(self, content):
        super().__init__()
        self.language = None
        self.examples = {}
        self.contract = None
        self.capture = None
        self.feed(content)
        self.close()
        if self.capture:
            raise ValueError(f"Unclosed {self.capture}")

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "html":
            self.language = attrs.get("lang")
        if tag == "pre" or attrs.get("id") == "runtime-contract":
            if self.capture:
                raise ValueError("Nested listing or runtime summary")
            self.capture = tag
            self.attrs = attrs
            self.parts = []

    def handle_data(self, data):
        if self.capture:
            self.parts.append(data)

    def handle_endtag(self, tag):
        if tag != self.capture:
            return
        text = "".join(self.parts).strip()
        if tag == "pre":
            key = self.attrs.get("data-example")
            if not key or key in self.examples:
                raise ValueError(f"Unclassified or duplicate listing {key!r}")
            self.examples[key] = (self.attrs.get("data-label"), text)
        else:
            if self.contract is not None:
                raise ValueError("Duplicate runtime summary")
            self.contract = text
        self.capture = None


def check_page(root, content, lang, manifest):
    page = Listings(content)
    if page.language != lang:
        raise ValueError(f"Expected page language {lang}")
    if (not page.contract or f"Tinox {manifest['compiler']} " not in page.contract
            or digest(page.contract) != manifest["runtime"][lang]):
        raise ValueError(f"{lang}: compiler version or reviewed runtime summary changed")
    expected = manifest["examples"]
    if page.examples.keys() != expected.keys():
        raise ValueError(f"{lang}: unmatched examples {sorted(page.examples.keys() ^ expected.keys())}")
    for key, spec in expected.items():
        label, code = page.examples[key]
        if not label or label != spec["label"][lang]:
            raise ValueError(f"{lang}/{key}: missing or changed label")
        if spec["kind"] in {"run", "service", "invalid"}:
            if code != (root / spec["source"]).read_text().strip():
                raise ValueError(f"{lang}/{key}: source differs from {spec['source']}")
        elif spec["kind"] in {"fragment", "diagram", "config", "pseudocode"}:
            if digest(code) != spec["digest"][lang]:
                raise ValueError(f"{lang}/{key}: changed illustration requires review")
        else:
            raise ValueError(f"Unknown kind for {key}")


def invoke(argv, cwd, expect_failure=False):
    result = subprocess.run(argv, cwd=cwd, capture_output=True, text=True, timeout=60)
    if (result.returncode != 0) != expect_failure:
        raise ValueError(f"Unexpected exit {result.returncode} for {argv}: {result.stdout} {result.stderr}")
    return result.stdout


def verify_fixtures(root, binary, manifest):
    version = manifest["compiler"]
    if invoke([binary, "--version"], root).strip() != f"tinox {version}":
        raise ValueError(f"Website expects Tinox {version}")
    # Execute only known local files. A staged HTML document is always data.
    services = {name: set() for name in manifest["services"]}
    for spec in manifest["examples"].values():
        if "source" not in spec:
            continue
        source = root / spec["source"]
        if spec["kind"] == "service":
            services[source.parent.name].add(source)
            continue
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copyfile(source, Path(tmp) / "Main.tnx")
            if spec["kind"] == "invalid":
                reply = json.loads(invoke([binary, "check", "--json", "Main.tnx"], tmp, True))
                errors = reply["diagnostics"]
                if reply["success"] or len(errors) != 1:
                    raise ValueError(f"Unexpected diagnostics for {source}: {errors}")
                error = errors[0]
                actual = {k: error[k] for k in ("code", "actual", "expected")}
                actual["line"] = error["range"]["start"]["line"]
                if actual != spec["diagnostic"]:
                    raise ValueError(f"Wrong diagnostic for {source}: {actual}")
            else:
                invoke([binary, "check", "Main.tnx"], tmp)
                invoke([binary, "build", "Main.tnx", "-o", "app"], tmp)
                if invoke([Path(tmp) / "app"], tmp) != spec["stdout"]:
                    raise ValueError(f"Unexpected stdout from {source}")
    for project, files in services.items():
        base = root / "examples" / project
        if files != set(base.glob("*.tnx")) or base / "Main.tnx" not in files:
            raise ValueError(f"Incomplete website service {project}")
        with tempfile.TemporaryDirectory() as tmp:
            for file in files:
                shutil.copyfile(file, Path(tmp) / file.name)
            config = (base / "tinox.toml").read_text()
            package = tomllib.loads(config)
            if package["package"]["compiler"] != version:
                raise ValueError(f"Stale compiler pin in {project}")
            # Use local package sources so docs-check works without a registry.
            deps = list(package["dependencies"])
            for name, pin in manifest["services"][project].items():
                directory = root / "crates/tinox-core-ext" / name
                module = tomllib.loads((directory / "tinox.toml").read_text())
                if module["package"]["version"] != pin or module["package"]["compiler"] != version:
                    raise ValueError(f"Stale dependency pin for {name} in {project}")
                deps.extend(module.get("dependencies", []))
                config += (f'\n[[overrides]]\ngroup = "tinox.core"\nartifactId = "{name}"\n'
                           f'path = {json.dumps(str(directory))}\n')
            if {(d["group"], d["artifactId"], d["version"]) for d in deps} != {
                    ("tinox.core", name, pin) for name, pin in manifest["services"][project].items()}:
                raise ValueError(f"Dependency set changed for {project}")
            (Path(tmp) / "tinox.toml").write_text(config)
            invoke([binary, "check", "Main.tnx"], tmp)
            invoke([binary, "build", "Main.tnx", "-o", "service"], tmp)


def check_site(root, binary, stage=None, language=None):
    manifest = json.loads((root / "docs/website/examples.json").read_text())
    for lang, name in PAGES.items():
        content = (root / name).read_text()
        check_page(root, content, lang, manifest)
        if stage and (not language or lang == language):
            if (stage / name).read_bytes() != (root / name).read_bytes():
                raise ValueError(f"{name}: staged page differs from the checked source")
    verify_fixtures(root, binary, manifest)
    return len(manifest["examples"])


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--tinox", type=Path, default=ROOT / "target/ci/tinox")
    cli.add_argument("--stage", type=Path, help="Compare the staged HTML files with the checked inputs")
    cli.add_argument("--language", choices=PAGES, help="Limit staging comparison to one deployed language")
    args = cli.parse_args()
    if args.language and not args.stage:
        cli.error("--language requires --stage")
    try:
        count = check_site(ROOT, args.tinox.resolve(), args.stage, args.language)
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
        cli.exit(1, f"website check failed: {error}\n")
    print(f"Website OK: {count} listings per language, German and English")
