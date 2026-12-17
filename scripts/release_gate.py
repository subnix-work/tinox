#!/usr/bin/env python3
"""Release candidate approval: every mandatory gate must have passed for the candidate (#832).

An evidence file (docs/releases/evidence/<version>.toml) names the candidate commit, one result per
mandatory gate and the reviewed scorecard (#831). Approval needs ALL of:

* every mandatory gate present with status "pass" -- absent, skipped, failed or unknown blocks;
* every gate's result recorded for the candidate commit (a result for another commit is stale) and
  linked to immutable evidence (a URL or path that contains a run id or a commit SHA);
* zero unresolved critical correctness or security findings, zero unexplained performance regressions;
* a valid scorecard for the same candidate that reaches the target.

A passing score never compensates for a missing or failed gate. Ordinary development (`make check`,
develop -> main PRs) is unaffected: this runs only when approving a release candidate.

usage: release_gate.py EVIDENCE.toml
"""
import argparse
from pathlib import Path
import re
import sys
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import release_scorecard  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]

# gate id -> what it proves. Order is the checklist order (docs/release-checklist.md).
GATES = {
    'make_check': 'make check green on the candidate',
    'conformance': 'full normative conformance suite (#770)',
    'native_x86_64': 'native Linux x86-64 release lane (#830)',
    'native_arm64': 'native Linux ARM64 release lane (#830)',
    'artifacts_verified': 'reproducible, verified release artifacts (#813) and release_manifest.py verify --strict --registry',
    'docs_current': 'documentation and per-version package doc pages current',
    'service_acceptance': 'reference services accepted (#825, #826, #827)',
    'concurrency_repetitions': 'repeated concurrency qualification lane (#802)',
    'sanitizers': 'sanitizer and checked-runtime jobs (#816)',
    'endurance': '72-hour release candidate endurance run (#829)',
    'dependency_review': 'dependency inventory and advisory policy with --release, both architectures (#814)',
    'security_signoff': 'pre-release security review sign-off (#818)',
    'performance_comparison': 'performance comparison against the previous release (#819)',
}
SHA = re.compile(r'\b[0-9a-f]{40}\b')
RUN_ID = re.compile(r'/actions/runs/\d+|/releases/download/|@sha256:[0-9a-f]{64}')


def immutable(link, commit):
    """A link pins content: it names the candidate commit, a CI run id, a release asset or a digest."""
    return isinstance(link, str) and (commit in link or bool(RUN_ID.search(link)))


def check(evidence, root=ROOT):
    """Returns the blocking problems (empty means the candidate may be approved)."""
    problems = []
    candidate = evidence.get('candidate', {})
    commit = candidate.get('commit', '')
    version = candidate.get('version', '')
    if not isinstance(commit, str) or not SHA.fullmatch(commit):
        problems.append('candidate.commit must be a full 40-character commit SHA')
        commit = '<missing>'
    if not isinstance(version, str) or not version:
        problems.append('candidate.version is missing')

    gates = evidence.get('gates', {})
    for gate in gates:
        if gate not in GATES:
            problems.append(f'unknown gate {gate!r}')
    for gate, meaning in GATES.items():
        result = gates.get(gate)
        if result is None:
            problems.append(f'{gate}: absent ({meaning})')
            continue
        status = result.get('status')
        if status != 'pass':
            problems.append(f'{gate}: status is {status!r}, a mandatory gate must be "pass" ({meaning})')
        if result.get('commit') != commit:
            problems.append(f'{gate}: result is for commit {result.get("commit")!r}, not the candidate (stale)')
        links = result.get('evidence')
        if not isinstance(links, list) or not links:
            problems.append(f'{gate}: no evidence link')
        elif not all(immutable(link, commit) for link in links):
            problems.append(f'{gate}: evidence must be immutable (candidate SHA, CI run id, release asset or digest): {links}')

    findings = evidence.get('findings', {})
    for key in ('critical_correctness', 'critical_security'):
        n = findings.get(key)
        if not isinstance(n, int) or isinstance(n, bool):
            problems.append(f'findings.{key} must be recorded as a count')
        elif n != 0:
            problems.append(f'findings.{key}: {n} unresolved critical finding(s)')
    regressions = evidence.get('performance', {}).get('unexplained_regressions')
    if not isinstance(regressions, list):
        problems.append('performance.unexplained_regressions must be recorded as a list')
    elif regressions:
        problems.append(f'performance: unexplained regressions {regressions}')

    scorecard = evidence.get('scorecard')
    if not isinstance(scorecard, str) or not scorecard:
        problems.append('scorecard: no reviewed scorecard linked')
    else:
        path = (root / scorecard) if not Path(scorecard).is_absolute() else Path(scorecard)
        try:
            with open(path, 'rb') as f:
                card = tomllib.load(f)
            score = release_scorecard.weighted_score(card)
            if card['release']['commit'] != commit:
                problems.append(f'scorecard is for commit {card["release"]["commit"]!r}, not the candidate')
            if not release_scorecard.reaches(score):
                problems.append(f'scorecard: weighted score {float(score)} does not reach {release_scorecard.TARGET}')
        except FileNotFoundError:
            problems.append(f'scorecard {scorecard} does not exist')
        except (release_scorecard.ScorecardError, tomllib.TOMLDecodeError) as e:
            problems.append(f'scorecard {scorecard} is invalid: {e}')
    return problems


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('evidence')
    args = parser.parse_args(argv)
    with open(args.evidence, 'rb') as f:
        evidence = tomllib.load(f)
    problems = check(evidence)
    if problems:
        print(f'release candidate NOT approved ({len(problems)} blocking problem(s)):', file=sys.stderr)
        for p in problems:
            print(f'  - {p}', file=sys.stderr)
        return 1
    print(f'release candidate {evidence["candidate"]["version"]} ({evidence["candidate"]["commit"]}) approved: '
          f'all {len(GATES)} mandatory gates passed')
    return 0


if __name__ == '__main__':
    sys.exit(main())
