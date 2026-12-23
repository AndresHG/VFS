"""Tests for rerun_unacquired.py. Run: python3 -m unittest discover -s scripts -p "test_*.py" """

import unittest

import rerun_unacquired as rerun

NO_MACHINE = "The job was not acquired by Runner of type hosted even after multiple attempts"
SHORT = "Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times."


def run(attempt=1, head="o/r"):
    return {"id": 7, "run_attempt": attempt, "head_branch": "feat/x",
            "repository": {"full_name": "o/r"}, "head_repository": {"full_name": head}}


def decide(mac, why, windows="success", newest=7, **kw):
    jobs = [{"id": 1, "name": "test (windows-latest)", "conclusion": windows},
            {"id": 2, "name": "test (macos-latest)", "conclusion": mac}]
    return rerun.decide(run(**kw), jobs, {1: [], 2: [why, SHORT]}, newest)[0]


class Decide(unittest.TestCase):
    def test_a_job_no_machine_took_runs_again_twice_at_most(self):
        self.assertTrue(decide("cancelled", NO_MACHINE))
        self.assertTrue(decide("cancelled", NO_MACHINE, attempt=2))
        self.assertFalse(decide("cancelled", NO_MACHINE, attempt=3))

    def test_a_failure_or_another_cancel_is_left_as_it_is(self):
        self.assertFalse(decide("failure", "Process completed with exit code 1."))
        self.assertFalse(decide("cancelled", NO_MACHINE, windows="failure"))
        self.assertFalse(decide("cancelled", "The run was canceled by @someone."))
        self.assertFalse(decide("cancelled", "Canceling since a higher priority waiting request for ci-x exists"))
        self.assertFalse(decide("success", ""))

    def test_an_old_run_or_a_fork_is_left_as_it_is(self):
        self.assertFalse(decide("cancelled", NO_MACHINE, newest=8))
        self.assertFalse(decide("cancelled", NO_MACHINE, head="someone/r"))


if __name__ == "__main__":
    unittest.main()
