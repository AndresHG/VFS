"""Tests for scripts/pr_critic_verdict.py: which critic a branch needs before its PR opens."""

import os
import subprocess
import tempfile
import unittest

import pr_critic_verdict as verdict


class GateTest(unittest.TestCase):
    """VFS-62 AC-3, AC-4: a UI change also waits for the ui-critic, and its verdict lasts while
    the UI files do not change."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = tmp.name
        self.git("init", "-q")
        self.commit("apps/desktop/ui/styles.css", "a {}")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

    def git(self, *args):
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com",
                        "-c", "commit.gpgsign=false", *args], cwd=self.repo, check=True, capture_output=True)

    def commit(self, path, text):
        full = os.path.join(self.repo, path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "w", encoding="utf-8") as f:
            f.write(text)
        self.git("add", "-A")
        self.git("commit", "-q", "-m", path)

    def test_a_change_outside_the_ui_needs_only_the_pr_critic(self):
        self.commit("crates/x.rs", "fn x() {}")
        self.assertIn("No pr-critic verdict", verdict.gate_reason(self.repo))
        verdict.record(self.repo, "pass", "ok")
        self.assertIsNone(verdict.gate_reason(self.repo))

    def test_a_ui_change_needs_both_critics(self):
        self.commit("apps/desktop/ui/styles.css", "a { margin: 0 }")
        verdict.record(self.repo, "pass", "ok")
        self.assertIn("No ui-critic verdict", verdict.gate_reason(self.repo))
        verdict.record(self.repo, "block", "misaligned", ["U1=apps/desktop/ui/styles.css"], verdict.UI)
        self.assertIn("The ui-critic blocked", verdict.gate_reason(self.repo))
        verdict.record(self.repo, "pass", "ok", critic=verdict.UI)
        self.assertIsNone(verdict.gate_reason(self.repo))

    def test_the_ui_verdict_lasts_until_the_ui_changes(self):
        self.commit("apps/desktop/ui/styles.css", "a { margin: 0 }")
        verdict.record(self.repo, "pass", "ok", critic=verdict.UI)
        self.commit("crates/x.rs", "fn x() {}")
        verdict.record(self.repo, "pass", "ok")
        self.assertIsNone(verdict.gate_reason(self.repo))
        self.commit("apps/desktop/ui/styles.css", "a { margin: 1px }")
        verdict.record(self.repo, "pass", "ok")
        self.assertIn("ui-critic verdict is for another commit", verdict.gate_reason(self.repo))

    def test_each_critic_cites_its_own_checks(self):
        with self.assertRaises(SystemExit):
            verdict.parse_findings("block", ["R1=a.css"], verdict.UI)
        with self.assertRaises(SystemExit):
            verdict.parse_findings("block", ["U1=a.css"])


if __name__ == "__main__":
    unittest.main()
