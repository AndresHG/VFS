# VFS-66 — Folders that change together are written together

- **Status**: approved
- **Size**: M
- **Links**: VFS-5 (R3, D2), VFS-33 (R4)

## Problem

Outside a full walk the indexer lists one folder, commits it, and goes on. A commit writes whole
16 KB pages to the log and later to the index, however little changed. When a tree of folders
appears at once (a download unpacked, a synced folder arriving) each folder costs a commit: the
owner's log shows 2,073 commits and 202 MB written to record 228 files, and 5.6 GB in a day of
such work.

## Requirements (EARS)

- R1. WHILE a pass is incremental, THE indexer SHALL list up to 64 pending folders, 5,000 entries
  or 1 s of listing, whichever comes first, with no transaction open, and then write them in one
  commit. A folder alone is written at once.
- R2. No listing SHALL run with that transaction open (VFS-5 R3). WHEN the pass is told to stop,
  IT SHALL write the folders already listed, list no more and leave the rest pending.

## Acceptance scenarios

- AC-1 (R1, R2) Given three changed folders, when they are updated, then every commit comes after
  the last listing, outside background mode.
- AC-2 (R1) Given a new tree of 192 folders, when it is indexed incrementally, then every folder
  and file is in the index, none is pending, and it took fewer than 20 commits.
- AC-3 (R2) Given four changed folders, when the pass is stopped after the second listing, then
  one commit writes those two, the others stay pending, and the next pass indexes them.
- AC-4 (R1) Given a group at its limit of folders, entries or time, when a folder is listed, then
  the group is written before the next listing.

VFS-5 AC-3, AC-5 and AC-6 and VFS-31 AC-2 keep their tests.

## Measurements

Release build on the development Mac, index of 60,000 files, 2,000 new folders with a file each:

| | One folder per commit | Groups |
|---|---|---|
| Written to disk | 355 MB | 8 MB |
| CPU | 1 | 0.47 |
| Time | 0.37 s | 0.16 s |

Memory: at most the listings of one group, 5,000 entries (about 0.5 MB **[estimate]**) and the
folder that passes the limit.

## Non-goals

- Walk mode, which already commits by batches of 20,000 rows or 5 s.

## Pre-mortem

- Slow HDD: this is who gains; a listing that takes long closes its group after 1 s.
- Antivirus locking the database: the wait for the lock is the same, on fewer commits.
- Killed mid-write: a group is written whole or not at all, and what is not written is pending.
- A folder that changes after its listing and before its commit: its change is a new hint, marked
  by the indexer's own thread after the commit, so it is listed again. A mark set by
  another connection («mostrar en carpeta») in between is lost, as it already was during a
  listing; the watcher's own hint covers it.
- A parent folder added as a root meanwhile (VFS-31 R2a): the group is dropped from the folder
  that moved on, and the pass starts again.
- Long paths, NFC/NFD, denied folders, cloud files, a million hits: n/a, listings are unchanged.
- Already shipped: no.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | Group listings, or keep a transaction open across them | Group: the write lock is never held while the disk is read in background mode, as VFS-5 decision 2 asks; this replaces its "committed alone" | agent | 2026-12-22 |

## Open questions

None.
