# Dependency inventory and advisory review

`scripts/dependency_inventory.py` records what a Tinox build depends on and checks it against
public advisories (#814). The weekly `deep-checks` workflow runs it on x86-64 and ARM64.
Release qualification runs the same steps with `--release` (`dependency_review` gate,
`docs/release-checklist.md`).

```sh
cargo build --release -p tinox
python3 scripts/dependency_inventory.py inventory --binary target/release/tinox \
    --binary path/to/compiled-service --image debian:trixie-slim --release 3.0.0 --out inventory.json
python3 scripts/dependency_inventory.py diff previous-release/inventory.json inventory.json
python3 scripts/dependency_inventory.py advisories --inventory inventory.json --out advisories.json
python3 scripts/dependency_inventory.py policy --inventory inventory.json --advisories advisories.json --release
```

## Inventory

The inventory is JSON (`schema: 1`) tied to the build. It records:

- the release, commit and architecture;
- the SHA-256 of every inventoried binary and of `Cargo.lock`;
- every Rust crate with its version, source and checksum;
- the native libraries each binary loads (`ldd`), with the owning distribution package and version where `pacman` or `dpkg` knows it;
- optionally, a container image's ID, repository digests, architecture and layer digests.

Inventory both the compiler and a compiled service. They load different native libraries: a
service links `libgc`, `zlib` and OpenSSL, plus database clients when configured. A part that
cannot be determined is recorded as `unavailable` with a reason, never left out: a missing
binary, failing `ldd`, no Docker or an unknown image.

`diff` compares two inventories (crates added, removed or changed; native libraries by
soname and package version). Run it against the previous release's inventory before release.

## Advisories

`advisories` queries [OSV](https://osv.dev) for every registry crate. Only crate names and
versions from the public `Cargo.lock` are sent. Severity comes from the CVSS v3 vector (base
score computed locally) or from the database's severity label. RustSec notices such as
"unmaintained" are classified `informational`. Native libraries and container layers are
listed under `unchecked`, because OSV does not cover the distribution packages; track them
through the base image's distribution advisories.

If the advisory data cannot be fetched, or the response does not match the inventory, the
result is `status: "unavailable"` with the error. It is never an empty, clean list. `--source
FILE` reads a saved OSV-format response instead (used by the tests).

## Policy

`policy` qualifies a build or blocks it:

| Condition | Scheduled run | `--release` |
|---|---|---|
| unresolved critical finding (CVSS ≥ 9.0) | blocks | blocks |
| finding without any severity, not excepted | noted as untriaged | blocks |
| high, medium, low or informational finding | does not block | does not block |
| advisory data unavailable | noted | blocks |
| inventory missing | noted | blocks |
| exception expired or missing a field | blocks | blocks |

An unrated finding blocks a release because it cannot be ruled out as critical. Triage it by
upgrading the dependency or by recording an exception.

## Exceptions

Accepted findings live in `security/advisory-exceptions.toml`. Each `[[exception]]` needs:

- `id`: the advisory ID or any alias;
- `owner`: who re-evaluates it;
- `expires`: the date by which to re-evaluate;
- `issue`: the tracking issue;
- `reason`.

An expired entry or one missing a field blocks qualification, so an acceptance cannot
silently outlive its review. Keep reasons non-sensitive. If the assessment shows how Tinox
itself is exploitable, handle it privately under [SECURITY.md](../SECURITY.md), reference
only the private tracking ID, and publish details after the fix.

`tests/dependency_inventory_test.py` contains the synthetic policy fixtures:

- an unresolved critical finding blocks;
- an owned, unexpired exception accepts it, also by alias;
- an expired exception blocks, and so does one without an owner;
- unavailable data and a missing inventory block a release.

## First run

The first run, on 2026-12-17, found two critical public advisories in `zip` 2.4.2, the crate
used to extract `url` dependency packages. It was upgraded to 9.0.5 (Bug 538, #924), which also
removed `zstd`/`zstd-safe` and two native libraries from the compiler.

Six unrated advisories remain, in `rustls-webpki`, `serde_json`, `url` and `webpki-roots`.
They need triage before the next release.
