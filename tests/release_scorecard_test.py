"""Release scorecard rubric and validation (#831)."""
import copy
from fractions import Fraction
from pathlib import Path
import sys
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
import release_scorecard as rs  # noqa: E402

EXAMPLE = ROOT / 'docs/releases/scorecards/example-audit-baseline.toml'


def example():
    with open(EXAMPLE, 'rb') as f:
        return tomllib.load(f)


class Rubric(unittest.TestCase):
    def test_weights_are_the_versioned_rubric(self):
        self.assertEqual(list(rs.WEIGHTS.values()), [10, 10, 10, 10, 10, 10, 8, 10, 7, 6, 4, 5])
        self.assertEqual(sum(rs.WEIGHTS.values()), 100)
        rs.validate_weights(rs.WEIGHTS)

    def test_invalid_weights_are_rejected(self):
        for bad in ({**rs.WEIGHTS, 'tooling': 5}, {**rs.WEIGHTS, 'tooling': 4.0}, {**rs.WEIGHTS, 'qa': 0, 'tooling': 10}):
            with self.assertRaises(rs.ScorecardError):
                rs.validate_weights(bad)

    def test_worked_example_reproduces_the_audit_baseline(self):
        score = rs.weighted_score(example())
        self.assertEqual(score, Fraction(61, 10))
        self.assertFalse(rs.reaches(score))
        self.assertEqual([example()['areas'][a]['score'] for a in rs.WEIGHTS], [6, 7, 7, 6, 5, 6, 5, 5, 7, 8, 7, 5])

    def test_target_uses_the_unrounded_score(self):
        card = example()
        for area in rs.WEIGHTS:
            card['areas'][area]['score'] = 8.7
        self.assertTrue(rs.reaches(rs.weighted_score(card)))
        card['areas']['architecture']['score'] = 8.69  # 8.6995: would round to 8.7, must not count
        self.assertEqual(rs.weighted_score(card), Fraction('8.6995'))
        self.assertFalse(rs.reaches(rs.weighted_score(card)))


class Validation(unittest.TestCase):
    def assert_problem(self, card, fragment):
        problems = rs.validate(card)
        self.assertTrue(any(fragment in p for p in problems), problems)
        with self.assertRaises(rs.ScorecardError):
            rs.weighted_score(card)

    def test_missing_evidence_is_rejected(self):
        card = example()
        card['areas']['security']['evidence'] = []
        self.assert_problem(card, 'security: at least one evidence link')
        card['areas']['security']['evidence'] = ['  ']
        self.assert_problem(card, 'security: at least one evidence link')

    def test_unassessed_or_unknown_area_is_rejected(self):
        card = example()
        del card['areas']['qa']
        self.assert_problem(card, 'area qa is not assessed')
        card = example()
        card['areas']['vibes'] = {'score': 10, 'evidence': ['x']}
        self.assert_problem(card, "unknown area 'vibes'")

    def test_score_range_and_type(self):
        for bad in (11, -1, '7', True, float('nan')):
            card = example()
            card['areas']['llvm']['score'] = bad
            self.assert_problem(card, 'llvm: score must be a number from 0 to 10')

    def test_reviewer_independence_and_conflicts_are_required(self):
        card = example()
        card['reviewer']['independence'] = ''
        self.assert_problem(card, 'reviewer.independence')
        card = example()
        del card['reviewer']['conflicts']
        self.assert_problem(card, 'reviewer.conflicts')
        card = example()
        del card['assumptions']
        self.assert_problem(card, 'assumptions must be a list')

    def test_rubric_version_and_release_identity(self):
        card = copy.deepcopy(example())
        card['rubric_version'] = 2
        self.assert_problem(card, 'rubric_version must be 1')
        card = example()
        card['release']['commit'] = ''
        self.assert_problem(card, 'release.commit is missing')


class Cli(unittest.TestCase):
    def test_exit_status(self):
        self.assertEqual(rs.main([str(EXAMPLE)]), 1)
        self.assertEqual(rs.main([str(EXAMPLE), '--target', '6.1']), 0)


if __name__ == '__main__':
    unittest.main()
