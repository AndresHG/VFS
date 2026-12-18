# VFS-59 — Formatting in Chat answers

- **Status**: implemented (PR pending)
- **Size**: M (the Chat view and the answer prompt; no index, no shell change)
- **Links**: VFS-58 (answer layout, its non-goal), VFS-28 R7a, VFS-49 (Chat tab)
- **Supersedes**: VFS-28 R7a's plain-text, no-Markdown rendering; R7a's no HTML and no remote
  loads still hold.

## Problem

Answers that list several facts read as one dense paragraph, and when a model writes
`**fianza**` or `- punto` anyway, the asterisks and hyphens show as they are. The owner asked
for lists and bold in answers (follow-up of VFS-58), drawn safely and without a heavy library.

## Requirements (EARS)

- R1. (Supersedes VFS-28 R7a's no-Markdown rendering.) THE Chat SHALL draw a small Markdown subset in an answer: paragraphs (blank lines),
  bullet lists (`-`, `*`, `+`), numbered lists (`1.` or `1)`, keeping the first number),
  lists nested by indentation, headings (`#` to `######`, all drawn at one quiet size),
  `**bold**` / `__bold__`, `*italic*`, and `` `code` ``. A single line break stays a break.
- R2. Everything else SHALL stay literal text: links, images, HTML, tables, quotes, rules and
  code fences. A backslash before a punctuation character shows that character as is.
- R3. THE Chat SHALL build the answer from elements and text nodes only (VFS-28 R7a): no
  markup from answer text, no attribute from it, nothing fetched.
- R4. A citation marker SHALL stay where it falls, inside the list item, heading or
  emphasis it follows. A marker that falls at the start of a line (the model's block ended
  with the line break) SHALL join the end of the line before it.
- R5. WHILE an answer streams, THE Chat SHALL draw the same formatting on the text so far,
  at most once per frame.
- R6. THE answer prompt SHALL allow that subset (short lists and bold for key facts, used
  only when they help) and keep forbidding links, images, HTML and tables.
- R7. «Copiar» SHALL keep copying the answer's text as written, Markdown included, with its
  markers and sources (VFS-28 R9 unchanged).

## Acceptance scenarios

- AC-1 (R1) `Dos pagos:\n- **Fianza**: 1.200 €[1]\n- Mes: 600 €` draws a paragraph and a
  `ul` of two items, the first with a `strong` and the marker inside it.
- AC-2 (R1) `3. a\n4. b` draws an `ol` with `start=3`; an item indented under another
  draws a nested list; `# T` draws a heading.
- AC-3 (R2, R3) The hostile answer of VFS-28 AC-13 (an `<img>` tag, a Markdown image and an
  instruction) stays literal text: only its paragraph and the marker are elements, nothing
  is fetched. `[a](https://x)`, `| a | b |` and `` ``` `` stay literal.
- AC-4 (R4) A marker run that starts a line joins the end of the line before it.
- AC-5 (R1) `snake_case_name`, `2 * 3 * 4` and an unclosed `**` stay literal.
- AC-6 (R5) While streaming, a `- **x**` line shows as a list item with bold text.
- AC-7 (R6) The answer prompt allows lists and bold and still forbids links, images, HTML
  and tables.

## Non-goals

- Tables, links, images, quotes, code blocks: more surface, little use in short answers.
- A Markdown library: the subset is ~150 lines of our own code, tested (rubric R13: the
  mature parsers either build HTML strings, which R7a forbids, or weigh 20–40 KB for
  features R2 leaves out).
- Formatting in the search tab, the bibliography or the source passages.

## Pre-mortem

- HTML injection: the parser outputs a tree of plain objects; the renderer makes only a
  fixed set of tags (`p`, `ul`, `ol`, `li`, `h3`, `strong`, `em`, `code`) and text nodes. The
  `start` attribute takes a parsed integer. The hostile test stays.
- Odd model output (stray `*`, file names with `_`): emphasis needs a closing delimiter and
  non-space inside; single `_` is not emphasis.
- Markers lost or moved: markers become private-use placeholder characters before parsing
  and are drawn back as buttons; any such character the model wrote is dropped first.
- Slow PC: parsing is linear in the answer (a few KB); streaming redraws once per frame.
- Files, privacy, network: untouched.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | Which formatting | Lists, bold, italic, inline code, headings; no links, images, tables (R1, R2). | owner approved «listas, negritas, etc.»; subset by Claude | 2026-12-18 |
| D2 | Library or own code | Own parser over text nodes (see Non-goals). | Claude | 2026-12-18 |

## Open questions

None blocking.
