# VFS-57 — A partial answer keeps its text and sources

- **Status**: implemented (PR pending)
- **Size**: M (the ask flow and the Chat view; it supersedes VFS-46 R2's discarded citations
  and AC-2)
- **Links**: VFS-46 (ask flow tuned live), VFS-49 (Chat tab), VFS-28 R8 (not found)

## Problem

A question about a pension plan streamed a useful answer: two amounts with their sources, and
a sentence saying the total and the yearly limit were not in the documents. The model marked
it `found: false`, VFS-46 R2 discarded its citations, and the Chat replaced the text the user
had just read with «No he encontrado la respuesta en sus documentos» and the closest documents.
It looked like a crash. The per-question diagnostic line (VFS-28 R14) never reached the app's
log, so the verdict could not be confirmed afterwards.

## Requirements (EARS)

- R1. THE answer schema SHALL ask for the citations behind every fact the answer states, also
  when `found` is false, and THE app SHALL keep them whatever the verdict. THE answer prompt
  SHALL ask for them too: it says «cite nothing» only for an answer that states no fact. Supersedes VFS-46
  R2's discarding; the answer still shows as not found when `found` is false (VFS-28 R8).
- R2. WHEN `found` is false and a citation passes the check, THE Chat SHALL keep the answer
  text with its markers and sources and show «No responde a todo lo que ha preguntado» above
  the closest documents, with «Copiar». WHEN no citation passes, it shows as not found as
  before.
- R3. THE per-question diagnostic line SHALL go to the app's log target, with the verdict
  (`found`, `partial` or `not_found`) beside the R14 counts. It carries no question, passage
  or name (VFS-5 R8).

## Acceptance scenarios

Tests cite these ids (`VFS-57 AC-<m>`) in their doc comments.

- AC-1 (R1, R2) Given an answer with `found: false` citing a quote that is in its passage,
  Then the reply is not found and partial and keeps the citation; with the quote not in its
  passage, it is not found and not partial.
- AC-2 (R1) Given an OpenAI answer with `found: false`, When it is parsed, Then it carries the
  verdict and its citations. Supersedes VFS-46 AC-2.
- AC-3 (R2) Given a partial answer, Then the Chat shows its text, marker and chip, then «No
  responde a todo lo que ha preguntado» and the closest documents, and «Copiar» copies the text.
- AC-4 (R2) A chat saved before this change opens, its turns not partial.
- AC-5 (R3) A question's diagnostic line goes to the app's diagnostic target with
  `verdict=found`, and a chat message answered partially with `verdict=partial`.
- AC-6 (R1) The answer prompt asks to give and cite the part the passages answer, and says
  «cite nothing» only when they answer nothing. Its blanket «cite nothing» made Haiku drop
  the citations of the pension-plan answer in the 0.6.1 test build.

## Non-goals

- Changing when the model says `found`.
- The CLI's `ask`: it still lists a partial reply as not found under its streamed text.
- The golden set's scoring: a live recording keeps no citations for a not-found answer, so the
  offline check still reads it as not found.

## Pre-mortem

- Slow PC / HDD, long paths, NFC/NFD, antivirus, kill or power cut, permission-denied, user
  files: n/a because nothing new is read or written but one boolean in a saved chat.
- A cheap model citing a nearby fact for an unanswerable question (VFS-46's first live run):
  it now shows that fact with its source under «No responde a todo», which is true.
- Secrets and privacy: the log line gains one fixed word.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | A partial answer | Keep its text and sources, «No responde a todo» and the closest documents below (option A; the others were waiting for the verdict before showing text, and leaving it as it was). | owner | 2026-12-13 |

## Open questions

None blocking.
