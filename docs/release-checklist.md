# Release candidate checklist (#832)

Ordinary development is unchanged: feature branches merge into `develop` once `make check` is green,
and `develop` merges into `main` by PR. This checklist applies only when a candidate is **approved
as a stable release**. It is enforced by `scripts/release_gate.py` against an evidence file
(`docs/releases/evidence/<version>.toml`, see `TEMPLATE.toml` next to it).

```sh
python3 scripts/release_gate.py docs/releases/evidence/<version>.toml   # exit 0 only when approved
```

## Mandatory gates

All of them must be recorded as `pass` **for the candidate commit**:

| Gate | Evidence |
|---|---|
| `make_check` | `make check` green on the candidate |
| `conformance` | full normative conformance suite (#770) |
| `native_x86_64`, `native_arm64` | native Linux release lanes, no skipped mandatory test (#830); release binaries built with `tinox build --qualify`, their `*.toolchain.json` records attached (#796, `docs/llvm-toolchain.md`) |
| `artifacts_verified` | reproducible, verified artifacts (#813); `release_manifest.py verify --strict --registry` |
| `docs_current` | reference docs and per-version package doc pages for every published package |
| `service_acceptance` | reference services (#825, #826, #827) |
| `concurrency_repetitions` | repeated concurrency qualification lane (#802) |
| `sanitizers` | sanitizer and checked-runtime jobs (#816) |
| `endurance` | 72-hour endurance report (#829) |
| `dependency_review` | `dependency_inventory.py` inventory, advisories and `policy --release` on x86-64 and ARM64, compared with the previous release's inventory (#814, `docs/dependency-review.md`) |
| `security_signoff` | pre-release security review sign-off (#818) |
| `performance_comparison` | comparison against the previous release (#819) |

In addition:

- zero unresolved critical correctness and security findings;
- no unexplained performance regression;
- a valid reviewed scorecard (#831, `docs/release-scorecard.md`) for the same commit that reaches 8.7.

## What blocks

- A gate that is **absent**, **skipped**, **failed** or has any status other than `pass`.
- A **stale** result: recorded for another commit than the candidate.
- **Mutable** evidence: every link must contain the candidate SHA, a CI run id, a release asset or an
  image digest, never a moving branch.
- A missing finding count or regression list (unknown is not zero).
- A scorecard that is missing, invalid, for another commit or below the target.

The numeric score never compensates for a gate: a candidate scoring 10 with one missing gate is not
approved. `tests/release_gate_test.py` exercises the approved case and each blocking case.
