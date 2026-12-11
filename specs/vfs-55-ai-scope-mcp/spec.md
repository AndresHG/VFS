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

- R1. THE app SHALL keep one AI scope: folders the user chooses (`include`), folders taken out
  of them again (`exclude`), each an indexed root or a folder inside one, folder names whose
  every folder is included wherever it is (`names`, «Todas las carpetas llamadas X»: exact
  name, case and accents folded, no patterns), and a set of document
  types (PDF, Word, Excel, PowerPoint, text and Markdown, OpenDocument, RTF), matched by file
  extension (new: `SearchFilters.kinds` only knows «Document»). Nothing is visible until the
  user includes a folder (opt-in, owner 2026-12-10: archives of millions of files); an empty
  type set means every type.
- R2. A document SHALL be visible to the AI WHEN its type is selected and the deepest folder of
  the scope holding it is an included one (an excluded folder inside an included one is hidden;
  an included folder inside an excluded one is visible again). A folder a name rule matches
  counts as an included folder at its own depth.
- R2a. WHILE no folder is included, THE Chat SHALL answer a question with one line that sends
  the user to «Qué puede leer la IA» in Ajustes, and THE MCP content tools SHALL return a
  plain-words tool error saying no folder is chosen; names and folders stay searchable (R4).
- R3. THE Chat (VFS-49), and THE MCP tools `search_documents`, `read_passage`,
  `related_documents` and `search` (its content part), SHALL return only passages and documents
  visible to the AI. A `read_passage` (`file_id`, `ordinal`) or `related_documents` (`file_id`)
  call on a document that is not visible SHALL be the same plain-words tool error as an unknown
  id, so a client cannot read hidden text by guessing ids; related lists SHALL omit hidden documents.
- R4. Names, folders, dates and sizes SHALL stay searchable by the AI everywhere
  (`search_files`, the name part of `search`), whatever the AI scope, so «¿dónde está X?» always
  answers (owner, 2026-12-10, 2B). Content search inside the VFS window SHALL be unaffected.
- R5. For the Chat and MCP, THE AI scope SHALL be a filter at query time over the stores VFS
  already has: no new index and no re-reading when it changes; a change applies to the next
  question.
- R5a. THE meaning index (VFS-29, VFS-53) SHALL embed only documents visible to the AI: a run
  embeds what the scope shows and drops the vectors of what it no longer shows, and a scope
  change starts a run. Search by words keeps reading every indexed document (owner, 2026-12-10:
  embedding a whole archive costs too much; words are cheap). While no folder is included,
  nothing is embedded, and an unreadable scope file stops runs without dropping vectors.
- R6. THE scope SHALL live in one small file in the app data folder, written by the app
  atomically and read (never written) by the MCP server on each call, so a change in Ajustes
  reaches a running MCP server without a restart.
- R6a. WHEN the scope file is missing, THE scope SHALL be empty (nothing visible, R1, R2a).
  IF the scope file exists but cannot be read or parsed, THEN THE Chat and the MCP content tools
  SHALL return no content, `index_status` SHALL say the scope is unreadable, and the Chat SHALL
  say so in one line (fail closed, D7); names and folders stay searchable (R4).

Settings screen (Ajustes → «Preguntar (IA)»)

- R7. Ajustes SHALL show «Qué puede leer la IA» as a short list of the folders the AI reads
  (each with its readable documents and the subfolders taken out of it, «excepto …», each with
  «Incluirla también»), «Quitar» per folder, «Empezar de cero», «Añadir carpetas…» and the
  document types (all by default, «cambiar» shows the type chips). With nothing chosen it says
  the AI reads nothing yet (owner, 2026-12-11: variant D).
- R7a. «Añadir carpetas…» SHALL open a window that starts on a search of folders by name
  (accent and case folded, at most 6 results, each with its shortened path and documents), with
  a second tab that explores the folders level by level from the indexed roots, with a
  shortened breadcrumb. Each folder offers the one action that changes it: «Añadir», «Quitar»,
  «Excluir» (inside an included folder) or «Volver a incluir». WHEN several folders share the
  exact name searched, the window SHALL offer «Todas las carpetas llamadas X» as one rule. The
  window edits a draft, says how many documents the AI would read with it, and only «Guardar»
  writes the scope.
- R8. THE screen SHALL say in one line that names and folders remain findable, show how many
  read documents the AI can read out of the total and, while search by meaning is on, about how
  long preparing them takes the first time; above 100,000 documents it SHALL suggest choosing
  more specific folders.
- R9. Listing a folder's subfolders or searching folders SHALL read only `dirs` (never files)
  for the rows and answer within 100 ms on the 238,000-file development index; the document
  counts of the shown rows come after, in one request.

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
- R13. `index_status` SHALL also report the AI scope (`empty`, `chosen` or `unreadable`) and how
  many read documents the AI cannot read, so a client can tell the user why something is missing.

MCP retrieval and reading (owner, 2026-12-10: core and package A; no reveal in folder, absolute
paths only)

- R14. A tool `retrieve` SHALL return the best passages (not documents) of the visible archive,
  each with its text, score, path, pages, `file_id` and `ordinal`, under the folder, type and
  date filters of `search_documents`; through the same retrieval the Chat uses.
- R15. `retrieve` SHALL accept `queries` (up to 4 phrasings of one question), fused into one
  list without duplicates by reciprocal rank; `file_ids`, to retrieve only inside those
  documents; and `max_chars`, a budget on the total passage text, besides `limit`.
- R16. A tool `read_document` SHALL return a visible document's text by `file_id` or path in
  ranges of passages, from an `ordinal`, up to about 8,000 characters, with `next_ordinal` to
  continue; a hidden document SHALL be the same error as an unknown one.
- R17. A tool `list_folder` SHALL list an indexed folder's direct subfolders and files with
  size, modified date and counts, sorted by name or date, paged; names, so visible whatever the
  scope (R4).
- R18. `search_files` SHALL accept an empty query WHEN a date, folder or type filter is given,
  so «lo último que guardé» answers with `sort` `newest`.
- R19. A tool `file_info` SHALL turn a path into its card: `file_id`, size, dates, kind, whether
  its content is read, its pages, and whether the AI may read it (and if not, why).
- R20. Every tool SHALL declare an `outputSchema` and return `structuredContent` (with the same
  JSON as text), the first 20 distinct result paths also as `resource_link`s with a `file://`
  URI (a long listing would otherwise double its size), and searches
  SHALL report `total` and `offset` for paging.

## Acceptance scenarios

Tests cite these ids (`VFS-55 AC-<m>`) in their doc comments.

- AC-1 (R1, R2) Given roots A and B, nothing chosen, When visibility is asked, Then nothing is
  visible. Given A and B included, A/privado excluded and A/privado/publicable included, Then
  A/x.pdf, A/privado/publicable/y.pdf and B/z.docx are visible and A/privado/w.pdf is not; with
  only PDF selected, B/z.docx is not.
- AC-1b (R2a) Given no folder chosen, When the Chat asks or `search_documents` is called, Then
  the Chat's error is `scope_empty` and the tool error says no folder is chosen.
- AC-2 (R3) Given A/privado excluded and a document there with the word «hipoteca», When
  `search_documents` or the Chat retrieval asks for «hipoteca», Then no hit or passage comes
  from A/privado; `read_passage` on its passage id is the same tool error as an unknown id.
- AC-3 (R4) Given the same scope, When `search_files` asks for that document's name, Then it is
  found with its path; the VFS window's content search still finds «hipoteca» there.
- AC-4 (R5, R6) Given a running MCP server, When the app writes a narrower scope, Then the next
  call honours it, and neither `content.db` nor `vectors.db` is written.
- AC-5 (R7, R7a, R9) Given a root with subfolders, When the window explores it, Then only its
  direct subfolders appear; adding the root and excluding one subfolder saves one included and
  one excluded folder, and the list shows the root «excepto» that subfolder.
- AC-16 (R1, R2, R7a) Given folders named «Facturas» in two places and a third elsewhere, When
  the user adds «Todas las carpetas llamadas Facturas», Then the documents of all three are
  visible, a «Facturas» folder created later is too, and excluding one of them hides it.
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
  unreadable; with no scope file at all, the scope is empty (AC-1b).
- AC-10 (R8, R13) Given 10 read documents of which 3 sit in an excluded folder of an included
  root, When `index_status` is called or the Ajustes screen loads, Then both report the scope as
  chosen with 3 hidden (7 of 10 visible); with nothing chosen, as empty with 10 hidden.
- AC-11 (R5a) Given a root with folders A and B, A included, When a meaning run completes, Then
  only A's documents have vectors; When B is then included and A excluded, Then the next run
  embeds B's and drops A's.
- AC-12 (R14, R15) Given documents about «hipoteca» in two files, When `retrieve` asks with two
  phrasings, Then passages come back once each, ranked; with `file_ids` of one file, only its
  passages; with `max_chars` 500, their text totals at most 500 characters.
- AC-13 (R16) Given a visible document of 20 passages, When `read_document` reads from ordinal 0,
  Then it returns passages up to the budget and `next_ordinal`; reading on from there returns
  the rest; for a hidden document, the unknown-document error.
- AC-14 (R17, R18, R19) Given a folder with a subfolder and 3 files, When `list_folder` lists it,
  Then 4 entries with sizes and dates; When `search_files` asks with no query, a folder and
  `sort` `newest`, Then its files newest first; When `file_info` asks for one file's path, Then
  its card says whether the AI may read it.
- AC-15 (R20) Given any tool call, Then the result has `structuredContent` matching the tool's
  `outputSchema`, and each of its first 20 distinct paths also comes as a `resource_link`.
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
3. **Opt-in scope** (R1, R2, R2a, R6a, R13; AC-1, AC-1b, AC-9, AC-10), with this spec update.
4. **Meaning follows the scope** (R5a, AC-11).
5. **MCP retrieval** (R14, R15; AC-12), then **MCP reading** (R16–R20; AC-13 to AC-15).
6. **Ajustes screen** (variant D): the list of included folders, the window with folder search
   and level-by-level exploring, name rules, the counter (AC-5, AC-10, AC-16); a saved scope
   starts a meaning run (R5a); both catalogs (ES, EN), checked in WKWebView as well as Chrome.
7. **Release 0.6**: Chrome and Brave bookmarks (VFS-44) and the MCP server (VFS-54), already in
   main, plus 1–6; notes and the roadmap row.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | Who writes the answer over MCP | The client's model; VFS returns paths and passages | owner (1A) | 2026-12-10 |
| D2 | What is selected | Two levels: local search reads everything indexed; a separate AI scope limits Chat and MCP content; names and folders always visible | owner (2B) | 2026-12-10 |
| D3 | Interface | A short list of included folders and a window to add them, searching folders by name first, exploring by levels second (variant D); replaces the tri-state tree, which needs too many clicks in archives of millions of files | owner | 2026-12-11 |
| D4 | Which date answers «¿cuándo?» | The file's modified date, already indexed | owner (4A) | 2026-12-10 |
| D5 | Where the scope is stored | A JSON file in the app data folder, not `index.db`: the MCP server opens indexes read-only and must see changes without a restart | agent | 2026-12-10 |
| D6 | Filter or separate index | Filter at query time: zero index cost, instant changes | agent | 2026-12-10 |
| D7 | Fail mode | Closed: if the scope file exists but cannot be read, the AI sees no content; a missing file is an empty scope (D9) | agent | 2026-12-10 |
| D8 | Sort by date for content | Not in 0.6: date filters only; the client orders what it gets | agent | 2026-12-10 |
| D9 | Default scope | Opt-in: nothing until the user includes folders; the 0.5 Chat asks for a choice | owner | 2026-12-10 |
| D10 | What the meaning index embeds | Only what the AI scope shows; words still cover everything | owner | 2026-12-10 |
| D11 | MCP additions in 0.6 | Retrieval core and package A; no reveal in folder over MCP | owner | 2026-12-10 |
| D12 | How a name rule applies | One test on the document's folded folder path: a component equal to the name, deeper than every folder entry holding the document (a named root is an include). New folders count, the deepest rule still wins, and the cost does not grow with the folders of that name: listing 296 of them as entries took 870 ms per count on the development index, the path test 15 ms | agent | 2026-12-11 |

## Open questions

None blocking.
