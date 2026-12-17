#!/usr/bin/env bash
# Issue #809: install the supported service stack (docs/releases/<compiler>.json) into a throwaway
# consumer from the real registry, then prove that frozen installs reproduce it:
#   1. `tinox install` with an empty package cache writes tinox.lock;
#   2. `tinox install --frozen` with a warm cache leaves it byte-identical;
#   3. `tinox install --frozen` with an empty cache downloads everything again, verifies each archive
#      against the pins and leaves the lock byte-identical.
# Needs network access to the registry. Usage: scripts/frozen_stack_consumer.sh [path/to/tinox]
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
TINOX=${1:-$ROOT/target/release/tinox}
COMPILER=$("$TINOX" --version | awk '{print $2}')
MANIFEST=$ROOT/docs/releases/$COMPILER.json
[ -f "$MANIFEST" ] || { echo "no release manifest for compiler $COMPILER ($MANIFEST)" >&2; exit 1; }

WORK=$(mktemp -d)
trap 'rm -rf "${WORK:?}"' EXIT
mkdir -p "$WORK/app/src"
python3 - "$MANIFEST" "$COMPILER" > "$WORK/app/tinox.toml" <<'PY'
import json, sys
release = json.load(open(sys.argv[1]))
print(f'[package]\ncompiler = "{sys.argv[2]}"\nname = "stack-consumer"\nversion = "0.1.0"')
for p in release["packages"]:
    print(f'\n[[dependencies]]\ngroup = "{p["group"]}"\nartifactId = "{p["name"]}"\nversion = "{p["version"]}"')
PY
printf 'class Main\n{\n    fnc main() -> Int32\n    {\n        return 0\n    }\n}\n' > "$WORK/app/src/Main.tnx"
cd "$WORK/app"

export TINOX_HOME=$WORK/home-cold
"$TINOX" install
cp tinox.lock "$WORK/lock.first"
echo "--- warm cache, --frozen"
"$TINOX" install --frozen
cmp tinox.lock "$WORK/lock.first"
echo "--- empty cache, --frozen"
export TINOX_HOME=$WORK/home-clean
"$TINOX" install --frozen
cmp tinox.lock "$WORK/lock.first"
echo "frozen stack install reproduced $(grep -c 'artifactId:' tinox.lock) pinned packages; tinox.lock unchanged"
