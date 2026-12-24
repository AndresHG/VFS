# VFS-71 — On a Mac, the stored position of the change history is a minute old

- **Status**: implemented
- **Size**: M (macOS change history; no schema change)
- **Links**: VFS-70 (R1, AC-1 and AC-3, replaced here; R2 stays), VFS-9 (R1, R2, R6), VFS-26 (R3),
  VFS-3 (AC-2, AC-5)

## Problem

VFS-70 made a replay store the id of `HistoryDone` instead of the current event id. A change made
around a start could still be lost for good, more rarely: `torn_writes_are_recovered` never
converged in 3 of 21 runs on a busy Mac.

A replay can deliver a recent change and miss older ones still in the memory of the system's event
daemon, even some the live watch has reported. An id taken now, whatever its source, can therefore
be past changes that no replay from it delivers.

Windows is not affected: the NTFS journal has each change before the call that made it returns.

## Requirements (EARS)

- R1. On macOS, every cursor stored (by a walk, a check while running or a replay) SHALL be the last
  event id recorded over a minute before it was taken; after a replay, the one it started from when
  that is later. Never the id of `HistoryDone` nor the last one delivered, and the current id only
  when the volume has no older one.

## Acceptance scenarios

- AC-1 (R1) Given a change the system has just reported, when a cursor is taken as a walk or a check
  does, and another by replaying the history from it, then a replay from either delivers the change.
- AC-2 (R1) The crash scenarios of VFS-3 AC-2 and AC-5 converge to the disk once the system has
  recorded the changes, however late that is.

## Measurements

On the development Mac, with other builds running and the event daemon at about 100 % CPU:

- `HistoryDone`: a traced replay delivered 53 changes up to id 2027674676, then `HistoryDone` with
  id 2027679644. The store held 35 more between the two, delivered to no replay.
- The last id delivered: a replay delivered only the two latest changes and missed 81 folders with
  lower ids.
- The current id: a probe changed 60 folders, took the id 1.5 s later, changed them again and
  replayed 12 s after. In 7 of 12 rounds that replay delivered none; from the id of a minute earlier,
  always the 60. With only the replays corrected, 1 of 36 crash runs still lost three folders,
  changed after the walk took its cursor.
- `FSEventsGetLastEventIdForDeviceBeforeTime` answers in about 10 ms, with an id 59.5 to 64.9 s old
  when asked for 60 s.
- A change took up to 74 s to be recorded, and once over 5 minutes. With every cursor corrected, 38
  of 38 crash runs and 19 of 19 runs of `tests/cursor.rs` passed.

Cost: every replay (at a start or resume, 10 s later, and after a watcher overflow, VFS-26) lists
again the folders changed in the minute or so before the cursor was taken; older changes are listed
once. So on macOS a folder untouched while VFS was closed is listed again when it had changed in
that minute (VFS-9 AC-1, AC-2); no full walk runs for it. Nothing on Windows.

## Non-goals

- Waiting at start until the store has caught up: nothing says when it has.

## Pre-mortem

- An older cursor on a quiet root: the next start reads a little more history, still one stream.
- The clock is set back or forward: the id asked for is too old (more is listed again), or as new
  as the last one written to the store; one above the current id is not used.
- The system records a change minutes late: its id is above the cursor, so the live watch or the
  next start picks it up.
- Events are lost and a full walk starts within the same minute: it can store the cursor already
  held, and the hold of VFS-9 R6 then lasts until another walk or a restart. Nothing is lost; the
  next start reads a longer history.
- The history reports a loss in the minute before a walk starts and VFS closes within about ten
  minutes: the next start sees the loss again and owes one more full walk.
- Slow HDD, long paths, a million hits: search is unchanged.
