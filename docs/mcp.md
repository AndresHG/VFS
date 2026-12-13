# Connecting an AI app to VFS (MCP)

VFS can answer an AI app on the same computer, such as Claude Desktop or the author's other
project, through the [Model Context Protocol](https://modelcontextprotocol.io). The app starts
VFS's executable with `--mcp` and talks to it over standard input and output: no network port
is opened and the VFS window need not be open. Specs: [VFS-54](../specs/vfs-54-mcp-server/spec.md),
[VFS-55](../specs/vfs-55-ai-scope-mcp/spec.md), [VFS-56](../specs/vfs-56-061-polish/spec.md).

Nothing answers until the user turns on «Permitir que otras aplicaciones de IA consulten VFS»
in Ajustes › Avanzado (off by default, also after an upgrade from 0.6.0; the setting is the file
`mcp.json` in the data folder). While it is off, every tool call returns an error that says where
to turn it on; the AI app still connects and lists the tools. The server reads the setting on
each call, so turning it on or off needs no restart of the AI app.

Everything is read-only. The server reads the indexes VFS already built and never opens,
changes or moves a file. It follows the switches in VFS's Ajustes: documents only while search
inside documents is on, meaning and related documents only while search by meaning is on,
bookmarks only for the browsers switched on. Document content also follows «Qué puede leer la
IA» (the file `ai-scope.json` in the data folder): the AI app reads only the folders and file
types chosen there, and nothing until some folder is chosen. Other documents never reach it as
a passage or a result of `search_documents` or `related_documents`, while their names stay
findable with `search_files`. If that file cannot be read, the AI app gets no content at all
until it is fixed. What the AI app does with the answers (for
example sending a passage to its cloud model) is up to that app.

## Tools

| Tool | What it returns |
|---|---|
| `search` | One call for a spoken question: up to 10 files by name and 5 documents by content, each with one passage |
| `search_files` | Files, folders and bookmarks by name and folder path, with each absolute path or address; `modified_from` / `modified_to` (YYYY-MM-DD) and `sort` (`relevance`, `newest`, `oldest`); with no query and a filter, what the filter keeps, such as the newest files of a folder |
| `retrieve` | The best passages, with their text, for a question asked in up to 4 phrasings (`queries`), fused without duplicates; `file_ids` limits it to up to 20 given documents (other filters then do not apply), `max_chars` caps the text (default 12,000) |
| `search_documents` | Documents by their words, fused with search by meaning when it is on; path, title, passages; `modified_from` / `modified_to` |
| `read_document` | A document's text by `file_id` or path, in whole passages from `ordinal` up to `max_chars` (default 8,000), with `next_ordinal` to read on |
| `list_folder` | An indexed folder's subfolders and files (sizes, dates, counts), by name or newest, paged; no path lists the indexed folders |
| `file_info` | One file's card by path or `file_id`: kind, size, date, whether its content is read and whether the AI may read it |
| `read_passage` | The text of one passage (and up to two neighbours on each side), with its path and pages |
| `related_documents` | Up to 5 documents about the same subject as a document |
| `index_status` | Indexed folders, file count, which of content, meaning and bookmarks are on, `ai_scope` (`empty`, `chosen` or `unreadable`) and `ai_hidden_documents`, the read documents the AI cannot read |

The content tools (`retrieve`, `search_documents`, `read_document`, `read_passage`,
`related_documents`) answer only from what
the AI may read, set in VFS's Ajustes; a hidden document answers as an unknown one. Names stay
findable with `search_files`.

Every result also comes as `structuredContent` that matches the tool's `outputSchema`, and its
first 20 distinct paths as `resource_link`s with a `file://` URI. Searches report `total` and take `offset`
to page.

Dates are the file's modified date, the one Explorer and Finder show; VFS does not read dates
written inside documents. The server also offers the prompt `answer_from_my_documents`: it
tells the AI app's model to answer only from VFS's passages and to cite each path, so the
answer is written by the app's own model and VFS needs no AI key.

## Setup

1. In VFS, open Ajustes › Avanzado and turn on «Permitir que otras aplicaciones de IA consulten
   VFS».
2. Press «Conectar una aplicación…». For Claude Desktop it shows the configuration with this
   computer's path to VFS already in it; «Copiar» copies it. In Claude Desktop, open Settings ›
   Developer › Edit Config, paste it into `claude_desktop_config.json` (if other servers are
   there, add only the `"vfs"` block) and save. For another app, «Otra aplicación» shows the
   executable to run with the argument `--mcp`. VFS never edits another app's configuration.
3. Quit the AI app completely and open it again.

On macOS, a VFS opened straight from Downloads or from the disk image runs from a temporary
copy whose path changes on every launch; the dialog then asks to move VFS to Aplicaciones first.

The configuration it produces looks like this. macOS:

```json
{
  "mcpServers": {
    "vfs": {
      "command": "/Applications/VFS.app/Contents/MacOS/vfs-desktop",
      "args": ["--mcp"]
    }
  }
}
```

Windows (the installer puts VFS in your user's local programs folder):

```json
{
  "mcpServers": {
    "vfs": {
      "command": "C:\\Users\\<you>\\AppData\\Local\\VFS\\vfs-desktop.exe",
      "args": ["--mcp"]
    }
  }
}
```

A voice copilot or any other MCP client is set up the same way: the command is the
executable above, the single argument is `--mcp`.

`--data-dir <folder>` points the server at another VFS data folder; by default it reads the
one the app uses (`~/Library/Application Support/app.vfs.desktop` on macOS,
`%LOCALAPPDATA%\app.vfs.desktop` on Windows).

To disconnect, turn the switch off, or remove the `"vfs"` block from the app's configuration.
«Cómo funciona», next to the switch, says the same in the app.

## Cost

Between questions the process waits on its input and uses no CPU; about 20 MB of memory after
searches over a 238,000-file index. A search by meaning loads the local model (about 0.57 GB)
on first use and releases it after 5 minutes without one, as the app does.
