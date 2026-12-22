# VFS-65 — A changed document costs one document

- **Status**: approved
- **Size**: L (`vectors.db` schema version 4)
- **Links**: VFS-29 (R6, R10, D19, D20), VFS-50 (the same rule for the content run), VFS-53
  (R2, R3), VFS-55 (R5a), VFS-61

## Problem

With search by meaning on, every time content indexing reports a change, the embedding run
reads, decompresses and hashes the text of the whole archive to find out which chunks are new,
and loads every chunk's place into memory twice. On the owner's archive that is 246 MB of
compressed text for one edited note; on the target PC (about 540,000 chunks, spinning disk) it
is minutes of disk **[estimate]** each time. And the first search after a rest reads 1-bit rows that
lie between int8 rows seven times their size.

## Requirements (EARS)

- R1. WHEN an embedding run starts, IT SHALL read the text of only the documents that content
  indexing may have changed since the run last read them, told by a stamp (place, size, date,
  number of extractions, identity of the content store) that it gets without reading any text; and record
  the chunk texts of only those.
- R2. WHEN a run ends with nothing left to do, THE set SHALL be marked current; WHILE a set is
  current, a run SHALL look for missing vectors, vectors to drop and document vectors to
  compute only among the documents just read. Reading a document SHALL take the mark off, so
  a run cut short is taken up by comparing the whole set, still without reading text again.
  A run that finds a document changed since it read it SHALL NOT mark the set current.
- R3. THE store SHALL keep the 1-bit rows in a table of their own. WHEN a version-2 or
  version-3 store is opened for writing, ITS vectors SHALL be kept: no text is embedded again.
- R4. WHILE a run reads changed documents, IT SHALL yield to the pace (VFS-27 R7) and to a
  stop between groups of at most 512 documents.

## Acceptance scenarios

- AC-1 (R1, R2) Given an embedded archive with copies, when documents are changed and removed,
  then the next run reads only the changed ones, and vectors, places and document vectors equal
  those of a run over the same archive from scratch; with no change, it reads none.
- AC-2 (R2) Given a run stopped between reading a changed document and embedding it, when the
  next run starts, then it embeds that text without reading the document's change again, and
  drops the old one.
- AC-3 (R3) Given a version-3 store, when it is searched before the first run, then its rows are
  found; and that run embeds nothing it already had, and drops what is gone.
- AC-4 (R1) Given a content store, when stamps are read, then only the `docs_meta` index is used;
  and a store made again gives other stamps for the same files.
- AC-5 (R4) Given more changed documents than a group, when the pace says to stop after the
  first, then the run stops there and the next one reads only the rest.
- AC-6 (R2) Given two documents with the same text, when the first is removed, shortened or
  edited after the run read it and before it embedded it, then the next run embeds the text for
  the other.

## Measurements

Release build on the development Mac, 20,000 synthetic documents, 180,000 chunks, 172 MB of
compressed text, file cache warm, instant fake model: what a run costs besides the model.

| | Before | After |
|---|---|---|
| Run after one document changed | 2.6 s of CPU, 46–49 MB | 0.08 s of CPU, 14 MB |
| Run with nothing changed | 2.3 s | 0.05 s |
| First run over everything | 16.3 s, 59 MB | 19.1 s, 37 MB |
| First run after the upgrade, nothing to embed | – | 3.2 s of CPU, once |
| Loading the 1-bit rows | 0.12 s | 0.03 s |
| `vectors.db` | 124 MB | 127 MB |

The first run costs 16 µs more per chunk, against tens of milliseconds in the model. With a cold
cache the gain is larger: a changed document no longer reads `content.db`'s text at all.

## Non-goals

- Smaller rows in memory while searching (96 bytes per chunk, 52 MB at 540,000 chunks): a
  tighter layout saves about a fifth and complicates the search.
- An index of places by text hash, to drop old texts without reading `locations`: 16 MB more
  disk at 540,000 chunks to save one sequential read of about 35 MB **[estimate]**.

## Pre-mortem

- Slow HDD: the one full read of the first run is sequential, paced (R4) and resumable. The
  upgrade rewrites `vectors.db` once, about its own size, and reads all text once.
- Long paths, NFC/NFD, denied folders, cloud files: n/a, no user file or path is touched.
- Antivirus locking the database: the 10 s busy timeout, as before.
- Killed mid-write: reads are recorded in one transaction with their stamps, and the upgrade is
  one transaction; either all of it is there or none.
- A million hits: n/a, results do not change.
- A document edited while the run reads it: the stamp is taken before the text, so the next run
  sees a newer one and reads it again.
- A rebuilt content store counts extractions from one again: its new identity changes every
  stamp. Stores made before this version have identity 0 until they are rebuilt.
- Already shipped: no; VFS-50 did this for the content run only.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | How to know a document changed | A stamp from the `docs_meta` index VFS-50 added; `content.db`'s version stays, so nobody's documents are read again. Its identity goes in SQLite's `application_id` | agent | 2026-12-22 |
| D2 | Where the 1-bit rows go | A table of their own in the same file | agent | 2026-12-22 |

## Open questions

None.
