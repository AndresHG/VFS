# VFS-56 — 0.6.1 polish: one bar for Buscador and Chat, clearer Ajustes, AI file types, MCP switch

- **Status**: agreed (owner 2026-12-13: the designer's renders and every recommended option)
- **Size**: M per PR, three PRs: (1) the shared top bar, (2) Ajustes Documentos and IA, (3) MCP
  in Avanzado.
- **Links**: [VFS-49](../vfs-49-chat-tab/spec.md) Chat, [VFS-55](../vfs-55-ai-scope-mcp/spec.md)
  AI scope and MCP, [VFS-54](../vfs-54-mcp-server/spec.md) MCP server, [`docs/mcp.md`](../../docs/mcp.md).

## Problem

Owner feedback on 0.6.0. The Buscador/Chat switch sits in a different place on each screen,
and the Chat screen has no way to reach Ajustes or feedback. In Ajustes › Documentos the first
card runs three parts together and does not say which file types are read. In Ajustes › IA the
folder choice hides below a long section. The AI can be limited by folder but the file-type
choice is buried. The MCP server can only be found in the docs, and nothing in the app turns it
on or off or says how to connect an AI app.

## Requirements (EARS)

Shared top bar (PR 1)

- R1. THE window SHALL show one top bar on both screens, the Buscador | Chat switch at its left
  and two icon buttons at its right, feedback (megaphone) then Ajustes (gear), at the same
  place on both screens and at every window width; the text buttons for Ajustes and feedback
  leave the bottom bar.
- R2. Each icon button SHALL have an accessible name and a tooltip («Enviar comentarios»,
  «Ajustes») that show on hover and on keyboard focus, and a hit area of at least 2.5rem.
- R3. Ctrl+, (Cmd+, on macOS) SHALL open Ajustes from either screen.
- R4. Focus order SHALL be switch, then the screen's content (the search box keeps autofocus),
  with the icons after the switch; a window under 760 px high shrinks the bar.

Ajustes › Documentos and IA (PR 2)

- R5. The two Documentos cards SHALL carry a one-line explanation with an example each
  («fianza» finds a scanned contract; «gastos médicos» finds a dentist's invoice).
- R6. The first card SHALL show its parts as separate, titled sections: what it does, «Qué
  tipos lee» (the type groups and their extensions, from the same list the AI types use),
  «Progreso» (a bar whose colour matches the «Leídos» dot, and the pending counts), and a
  footer with the disk size and «Borrar lo leído», which keeps its confirmation. Below 44rem
  the two columns stack.
- R7. «Qué puede leer la IA» SHALL be its own entry in the Ajustes list, under «Preguntar
  (IA)», a plain tab in the same arrow-key order, named in full, reachable when the Chat is
  off (MCP uses the same scope); the IA panel links to it with one button. The Chat's
  «Elegir carpetas» prompt opens it.
- R8. «Qué puede leer la IA» SHALL offer the document types as checkboxes, all checked by
  default, saved as the scope's `types` (VFS-55 R1: every type when all are checked). WHEN the
  user unchecks the last type THEN the app SHALL keep it checked and say at least one type is
  needed, so an empty set never means «every type» by accident. The count line names the
  types («La IA puede leer 655 de los 1.200 documentos de esas carpetas»). The old «Tipos:
  todos · cambiar» line goes.

MCP in Avanzado (PR 3)

- R9. Ajustes › Avanzado SHALL have an MCP card: a switch «Permitir que otras aplicaciones de
  IA consulten VFS», a button «Conectar una aplicación…» and a button «Cómo funciona». The
  switch is off by default, for new installs and upgrades alike.
- R10. WHILE the switch is off, `vfs-desktop --mcp` SHALL answer every tool call with an error
  that says to turn it on in VFS › Ajustes › Avanzado, and list no content. It reads the
  setting on each call, so turning it on needs no restart of the AI app.
- R11. «Conectar una aplicación…» SHALL open one dialog: the app's config snippet built with a
  JSON serializer from the running executable's real path, one «Copiar» button that confirms
  «Copiado» in a live region, and a closing line to restart the AI app. VFS never writes
  another app's configuration. WHEN the macOS executable runs translocated (from Downloads or
  a quarantined disk image) THEN the dialog SHALL ask to move VFS to Aplicaciones first.
- R12. «Cómo funciona» SHALL open a short dialog: what the AI app can do (search, read a
  document, list a folder), what it never does («No modifica, mueve ni borra ningún archivo»,
  no network port), that it follows «Qué puede leer la IA», and how to disconnect. Closing a
  dialog returns focus to its button and Esc closes only the top dialog.

## Acceptance (AC)

- AC-1 (R1, R2): on Buscador and on Chat the switch and both icons have the same position;
  each icon has its accessible name; the bottom bar has no Ajustes or feedback text button.
- AC-2 (R3): Ctrl+, opens Ajustes from Chat.
- AC-3 (R6): the «Qué tipos lee» list equals the AI type groups.
- AC-4 (R7): the «Qué puede leer la IA» tab is reachable with arrow keys and with the Chat off.
- AC-5 (R8): unchecking a type saves `types` without it; unchecking the last one is refused.
- AC-6 (R10): with the switch off a tool call returns the error; with it on it answers.
- AC-7 (R11): the snippet parses as JSON and its command equals the running executable.

## Non-goals

- Searching inside chat contents (later).
- Writing Claude Desktop's or any other app's configuration file.
- A separate «excluded for the AI» pattern list (owner chose the type checkboxes).

## Pre-mortem

- An empty type list read as «all» gives the AI more than the user meant: R8 refuses it.
- An upgrade turns off an MCP client that worked in 0.6.0: accepted by the owner (2026-12-13),
  0.6.0 was out two days; the error text says how to turn it back on.
- A wrong path in the copied snippet (Windows escaping, macOS translocation): R11.
