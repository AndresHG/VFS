# Connecting an AI app to VFS (MCP)

VFS can answer an AI app on the same computer, such as Claude Desktop or the author's other
project, through the [Model Context Protocol](https://modelcontextprotocol.io). The app starts
VFS's executable with `--mcp` and talks to it over standard input and output: no network port
is opened and the VFS window need not be open. Spec: [VFS-54](../specs/vfs-54-mcp-server/spec.md).

Everything is read-only. The server reads the indexes VFS already built and never opens,
changes or moves a file. It follows the switches in VFS's Ajustes: documents only while search
inside documents is on, meaning and related documents only while search by meaning is on,
bookmarks only for the browsers switched on. What the AI app does with the answers (for
example sending a passage to its cloud model) is up to that app.

## Tools

| Tool | What it returns |
|---|---|
| `search_files` | Files, folders and bookmarks by name and folder path, with each absolute path or address |
| `search_documents` | Documents by their words, fused with search by meaning when it is on; path, title, passages |
| `read_passage` | The text of one passage (and up to two neighbours on each side), with its path and pages |
| `related_documents` | Up to 5 documents about the same subject as a document |
| `index_status` | Indexed folders, file count, which of content, meaning and bookmarks are on, `ai_scope` (`all`, `narrowed` or `unreadable`) and `ai_hidden_documents`, the read documents the AI cannot read |

The content tools (`search_documents`, `read_passage`, `related_documents`) answer only from what
the AI may read, set in VFS's Ajustes; a hidden document answers as an unknown one. Names stay
findable with `search_files`.

## Setup

Add VFS as a stdio server in the AI app's MCP settings. For Claude Desktop, in
`claude_desktop_config.json`:

macOS:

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

`--data-dir <folder>` points the server at another VFS data folder; by default it reads the
one the app uses (`~/Library/Application Support/app.vfs.desktop` on macOS,
`%LOCALAPPDATA%\app.vfs.desktop` on Windows).

## Cost

Between questions the process waits on its input and uses no CPU; about 20 MB of memory after
searches over a 238,000-file index. A search by meaning loads the local model (about 0.57 GB)
on first use and releases it after 5 minutes without one, as the app does.
