# VFS-54 — A local, read-only MCP server

- **Status**: approved (owner asked for it, 2026-11-29; D1–D4 recommended in the thread).
- **Size**: L. The app's executable gains a second way to start (`--mcp`), on Windows and
  macOS.
- **Links**:
  - [`docs/roadmap.md`](../../docs/roadmap.md) D2 and [`docs/vision.md`](../../docs/vision.md)
    «Boundary with the work copilot»: a local read-only MCP server.
  - [VFS-1](../vfs-1-core-search/spec.md) name search, [VFS-6](../vfs-6-bookmarks/spec.md) and
    [VFS-44](../vfs-44-sources/spec.md) bookmarks, [VFS-2](../vfs-2-content-search/spec.md) R15
    `retrieve` and `passage_text`, [VFS-29](../vfs-29-hybrid-search/spec.md) search by meaning
    (R11, R13, R15), [VFS-53](../vfs-53-related-topics/spec.md) «Relacionados».
  - [Model Context Protocol](https://modelcontextprotocol.io/specification), stdio transport.

## Problem

The author's other project (a work copilot) and AI apps such as Claude Desktop want to search the
user's archive and read the passages they cite, as the Chat tab does. Today only the VFS window
can run those searches. VFS already has every search as a library call over its local indexes;
what is missing is a way for another local program to call them that stays read-only, opens no
network port, needs no open window, and costs nothing while no one asks.

## Requirements (EARS)

Transport and lifetime

- R1. THE server SHALL speak MCP (JSON-RPC 2.0, one message per line) on its
  standard input and output, answer `initialize`, `ping`, `tools/list` and `tools/call`, and
  exit when its input closes. It SHALL open no network socket.
- R2. WHILE no request is in flight, THE server SHALL hold no thread but the one blocked on its
  input and run no work (D3); the embedding model, when search by meaning is on, SHALL load only
  for a search by meaning and be released after VFS-29's idle release (R15, 5 minutes).
- R3. THE server SHALL find the app's data folder by itself (the app's local data folder,
  `app.vfs.desktop`) and accept `--data-dir <dir>` instead.

Read-only

- R4. THE server SHALL open every index read-only: no session marker, no recovery, no
  migration, no root backup, no indexer, no bookmark refresh; a call that would write SHALL fail.
  It SHALL never open, write, move or delete a user file: passages come from `content.db`.
- R5. THE server SHALL follow the app's switches: bookmarks only while a browser's bookmarks are
  on (VFS-44), content only while content search is on (VFS-27), meaning and related documents
  only while search by meaning is on and serves (VFS-29 R11). It SHALL store nothing about the
  client or its questions (D4).

Tools (each result cites the item's absolute path, or the bookmark's address)

- R6. `search_files` SHALL run the app's name and folder search over files and bookmarks
  (VFS-1, VFS-44 `search_sources`) with optional kinds, folder, names-only scope, source and a
  limit of at most 50 hits.
- R7. `search_documents` SHALL run `retrieve` (VFS-2 R15) over document content, fused with
  search by meaning when it serves (VFS-29 R11), with optional kinds, folder and a limit of at
  most 20 documents; each hit carries its file id, path, title, score, whether it was found by
  meaning, and its passages (ordinal, page, snippet). The response says whether meaning was
  used, off or unavailable (VFS-29 R13).
- R8. `read_passage` SHALL return the text of one chunk of a document joined with at most 2
  chunks before and 2 after (VFS-2 R15 `passage_text`), with the document's path and the pages
  it covers.
- R9. `related_documents` SHALL return up to 5 documents related to a document (VFS-53 R5), each
  with its path, similarity and closest passage.
- R10. `index_status` SHALL return the roots, the file count, and whether content, meaning and
  bookmarks are on, so a client knows which tools can answer.
- R11. IF a tool cannot answer (no index yet, content off, an unknown id), THEN THE server SHALL
  return a tool error in plain words, and keep serving.

Packaging

- R12. WHEN the app's executable starts with `--mcp` (and optionally `--data-dir <dir>`), IT
  SHALL serve the MCP server on its standard input and output and start no window, no Tauri
  runtime and no single-instance check; the installer gains no file (D1).

## Acceptance scenarios

Tests cite these ids (`VFS-54 AC-<m>`) in their doc comments.

- AC-1 (R1) Given the server, When a client sends `initialize`, `notifications/initialized`
  and `tools/list`, Then it answers with the server name and version and the five tools, sends
  nothing for the notification, and answers an unknown method with JSON-RPC error -32601.
- AC-2 (R4) Given an index, When it is opened read-only, Then no session marker is created and
  adding a root fails without changing the index.
- AC-3 (R6, R11) Given an index holding `factura-dentista.pdf`, When `search_files` asks for
  «factura dentista», Then the hit carries its absolute path; with no index in the data folder,
  the call is a tool error and the next call is still answered.
- AC-4 (R7, R8, R5) Given a content store with a document, When `search_documents` asks for one
  of its words, Then the hit carries its path and a passage, `meaning` is `off`, and
  `read_passage` on that passage returns its text and path; with content off, both are tool
  errors.
- AC-5 (R12) Given the app's executable, When it starts with `--mcp` and receives
  `initialize`, Then it answers with the app's version and exits once its input closes.

## Non-goals

- Writing anything anywhere: no notes, tags, saved searches, root changes or bookmark changes.
- Asking the user's AI key for an answer: the client is the model; VFS returns passages.
- Memory, learned facts or a graph for the client (VFS gives access, `docs/vision.md`).
- A network transport (HTTP, SSE) or a server inside the running app's window (D1).
- A switch or configuration screen in Ajustes (D2); a later change may show the snippet to copy.
- Reading the full text of a whole document in one call: passages are capped (R8).

## Pre-mortem

- Slow PC and HDD: each call is one indexed SQLite read, as in the window; no scan, no
  background I/O. Meaning loads the 0.57 GB query model only on demand (R2).
- Paths over 260 characters, NFC/NFD: paths come from the index, built as the window builds them.
- Antivirus: no new file; the signed app executable runs in a second mode.
- Killed mid-request: it only reads; SQLite read transactions leave nothing behind.
- A million matches: limits cap every tool (R6–R9); the core's own caps and deadline apply.
- Permission-denied, links, cloud placeholders: n/a because no user file is opened.
- Opening, writing, moving or deleting user files: no (R4).
- The app writing while the server reads: WAL lets readers run beside the app's writer; the
  server never takes a write lock.
- Does any of this already ship? `grep -rni mcp crates apps` finds nothing; the roadmap lists it
  as D2.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | Where the server runs | A process the client starts over stdio: no port, works with the window closed, asleep between calls. A server inside the running app would need the window open and a local port. The process is the app's own executable in `--mcp` mode, not a new one: a separate `vfs-mcp` measured 2.3 MB (1.2 MB compressed), and the 0.5.0 Windows installer is 15.48 MB of VFS-27's 16 MB; the app already links every crate the server needs. The crate's `vfs-mcp` binary stays for development only | agent, recommended to owner | 2026-11-29 |
| D2 | A switch in Ajustes | None in v1: the server does nothing until the user adds it to their AI app's settings, and it follows the app's own switches (R5) | agent, recommended to owner | 2026-11-29 |
| D3 | MCP library | Hand-written JSON-RPC over `serde_json` (synchronous, ~300 lines): the `rmcp` SDK brings an async runtime and schema generation, too heavy for five tools | agent | 2026-11-29 |
| D4 | What the server keeps | Nothing: no log of questions, no cache on disk; open connections and the meaning ranker live only while the process does | agent | 2026-11-29 |

## Open questions

None.
