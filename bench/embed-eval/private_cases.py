#!/usr/bin/env python3
"""Real searches as test cases, kept on this computer and never in the repository.

    private_cases.py add "lo que busqué" "Documento que esperaba.pdf"
    private_cases.py list
    private_cases.py run e5-small-int8 [MODEL ...]     # position of each document, per model

A case is a search and the file name of the document it should have found. Cases live in
~/.vfs-eval/cases.jsonl (or $VFS_EVAL_HOME), outside any checkout, since the repository is
public. `run` opens the app's content.db read-only and ranks the chunks of the expected
documents among a fixed sample of the other documents, by meaning only and as the app does
(bench.shipped_rank). It writes nothing and prints case numbers and counts, never a search or
a name, so its output can be pasted into a public place; `list` prints both, so its output
cannot.
"""

import argparse
import json
import os
import random
import sqlite3
import sys
import unicodedata
from pathlib import Path

HOME = Path(os.environ.get("VFS_EVAL_HOME", Path.home() / ".vfs-eval"))
CASES = HOME / "cases.jsonl"
SAMPLE = 3000  # chunks of other documents each search competes with


def default_db():
    if sys.platform == "darwin":
        base = Path.home() / "Library/Application Support"
    elif sys.platform == "win32":
        base = Path(os.environ["APPDATA"])
    else:
        base = Path.home() / ".local/share"
    return base / "app.vfs.desktop/content.db"


def open_ro(db):
    return sqlite3.connect(f"{Path(db).absolute().as_uri()}?mode=ro", uri=True)


def load_cases():
    if not CASES.exists():
        return []
    return [json.loads(line) for line in CASES.read_text(encoding="utf-8").splitlines() if line]


def cmd_add(a):
    # Names are stored as on disk, where macOS may hold «é» as two characters.
    want = unicodedata.normalize("NFC", a.file)
    names = {n for n, in open_ro(a.db).execute("SELECT name FROM docs WHERE text IS NOT NULL")
             if unicodedata.normalize("NFC", n) == want}
    if not names:
        sys.exit("No document with that exact file name has been read by the app.")
    HOME.mkdir(mode=0o700, parents=True, exist_ok=True)
    with CASES.open("a", encoding="utf-8") as f:
        f.write(json.dumps({"q": a.query, "want": names.pop()}, ensure_ascii=False) + "\n")
    print(f"Case {len(load_cases())} saved")


def cmd_list(_):
    for i, c in enumerate(load_cases(), 1):
        print(f"{i:3d}  {c['q']}  ->  {c['want']}")


def cmd_run(a):
    from bench import TOP, load_chunks, shipped_rank
    from models import TRANSFORMER, Encoder

    cases = load_cases()
    if not cases:
        sys.exit("No cases yet: add one with `add`.")
    wanted = {c["want"] for c in cases}
    chunks = load_chunks(open_ro(a.db))
    others = [c for c in chunks if c[0] not in wanted]
    random.Random(0).shuffle(others)
    # The sample goes first: its first texts also centre the 1-bit rows, as in the app.
    pool = others[:a.sample] + [c for c in chunks if c[0] in wanted]
    names = [c[0] for c in pool]
    print(f"{len(cases)} cases among {len(pool)} chunks")
    for m in a.models:
        enc = Encoder(m, a.threads)
        batch = 1 if enc.spec["kind"] == TRANSFORMER else 64
        docs = enc.embed([c[2] for c in pool], batch=batch)
        qv = enc.embed([c["q"] for c in cases], query=True, batch=batch)
        pos = []
        for c, v in zip(cases, qv):
            r = shipped_rank(docs, names, v)
            pos.append(r.index(c["want"]) + 1 if c["want"] in r else None)
        print(f"{m:26s} top {TOP}: {sum(p is not None and p <= TOP for p in pos)}/{len(pos)}   "
              + " ".join(f"{i}:{p or '-'}" for i, p in enumerate(pos, 1)), flush=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--db", default=default_db(), help="the content.db to read")
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("add")
    p.add_argument("query")
    p.add_argument("file")
    sub.add_parser("list")
    p = sub.add_parser("run")
    p.add_argument("models", nargs="+")
    p.add_argument("--threads", type=int, default=2)
    p.add_argument("--sample", type=int, default=SAMPLE)
    a = ap.parse_args()
    {"add": cmd_add, "list": cmd_list, "run": cmd_run}[a.cmd](a)


if __name__ == "__main__":
    main()
