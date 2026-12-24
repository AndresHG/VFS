#!/usr/bin/env python3
"""Creates the draft release of a tag, or completes the one an earlier attempt left.

    python3 scripts/draft_release.py <tag> <file>...

release.yml calls this last. A person publishes the draft, so nothing here reaches users. Run
again, it must not leave two drafts, touch a published release, or attach the builds of a tag
that has since moved to another commit: GitHub allows all three. A draft keeps its notes, which
may have been edited; its files are replaced. Needs `gh`, GITHUB_REPOSITORY and GITHUB_SHA.
"""

import json
import os
import subprocess
import sys


def decide(tag, sha, tag_sha, releases):
    """The `gh release` command to use, "create" or "upload"; ValueError when neither is safe."""
    if tag_sha != sha:
        raise ValueError(f"{tag} is now at {tag_sha}, and these builds are from {sha}")
    same = [r for r in releases if r["tagName"] == tag]
    if any(not r["isDraft"] for r in same):
        raise ValueError(f"{tag} is already published; it is not changed")
    return "upload" if same else "create"


def gh(*args):
    return subprocess.run(["gh", *args], check=True, stdout=subprocess.PIPE, text=True, encoding="utf-8").stdout


def main(argv):
    tag, *files = argv
    # `refs/tags/`, not `tags/`: GitHub answers the short form with an error for an annotated tag.
    tag_sha = gh("api", f"repos/{os.environ['GITHUB_REPOSITORY']}/commits/refs/tags/{tag}", "-q", ".sha").strip()
    releases = json.loads(gh("release", "list", "--limit", "1000", "--json", "tagName,isDraft"))
    try:
        command = decide(tag, os.environ["GITHUB_SHA"], tag_sha, releases)
    except ValueError as why:
        sys.exit(str(why))
    options = {
        "create": ["--draft", "--verify-tag", "--title", f"VFS {tag}", "--generate-notes"],
        "upload": ["--clobber"],
    }[command]
    print(gh("release", command, tag, *options, *files))


if __name__ == "__main__":
    main(sys.argv[1:])
