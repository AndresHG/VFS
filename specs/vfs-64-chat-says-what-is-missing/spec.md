# VFS-64 — The Chat says what it needs before a question is paid for

- **Status**: implemented (PR pending)
- **Size**: M (the Chat's setup page and its first check, and notices in Ajustes; no schema change)
- **Links**: VFS-28 and VFS-49 (questions and the Chat), VFS-55 (folders the AI may read), VFS-63
- **Supersedes**: the setup page of VFS-49 R12, the name of the default sources in VFS-49 R6, and
  VFS-55 R1's error as the way to learn that no folder is chosen

## Problem

A UX review of 0.6.1 found that with a key saved and no folder chosen, the default, the Chat
looks ready and names its sources «Todos sus documentos». A question then pays for the call that
rewrites it, fails for lack of folders, and is gone from the box. What the Chat needs is spread
over three tabs of Ajustes. The review also found errors drawn behind Ajustes, switches with
effects that were not said, and a privacy line that is untrue once the Chat is used.

## Requirements (EARS)

- R1. WHILE the AI may read nothing, a question SHALL fail before any request to the provider.
- R2. WHILE the AI is off or has no key, search inside documents is off, or no folder is chosen,
  THE Chat SHALL show those three steps, each done or with a button that opens its tab of
  Ajustes, instead of the question box. It SHALL open by itself once the last step is done.
- R3. WHEN a question gets no answer, THE Chat SHALL put it back in the box, unless something
  else was typed meanwhile.
- R4. WHEN an error or a notice is given while a dialog is open, THE app SHALL draw it over the
  dialog. IF preparing search by meaning failed, THEN its status SHALL offer «Reintentar».
- R5. WHEN switching off or deleting document search also switches off search by meaning, THE
  app SHALL say so: before deleting, and after switching off.
- R6. WHEN no name matches and document search is on, THE empty state SHALL offer to search
  inside documents.
- R7. WHILE Ajustes is open, «Progreso» SHALL follow the reading, as the bottom bar does.
- R8. «Acerca de» SHALL say when passages of documents leave the computer, and the Chat's
  sources SHALL be named after the folders chosen.

## Acceptance scenarios

- AC-1 (R1) With no folder chosen, a question ends in the no-folders error and the provider
  receives no request.
- AC-2 (R2) With a key and no folder chosen, the page shows two steps done and «Elegir
  carpetas»; saving a choice opens the Chat, and so does the document store once it exists.
- AC-3 (R3) After the monthly limit is declined, the question is in the box; what was typed
  meanwhile stays, and a new chat starts empty.
- AC-4 (R4) A notice given over Ajustes is the element on top at its place. «Reintentar» after a
  failed run starts it again.
- AC-5 (R5) With both on, the delete prompt and the notice after switching off name search by
  meaning.
- AC-6 (R6) A query with no name match has a button that opens «Documentos».
- AC-7 (R7) The count in «Progreso» changes while Ajustes stays open.

## Cost

One read of the small folder-choice file each time the AI's status is asked for. A question
with no folders costs nothing; before, it cost one rewrite call. No background work, no index
growth.

## Pre-mortem

- The choice file cannot be read: it counts as not chosen, and the same step opens the choice.
- Document search was just switched on and its store does not exist yet: the status is asked for
  again with each reading update until it does.
- The Popover API is missing (macOS before 14): the notice is placed inside the open dialog, so
  it still shows over it.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | Chat with something missing | The steps instead of the box, so no question is typed for nothing. | Claude | 2026-12-22 |

## Open questions

None blocking.
