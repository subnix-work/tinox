# Build configuration in tinox.toml

The CLI uses the typed manifest in `crates/tinox/src/pm.rs`. Project mode searches
upward from the current directory. An explicit source path selects the manifest
nearest the resolved file for native compilation and the implicit output name.
The output stays in the caller's directory. Use `-o` or `--output` to choose a path.

- `[package] entry` is the project entry. When omitted, the candidates are
  `src/Main.tnx` and `src/main.tnx` in that order. A configured missing file is an error.
- The package name is a single filename. A build without a package name defaults
  to the source file stem. Docker retains its fallback name `app`.
- Build mode and explicit output are CLI options. The historical `[build]`
  table is preserved as unrelated data. Its `entry` and `output` keys have no
  effect on the CLI.
- `[native]` accepts arrays of strings for `libs`, `lib_dirs`, `objects`, `sources`,
  `rpath`, `pkg_config` and `cflags`. Paths and relative compiler includes resolve
  from the manifest directory. Loader paths starting with `$` are kept verbatim.
  Each supplied `[native.test]` list replaces the matching list only for test
  executables. An empty list clears it. Missing lists inherit their base values.
- `[docker]` accepts string settings `image`, `builder` and `base`, string arrays
  `extra_packages` and `include`, a nonnegative integer `uid` and an integer
  array `ports` with values from 1 to 65535. Default UID is 10001. A UID of
  zero explicitly selects root. The ports describe exposure in the image.
  They do not configure listeners.
- Use TOML arrays, literal or basic strings and comments. Correct duplicate
  assignments, unknown Docker or native keys and values of the wrong type
  before building. For example, change `ports = ["8080"]` to `ports = [8080]`.
  See [service settings](compiler-explain.md) for database, metrics, startup and dev.

## Reader inventory

| Owner | Inputs and boundary |
|---|---|
| Package manager and language server | `pm::parse_manifest` and `read_manifest` deserialize the full document. The compiler supplies its tracked file reader. The library used by the language server reads from disk. The writer edits the original TOML document and matches existing repository and dependency tables by ID or coordinate. |
| CLI driver, debugger and API tools | `main.rs`, `native.rs`, `dap.rs`, `i18n.rs` and `describe.rs` use the package model or the shared entry helper. The Docker staging code checks the parsed dependency list. `dockerfile.rs` renders plans without parsing TOML. |
| Complexity checker | `main.rs::read_analysis_config` and `parse_analysis_config` still scan `[analysis]` separately from the working directory. This is a remaining parser with its own limits and diagnostics. Do not assume it supports all TOML spellings. |
| Release and documentation tooling | `scripts/publish-stdlib.py`, `reference.py`, `website.py` and `check-workspace-stdlib.sh` use Python `tomllib`. `set_compiler_version.py` edits version literals in source templates and manifests. It is a text transformation. |
| Eclipse integration | `editors/eclipse/tinox-eclipse/src/tinox/eclipse/TinoxToml.java` reads import metadata independently in the Java wizard. The compiler still validates actual builds. |
| Integration and benchmark fixtures | `crates/tinox/tests/common/mod.rs` and suite-local module-version helpers scan controlled package fixtures. `scripts/check-observability-amqp.py` scans module versions. `benchmarks/executor_db/run.py` substitutes parameters in its own template. These helpers do not select settings for CLI builds. |

`tinox.overrides.yaml`, `tinox.lock`, environment variables, runtime application
properties and the build cache's `manifest.yaml` have their own formats and owners.
They are outside the TOML document. Fixture generators, archive copies and tools
that only check for a manifest's existence do not interpret its settings.

## Toolchain checks

The LLVM verifier, the development fallback without `opt` and release qualification builds
(`tinox build --qualify`, toolchain record) are described in [llvm-toolchain.md](llvm-toolchain.md).
