#!/usr/bin/env python3
"""Release quality scorecard: validate a reviewer's scorecard and compute its weighted score (#831).

The rubric (areas, fixed weights in percent, score range) is versioned here; the procedure, score anchors and
independence rules are in docs/release-scorecard.md. The score is a quality target and never replaces the
individual release gates (#832).

usage: release_scorecard.py SCORECARD.toml [--target 8.7]
"""
import argparse
from fractions import Fraction
import math
import sys
import tomllib

RUBRIC_VERSION = 1
# Order matters: it is the order of the 6.1 audit baseline and of every report.
WEIGHTS = {
    'specification': 10,
    'frontend': 10,
    'llvm': 10,
    'runtime': 10,
    'concurrency': 10,
    'libraries': 10,
    'packages': 8,
    'security': 10,
    'performance': 7,
    'qa': 6,
    'tooling': 4,
    'architecture': 5,
}
TARGET = 8.7


class ScorecardError(ValueError):
    pass


def validate_weights(weights):
    """Weights are whole percentages of 1..100 that sum to exactly 100."""
    problems = []
    for area, w in weights.items():
        if not isinstance(w, int) or isinstance(w, bool) or not 1 <= w <= 100:
            problems.append(f'weight of {area} must be a whole percentage between 1 and 100, got {w!r}')
    total = sum(w for w in weights.values() if isinstance(w, int) and not isinstance(w, bool))
    if total != 100:
        problems.append(f'weights must sum to 100 percent, got {total}')
    if problems:
        raise ScorecardError('; '.join(problems))


def _text(value):
    return isinstance(value, str) and value.strip() != ''


def validate(card, weights=WEIGHTS):
    """Returns the list of problems with a parsed scorecard (empty when it is complete and well-formed)."""
    validate_weights(weights)
    problems = []
    if card.get('rubric_version') != RUBRIC_VERSION:
        problems.append(f'rubric_version must be {RUBRIC_VERSION}, got {card.get("rubric_version")!r}')
    release = card.get('release', {})
    for key in ('version', 'commit'):
        if not _text(release.get(key)):
            problems.append(f'release.{key} is missing')
    reviewer = card.get('reviewer', {})
    if not _text(reviewer.get('name')):
        problems.append('reviewer.name is missing')
    if not _text(reviewer.get('independence')):
        problems.append('reviewer.independence (statement of independence) is missing')
    if not isinstance(reviewer.get('conflicts'), list):
        problems.append('reviewer.conflicts must be a list (empty when there are none)')
    if not isinstance(card.get('assumptions'), list):
        problems.append('assumptions must be a list of unresolved assumptions (empty when there are none)')
    areas = card.get('areas', {})
    for area in areas:
        if area not in weights:
            problems.append(f'unknown area {area!r}')
    for area in weights:
        entry = areas.get(area)
        if entry is None:
            problems.append(f'area {area} is not assessed')
            continue
        score = entry.get('score')
        if not isinstance(score, (int, float)) or isinstance(score, bool) or not math.isfinite(score) or not 0 <= score <= 10:
            problems.append(f'{area}: score must be a number from 0 to 10, got {score!r}')
        evidence = entry.get('evidence')
        if not isinstance(evidence, list) or not evidence or not all(_text(e) for e in evidence):
            problems.append(f'{area}: at least one evidence link is required')
    return problems


def weighted_score(card, weights=WEIGHTS):
    """The exact, unrounded weighted score of a valid scorecard (a Fraction: no binary rounding near 8.7)."""
    problems = validate(card, weights)
    if problems:
        raise ScorecardError('; '.join(problems))
    return sum(weights[a] * Fraction(str(card['areas'][a]['score'])) for a in weights) / 100


def reaches(score, target=TARGET):
    return score >= Fraction(str(target))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('scorecard')
    parser.add_argument('--target', type=float, default=TARGET)
    args = parser.parse_args(argv)
    with open(args.scorecard, 'rb') as f:
        card = tomllib.load(f)
    try:
        score = weighted_score(card)
    except ScorecardError as e:
        print(f'invalid scorecard {args.scorecard}: {e}', file=sys.stderr)
        return 2
    for area, w in WEIGHTS.items():
        print(f'{area:14} {w:3}%  {card["areas"][area]["score"]}')
    reached = reaches(score, args.target)
    exact = f'{score.numerator}/{score.denominator}' if score.denominator != 1 else str(score.numerator)
    print(f'weighted score {float(score)} (exact {exact}, unrounded); target {args.target}: {"reached" if reached else "not reached"}')
    if card['assumptions']:
        print(f'unresolved assumptions: {len(card["assumptions"])}')
    return 0 if reached else 1


if __name__ == '__main__':
    sys.exit(main())
