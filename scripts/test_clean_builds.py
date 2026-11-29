"""clean_builds: stale build folders go, busy or recent ones stay, the cap evicts oldest first."""

import os
import tempfile
import time
import unittest
from pathlib import Path

import clean_builds

DAY = 86400
GB = clean_builds.GB


def make_target(root, name="target", age_days=0.0):
    """A fake build folder with a profile, a Cargo lock file and every mtime `age_days` old."""
    d = Path(root) / name
    (d / "debug" / "deps").mkdir(parents=True)
    (d / "debug" / ".cargo-lock").write_bytes(b"")
    (d / "debug" / "deps" / "libx.rlib").write_bytes(b"x" * 1024)
    t = time.time() - age_days * DAY
    for p in [d, *d.rglob("*")]:
        os.utime(p, (t, t))
    return d


class PlanTest(unittest.TestCase):
    now = 1_000 * DAY

    def info(self, name, age_days, size_gb, busy=False):
        return (Path(name), self.now - age_days * DAY, size_gb * GB, busy)

    def test_stale_goes_recent_stays(self):
        dirs = [self.info("old", 5, 1), self.info("fresh", 1, 1)]
        doomed = clean_builds.plan(dirs, self.now, 3, 100 * GB)
        self.assertEqual([p for p, _ in doomed], [Path("old")])

    def test_cap_evicts_least_recently_used_first(self):
        dirs = [self.info("a", 2, 10), self.info("b", 1, 10), self.info("c", 0.5, 10)]
        doomed = clean_builds.plan(dirs, self.now, 3, 15 * GB)
        self.assertEqual([p for p, _ in doomed], [Path("a"), Path("b")])

    def test_busy_or_active_folder_is_never_deleted(self):
        dirs = [self.info("building", 30, 50, busy=True), self.info("just-used", 0.01, 50)]
        self.assertEqual(clean_builds.plan(dirs, self.now, 3, 10 * GB), [])

    def test_busy_folders_count_toward_the_cap(self):
        dirs = [self.info("building", 0, 30, busy=True), self.info("idle", 1, 20)]
        doomed = clean_builds.plan(dirs, self.now, 3, 40 * GB)
        self.assertEqual([p for p, _ in doomed], [Path("idle")])


class CleanTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_deletes_stale_target_dirs_and_keeps_sources(self):
        old = make_target(self.root, "target", age_days=10)
        extra = make_target(self.root, "target-bench", age_days=10)
        fresh_root = self.root / "wt"
        fresh_root.mkdir()
        fresh = make_target(fresh_root, age_days=0)
        (self.root / "src").mkdir()
        roots = [self.root, fresh_root]
        deleted = clean_builds.clean(roots, 3, 100 * GB, False, log=lambda _: None)
        self.assertEqual(sorted(deleted), sorted([old, extra]))
        self.assertTrue(fresh.exists())
        self.assertTrue((self.root / "src").exists())

    def test_dry_run_deletes_nothing(self):
        old = make_target(self.root, age_days=10)
        self.assertEqual(clean_builds.clean([self.root], 3, 100 * GB, True, log=lambda _: None), [])
        self.assertTrue(old.exists())

    def test_folder_whose_cargo_lock_is_held_stays(self):
        old = make_target(self.root, age_days=10)
        with open(old / "debug" / ".cargo-lock", "a+b") as held:
            self.assertTrue(clean_builds.try_lock(held))
            deleted = clean_builds.clean([self.root], 3, 0, False, log=lambda _: None)
        self.assertEqual(deleted, [])
        self.assertTrue(old.exists())


if __name__ == "__main__":
    unittest.main()
