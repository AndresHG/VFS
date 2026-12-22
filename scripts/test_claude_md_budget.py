"""Tests for the CLAUDE.md budget: `python3 -m unittest discover -s scripts -p "test_*.py"`."""

import pathlib
import subprocess
import tempfile
import unittest

import claude_md_budget as budget


class GrowthTest(unittest.TestCase):
    def test_a_windows_checkout_is_not_growth(self):
        """The same file with CRLF ends, as on Windows CI, passes like its LF twin (VFS-62)."""
        with tempfile.TemporaryDirectory() as folder:
            repo = pathlib.Path(folder)

            def git(*args):
                subprocess.run(["git", "-C", folder, *args], check=True, capture_output=True)

            text = b"rule\n" * 1_790  # 8950 B; its CRLF twin is 10740 B
            git("init", "-q")
            (repo / "CLAUDE.md").write_bytes(text)
            git("-c", "core.autocrlf=false", "add", ".")
            git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "base")
            git("update-ref", f"refs/remotes/{budget.GROWTH_BASE}", "HEAD")
            self.assertEqual(budget.check(repo), [])
            (repo / "CLAUDE.md").write_bytes(text.replace(b"\n", b"\r\n"))
            self.assertEqual(budget.check(repo), [])


if __name__ == "__main__":
    unittest.main()
