#!/usr/bin/env python3
"""Warm workspace lookup of tinox-lsp (#798).

Generates a project of `--packages` namespace directories with `--files` types each. Every type
imports the first type of the next package, so the entry file's project-local closure is the whole
workspace, reached through imports and same-namespace siblings. The script then starts the given
tinox-lsp binary, opens the entry file and waits for its first diagnostics (the cold run). Next it
saves the unchanged file `--rounds` times and measures each didSave -> publishDiagnostics round
trip (warm: the parser and type-check caches are populated). It prints the median and p90.

    python3 scripts/lsp_import_bench.py --lsp target/release/tinox-lsp
"""
import argparse
import json
import os
import shutil
import statistics
import subprocess
import tempfile
import threading
import time
from pathlib import Path


def generate(root, packages, files):
    (root / "tinox.toml").write_text('[package]\ncompiler = "2.9.11"\nname = "bench"\nversion = "0.1.0"\n')
    for p in range(packages):
        d = root / "src" / "pkg" / f"p{p}"
        d.mkdir(parents=True)
        for f in range(files):
            imports = f"import pkg.p{p + 1}.C{p + 1}_0\n\n" if p + 1 < packages else ""
            call = f" + C{p + 1}_0::value()" if p + 1 < packages and f == 0 else ""
            sibling = f" + C{p}_{f - 1}::value()" if f > 0 else ""
            (d / f"C{p}_{f}.tnx").write_text(
                f"{imports}namespace pkg.p{p}\n{{\n    class C{p}_{f}\n    {{\n"
                f"        fnc value() -> Int64\n        {{\n            return {f}{call if f == 0 else sibling}\n        }}\n    }}\n}}\n")
    main = root / "src" / "Main.tnx"
    main.write_text("import pkg.p0.C0_0\n\nclass Main\n{\n    fnc main() -> Int32\n    {\n"
                    "        println(C0_0::value().toString())\n        return 0\n    }\n}\n")
    return main


class Client:
    def __init__(self, exe, root):
        self.proc = subprocess.Popen([exe], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.messages, self.cond, self.next_id = [], threading.Condition(), 1
        threading.Thread(target=self._read, daemon=True).start()
        self.request("initialize", {"processId": None, "rootUri": root.as_uri(), "capabilities": {}})
        self.notify("initialized", {})

    def _read(self):
        out = self.proc.stdout
        while True:
            length = 0
            while True:
                line = out.readline()
                if not line:
                    return
                line = line.strip()
                if not line:
                    break
                if line.startswith(b"Content-Length:"):
                    length = int(line.split(b":")[1])
            msg = json.loads(out.read(length))
            with self.cond:
                self.messages.append(msg)
                self.cond.notify_all()

    def _send(self, msg):
        body = json.dumps(msg).encode()
        self.proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.proc.stdin.flush()

    def notify(self, method, params):
        self._send({"jsonrpc": "2.0", "method": method, "params": params})

    def request(self, method, params):
        rid = self.next_id
        self.next_id += 1
        self._send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        return self.wait(lambda m: m.get("id") == rid and "method" not in m)

    def wait(self, pred, start=0, timeout=60):
        deadline = time.monotonic() + timeout
        with self.cond:
            while True:
                for m in self.messages[start:]:
                    if pred(m):
                        return m
                left = deadline - time.monotonic()
                if left <= 0:
                    raise TimeoutError("no matching message")
                self.cond.wait(left)

    def diagnostics(self, uri, start):
        return self.wait(lambda m: m.get("method") == "textDocument/publishDiagnostics" and m["params"]["uri"] == uri, start)

    def close(self):
        self.proc.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--lsp", required=True)
    parser.add_argument("--packages", type=int, default=40)
    parser.add_argument("--files", type=int, default=5)
    parser.add_argument("--rounds", type=int, default=30)
    args = parser.parse_args()
    root = Path(tempfile.mkdtemp(prefix="tinox-lsp-bench-")).resolve()
    try:
        main_file = generate(root, args.packages, args.files)
        uri, text = main_file.as_uri(), main_file.read_text()
        client = Client(os.path.abspath(args.lsp), root)
        start = time.monotonic()
        mark = len(client.messages)
        client.notify("textDocument/didOpen", {"textDocument": {"uri": uri, "languageId": "tinox", "version": 1, "text": text}})
        first = client.diagnostics(uri, mark)
        cold = (time.monotonic() - start) * 1000
        problems = [d["message"] for d in first["params"]["diagnostics"]]
        times = []
        for _ in range(args.rounds):
            mark = len(client.messages)
            t = time.monotonic()
            client.notify("textDocument/didSave", {"textDocument": {"uri": uri}, "text": text})
            client.diagnostics(uri, mark)
            times.append((time.monotonic() - t) * 1000)
        client.close()
        times.sort()
        print(json.dumps({
            "lsp": args.lsp, "files": args.packages * args.files + 1, "cold_ms": round(cold, 1),
            "warm_median_ms": round(statistics.median(times), 2), "warm_p90_ms": round(times[int(len(times) * 0.9) - 1], 2),
            "rounds": args.rounds, "diagnostics": problems[:3],
        }))
    finally:
        shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    main()
