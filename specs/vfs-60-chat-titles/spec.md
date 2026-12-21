# VFS-60 — Chat titles that can be read, and room under the search box

- **Status**: implemented (PR pending)
- **Size**: M (the Chat list, the answer schema of a chat's first message, one margin; no index
  and no `ai.db` change)
- **Links**: VFS-49 (Chat tab), VFS-58 R4 (actions on hover), VFS-28 R7 (answer schema)
- **Supersedes**: VFS-49 R3's title (the first question, «no model call names it») and its
  non-goal of a model-written title. The first question stays as the fallback.

## Problem

Owner feedback on the 0.6.1 build: in the chat list the names are cut far too short although the
strip has room, because each row keeps the width of its two hidden buttons (5.5rem of 15.5).
The names are odd too: they are the first question, cut. And on the search screen the box's
focus ring lies over the filter pills in the default window (1100×720) and nearly touches them
on shorter ones.

## Requirements (EARS)

- R1. WHILE a chat's row is at rest, THE list SHALL give the title the row's whole width.
- R2. WHEN the pointer is over the row or the focus is in it, THE actions SHALL show at its end
  and the title SHALL end before them. The actions stay reachable with the keyboard.
- R3. WHILE the pointer is over the row or the title has the keyboard focus, IF the title does
  not fit, THEN it SHALL slide from right to left to its end, wait and come back. With reduced
  motion it SHALL stay still and its tooltip SHALL hold the whole title.
- R4. WHEN a message starts a chat, THE answer call SHALL also ask for a short title of the
  conversation, in the same response, and THE chat SHALL take it, on one line and at most 60
  characters. No other call is made, and later messages do not ask for a title.
- R5. IF the title is missing or blank, THEN THE chat SHALL take the first question, as before.
- R6. THE search box's focus ring SHALL leave at least 6 px free above what follows it (the
  filters, or «Preguntar en el chat» while it shows) at every supported window and text size.

## Acceptance scenarios

- AC-1 (R1, R2) At rest a long title is as wide as its row inside the row's padding; under the
  pointer it ends before the first action.
- AC-2 (R3) Under the pointer a title that does not fit moves left until its end is in sight,
  and one that fits does not move; with reduced motion neither moves.
- AC-3 (R4) A chat's first message sends a schema that requires `title`, with one rewrite and
  one answer call; the second sends the schema without it, and the title does not change.
- AC-4 (R4, R5) A title from the model names the chat; a missing or blank one leaves the first
  question; a long one is cut at 60 characters.
- AC-5 (R6) The gap between the focus ring and the first filter is at least 6 px in every
  viewport of the layout check and in the default window, on the start and the results view,
  and above «Preguntar en el chat».

## Cost

About 80 input tokens for the schema and 10 output tokens, once per chat. No CPU, disk or index
cost; the slide is one CSS animation, only while the pointer or the focus is there.

## Non-goals

- Renaming chats saved before this: it would need a call per chat. «Renombrar» does it.
- Updating the title as the conversation moves on.

## Pre-mortem

- A model that ignores the schema's length: the title is cut (R4).
- A title as an injection route: it is drawn as text only, like any title (VFS-28 R7a).
- A title that delays or breaks the answer: it comes after the answer's text in the JSON and is
  optional when read (R5).
- Slow PC, long paths, antivirus, power cut, user files: n/a, nothing new is read or written.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | Long names | Whole width at rest; actions and a right-to-left slide on hover. | owner | 2026-12-21 |
| D2 | Who names a chat | The model that answers, in the first answer only. | owner | 2026-12-21 |
| D3 | Older chats | Keep their names. | Claude | 2026-12-21 |

## Open questions

None blocking.
