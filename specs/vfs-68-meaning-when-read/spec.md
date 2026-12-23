# VFS-68 — Search by meaning is ready once the chosen folders are read

- **Status**: approved
- **Size**: M
- **Links**: VFS-29 (R6, R10, D20; replaces "the whole archive" as the condition), VFS-50,
  VFS-55 (R5a), VFS-65
- **Supersedes** (implemented specs are not edited; this is the record): the counts of documents
  left in VFS-63 R5 and AC-5; and the name «Todos sus documentos» of VFS-49 R6, which VFS-64
  changed without saying so

## Problem

Search by meaning only covers the folders the user chose for the AI, but it could not be used
until VFS had read every document of the archive. On a large, slow disk that wait is long, and
the chosen folders could be the last ones read.

## Requirements (EARS)

- R1. WHILE folders are chosen for the AI, a content run SHALL read their waiting documents
  before the others, and SHALL follow another choice from the next document on. Every document
  is still read once, at the same pace.
- R2. WHEN the chosen folders' documents are read and stored, THE content run SHALL report it,
  and search by meaning SHALL embed them as after any finished content run (VFS-29 R4).
- R3. A run SHALL mark the vector set complete when no document the AI may read waited in the
  content queue as it started, nor as it ends. Documents of other folders do not count. New
  documents of the chosen folders are added later while the set keeps serving (VFS-29 D20).
- R4. THE offer and the status line SHALL say that the chosen folders go first and that search
  by meaning can be used once they are read, without the archive-wide count, which says nothing
  about that wait. Until the first document is read, the line says only that it waits for the text
  of the documents.

## Acceptance scenarios

- AC-1 (R1, R2) Given three folders and the last one chosen, when a run reads them, then the
  chosen one goes first and the run reports it before reading the rest; with the choice changed
  after the first document, the new folder goes next, and each document is read once.
- AC-2 (R3) Given a chosen folder and another one with documents waiting, when a run ends, then
  search by meaning is not ready while a chosen document waits, and is ready once only the other
  folder's wait.
- AC-3 (R4) Given documents still being read, when the status line is shown, then it names the
  chosen folders as what the wait is for.

## Non-goals

- A chosen folder that is paused or on a disconnected disk keeps its unread documents waiting
  or out of the queue as before.
- The two-minute settling time after new text (VFS-50) also applies to R2.

## Cost (R11)

Reading `ai-scope.json` before each document (a file of a few hundred bytes, next to the
extraction of a document). One more pass over the queue table per content run while folders are
chosen, and up to two per embedding run, each stopping at the first match; each also looks up
the folder of every queued row. With 2 M files and 400,000 queued, none of them chosen, a pass
takes 0.05–0.06 s: the same query run from a script on a simplified copy of the tables, on an SSD
with a warm cache. The app itself and a cold spinning disk were not measured. No new memory, disk
or index size.

## Decisions

| # | Decision | Choice | Who | Date |
|---|---|---|---|---|
| D1 | When it is ready | Once the chosen folders are read, not the whole archive | owner | 2026-12-22 |
| D2 | Reading order | The chosen folders first: otherwise "once they are read" could still mean at the end | agent | 2026-12-22 |
