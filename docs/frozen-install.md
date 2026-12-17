# Reproducible installs: `tinox install --frozen` (#809)

`tinox.lock` pins every installed package, direct and transitive. For each one it records the
coordinate, the resolved download URL and the SHA-256 of the archive. There are three ways to
install:

| Command | Use it for | What happens to `tinox.lock` |
|---|---|---|
| `tinox install` | development | Verifies the existing pins and adds pins for new dependencies. A pin whose archive changed is a hard error. |
| `tinox install --update` | an intentional refresh | Re-pins whatever the URLs currently serve. |
| `tinox install --frozen` | CI, release builds, images | Installs exactly what is pinned and never writes the lock. |

`--frozen` and `--update` together are rejected.

## Guarantees

A clean package cache and a warm one install the same locked graph. In both cases `tinox.lock`
stays byte-identical. A refresh that does not change anything also leaves the lock as it was:
existing pins keep their position.

With `--frozen`, each of the following fails the install. The lock is not touched and the
message names the coordinate:

| Situation | Message contains |
|---|---|
| no `tinox.lock` while dependencies are declared | `no tinox.lock to install from` |
| a dependency, also a transitive one, without a pin | `(missing pin)` |
| a pin nothing in the graph requires any more | `(stale pin)` |
| a `sha256` in `tinox.toml` that differs from the pin | `(stale pin)` |
| the same version now resolves to another URL | `download URL of … changed` |
| a downloaded archive that differs from the pin | `checksum mismatch` |
| a cached copy recorded from a different archive | `checksum mismatch` |
| `[[overrides]]` in `tinox.toml`, entries in `tinox.overrides.yaml`, or `local_sources` in the lock | mutable local sources |

Local overrides are mutable sources outside the lock, so a frozen install refuses them instead of
ignoring them ([local dependency workflows](local-dependencies.md)).

## Recovering by an intentional refresh

When a frozen install fails, decide whether the change is intended. If it is, refresh the lock
on a development machine and commit the result:

```sh
tinox install --frozen          # CI: error: --frozen: com.example:Leaf:1.0.0 is not pinned in tinox.lock (missing pin)
tinox install                   # adds the missing pin and keeps every existing pin as it is
git diff tinox.lock             # review: exactly the new coordinate
tinox install --frozen          # passes again
```

- **A changed URL or archive**, for example a dependency that moved to a mirror or was republished on
  purpose: `tinox install --update`. Then review the new hashes in `git diff tinox.lock` before
  committing.
- **A stale pin left over from a removed dependency**: `tinox install` without flags only adds and
  verifies pins. Delete the entry from `tinox.lock` (or the whole file, then run `tinox install`),
  then commit.

Never "fix" a checksum mismatch by editing the hash by hand. The mismatch means the bytes behind a
pinned URL changed.

## CI

`scripts/frozen_stack_consumer.sh` installs the supported service stack
([supported-stack.md](supported-stack.md), `docs/releases/<compiler>.json`) from the registry into a
throwaway consumer in three steps:

1. A normal install with an empty cache.
2. A frozen install with a warm cache.
3. A frozen install with an empty cache again (`TINOX_HOME`).

After each frozen step it compares `tinox.lock` byte for byte. The scheduled `deep-checks` workflow
runs it. `crates/tinox/tests/install_frozen.rs` covers every diagnostic above against a local HTTP
server, with one direct and one transitive package.
