# VFS-63 — Turning on search by meaning says what it will do, and does it

- **Status**: implemented (PR pending)
- **Size**: M (the meaning service's start, its confirmation and its status line; no index or
  `vectors.db` schema change)
- **Links**: VFS-29 (search by meaning), VFS-55 R5a (it embeds only what the AI may read),
  VFS-50 (changes settle first)
- **Supersedes**: the text of VFS-29 R1a's confirmation, and its figures for the whole archive

## Problem

The owner turned on search by meaning in 0.6.1 and could not tell whether the notice follows
the folders chosen or lets one choose them. It does neither. It gives the time for every read
document, while the service embeds only the folders chosen in «Qué puede leer la IA». With no
folder chosen, the default, it downloads 151 MB, embeds nothing and says that it is ready. An
empty set counts as searchable, so each search then loads the model for nothing.

## Requirements (EARS)

- R1. WHEN the user turns on search by meaning, THE confirmation SHALL give the chosen folders,
  how many read documents they hold, and the time for those documents only, with the memory;
  and the download size, or that the model is already on this computer.
- R2. THE confirmation SHALL open the folder choice, and WHEN a choice is saved its figures
  SHALL follow. WHILE no folder is chosen, it SHALL offer only the choice, not turning on.
- R3. WHILE search by meaning is on and no folder is chosen, or the choice cannot be read, THE
  service SHALL download nothing, serve no search and load no model, and its status SHALL say
  so and offer the choice. Vectors kept on disk serve again once there is a choice.
- R4. WHEN the folder choice changes, THE service SHALL act on it at once: it ends the download
  or run in flight, keeping what is stored, and does not wait for content indexing to settle.
- R5. WHILE documents are still being read, THE status SHALL say how many are left and whether
  search by meaning can be used already. IF the chosen folders hold no read document, THEN it
  SHALL say so instead of being ready, and offer the choice.
- R6. THE folder choice SHALL say that it also decides what search by meaning prepares, and
  «Empezar de cero» SHALL say that what was prepared is deleted.

## Acceptance scenarios

- AC-1 (R1) With one of an archive's folders chosen, the confirmation counts that folder's read
  documents and gives the same time as «Qué puede leer la IA».
- AC-2 (R2) With no folder chosen the confirmation has no button to turn it on; choosing one
  from it shows its documents and the button, and choosing another changes the number.
- AC-3 (R3) On with no folder chosen: no model file, no worker, not searchable, and a status
  whose button opens the choice. The same for a choice that cannot be read, or emptied while
  documents wait to be read, after vectors were stored and after a restart.
- AC-4 (R4) Choosing a folder starts the download and the run even with a long settling time;
  removing every folder drops the vectors and ends a download in flight; another choice part
  way through a run embeds nothing more of the old one.
- AC-5 (R5) With 403 of 1,200 documents read, the status line gives both numbers, and says
  when the reading is paused. With only an empty folder chosen, a run ends without serving and
  the line says there is nothing to prepare.

## Cost

Less than before: no download, worker or query model with no folder chosen. The confirmation
runs the counting query of «Qué puede leer la IA» once each time it is drawn (15 ms on
the 238,000-file development index, VFS-55 D12). While content
changes settle, the service thread now sleeps; before, it spun on one core for up to two
minutes after each reported change.

## Non-goals

- Serving the chosen folders before the whole archive has been read (VFS-29 D20): a product
  question for the owner.
- A folder choice for search by meaning apart from the AI's (VFS-55 owner decision).

## Pre-mortem

- Someone who already has it on with no folder: the model stays on disk, the status changes
  to «Falta elegir qué carpetas preparar».
- Folders chosen but not read yet: the time is «Se sabrá cuando se lean», never 0 minutes.
- The choice changes while the confirmation is open: the figures of an older request are
  dropped.
- Slow PC, antivirus, power cut, user files: nothing new is read or written.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | No folder chosen | Ask for one before turning on, instead of taking the whole archive: opt-in stays (VFS-55). | Claude | 2026-12-22 |
| D2 | Where to choose | The window of «Qué puede leer la IA», over the confirmation: one list, one place. | Claude | 2026-12-22 |

## Open questions

None blocking.
