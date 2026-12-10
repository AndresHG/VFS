# VFS-55 — What the AI sees, and the MCP server for the user's AI apps (0.6)

- **Status**: draft
- **Size**: L. A new setting read by the app and the MCP server, a settings screen, and new
  MCP parameters; several PRs.
- **Links**:
  - [VFS-54](../vfs-54-mcp-server/spec.md) the read-only MCP server this extends;
    [`docs/mcp.md`](../../docs/mcp.md).
  - [VFS-49](../vfs-49-chat-tab/spec.md) Chat and its scope, [VFS-2](../vfs-2-content-search/spec.md)
    R15 `retrieve`, [VFS-29](../vfs-29-hybrid-search/spec.md) meaning,
    [VFS-53](../vfs-53-related-topics/spec.md) related documents.
  - Issue 198 (content-only exclusion), which this replaces for the AI side.
  - [`docs/roadmap.md`](../../docs/roadmap.md) 0.6.

## Problem

The owner wants to use their archive from the AI apps they already have, above all their own
voice copilot (the author's other project), and Claude Desktop: «¿dónde tenía este proyecto?»,
«¿cuándo hice esto?», and questions answered from their documents. VFS-54 already serves search
and passages over MCP, but today every document VFS reads is visible to any AI that asks, through
the Chat or through MCP; there is no way to keep a folder of contracts or medical papers
searchable on this computer but out of every AI. And a spoken question wants one quick call
that covers files, folders and content, with dates, where today a client needs several calls
and cannot filter by date.

## Requirements (EARS)

What the AI sees («Visible para la IA»)

- R1. THE app SHALL keep one AI scope: a set of included folders (each an indexed root or a
  folder inside one), a set of excluded folders inside included ones, and a set of document
  types (PDF, Word, Excel, PowerPoint, text and Markdown, OpenDocument, RTF), matched by file
  extension (new: `SearchFilters.kinds` only knows «Document»). By default every
  indexed root and every type is included, so 0.5 behaviour is unchanged until the user narrows it.
- R2. A document SHALL be visible to the AI WHEN its path is inside an included folder, not
  inside an excluded folder deeper than that included one, and its type is selected. The
  deepest matching folder wins (an included folder inside an excluded one is visible).
- R3. THE Chat (VFS-49), and THE MCP tools `search_documents`, `read_passage`,
  `related_documents` and `search` (its content part), SHALL return only passages and documents
  visible to the AI. A `read_passage` (`file_id`, `ordinal`) or `related_documents` (`file_id`)
  call on a document that is not visible SHALL be the same plain-words tool error as an unknown
  id, so a client cannot read hidden text by guessing ids; related lists SHALL omit hidden documents.
- R4. Names, folders, dates and sizes SHALL stay searchable by the AI everywhere
  (`search_files`, the name part of `search`), whatever the AI scope, so «¿dónde está X?» always
  answers (owner, 2026-12-10, 2B). Content search inside the VFS window SHALL be unaffected.
- R5. THE AI scope SHALL be a filter at query time over the stores VFS already has: no new
  index, no re-reading and no re-embedding when it changes; a change applies to the next question.
- R6. THE scope SHALL live in one small file in the app data folder, written by the app
  atomically and read (never written) by the MCP server on each call, so a change in Ajustes
  reaches a running MCP server without a restart.
- R6a. WHEN the scope file is missing, THE scope SHALL be the default (everything visible, R1).
  IF the scope file exists but cannot be read or parsed, THEN THE Chat and the MCP content tools
  SHALL return no content, `index_status` SHALL say the scope is unreadable, and the Chat SHALL
  say so in one line (fail closed, D7); names and folders stay searchable (R4).

Settings screen (Ajustes → «Preguntar (IA)»)

- R7. Ajustes SHALL show «Qué puede leer la IA»: the tree of indexed folders with a tri-state
  checkbox per folder (checked, unchecked, mixed when some subfolder differs), lazily expanded
  one level at a time from the index (`dirs` by `parent_id`, index `dirs_parent`), and a row of type chips. Unchecking a folder hides its
  content from the AI; checking one inside it brings that subfolder back.
- R8. THE screen SHALL say in one line that names and folders remain findable, and show how many
  read documents the AI can see out of the total.
- R9. Expanding a folder SHALL read only that folder's direct subfolders from `dirs` and answer within 100 ms on the 238,000-file development index; the tree SHALL never list files.

MCP for voice copilots and AI apps

- R10. `search_files` and `search_documents` SHALL accept `modified_from` and `modified_to`
  (ISO dates; from inclusive, to exclusive), mapped onto the existing `SearchFilters` dates;
  `search_files` SHALL also accept `sort` (`relevance`, `newest`, `oldest`), mapped onto the name
  search's existing `SortOrder`. Content results stay ranked by relevance (content retrieval has
  no sort, and ordering fused results by date would change how much a search reads), so «¿cuándo hice esto?» and
  «lo último que guardé sobre X» answer in one call (owner, 2026-12-10, 4A: the file's modified
  date; dates written inside a document are read from its passages by the client).
- R11. A new tool `search` SHALL answer one query with, in one response, the best folders and
  files by name (at most 10) and the best documents by content (at most 5, each with its best
  passage), under the same date filters, within 1 s on the development Mac for a warm index and
  meaning off. Its description SHALL tell a client to use it first and the narrower tools to
  go deeper.
- R12. THE server SHALL expose one MCP prompt, `answer_from_my_documents`, that tells the client
  how to answer from VFS: search first, read passages, cite each path, and say when nothing was
  found. It SHALL hold no model call: the client's own model writes the answer (owner,
  2026-12-10, 1A).
- R13. `index_status` SHALL also report whether the AI scope is narrowed and how many read
  documents it hides, so a client can tell the user why something is missing.

## Acceptance scenarios

Tests cite these ids (`VFS-55 AC-<m>`) in their doc comments.

- AC-1 (R1, R2) Given roots A and B, A/privado excluded and A/privado/publicable included, When
  visibility is asked, Then A/x.pdf, A/privado/publicable/y.pdf and B/z.docx are visible and
  A/privado/w.pdf is not; with only PDF selected, B/z.docx is not.
- AC-2 (R3) Given A/privado excluded and a document there with the word «hipoteca», When
  `search_documents` or the Chat retrieval asks for «hipoteca», Then no hit or passage comes
  from A/privado; `read_passage` on its passage id is the same tool error as an unknown id.
- AC-3 (R4) Given the same scope, When `search_files` asks for that document's name, Then it is
  found with its path; the VFS window's content search still finds «hipoteca» there.
- AC-4 (R5, R6) Given a running MCP server, When the app writes a narrower scope, Then the next
  call honours it, and neither `content.db` nor `vectors.db` is written.
- AC-5 (R7, R9) Given a root with subfolders, When the user expands it, Then only its direct
  subfolders appear; unchecking the root and checking one subfolder shows the root as mixed and
  saves one excluded and one included folder.
- AC-6 (R10) Given files modified in 2024 and 2025, When `search_files` asks with
  `modified_from` 2025-01-01 and `sort` `newest`, Then only 2025 files come back, newest first.
- AC-6b (R10) Given documents with the word «presupuesto» modified in 2024 and 2025, When
  `search_documents` asks with `modified_from` 2025-01-01, Then only the 2025 documents come back.
- AC-7 (R11) Given an index with a folder «Proyecto Faro» and a document mentioning it, When
  `search` asks for «proyecto faro», Then the response holds the folder with its path and the
  document with a passage, in one call.
- AC-8 (R12) Given the server, When a client sends `prompts/list` and `prompts/get` for
  `answer_from_my_documents`, Then it receives the prompt text and the server makes no network
  call.
- AC-9 (R6a) Given a corrupt or truncated scope file, When `search_documents`, `read_passage` or
  the Chat retrieval asks, Then no content is returned and `index_status` reports the scope as
  unreadable; with no scope file at all, content is visible as by default.
- AC-10 (R8, R13) Given 10 read documents of which 3 sit in an excluded folder, When
  `index_status` is called or the Ajustes screen loads, Then both report the scope as narrowed
  with 3 hidden (7 of 10 visible).
- The time budgets of R9 (100 ms per expand) and R11 (1 s) are checked with `vfs bench` numbers in
  the PRs that build them, not by a unit test.

## Non-goals

- VFS writing the answer over MCP with the user's key (owner, 1A): the client is the model.
- Extracting dates written inside documents (owner, 4A).
- A separate AI index, or excluding folders from reading content at all (that stays issue 198,
  for the local search side, if a user asks).
- Per-client scopes (one scope for every AI app), write tools, a network transport (VFS-54).
- Memory, learned facts, a graph or notes for the client (VFS gives access, `docs/vision.md`).

## Pre-mortem

- Slow PC and HDD: the filter is a path-prefix and extension check on hits VFS already fetched;
  the tree reads one folder's children per expand from `index.db` (`dirs_parent`). No scan, no I/O
  between questions.
- Paths over 260 characters, NFC/NFD, case: scope folders are stored as the index's own paths
  and compared with the index's comparison, as `SearchFilters.folder` already does.
- Antivirus: one small settings file, written atomically (temp file and rename).
- Killed mid-write: the rename is atomic; an unreadable file fails closed (R6a, AC-9). A file
  the user deletes by hand falls back to the default, as on a fresh install.
- A million matches: limits stay as in VFS-54. The filter is pushed into retrieval as a path
  and extension condition, so a narrowed scope still fills the page without over-fetching; the
  PR reports `vfs bench` numbers before and after (rubric R7).
- Permission-denied, links, cloud placeholders: n/a because no user file is opened.
- Opening, writing, moving or deleting user files: no.
- A root removed while its folders are in the scope: entries outside every root are ignored and
  dropped on the next save.
- Does any of this already ship? Chat limits a question to a folder or a document (VFS-49), and
  `SearchFilters` already has dates and folder; nothing restricts what the AI sees across
  questions, and VFS-54 exposes no date filter, sort, combined search or prompt.

## Plan (PRs, in order)

1. **Core AI scope**: the scope file, the visibility check (AC-1), applied in retrieval for the
   Chat and in the four MCP content tools, fail-closed on a bad file (AC-1 to AC-4, AC-9).
2. **MCP for voice copilots**: date filters and sort (AC-6, AC-6b), `search` (AC-7), the prompt
   (AC-8), `index_status` fields (AC-10); `docs/mcp.md` with a setup snippet for the voice copilot.
3. **Ajustes screen**: the lazy tree with tri-state checkboxes and type chips (AC-5, AC-10), both
   catalogs (ES, EN), checked in WKWebView as well as Chrome.
4. **Release 0.6**: Chrome and Brave bookmarks (VFS-44) and the MCP server (VFS-54), already in
   main, plus 1–3; notes and the roadmap row.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | Who writes the answer over MCP | The client's model; VFS returns paths and passages | owner (1A) | 2026-12-10 |
| D2 | What is selected | Two levels: local search reads everything indexed; a separate AI scope limits Chat and MCP content; names and folders always visible | owner (2B) | 2026-12-10 |
| D3 | Interface | Folder tree with tri-state checkboxes plus type chips, in Ajustes, the selective-sync pattern | owner (3A) | 2026-12-10 |
| D4 | Which date answers «¿cuándo?» | The file's modified date, already indexed | owner (4A) | 2026-12-10 |
| D5 | Where the scope is stored | A JSON file in the app data folder, not `index.db`: the MCP server opens indexes read-only and must see changes without a restart | agent | 2026-12-10 |
| D6 | Filter or separate index | Filter at query time: zero index cost, instant changes | agent | 2026-12-10 |
| D7 | Fail mode | Closed: if the scope file exists but cannot be read, the AI sees no content; a missing file is the default (everything visible) | agent | 2026-12-10 |
| D8 | Sort by date for content | Not in 0.6: date filters only; the client orders what it gets | agent | 2026-12-10 |

## Open questions

None blocking.
