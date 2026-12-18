# VFS-58 — A clearer Chat answer

- **Status**: implemented (PR pending)
- **Size**: M (the Chat view only; it supersedes VFS-57 R2, AC-3 and D1)
- **Links**: VFS-57 (partial answers), VFS-49 (Chat tab)

## Problem

Under a partial answer the note «No responde a todo lo que ha preguntado», a row of citation
chips and the open closest documents took more room than the answer. The owner asked for an
answer that reads first, with its citations less prominent and the closest documents folded,
using today's assistant chats as the reference.

## Requirements (EARS)

- R1. THE Chat SHALL show the answer as paragraphs (split on blank lines) in a larger type
  with a comfortable measure, its markers where they fall.
- R2. UNDER the answer, THE Chat SHALL show one quiet row: «Copiar», «N fuentes» («1 fuente»),
  «Bibliografía», then the model and cost. «N fuentes» folds the cited sources, closed by
  default; each source opens its passage as the old chips did.
- R3. WHEN an answer is partial, THE Chat SHALL show «No he encontrado todo lo que pregunta.»
  and the closest documents, folded, in one quiet box under the answer. Supersedes VFS-57 R2
  and AC-3. A not-found answer keeps the closest documents open.
- R4. A chat item's actions SHALL show on hover or focus only, the current chat's too.

## Acceptance scenarios

- AC-1 (R1) An answer with a blank line shows two paragraphs, the marker in the second.
- AC-2 (R2) «2 fuentes» starts folded (`aria-expanded=false`) and opens the source rows; a
  one-source answer reads «1 fuente».
- AC-3 (R3) A partial answer shows its text and marker, then the note and the folded closest
  documents in one box; «Copiar» copies the text.
- AC-4 (R4) The current chat's actions are hidden at rest and shown on hover or focus.
- AC-5 The layout check covers an answer with its sources and closest documents open.

## Non-goals

- Markdown in answers (lists, bold): it needs its own spec for safety.
- Changing what the model answers.

## Pre-mortem

- Untrusted answer text: still text nodes only; paragraphs come from splitting the string.
- Slow PC, files, privacy: n/a, the change is markup and CSS.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | Citations under the answer | Fold them into «N fuentes» in the row under the answer (supersedes VFS-57 D1). | owner | 2026-12-17 |
| D2 | The partial note | «No he encontrado todo lo que pregunta.» | owner | 2026-12-17 |

## Open questions

None blocking.
