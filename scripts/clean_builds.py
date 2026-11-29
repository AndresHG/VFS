#!/usr/bin/env python3
"""Delete stale Rust build output in the checkout and every git worktree.

Each worktree builds into its own `target/` (and `target-*` folders made with
CARGO_TARGET_DIR), a few GB each, and nothing removes them, so a dev machine
with many worktrees fills its disk. The rules, applied to whole build folders:

  - a folder in use is never touched: Cargo holds the lock on one of its
    `.cargo-lock` files, or anything in its top two levels changed within the
    last ACTIVE_HOURS;
  - a folder unused for more than --max-age-days is deleted;
  - while all folders together exceed --cap-gb, the least recently used of the
    rest is deleted.

Everything in a build folder is rebuilt by the next `cargo build`, so deleting
a whole folder loses only build time. A shared CARGO_TARGET_DIR would save the
duplication instead, but parallel sessions would then queue on one Cargo lock.

`--auto` runs at most once per THROTTLE_HOURS, at low CPU priority, and writes
what it did to `vfs-clean-builds.log` in the shared git dir; the SessionStart
hook in .claude/settings.json calls it so. Run it by hand with --dry-run to
see what it would delete.
"""

import argparse
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

try:
    import fcntl
except ImportError:  # Windows
    fcntl = None
    import msvcrt

ACTIVE_HOURS = 1
THROTTLE_HOURS = 20
DEFAULT_MAX_AGE_DAYS = 3
DEFAULT_CAP_GB = 40
STAMP = "vfs-clean-builds.stamp"
LOG = "vfs-clean-builds.log"
GB = 1024**3


def _git(cwd, *args):
    out = subprocess.run(
        ["git", "-C", str(cwd), *args], capture_output=True, text=True, timeout=10, check=True
    )
    return out.stdout.strip()


def worktree_roots(cwd):
    """The main checkout and every worktree git knows, as paths."""
    porcelain = _git(cwd, "worktree", "list", "--porcelain")
    prefix = "worktree "
    return [Path(line[len(prefix) :]) for line in porcelain.splitlines() if line.startswith(prefix)]


def build_dirs(root):
    """`target` and `target-*` folders at a worktree root (the .gitignore patterns)."""
    try:
        entries = list(os.scandir(root))
    except OSError:
        return []
    return [
        Path(e.path)
        for e in entries
        if (e.name == "target" or e.name.startswith("target-")) and e.is_dir(follow_symlinks=False)
    ]


def _shallow(d):
    """`d`, its entries and their entries: where every build leaves a fresh mtime."""
    yield d
    try:
        children = list(os.scandir(d))
    except OSError:
        return
    for c in children:
        yield Path(c.path)
        if c.is_dir(follow_symlinks=False):
            try:
                grandchildren = list(os.scandir(c.path))
            except OSError:
                continue
            yield from (Path(g.path) for g in grandchildren)


def last_used(d):
    """Newest mtime in the top two levels of `d`; a build adds or replaces files there."""
    newest = 0.0
    for p in _shallow(d):
        try:
            newest = max(newest, p.lstat().st_mtime)
        except OSError:
            pass
    return newest


def size_bytes(d):
    """Disk use of `d`; `du` where present, a walk otherwise."""
    try:
        out = subprocess.run(["du", "-sk", str(d)], capture_output=True, text=True, timeout=300)
        if out.returncode == 0:
            return int(out.stdout.split()[0]) * 1024
    except (OSError, ValueError, IndexError, subprocess.TimeoutExpired):
        pass
    total = 0
    for top, _, files in os.walk(d):
        for f in files:
            try:
                total += os.lstat(os.path.join(top, f)).st_size
            except OSError:
                pass
    return total


def try_lock(f):
    """Take an exclusive lock on open file `f` without waiting; False when held elsewhere."""
    try:
        if fcntl:
            fcntl.flock(f.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        else:
            f.seek(0)
            msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
        return True
    except OSError:
        return False


def lock_build_dir(d):
    """Lock every `.cargo-lock` in `d` (profile and per-target folders), so no build starts
    while it is deleted. Returns the open files, or None when a build holds one."""
    held = []
    for p in _shallow(d):
        if p.name != ".cargo-lock":
            continue
        try:
            f = open(p, "a+b")
        except OSError:
            continue
        if not try_lock(f):
            f.close()
            for h in held:
                h.close()
            return None
        held.append(f)
    return held


def plan(dirs, now, max_age_days, cap_bytes):
    """Which folders to delete and why.

    `dirs` holds (path, last_used, size, busy) tuples; returns (path, reason) pairs,
    oldest first. Busy or recently used folders count toward the cap but stay."""
    active_after = now - ACTIVE_HOURS * 3600
    stale_before = now - max_age_days * 86400
    keep = [d for d in dirs if d[3] or d[1] > active_after]
    candidates = sorted((d for d in dirs if d not in keep), key=lambda d: d[1])
    doomed = [
        (d[0], f"unused {(now - d[1]) / 86400:.1f} days") for d in candidates if d[1] < stale_before
    ]
    gone = {p for p, _ in doomed}
    total = sum(d[2] for d in dirs if d[0] not in gone)
    for d in candidates:
        if total <= cap_bytes:
            break
        if d[0] in gone:
            continue
        doomed.append((d[0], f"over the {cap_bytes / GB:.0f} GB cap"))
        total -= d[2]
    return doomed


def _remove(path):
    def tolerate_missing(func, p, exc):
        if not isinstance(exc, FileNotFoundError):
            raise exc

    if sys.version_info >= (3, 12):
        shutil.rmtree(path, onexc=tolerate_missing)
    else:
        shutil.rmtree(path, onerror=lambda f, p, info: tolerate_missing(f, p, info[1]))


def clean(roots, max_age_days, cap_bytes, dry_run, now=None, log=print):
    """Apply the rules to the build folders under `roots`; returns the paths deleted."""
    now = time.time() if now is None else now
    infos = {}
    for root in roots:
        for d in build_dirs(root):
            held = lock_build_dir(d)
            busy = held is None
            for h in held or []:
                h.close()
            infos[d] = (d, last_used(d), size_bytes(d), busy)
    total = sum(i[2] for i in infos.values())
    log(f"{len(infos)} build folders, {total / GB:.1f} GB")
    deleted = []
    for path, reason in plan(list(infos.values()), now, max_age_days, cap_bytes):
        size = infos[path][2] / GB
        if dry_run:
            log(f"would delete {path} ({size:.1f} GB, {reason})")
            continue
        held = lock_build_dir(path)
        if held is None:
            log(f"skipped {path}: a build started")
            continue
        if not fcntl:  # Windows cannot delete a file open in this process
            for h in held:
                h.close()
        try:
            _remove(path)
            deleted.append(path)
            log(f"deleted {path} ({size:.1f} GB, {reason})")
        except OSError as e:
            log(f"could not delete {path}: {e}")
        finally:
            for h in held:
                h.close()
    return deleted


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--dry-run", action="store_true", help="list what would be deleted")
    ap.add_argument("--max-age-days", type=float, default=DEFAULT_MAX_AGE_DAYS)
    ap.add_argument("--cap-gb", type=float, default=DEFAULT_CAP_GB)
    ap.add_argument("--auto", action="store_true", help="throttled background run for the hook")
    args = ap.parse_args(argv)

    here = Path(__file__).resolve().parent
    try:
        roots = worktree_roots(here)
        common = Path(_git(here, "rev-parse", "--path-format=absolute", "--git-common-dir"))
    except (OSError, subprocess.SubprocessError) as e:
        print(f"clean_builds: git did not answer: {e}", file=sys.stderr)
        return 0 if args.auto else 1

    if not args.auto:
        clean(roots, args.max_age_days, args.cap_gb * GB, args.dry_run)
        return 0

    stamp = common / STAMP
    try:
        if time.time() - stamp.stat().st_mtime < THROTTLE_HOURS * 3600:
            return 0
    except FileNotFoundError:
        pass
    stamp.touch()  # first, so sessions starting together run it once
    if hasattr(os, "nice"):
        os.nice(10)
    lines = [time.strftime("%Y-%m-%d %H:%M")]
    clean(roots, args.max_age_days, args.cap_gb * GB, args.dry_run, log=lines.append)
    (common / LOG).write_text("\n".join(lines) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
