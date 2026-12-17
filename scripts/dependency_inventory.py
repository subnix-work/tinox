#!/usr/bin/env python3
"""Dependency inventory and advisory review (#814, docs/dependency-review.md).

  inventory   versioned machine-readable inventory tied to the build digest: Rust crates from
              Cargo.lock, the native libraries the given binaries load (ldd, with the owning
              distribution package when pacman or dpkg knows it) and, optionally, the layers of a
              container image. Missing parts are recorded as unavailable, never left out.
  diff        compare two inventories (e.g. previous release vs. candidate).
  advisories  look the crates up in OSV (https://osv.dev; only names and versions from the public
              Cargo.lock are sent) or read a saved OSV-format response with --source FILE.
              Native libraries and container layers are not covered by OSV and are reported as
              unchecked.
  policy      decide qualification: an unresolved critical finding blocks, so do an expired or
              incomplete exception and, with --release, missing inventory or advisory data.

    python3 scripts/dependency_inventory.py inventory --binary target/release/tinox --out inv.json
    python3 scripts/dependency_inventory.py advisories --inventory inv.json --out adv.json
    python3 scripts/dependency_inventory.py policy --advisories adv.json --release
"""
import argparse
import datetime
import hashlib
import json
import math
import platform
import re
import shutil
import subprocess
import sys
import tomllib
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EXCEPTIONS = ROOT / "security" / "advisory-exceptions.toml"
OSV = "https://api.osv.dev/v1"
CRITICAL = 9.0


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def run(cmd):
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
        return out.stdout if out.returncode == 0 else None
    except (OSError, subprocess.SubprocessError):
        return None


# ---- inventory ----

def rust_crates(lock):
    data = tomllib.loads(Path(lock).read_text())
    crates = []
    for p in data.get("package", []):
        source = p.get("source")
        crates.append({"name": p["name"], "version": p["version"],
                       "source": "workspace" if source is None else source.split("+", 1)[0],
                       "checksum": p.get("checksum")})
    return sorted(crates, key=lambda c: (c["name"], c["version"]))


def owning_package(path):
    if shutil.which("pacman"):
        out = run(["pacman", "-Qo", path])
        m = out and re.search(r" is owned by (\S+) (\S+)|ist in (\S+) (\S+) enthalten", out)
        if m:
            name, version = (m[1], m[2]) if m[1] else (m[3], m[4])
            return {"manager": "pacman", "name": name, "version": version}
    if shutil.which("dpkg"):
        out = run(["dpkg", "-S", path])
        if out:
            name = out.split(":", 1)[0].strip()
            version = (run(["dpkg-query", "-W", "-f=${Version}", name]) or "").strip()
            return {"manager": "dpkg", "name": name, "version": version or None}
    return None


def native_libraries(binary):
    out = run(["ldd", str(binary)])
    if out is None:
        return None
    libs = []
    for line in out.splitlines():
        m = re.match(r"\s*(\S+)(?: => (\S+))? \(0x", line)
        if not m or m[1].startswith("linux-vdso"):
            continue
        path = m[2] or m[1]
        libs.append({"soname": m[1], "path": path, "package": owning_package(path)})
    return sorted(libs, key=lambda lib: lib["soname"])


def image_layers(image):
    if not shutil.which("docker"):
        return {"image": image, "status": "unavailable", "reason": "docker not installed"}
    out = run(["docker", "image", "inspect", image])
    if out is None:
        return {"image": image, "status": "unavailable", "reason": "image not found"}
    info = json.loads(out)[0]
    return {"image": image, "status": "ok", "id": info.get("Id"), "repo_digests": info.get("RepoDigests", []),
            "architecture": info.get("Architecture"), "layers": info.get("RootFS", {}).get("Layers", [])}


def inventory(binaries, lock, image=None, release=None):
    commit = (run(["git", "-C", str(ROOT), "rev-parse", "HEAD"]) or "").strip() or None
    builds, native = [], {}
    for b in binaries:
        path = Path(b)
        if not path.is_file():
            builds.append({"binary": str(b), "status": "unavailable", "reason": "missing"})
            continue
        builds.append({"binary": path.name, "sha256": sha256_file(path)})
        libs = native_libraries(path)
        native[path.name] = libs if libs is not None else {"status": "unavailable", "reason": "ldd failed"}
    return {
        "schema": 1, "release": release, "commit": commit, "architecture": platform.machine(),
        "generated": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "build": {"artifacts": builds, "cargo_lock_sha256": sha256_file(lock)},
        "rust": rust_crates(lock), "native": native,
        "container": image_layers(image) if image else {"status": "not requested"},
    }


def diff(old, new):
    def keyed(items, key):
        return {key(i): i for i in items}
    out = {"rust": {}, "native": {}}
    a = keyed(old.get("rust", []), lambda c: c["name"])
    b = keyed(new.get("rust", []), lambda c: c["name"])
    out["rust"] = {
        "added": sorted(f"{n} {b[n]['version']}" for n in b.keys() - a.keys()),
        "removed": sorted(f"{n} {a[n]['version']}" for n in a.keys() - b.keys()),
        "changed": sorted(f"{n} {a[n]['version']} -> {b[n]['version']}" for n in a.keys() & b.keys()
                          if a[n]["version"] != b[n]["version"]),
    }

    def libs(inv):
        result = {}
        for entries in inv.get("native", {}).values():
            for lib in entries if isinstance(entries, list) else []:
                pkg = lib.get("package") or {}
                result[lib["soname"]] = pkg.get("version")
        return result
    la, lb = libs(old), libs(new)
    out["native"] = {
        "added": sorted(lb.keys() - la.keys()), "removed": sorted(la.keys() - lb.keys()),
        "changed": sorted(f"{s} {la[s]} -> {lb[s]}" for s in la.keys() & lb.keys() if la[s] != lb[s]),
    }
    return out


# ---- advisories ----

def cvss3_score(vector):
    """CVSS v3.x base score from a vector string, or None if it is not one."""
    m = dict(part.split(":", 1) for part in vector.split("/")[1:] if ":" in part)
    try:
        av = {"N": 0.85, "A": 0.62, "L": 0.55, "P": 0.2}[m["AV"]]
        ac = {"L": 0.77, "H": 0.44}[m["AC"]]
        ui = {"N": 0.85, "R": 0.62}[m["UI"]]
        changed = m["S"] == "C"
        pr = {"N": 0.85, "L": 0.68 if changed else 0.62, "H": 0.5 if changed else 0.27}[m["PR"]]
        cia = [{"H": 0.56, "L": 0.22, "N": 0.0}[m[k]] for k in ("C", "I", "A")]
    except KeyError:
        return None
    iss = 1 - (1 - cia[0]) * (1 - cia[1]) * (1 - cia[2])
    impact = 7.52 * (iss - 0.029) - 3.25 * (iss - 0.02) ** 15 if changed else 6.42 * iss
    if impact <= 0:
        return 0.0
    exploitability = 8.22 * av * ac * pr * ui
    raw = min(1.08 * (impact + exploitability), 10) if changed else min(impact + exploitability, 10)
    return math.ceil(raw * 10 - 1e-9) / 10


def severity(vuln):
    """(score, label) from an OSV record; label is critical/high/medium/low/informational/unknown.
    RustSec notices such as "unmaintained" carry `informational` and describe no vulnerability."""
    for affected in vuln.get("affected", []):
        info = (affected.get("database_specific") or {}).get("informational")
        if info:
            return None, "informational"
    score = None
    for s in vuln.get("severity", []):
        if s.get("type", "").startswith("CVSS_V3"):
            score = cvss3_score(s.get("score", ""))
    label = (vuln.get("database_specific") or {}).get("severity")
    if score is None and isinstance(label, str):
        score = {"CRITICAL": 9.0, "HIGH": 7.0, "MODERATE": 5.0, "MEDIUM": 5.0, "LOW": 2.0}.get(label.upper())
    if score is None:
        return None, "unknown"
    return score, "critical" if score >= CRITICAL else "high" if score >= 7 else "medium" if score >= 4 else "low"


def osv_post(path, body):
    req = urllib.request.Request(f"{OSV}/{path}", data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json", "User-Agent": "tinox-dependency-review"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.load(r)


def osv_get(path):
    req = urllib.request.Request(f"{OSV}/{path}", headers={"User-Agent": "tinox-dependency-review"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.load(r)


def advisories(inv, source=None):
    crates = [c for c in inv.get("rust", []) if c["source"] != "workspace"]
    result = {"schema": 1, "inventory_commit": inv.get("commit"), "source": source or OSV,
              "checked": {"rust": len(crates)},
              "unchecked": ["native libraries (distribution advisories)", "container layers"],
              "findings": [], "status": "ok"}
    try:
        if source:
            data = json.loads(Path(source).read_text())
            vulns_by_crate = data["results"]
            details = {v["id"]: v for v in data.get("vulns", [])}
        else:
            queries = [{"package": {"name": c["name"], "ecosystem": "crates.io"}, "version": c["version"]}
                       for c in crates]
            vulns_by_crate = []
            for i in range(0, len(queries), 500):
                vulns_by_crate += osv_post("querybatch", {"queries": queries[i:i + 500]})["results"]
            details = {}
        if len(vulns_by_crate) != len(crates):
            raise ValueError(f"{len(vulns_by_crate)} results for {len(crates)} crates")
        for crate, entry in zip(crates, vulns_by_crate):
            for v in entry.get("vulns", []):
                record = details.get(v["id"]) or osv_get(f"vulns/{v['id']}")
                score, label = severity(record)
                result["findings"].append({
                    "id": v["id"], "aliases": record.get("aliases", []), "package": crate["name"],
                    "version": crate["version"], "score": score, "severity": label,
                    "summary": record.get("summary", "")})
    except (OSError, urllib.error.URLError, ValueError, KeyError, json.JSONDecodeError) as e:
        result["status"] = "unavailable"
        result["error"] = str(e)
    return result


# ---- policy ----

def load_exceptions(path):
    if not Path(path).is_file():
        return []
    return tomllib.loads(Path(path).read_text()).get("exception", [])


def policy(adv, exceptions, today, release=False, inventory_present=True):
    problems, accepted = [], []
    valid = {}
    for e in exceptions:
        missing = [k for k in ("id", "owner", "expires", "reason", "issue") if not e.get(k)]
        if missing:
            problems.append(f"exception {e.get('id', '?')} lacks {', '.join(missing)}")
            continue
        expires = e["expires"] if isinstance(e["expires"], datetime.date) else datetime.date.fromisoformat(str(e["expires"]))
        if expires < today:
            problems.append(f"exception {e['id']} (owner {e['owner']}) expired on {expires}")
            continue
        valid[e["id"]] = e
    if adv is None or adv.get("status") != "ok":
        msg = "advisory data unavailable" + (f": {adv.get('error')}" if adv and adv.get("error") else "")
        (problems if release else accepted).append(msg)
    if not inventory_present:
        (problems if release else accepted).append("dependency inventory missing")
    for f in (adv or {}).get("findings", []):
        ids = [f["id"], *f.get("aliases", [])]
        exception = next((valid[i] for i in ids if i in valid), None)
        # Critical always blocks. A finding without a severity cannot be ruled out as critical: it
        # needs triage (an upgrade or a recorded exception) before a release, and is noted otherwise.
        blocks = f["severity"] == "critical" or (f["severity"] == "unknown" and release)
        if blocks and not exception:
            problems.append(f"unresolved {f['severity']} finding {f['id']} in {f['package']} {f['version']}")
        elif f["severity"] == "unknown" and not exception:
            accepted.append(f"untriaged finding {f['id']} in {f['package']} {f['version']} (blocks a release)")
        elif exception:
            accepted.append(f"{f['id']} accepted until {exception['expires']} (owner {exception['owner']}, {exception['issue']})")
    return {"qualified": not problems, "problems": problems, "notes": accepted}


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    i = sub.add_parser("inventory")
    i.add_argument("--binary", action="append", default=[])
    i.add_argument("--lock", default=str(ROOT / "Cargo.lock"))
    i.add_argument("--image")
    i.add_argument("--release")
    i.add_argument("--out", required=True)
    d = sub.add_parser("diff")
    d.add_argument("old")
    d.add_argument("new")
    a = sub.add_parser("advisories")
    a.add_argument("--inventory", required=True)
    a.add_argument("--source", help="saved OSV-format response instead of the live API")
    a.add_argument("--out", required=True)
    p = sub.add_parser("policy")
    p.add_argument("--advisories")
    p.add_argument("--inventory")
    p.add_argument("--exceptions", default=str(EXCEPTIONS))
    p.add_argument("--today", help="YYYY-MM-DD (default: today, UTC)")
    p.add_argument("--release", action="store_true", help="missing inventory or advisory data blocks")
    args = ap.parse_args(argv)

    if args.cmd == "inventory":
        inv = inventory(args.binary, args.lock, args.image, args.release)
        Path(args.out).write_text(json.dumps(inv, indent=1) + "\n")
        print(f"inventory: {len(inv['rust'])} crates, {sum(len(v) for v in inv['native'].values() if isinstance(v, list))} native libraries -> {args.out}")
        return 0
    if args.cmd == "diff":
        print(json.dumps(diff(json.loads(Path(args.old).read_text()), json.loads(Path(args.new).read_text())), indent=1))
        return 0
    if args.cmd == "advisories":
        adv = advisories(json.loads(Path(args.inventory).read_text()), args.source)
        Path(args.out).write_text(json.dumps(adv, indent=1) + "\n")
        print(f"advisories: {adv['status']}, {len(adv['findings'])} finding(s) -> {args.out}")
        return 0
    today = datetime.date.fromisoformat(args.today) if args.today else datetime.datetime.now(datetime.timezone.utc).date()
    adv = json.loads(Path(args.advisories).read_text()) if args.advisories and Path(args.advisories).is_file() else None
    present = bool(args.inventory and Path(args.inventory).is_file())
    result = policy(adv, load_exceptions(args.exceptions), today, args.release, present)
    for n in result["notes"]:
        print("note:", n)
    for p_ in result["problems"]:
        print("blocking:", p_, file=sys.stderr)
    print("dependency review: " + ("qualified" if result["qualified"] else "NOT qualified"))
    return 0 if result["qualified"] else 1


if __name__ == "__main__":
    sys.exit(main())
