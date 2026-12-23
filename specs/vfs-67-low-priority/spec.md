# VFS-67 — Embedding is polite, not starved, on a Mac

- **Status**: approved
- **Size**: M
- **Links**: VFS-29 (R7, R16, D18), VFS-27 (R7), VFS-61

## Problem

On macOS the embedding worker puts itself in the Darwin background band. That band confines a
process to the efficiency cores and slows them, whether the Mac is busy or idle. Embedding a
text then takes about 345 ms, against 83 ms for the same work with the same two threads outside
it. The confirmation promises 90 ms at best, a figure measured outside the band: 315,000 texts,
as in the owner's archive, are 30 hours of work and not the 8 it says.

## Requirements (EARS)

- R1. THE embedding worker of the background run SHALL run at the lowest CPU priority of the
  system and with its disk I/O throttled; on macOS it SHALL do so without entering the
  background band. On Windows and Linux its priority is unchanged.
- R2. The pace of the run (VFS-27 R7: pauses while the disk or other programs are busy, half
  time while the PC is in use) SHALL be unchanged.
- R3. THE worker that answers searches SHALL NOT ask the OS for its background state: on Windows
  the only way to ask, `PROCESS_MODE_BACKGROUND_BEGIN`, turns that state on in a process that
  lacks it, and searches would run with throttled disk and memory.

The worker that reads documents keeps the background band: it is not held back by computation.

## Acceptance scenarios

- AC-1 (R1) Given a worker started for the background run, when it says hello, then it reports,
  read back from the OS, the lowest CPU priority and throttled disk I/O, outside the macOS band;
  one started for the foreground does not.

R2 keeps the tests of VFS-27. R3 has no test: Windows does not document a way to read that state
of another process, and the worker's own report is what must not be asked.

## Measurements

Development Mac (8 fast cores, 2 efficiency cores), release worker, two threads:

| | Background band | Lowest priority |
|---|---|---|
| Time per text, Mac otherwise quiet | 329–358 ms | 83 ms |
| Time per text, Mac loaded | 521–739 ms | 80–103 ms |
| Work on all ten cores at the same time, alone 2.7 s | 2.7–2.8 s | 2.9–3.1 s |

The last row is without the pace, which stops the run when others use 70 % of the processor; on
a loaded Mac the difference is lost in the noise. Memory is the same, 86 MB.

Four threads take 54 ms per text, but a third more processor time for each: two stay.

## Non-goals

- The time range the confirmation shows (`meaning.rs`): its lower figure becomes true.
- Pausing on battery: the run never did; the work now ends sooner, on faster and hungrier cores.

## Pre-mortem

- Slow HDD: disk I/O stays throttled, and the pace pauses while the disk is busy.
- A Mac with few cores: two threads may take half of a four-core one; programs in use go first
  by priority, and the pace works half the time while someone uses it.
- Killed mid-write, long paths, NFC/NFD, denied folders, antivirus, cloud files, a million hits:
  n/a, only the priority of a process changes.
- Already shipped: no.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | Which priority | `nice` 20 with the throttled disk policy. The «utility» class is as fast, but a process can only give it to itself thread by thread, and the threads of the model runtime are not ours | agent | 2026-12-22 |

## Open questions

None.
