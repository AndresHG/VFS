# VFS-70 — A change made just before VFS opens on a Mac is not lost

- **Status**: implemented (PR #289); R1, AC-1 and AC-3 superseded by VFS-71
- **Size**: M (macOS change history; no schema change)
- **Links**: VFS-9 (R2 and its pre-mortem, corrected here), VFS-26 (R2, R3), VFS-3 (AC-2, AC-5)

## Problem

On a Mac, a file created, renamed or deleted moments before VFS starts could stay wrong in the
index until its folder changed again or the weekly walk. macOS writes a change to its event store
some time after it is made. A start replayed the store, which did not have the change yet, and then
saved the current event id as the cursor. The change got an id below that cursor, so no later start
read it. VFS-9 assumed the opposite: that such a change always lands above the stored cursor.

It showed as «index != disk» in `kill_during_rewalk_and_rename` and `torn_writes_are_recovered`,
which start VFS right after changing the disk. It is as old as VFS-9.

Windows is not affected: the NTFS journal has each change before the call that made it returns.

## Requirements (EARS)

- R1. WHEN a macOS replay ends, THE cursor it returns SHALL be the event id of `HistoryDone`, how
  far the delivered history reaches, and never the current event id.
- R2. WHERE the history records changes late (macOS), WHEN a root's history has been replayed at
  start or on resume, THE indexer SHALL replay it once more after the quiet delay of VFS-26 (10 s),
  so a change missing from the first replay and older than the live watch shows in that session.

## Acceptance scenarios

- AC-1 (R1) Given a root with no changes and changes elsewhere on the disk, when its history is
  replayed, then the cursor returned is below the current event id.
- AC-2 (R2) Given a history that records late, when a root starts or resumes and only the
  second replay names a folder, then that folder is indexed, there are two replays and no walk.
- AC-3 (R1) The crash scenarios of VFS-3 AC-2 and AC-5 converge to the disk within a few runs,
  however late the changes reach the history.

## Measurements

Development Mac, chains of about 60 replays, each right after 3 changes in different folders:

| Cursor returned | Changes never reported |
|---|---|
| Current event id | 6 of 192, 7 of 186, 6 of 192 |
| `HistoryDone` | 0 of 189, 0 of 186, 0 of 198, 0 of 132 |

A change took 0.3 s on average and 1.4 s at most to be reported in those chains. With the Mac
overloaded by other builds (load average about 85 on 10 cores), six more chains of 99 changes with
`HistoryDone` lost none, and the slowest report took 4.7 s.

Cost: one more history stream per root, 10 s after a start or resume; it lists only folders changed since
the first replay's cursor.

## Non-goals

- Waiting at start until the store has caught up: nothing says when it has.
- Starting the live watch from the cursor: `notify` always watches from now.

## Pre-mortem

- An older cursor on a quiet root: the next start reads a longer history, still one stream; if the
  store no longer reaches it, the full walk runs as before (VFS-9 R3).
- A store more than 10 s behind: the change shows at the next start, not in this session.
- The second replay fails: a deferred walk is owed, as after an overflow (VFS-26 R4).
- Slow HDD, long paths, a million hits: n/a, listings and search are unchanged.

## Open questions

None.
