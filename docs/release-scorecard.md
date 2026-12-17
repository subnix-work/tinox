# Release scorecard and independent review (#831)

A release candidate is scored by a reviewer against a fixed, versioned rubric. The score is a
**quality target, not a release gate**: a candidate that reaches the target still has to pass every
mandatory release gate (#832), and a candidate that fails a gate is not released whatever its score.

The rubric and the validator live in `scripts/release_scorecard.py`; this document is the
procedure. A scorecard is a TOML file under `docs/releases/scorecards/<version>.toml`.

```sh
python3 scripts/release_scorecard.py docs/releases/scorecards/<version>.toml   # exit 0: target reached
```

## Rubric (version 1)

| Area | Weight | Covers |
|---|---:|---|
| specification | 10 % | normative language reference, conformance fixtures (#769, #770) |
| frontend | 10 % | parser, type checker, diagnostics, LSP agreement |
| llvm | 10 % | lowering, IR verification, optimisation correctness |
| runtime | 10 % | collectors, memory, I/O, C ABI |
| concurrency | 10 % | tasks, executors, channels, cancellation |
| libraries | 10 % | core and extended stdlib contracts |
| packages | 8 % | registry, lockfile, reproducibility, compatibility |
| security | 10 % | findings, review, hardening, dependency inventory |
| performance | 7 % | benchmarks against baselines, regressions |
| qa | 6 % | test depth, CI coverage, fuzzing, endurance |
| tooling | 4 % | CLI, editors, debugger, docs generation |
| architecture | 5 % | module boundaries, maintainability of the compiler |

The weights are whole percentages summing to 100. Changing a weight or an area is a new rubric
version; scorecards always name the version they were written against.

## Score anchors

Each area is scored from 0 to 10; decimals are allowed.

| Score | Meaning |
|---:|---|
| 10 | Complete, independently verified, no known gaps. |
| 8 | Production quality: documented contracts, verified against independent systems, only minor known gaps with issues. |
| 6 | Works for the supported stack, but with known gaps in verification or documentation that a user can hit. |
| 4 | Partially implemented or verified only by self-consistent tests. |
| 2 | Experimental: present but not dependable. |
| 0 | Missing, or contradicted by evidence. |

Scores between anchors are interpolated. A score must follow from the linked evidence, not from
intent or plans.

## Evidence

Every area needs at least one evidence link: a CI run, a test, a benchmark report, an issue, a
document at a fixed commit. Links must point at immutable content for the scored commit (a commit
SHA, a run id, a release asset), not at a moving branch. The validator rejects an area without
evidence; it cannot judge whether evidence is adequate, which is the reviewer's responsibility.

Separate in the evidence and notes what was **measured**, what was **observed in the source** and
what is **assumed**. Every assumption that could change a score belongs in `assumptions` (an empty
list when there are none), so a later review can resolve it.

## Reviewer independence

- `reviewer.independence` states the reviewer's relationship to the change authors and the project.
  A reviewer who authored or approved a substantial part of the scored changes is not independent
  for those areas and says so.
- `reviewer.conflicts` lists every conflict of interest (employment, funding, authorship of the
  areas being scored); it is an empty list only when there is none.
- An area scored by a non-independent reviewer must name that in its evidence notes; it counts
  towards the score, but #833 requires an independent reviewer for the whole card.

## Decision

The decision uses the **unrounded** weighted score: `sum(weight × score) / 100`, computed exactly
(no binary floating point). The target is **8.7**. A card at 8.6995 does not reach it, even though
it would print as 8.7 rounded.

## Worked example: the audit baseline

`docs/releases/scorecards/example-audit-baseline.toml` reproduces the 6.1 baseline from the scores
6, 7, 7, 6, 5, 6, 5, 5, 7, 8, 7 and 5 (in rubric order):

```
(10·6 + 10·7 + 10·7 + 10·6 + 10·5 + 10·6 + 8·5 + 10·5 + 7·7 + 6·8 + 4·7 + 5·5) / 100 = 610 / 100 = 6.1
```

`tests/release_scorecard_test.py` checks this example, the rubric weights, and that missing
evidence, unassessed or unknown areas, out-of-range scores, invalid weights and a missing
independence statement are rejected.

## Scorecard format

```toml
rubric_version = 1
assumptions = []                  # unresolved assumptions that could change a score

[release]
version = "3.0.0"
commit = "<full SHA of the candidate>"

[reviewer]
name = "<name>"
independence = "<relationship to the authors and the project>"
conflicts = []

[areas.specification]
score = 8.5
evidence = ["https://github.com/subnix-work/tinox/actions/runs/<id>", "..."]
# ... one table per rubric area
```
