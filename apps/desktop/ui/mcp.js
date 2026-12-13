// Other AI apps (MCP) in Ajustes › Avanzado (VFS-56 R9, R11, R12): the switch the `--mcp`
// process reads on each tool call, «Conectar una aplicación…» with the snippet the shell builds
// from the running executable, and «Cómo funciona». Both dialogs open over Ajustes: Esc closes
// only the top one, and closing one returns focus to the button that opened it.

/** The apps «Conectar una aplicación…» offers. */
export const McpApp = Object.freeze({ CLAUDE: 'claude', OTHER: 'other' });

/** What the dialog shows and «Copiar» copies for `app`: Claude Desktop's JSON, or the
 *  executable's path for another MCP client. */
export function connectText(S, info, app) {
  return app === McpApp.CLAUDE
    ? { how: S.mcpHowClaude, snippet: info.snippet }
    : { how: S.mcpHowOther, snippet: info.command };
}

export function setupMcp({ api, S, $, onError }) {
  const toggle = $('mcp-on');
  const connect = $('mcp-connect');
  const copied = $('mcp-copied');
  let info = null;
  let app = McpApp.CLAUDE;

  api.mcpSettings().then((s) => { toggle.checked = s.allowed; }, () => {});
  toggle.addEventListener('change', async () => {
    try {
      toggle.checked = (await api.mcpSetAllowed(toggle.checked)).allowed;
    } catch (err) {
      toggle.checked = !toggle.checked;
      onError(err);
    }
  });

  /** Opens `dialog` from `button`; closing it gives the focus back to `button` (R12). */
  function opens(button, dialog, before) {
    $(button).addEventListener('click', async () => {
      if (before) await before();
      dialog.showModal();
    });
    dialog.addEventListener('close', () => $(button).focus());
  }

  function render() {
    for (const [id, a] of [['mcp-app-claude', McpApp.CLAUDE], ['mcp-app-other', McpApp.OTHER]]) {
      $(id).setAttribute('aria-pressed', String(a === app));
    }
    const shown = info && !info.translocated;
    $('mcp-translocated').hidden = !info?.translocated;
    $('mcp-connect-body').hidden = !shown;
    $('mcp-copy').hidden = !shown;
    if (!shown) return;
    const t = connectText(S, info, app);
    $('mcp-connect-how').textContent = t.how;
    $('mcp-snippet').textContent = t.snippet;
  }

  for (const [id, a] of [['mcp-app-claude', McpApp.CLAUDE], ['mcp-app-other', McpApp.OTHER]]) {
    $(id).addEventListener('click', () => { app = a; copied.textContent = ''; render(); });
  }

  opens('mcp-connect-open', connect, async () => {
    copied.textContent = '';
    $('mcp-connect-off').hidden = toggle.checked;
    try { info = await api.mcpConnect(); } catch (err) { info = null; onError(err); }
    render();
  });
  opens('mcp-how-open', $('mcp-how'));

  $('mcp-copy').addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(connectText(S, info, app).snippet);
      copied.textContent = S.mcpCopied;
    } catch { /* clipboard refused: the text stays selectable */ }
  });
}
