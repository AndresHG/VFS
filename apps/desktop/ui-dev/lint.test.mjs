// The layout check (lint.mjs) over every main screen of the app, at a common laptop window and
// at the minimum window, at normal and large text (0.6.1 feedback: margins and fields that ran
// past their box shipped in each UI change). A new screen, panel, dialog or tab joins SCREENS.
// With VFS_UI_SHOTS=<folder>, each screen is also saved as a PNG there, to look at by eye.
// Run: node --test apps/desktop/ui-dev/lint.test.mjs   (needs Google Chrome or Chromium)

import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

import { startBrowser } from './browser.mjs';
import { lint, steady } from './lint.mjs';
import { ResultsTab } from '../ui/choices.js';

let page;
test.before(async () => { page = await startBrowser(); });
test.after(() => page?.close());

const evaluate = (expression) => page.evaluate(expression);
const until = (expression, what) => page.until(expression, what);

/** Each rule fires on the defect it names and stays quiet on its allowed look-alike. */
test('the layout check finds each defect', async () => {
  await page.load();
  await steady(page);
  await evaluate(`(() => {
    const f = document.createElement('div');
    f.style.cssText = 'position: fixed; inset: 0; padding: 16px; background: white; z-index: 99; font: 16px sans-serif';
    f.innerHTML = \`
      <div id="ok" style="width: 200px; padding: 8px; border: 1px solid black">Sound box <button>OK</button></div>
      <div id="clip" style="width: 100px; overflow: hidden"><span style="display: inline-block; width: 160px">wide</span></div>
      <div id="ellipsis" style="width: 100px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis">a long name, then <mark>the hit</mark></div>
      <div id="cut" style="width: 100px; height: 20px; overflow: hidden">one line<br>two lines<br>three</div>
      <div id="out" style="width: 100px"><input style="width: 160px; padding: 0 8px"></div>
      <div id="separator" style="width: 120px; border-right: 1px solid black"><span style="display: block; text-align: right">Touching</span></div>
      <div id="pill" style="background: black; color: white; display: inline-block">pill</div>
      <div id="field"><input style="padding: 0; border: 1px solid black"></div>
      <div id="cover" style="position: relative; height: 40px"><button>One</button><button style="position: absolute; left: 4px; top: 0; z-index: 5">Two</button></div>
      <div id="overlay" style="position: relative; height: 40px"><button>Under</button><div data-overlay style="position: absolute; inset: 0; z-index: 2"><button>Over</button></div></div>\`;
    document.body.append(f);
  })()`);
  const rules = async (id) => [...new Set((await lint(page, `#${id}`)).map((l) => l.split(':')[0]))];
  assert.deepEqual(await rules('ok'), []);
  assert.deepEqual(await rules('clip'), ['clipped']);
  assert.deepEqual(await rules('ellipsis'), [], 'a highlight past an ellipsis is cut on purpose');
  assert.deepEqual(await rules('cut'), ['cut']);
  assert.deepEqual(await rules('out'), ['outside']);
  assert.deepEqual(await rules('separator'), ['edge'], 'text against a separator');
  assert.deepEqual(await rules('pill'), ['edge'], 'text against its own background');
  assert.deepEqual(await rules('field'), ['edge'], 'a field with no padding');
  assert.deepEqual(await rules('cover'), ['overlap'], 'a raised control still overlaps');
  assert.deepEqual(await rules('overlay'), [], 'a panel laid over on purpose');
});

/** Each screen: opens itself from a fresh load on Buscador, calling `check()` once per view. */
const SCREENS = {
  async 'start view'(check) { await check(); },
  async results(check) {
    await page.type('foto');
    await until(`document.querySelectorAll('#results .row').length > 0`, 'name hits');
    await check('names');
    await page.tab(ResultsTab.DOCUMENTS);
    await check('documents');
  },
  async 'folders panel'(check) {
    await evaluate(`document.getElementById('open-folders').click()`);
    await until(`document.getElementById('folders').open`, 'the folders panel');
    await check();
  },
  /** VFS-58 AC-5: a partial answer to a long question (the chat's title), closest documents and sources open. */
  async chat(check) {
    await evaluate(`document.getElementById('view-chat').click()`);
    await until(`!document.getElementById('chat-body').hidden && document.getElementById('ai-model').options.length`, 'the Chat tab, ready');
    await check('empty');
    await evaluate(`(() => { document.getElementById('chat-input').value = '¿Cuánto he aportado este año al plan de pensiones entre el banco y la mutualidad, y cuál es el límite anual?'; document.getElementById('chat-form').requestSubmit(); })()`);
    await until(`document.getElementById('ai-notice').open`, 'the first-use notice');
    await check('first-use notice');
    await evaluate(`document.querySelector('#ai-notice button[value=ok]').click()`);
    await until(`document.querySelector('.chat-turn-meta')`, 'the answer');
    await evaluate(`document.querySelectorAll('details').forEach((d) => { d.open = true; })`);
    await evaluate(`document.querySelectorAll('.chat-tool[aria-expanded=false]').forEach((b) => b.click())`);
    await check('answer');
    // A narrow window folds the chat list behind «Chats».
    if (await evaluate(`!!document.getElementById('chat-side-toggle').offsetParent`)) {
      await evaluate(`document.getElementById('chat-side-toggle').click()`);
      await check('chat list open');
    }
  },
  /** VFS-64 R2: what the Chat still needs. */
  async 'Chat setup'(check) {
    await evaluate(`import('/ui/api.js').then(({ api }) => api.aiDeleteKey('anthropic')).then(() => true)`);
    await evaluate(`document.getElementById('open-settings').click()`); // reads the status again
    await until(`document.querySelector('.chat-setup-step .btn-primary')`, 'the steps');
    await evaluate(`document.getElementById('settings').close(); document.getElementById('view-chat').click()`);
    await check();
  },
  async Ajustes(check) {
    await evaluate(`document.getElementById('open-settings').click()`);
    await until(`document.getElementById('settings').open`, 'Ajustes');
    for (const tab of ['general', 'documents', 'ai', 'scope', 'advanced', 'about']) {
      await evaluate(`document.getElementById('stab-${tab}').click()`);
      await check(tab);
    }
  },
  /** VFS-63 R1–R3: the confirmation without and with folders chosen, and the card with none. */
  async 'search by meaning'(check) {
    const save = (include) => evaluate(`import('/ui/api.js').then(({ api }) => api.aiScopeSave({ include: ${JSON.stringify(include)}, exclude: [], names: [], types: [] })).then(() => true)`);
    const confirmation = async (view) => {
      await evaluate(`document.getElementById('open-settings').click()`);
      await evaluate(`document.getElementById('stab-documents').click()`);
      await until(`!document.getElementById('meaning-on').disabled`, 'the switch');
      await evaluate(`document.getElementById('meaning-on').click()`);
      await until(`document.getElementById('confirm-meaning').open`, 'the confirmation');
      await check(view);
    };
    await confirmation('no folders');
    await evaluate(`document.getElementById('confirm-meaning').close(); document.getElementById('settings').close()`);
    await save(['Facturas', 'Trabajo', '2023', '2024/Facturas'].map((d) => `/Users/ana/Documentos/${d}`));
    await confirmation('folders chosen');
    await save([]);
    await evaluate(`document.getElementById('confirm-meaning').close('enable')`);
    await until(`document.getElementById('meaning-action').dataset.action === 'choose'`, 'the card asking for folders');
    await evaluate(`document.getElementById('meaning-action').scrollIntoView({ block: 'end' })`);
    await check('card with no folders');
  },
};

const VIEWPORTS = [
  { name: '1366x688', width: 1366, height: 688 },
  { name: 'minimum window', width: 720, height: 480 },
];
const TEXT = [{ name: 'normal text', root: '100%' }, { name: 'large text', root: '125%' }];

for (const viewport of VIEWPORTS) {
  for (const text of TEXT) {
    test(`no layout defects at ${viewport.name}, ${text.name}`, async () => {
      await page.send('Emulation.setDeviceMetricsOverride', { width: viewport.width, height: viewport.height, deviceScaleFactor: 1, mobile: false });
      const found = [];
      for (const [screen, open] of Object.entries(SCREENS)) {
        // `ai=partial`: Chat ready, with an answer that keeps its text and lists the closest documents.
        await page.load('&ai=partial&bookmarks&content=on');
        await steady(page);
        await evaluate(`document.documentElement.style.fontSize = '${text.root}'`);
        // The app reopens on the tab it closed on (VFS-49 R1): start every screen on Buscador.
        await evaluate(`document.getElementById('view-search').click()`);
        await open(async (view) => {
          await evaluate(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`);
          const where = [screen, view, viewport.name, text.name].filter(Boolean).join(', ');
          for (const line of await lint(page)) found.push(`${line} [${where}]`);
          if (process.env.VFS_UI_SHOTS) {
            mkdirSync(process.env.VFS_UI_SHOTS, { recursive: true });
            const { data } = await page.send('Page.captureScreenshot', { format: 'png' });
            writeFileSync(join(process.env.VFS_UI_SHOTS, `${where.replace(/[^\p{L}\d]+/gu, '-')}.png`), Buffer.from(data, 'base64'));
          }
        });
      }
      assert.deepEqual(found, []);
    });
  }
}
