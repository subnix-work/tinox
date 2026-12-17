"""Release candidate gate validator (#832)."""
import copy
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
import release_gate as rg  # noqa: E402
import release_scorecard as rs  # noqa: E402

COMMIT = 'a' * 40
RUN = 'https://github.com/subnix-work/tinox/actions/runs/123'


def scorecard_toml(score, commit=COMMIT):
    areas = ''.join(f'[areas.{a}]\nscore = {score}\nevidence = ["{RUN}"]\n' for a in rs.WEIGHTS)
    return (f'rubric_version = 1\nassumptions = []\n[release]\nversion = "3.0.0"\ncommit = "{commit}"\n'
            f'[reviewer]\nname = "r"\nindependence = "not an author"\nconflicts = []\n{areas}')


class Gate(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.root = Path(self.dir.name)
        (self.root / 'card.toml').write_text(scorecard_toml(9))

    def tearDown(self):
        self.dir.cleanup()

    def evidence(self):
        return dict(
            candidate=dict(version='3.0.0', commit=COMMIT),
            gates={g: dict(status='pass', commit=COMMIT, evidence=[RUN]) for g in rg.GATES},
            findings=dict(critical_correctness=0, critical_security=0),
            performance=dict(unexplained_regressions=[]),
            scorecard='card.toml',
        )

    def problems(self, ev):
        return rg.check(ev, root=self.root)

    def assert_blocked(self, ev, fragment):
        problems = self.problems(ev)
        self.assertTrue(any(fragment in p for p in problems), problems)

    def test_complete_evidence_is_approved(self):
        self.assertEqual(self.problems(self.evidence()), [])

    def test_absent_skipped_failed_and_stale_gates_block(self):
        ev = self.evidence()
        del ev['gates']['endurance']
        self.assert_blocked(ev, 'endurance: absent')
        for status in ('skipped', 'fail', None):
            ev = self.evidence()
            ev['gates']['sanitizers']['status'] = status
            self.assert_blocked(ev, 'sanitizers: status is')
        ev = self.evidence()
        ev['gates']['native_arm64']['commit'] = 'b' * 40
        self.assert_blocked(ev, 'native_arm64: result is for commit')

    def test_a_passing_score_does_not_compensate_for_a_missing_gate(self):
        (self.root / 'card.toml').write_text(scorecard_toml(10))
        ev = self.evidence()
        del ev['gates']['security_signoff']
        self.assertEqual(len(self.problems(ev)), 1)
        self.assert_blocked(ev, 'security_signoff: absent')

    def test_mutable_or_missing_evidence_blocks(self):
        ev = self.evidence()
        ev['gates']['docs_current']['evidence'] = ['https://github.com/subnix-work/tinox/blob/main/docs.html']
        self.assert_blocked(ev, 'docs_current: evidence must be immutable')
        ev['gates']['docs_current']['evidence'] = [f'https://github.com/subnix-work/tinox/blob/{COMMIT}/docs.html']
        self.assertEqual(self.problems(ev), [])
        ev['gates']['docs_current']['evidence'] = []
        self.assert_blocked(ev, 'docs_current: no evidence link')

    def test_findings_and_regressions_block(self):
        ev = self.evidence()
        ev['findings']['critical_security'] = 1
        self.assert_blocked(ev, 'findings.critical_security: 1 unresolved')
        ev = self.evidence()
        del ev['findings']['critical_correctness']
        self.assert_blocked(ev, 'findings.critical_correctness must be recorded')
        ev = self.evidence()
        ev['performance']['unexplained_regressions'] = ['json p99 +12%']
        self.assert_blocked(ev, 'unexplained regressions')

    def test_scorecard_below_target_invalid_or_for_another_commit_blocks(self):
        (self.root / 'card.toml').write_text(scorecard_toml(8))
        self.assert_blocked(self.evidence(), 'does not reach 8.7')
        (self.root / 'card.toml').write_text(scorecard_toml(9, commit='c' * 40))
        self.assert_blocked(self.evidence(), 'scorecard is for commit')
        (self.root / 'card.toml').write_text(scorecard_toml(9).replace('independence = "not an author"', 'independence = ""'))
        self.assert_blocked(self.evidence(), 'is invalid')
        ev = self.evidence()
        ev['scorecard'] = 'missing.toml'
        self.assert_blocked(ev, 'does not exist')

    def test_candidate_identity_and_unknown_gates(self):
        ev = copy.deepcopy(self.evidence())
        ev['candidate']['commit'] = 'abc'
        self.assert_blocked(ev, 'full 40-character commit SHA')
        ev = self.evidence()
        ev['gates']['vibes'] = dict(status='pass', commit=COMMIT, evidence=[RUN])
        self.assert_blocked(ev, "unknown gate 'vibes'")


if __name__ == '__main__':
    unittest.main()
