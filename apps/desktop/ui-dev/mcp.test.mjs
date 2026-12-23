// VFS-56 R9, R11, R12: the MCP card in Ajustes › Avanzado and its two dialogs, on the real page in
// a headless Chrome against the development fake backend (browser.mjs).
// Run: node --test apps/desktop/ui-dev/mcp.test.mjs   (needs Google Chrome or Chromium)

import test from 'node:test';
import assert from 'node:assert/strict';

import { startBrowser } from './browser.mjs';
import { CATALOGS, Lang } from '../ui/strings.js';

const S = CATALOGS[Lang.ES];

let page;

test.before(async () => {
  page = await startBrowser();
  await page.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
});

test.after(() => page?.close());

const evaluate = (expression) => page.evaluate(expression);
const until = (expression, what) => page.until(expression, what);
const open = (id) => `document.getElementById(${JSON.stringify(id)}).open`;

async function key(name, keyCode) {
  for (const type of ['keyDown', 'keyUp']) {
    await page.send('Input.dispatchKeyEvent', { type, key: name, code: name, windowsVirtualKeyCode: keyCode });
  }
}

/** A real click on element `id`: dialogs opened with a user activation each get their own Esc
 *  (Chrome groups close watchers created without one). */
async function press(id) {
  const r = await evaluate(`(() => { const r = document.getElementById(${JSON.stringify(id)}).getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
  await clickAt(r.x, r.y);
}

async function clickAt(x, y) {
  for (const type of ['mousePressed', 'mouseReleased']) {
    await page.send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1 });
  }
}

/** Opens Ajustes on «Avanzado», once the AI tabs are in: they come with the first answer about the
 *  AI and push «Avanzado» down, from under a click aimed before. */
async function openAdvanced() {
  await press('open-settings');
  await until(open('settings'), 'Ajustes');
  await until(`document.getElementById('settings').getAnimations().every((a) => a.playState === 'finished')`, 'the fade-in');
  await until(`!document.getElementById('stab-ai').hidden && !document.getElementById('stab-scope').hidden`, 'the AI tabs');
  await press('stab-advanced');
}

/** VFS-56 AC-7 (R9, R11, R12): the switch starts off; «Conectar una aplicación…» says to turn it
 *  on, shows Claude Desktop's snippet (valid JSON naming the executable) and announces «Copiado»;
 *  Esc and a click outside close only the top dialog, and focus returns to its button. */
test('the MCP card and its dialogs', async () => {
  await page.load();
  await openAdvanced();
  assert.equal(await evaluate(`document.getElementById('mcp-on').checked`), false, 'off by default');
  assert.equal(await evaluate(`document.querySelector('#mcp-on + span').textContent`), S.mcpToggle);

  await evaluate(`navigator.clipboard.writeText = async (t) => { window.copiedText = t; }`);
  await press('mcp-connect-open');
  await until(open('mcp-connect'), 'the connect dialog');
  await until(`document.getElementById('mcp-snippet').textContent !== ''`, 'the snippet');
  assert.equal(await evaluate(`document.getElementById('mcp-connect-off').hidden`), false, 'asks to turn it on');
  const snippet = JSON.parse(await evaluate(`document.getElementById('mcp-snippet').textContent`));
  assert.deepEqual(snippet.mcpServers.vfs.args, ['--mcp']);
  assert.match(snippet.mcpServers.vfs.command, /vfs-desktop$/);
  await evaluate(`document.getElementById('mcp-copy').click()`);
  await until(`document.getElementById('mcp-copied').textContent === ${JSON.stringify(S.mcpCopied)}`, '«Copiado»');
  assert.equal(JSON.parse(await evaluate('window.copiedText')).mcpServers.vfs.command, snippet.mcpServers.vfs.command);
  await evaluate(`document.getElementById('mcp-app-other').click()`);
  assert.equal(await evaluate(`document.getElementById('mcp-snippet').textContent`), snippet.mcpServers.vfs.command);

  await key('Escape', 27);
  await until(`!${open('mcp-connect')}`, 'the connect dialog closed');
  assert.equal(await evaluate(open('settings')), true, 'Esc closes only the top dialog');
  // The dialog's close event returns focus one task after `open` turns false.
  await until(`document.activeElement.id === 'mcp-connect-open'`, 'focus back on its button');

  await press('mcp-how-open');
  await until(open('mcp-how'), '«Cómo funciona»');
  assert.ok((await evaluate(`document.getElementById('mcp-how').innerText`)).includes(S.mcpHowNeverFiles));
  await clickAt(5, 5);
  assert.equal(await evaluate(open('settings')), true, 'a click outside leaves Ajustes open');
  await key('Escape', 27);
  await until(`!${open('mcp-how')}`, '«Cómo funciona» closed');
  assert.equal(await evaluate(open('settings')), true);
  // The dialog's close event returns focus one task after `open` turns false.
  await until(`document.activeElement.id === 'mcp-how-open'`, 'focus back on its button');

  await evaluate(`document.getElementById('mcp-on').click()`);
  await until(`document.getElementById('mcp-on').checked`, 'the switch on');
  await press('mcp-connect-open');
  await until(open('mcp-connect'), 'the connect dialog');
  assert.equal(await evaluate(`document.getElementById('mcp-connect-off').hidden`), true, 'no hint while on');
});

/** VFS-56 R11: when macOS runs VFS translocated, the connect dialog asks to move it to
 *  Aplicaciones and shows no snippet and no «Copiar». */
test('a translocated VFS asks to move to Aplicaciones', async () => {
  await page.load('&translocated');
  await openAdvanced();
  await press('mcp-connect-open');
  await until(open('mcp-connect'), 'the connect dialog');
  await until(`!document.getElementById('mcp-translocated').hidden`, 'the move hint');
  assert.equal(await evaluate(`document.getElementById('mcp-translocated').offsetParent !== null`), true);
  assert.equal(await evaluate(`document.getElementById('mcp-connect-body').offsetParent === null`), true);
  assert.equal(await evaluate(`document.getElementById('mcp-copy').offsetParent === null`), true);
});
