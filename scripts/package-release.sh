#!/usr/bin/env bash
# Builds tinox-<version>-linux-x86_64.tar.gz from the release compiler and verifies that
# TINOX_PATH=<unpacked>/core resolves core modules (#751). The stdlib root must contain
# tinox/core/<module>/ (namespace-mirroring layout, #185), i.e. core/ is a copy of
# crates/tinox-core, NOT of crates/tinox-core/tinox.
set -euo pipefail
version="${1:?usage: $0 <version>}"
root="$(cd "$(dirname "$0")/.." && pwd)"
out="${2:-$root/target}"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
pkg="$stage/tinox-$version"
mkdir -p "$pkg"
cp "$root/target/release/tinox" "$pkg/"
cp "$root/runtime/runtime.c" "$root/runtime/runtime.h" "$root/LICENSE-APACHE" "$root/LICENSE-MIT" "$root/README.md" "$pkg/"
cp -r "$root/crates/tinox-core" "$pkg/core"
rm -rf "$pkg/core/tests" "$pkg/core/target"
[ -f "$pkg/core/tinox/core/option/Option.tnx" ] || ls "$pkg/core/tinox/core/option" >/dev/null
tarball="$out/tinox-$version-linux-x86_64.tar.gz"
tar -C "$stage" -czf "$tarball" "tinox-$version"

# Sanity test: unpack elsewhere and build a core-only program against TINOX_PATH.
check="$(mktemp -d)"
trap 'rm -rf "$stage" "$check"' EXIT
tar -C "$check" -xzf "$tarball"
mkdir "$check/app"
cat > "$check/app/Main.tnx" <<'EOF'
import tinox.core.option

class Main
{
    fnc main() -> Int32
    {
        println("ok")
        return 0
    }
}
EOF
(cd "$check/app" && TINOX_CACHE_TRACE=1 TINOX_PATH="$check/tinox-$version/core" "$check/tinox-$version/tinox" run Main.tnx \
    >"$check/out" 2>"$check/err")
grep -qx ok "$check/out"
# Bug 545: the archive must use the runtime it ships, not a checkout or a system install.
grep -qF "runtime source $check/tinox-$version/runtime.c" "$check/err" || { cat "$check/err" >&2; exit 1; }
echo "$tarball"
