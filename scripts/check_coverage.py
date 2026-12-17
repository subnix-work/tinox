#!/usr/bin/env python3
"""Run a test lane, account for omissions, and save one JSON file per attempt."""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET


def version(tool):
    command = {
        "nextest": ["cargo", "nextest", "--version"],
        "websockets": [sys.executable, "-c", "import websockets; print(websockets.__version__)"],
    }.get(tool, [tool, "--version"])
    try:
        result = subprocess.run(command, capture_output=True, text=True, timeout=10)
        lines = (result.stdout or result.stderr).strip().splitlines()
        if tool in {"llc", "opt"}:
            lines = [line.strip() for line in lines if "version" in line.lower()]
        return lines[0][:180] if lines and result.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired):
        return None


# Exceptions only for the aggregate workspace run. The dedicated image
# and h2spec jobs require the same cases to run without exceptions.
HTTP3 = {
    "http3_server_curl", "http3_annotated_curl", "browser_security_curl", "protocol_bytes",
    "service_lifecycle", "typed_rest_responses_curl", "request_dto_validation",
}


def workspace_exception(suite, test, reason):
    if suite == "tinox-lsp::navigation" and test == "large_workspace_timings" and reason == "#[ignore]":
        return "manual LSP benchmark (#555)"
    if suite == "tinox::docker_source_build" and "TINOX_DOCKER_E2E=1" in reason:
        return "dedicated native image jobs"
    if suite == "tinox::h2spec_conformance" and "h2spec" in reason:
        return "dedicated workspace-source job"
    if suite == "tinox::unicode_module" and reason.startswith("python3 knows Unicode "):
        return "requires matching Unicode tables"
    if suite.removeprefix("tinox::") in HTTP3 and re.search(r"HTTP/?3|ngtcp2", reason):
        return "requires an HTTP/3 client and native libraries"
    if suite == "benchmarks/ai" and reason.startswith("set TINOX_EVAL_TEST_COMPILER"):
        return "opt-in live compiler evaluation"
    return None


class Coverage:
    def __init__(self, policy):
        self.policy = policy
        self.executed = Counter()
        self.failed = []
        self.ignored = []
        self.skipped = []
        self.suite = "runner"
        self.test = ""
        self.run_id = None
        self.expected_ignored = 0
        self.python_skips = 0

    def omit(self, reason, *, ignored=False):
        exception = ("optional lane" if self.policy == "optional" else
                     workspace_exception(self.suite, self.test, reason) if self.policy == "workspace" else None)
        entries = self.ignored if ignored else self.skipped
        entries.append(dict(suite=self.suite, test=self.test, reason=reason, exception=exception))

    def marker(self, line):
        if match := re.search(r"(?:^|\s)SKIP(?:\s+|:\s*)(.*)", line):
            self.omit(match[1].strip() or "unspecified")

    def read_nextest(self, path):
        # A cached XML file must never stand in for the current run.
        root = ET.parse(path).getroot()
        if not self.run_id or root.get("uuid") != self.run_id:
            raise ValueError("missing or stale nextest report")
        cases = root.findall("./testsuite/testcase")
        if not cases or len(cases) != int(root.attrib["tests"]):
            raise ValueError("empty or incomplete nextest report")
        for case in cases:
            self.suite, self.test = case.attrib["classname"], case.attrib["name"]
            if case.find("skipped") is not None:
                self.omit("JUnit skipped", ignored=True)
                continue
            self.executed[self.suite] += 1
            for tag in ("error", "failure"):
                failure = case.find(tag)
                if failure is not None:
                    self.failed.append(dict(suite=self.suite, test=self.test, reason=failure.get("type", tag)))
            for tag in ("system-out", "system-err"):
                for line in case.findtext(tag, "").splitlines():
                    self.marker(line)

    def line(self, line):
        # Nextest omits #[ignore] from JUnit. Its status line identifies
        # the test. Parse libtest's --show-output for individual cargo jobs.
        if m := re.search(r"Nextest run ID ([\w-]+)", line):
            self.run_id = m[1]
        elif m := re.match(r"\s*SKIP\s+\[.*?\]\s+\(.*?\)\s+(\S+) (.+)", line):
            self.suite, self.test = m.groups()
            self.omit("#[ignore]", ignored=True)
        elif m := re.match(r"\s*Summary\s+\[.*?].*?(\d+) skipped", line):
            self.expected_ignored += int(m[1])
        elif m := re.match(r"\s*Running (.+?) \(.*\)$", line):
            self.suite, self.test = m[1], ""
        elif m := re.match(r"test (\S+) \.\.\. (ok|FAILED|ignored)\b(.*)", line):
            self.test = m[1]
            if m[2] == "ignored":
                self.omit(m[3].lstrip(", ") or "#[ignore]", ignored=True)
            else:
                self.executed[self.suite] += 1
                if m[2] == "FAILED":
                    self.failed.append(dict(suite=self.suite, test=self.test, reason="libtest failure"))
        elif m := re.match(r"---- (.+) stdout ----", line):
            self.test = m[1]
        elif m := re.match(r"python3 -m unittest discover .*?-s (\S+)", line):
            self.suite, self.test = m[1], ""
        elif m := re.match(r"Ran (\d+) tests? in ", line):
            self.executed[self.suite] += int(m[1]) - self.python_skips
            self.python_skips = 0
        elif m := re.match(r"test(\S+) \(.*\) \.\.\. skipped ['\"](.+)['\"]", line):
            self.python_skips += 1
            self.test = "test" + m[1]
            self.omit(m[2])
        elif m := re.search(r"\bskipped=(\d+)", line):
            if int(m[1]) > sum(item["suite"] == self.suite for item in self.skipped):
                self.omit("unidentified unittest skips, run with -v")
        elif m := re.match(r"(FAIL|ERROR): (.+)", line):
            self.failed.append(dict(suite=self.suite, test=m[2], reason=m[1]))
        elif line.startswith("== Dogfood:"):
            self.suite, self.test = "dogfood", ""
        elif self.suite == "dogfood" and line.strip().startswith("skipped ("):
            self.omit(line.strip())
        elif line == "Dogfood OK":
            self.executed["dogfood"] += 1
        else:
            self.marker(line)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lane", required=True)
    parser.add_argument("--policy", choices=("required", "workspace", "optional"), default="required")
    parser.add_argument("--require", action="append", default=[], metavar="TOOL")
    parser.add_argument("--nextest", action="store_true", help="require nextest XML from the workspace run")
    parser.add_argument("--out", type=Path, default=Path("target/coverage"))
    parser.add_argument("command", nargs="+")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    tools = {"cargo", "rustc", "nextest", "python3", "llc", "opt", "cc", "docker", "psql",
             "sqlite3", "redis-server", "curl", "gdb", "h2spec", "websockets", *args.require}
    versions = {tool: version(tool) for tool in sorted(tools)}
    missing = [tool for tool in args.require if not shutil.which(tool)]
    coverage = Coverage(args.policy)
    coverage.suite = args.lane
    env = dict(os.environ, CARGO_TERM_COLOR="never")
    if args.nextest:
        env.update(NEXTEST_PROFILE="coverage", NEXTEST_STATUS_LEVEL="skip")
    status = None
    errors = []
    if missing:
        coverage.omit("missing prerequisite: " + ", ".join(missing))
    else:
        try:
            with subprocess.Popen(args.command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                  env=env, text=True, errors="replace") as child:
                for line in child.stdout:
                    print(line, end="", flush=True)
                    coverage.line(line.rstrip())
                status = child.wait()
            if status:
                errors.append(f"command exited with {status}")
            if args.nextest:
                target = Path(env.get("CARGO_TARGET_DIR", "target"))
                coverage.read_nextest(target / "nextest/coverage/coverage.xml")
            if not sum(coverage.executed.values()):
                errors.append("no executed tests found")
            if coverage.expected_ignored > len(coverage.ignored):
                errors.append("missing ignored test records")
        except (OSError, ET.ParseError, KeyError, ValueError) as error:
            errors.append(str(error))
    for item in coverage.ignored + coverage.skipped:
        description = f"{item['suite']} {item['test']} {item['reason']}"
        if item["exception"]:
            print(f"Optional omission ({item['exception']}): {description}")
        else:
            errors.append("mandatory coverage missing: " + description)
    if coverage.failed:
        errors.append("one or more tests failed")
    elif status:
        coverage.failed.append(dict(suite=args.lane, test="", reason=f"command exited with {status}"))
    result = "passed_with_omissions" if coverage.ignored or coverage.skipped else "passed"
    report = dict(schema=1, lane=args.lane, policy=args.policy, platform=platform.machine(),
                  run=os.getenv("GITHUB_RUN_ID"), attempt=os.getenv("GITHUB_RUN_ATTEMPT"),
                  commit=os.getenv("GITHUB_SHA"), tools=versions, command_status=status,
                  executed=coverage.executed, failed=coverage.failed, ignored=coverage.ignored,
                  internally_skipped=coverage.skipped, errors=errors,
                  result="failed" if errors else "omitted" if missing else result)
    with tempfile.NamedTemporaryFile(mode="w", dir=args.out, prefix=args.lane + "-",
                                     suffix=".json", delete=False) as output:
        json.dump(report, output, indent=2, sort_keys=True)
        output.write("\n")
    print(f"Coverage report: {output.name}")
    for error in errors:
        print("error:", error, file=sys.stderr)
    return status or int(bool(errors))


if __name__ == "__main__":
    sys.exit(main())
