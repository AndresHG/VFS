"""Tests for draft_release.py. Run: python3 -m unittest discover -s scripts -p "test_*.py" """

import contextlib
import io
import os
import unittest
from unittest import mock

import draft_release

OTHER = {"tagName": "v0.1.0", "isDraft": False}
DRAFT = {"tagName": "v0.2.0", "isDraft": True}
PUBLISHED = {"tagName": "v0.2.0", "isDraft": False}


class DraftRelease(unittest.TestCase):
    def run_main(self, releases, tag_sha="abc"):
        """The `gh release` command that changes something, with GitHub's answers faked."""
        calls = []

        def gh(*args):
            calls.append(args)
            if args[0] == "api":  # the short `commits/tags/…` fails for an annotated tag
                self.assertEqual(args[1], "repos/o/r/commits/refs/tags/v0.2.0")
            return {"api": tag_sha + "\n", "release": draft_release.json.dumps(releases)}[args[0]]

        env = {"GITHUB_REPOSITORY": "o/r", "GITHUB_SHA": "abc"}
        with mock.patch.object(draft_release, "gh", gh), mock.patch.dict(os.environ, env), \
                contextlib.redirect_stdout(io.StringIO()):
            try:
                draft_release.main(["v0.2.0", "a.exe", "latest.json"])
            except SystemExit as stop:
                self.assertEqual(len(calls), 2, "nothing was changed")
                return str(stop)
        return calls[-1]

    def test_the_first_attempt_creates_a_draft(self):
        call = self.run_main([OTHER])
        self.assertEqual(call[:3], ("release", "create", "v0.2.0"))
        self.assertIn("--draft", call)
        self.assertEqual(call[-2:], ("a.exe", "latest.json"))

    def test_another_attempt_completes_the_same_draft(self):
        self.assertEqual(
            self.run_main([DRAFT, OTHER]),
            ("release", "upload", "v0.2.0", "--clobber", "a.exe", "latest.json"),
        )

    def test_a_published_release_is_never_changed(self):
        self.assertIn("already published", self.run_main([PUBLISHED, OTHER]))
        self.assertIn("already published", self.run_main([DRAFT, PUBLISHED]))

    def test_builds_of_a_tag_that_moved_are_refused(self):
        self.assertIn("is now at def", self.run_main([OTHER], tag_sha="def"))


if __name__ == "__main__":
    unittest.main()
