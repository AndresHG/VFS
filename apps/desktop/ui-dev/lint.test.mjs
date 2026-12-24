// The layout check (lint.mjs) over every main screen of the app, at the default, a common laptop
// and the minimum window, at normal and large text, light and dark (0.6.1 feedback: margins and fields that ran
// past their box shipped in each UI change). A new screen, panel, dialog or tab joins SCREENS.
// With VFS_UI_SHOTS=<folder>, each screen is also saved as a PNG there, to look at by eye.
// Run: node --test apps/desktop/ui-dev/lint.test.mjs   (needs Google Chrome or Chromium)

import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdirSync } from 'node:fs';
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
      <div id="overlay" style="position: relative; height: 40px"><button>Under</button><div data-overlay style="position: absolute; inset: 0; z-index: 2"><button>Over</button></div></div>
      <div id="room" style="display: flex; width: 300px"><span style="flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap">a chat title far longer than its row can ever show</span><button style="opacity: 0; width: 80px">Hidden</button></div>
      <div id="full" style="display: flex; width: 300px"><span style="flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap">a chat title far longer than its row can ever show</span><button style="width: 80px">Shown</button></div>
      <div style="padding: 1px"><div id="square" style="width: 200px; background: silver"><div style="border-radius: 16px; background: black; color: white; padding: 8px 16px">Bubble</div></div></div>
      <div style="padding: 1px"><div id="stick" style="width: 200px; border-radius: 16px; background: silver"><div style="background: black; color: white; padding: 8px 16px">Footer</div></div></div>
      <div style="padding: 1px"><div id="concentric" style="width: 200px; border-radius: 16px; background: silver"><div style="border-radius: 16px; background: black; color: white; padding: 8px 16px">Same</div></div></div>
      <div id="ring" style="padding: 8px"><input style="display: block; padding: 0 8px; outline: 3px solid blue; outline-offset: 2px"><button style="display: block; margin-top: 1px">Filter</button></div>
      <div id="apart" style="padding: 8px"><input style="display: block; padding: 0 8px; outline: 3px solid blue; outline-offset: 2px"><button style="display: block; margin-top: 12px">Filter</button></div>
      <dialog id="titled" open aria-labelledby="titled-h" style="position: static; margin: 0; height: 60px; overflow-y: auto; padding: 8px; border: 0"><h2 id="titled-h" style="margin: 0; font-size: 16px">Turn it on?</h2><p style="height: 200px"></p></dialog>\`;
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
  /** VFS-62 AC-1: each defect the owner had to point out, and its sound twin. */
  assert.deepEqual(await rules('room'), ['room'], 'text cut beside an invisible button');
  assert.deepEqual(await rules('full'), [], 'the button beside it can be seen');
  assert.deepEqual(await rules('square'), ['corner'], 'a square behind a round bubble');
  assert.deepEqual(await rules('stick'), ['corner'], 'a square footer past a round card');
  assert.deepEqual(await rules('concentric'), []);
  assert.deepEqual(await rules('ring'), ['ring'], 'a focus ring over the control below');
  assert.deepEqual(await rules('apart'), []);
  assert.deepEqual(await rules('titled'), []);
  await evaluate(`document.getElementById('titled').scrollTop = 80`);
  assert.deepEqual(await rules('titled'), ['title'], 'a window scrolled past its title');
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
    await until(`document.querySelector('.chat-turn-meta') && !document.getElementById('chat-send').hidden`, 'the answer, and the send button back');
    await evaluate(`document.querySelectorAll('details').forEach((d) => { d.open = true; })`);
    await evaluate(`document.querySelectorAll('.chat-tool[aria-expanded=false]').forEach((b) => b.click())`);
    await check('answer');
    // Whatever the labels beside it (VFS-64), the send button ends its row.
    assert.ok(await evaluate(`Math.abs(document.getElementById('chat-send').getBoundingClientRect().right - document.querySelector('.chat-composer-bar').getBoundingClientRect().right) < 2 && document.getElementById('chat-send').offsetTop < document.getElementById('chat-scope').offsetTop + document.getElementById('chat-scope').offsetHeight`), 'the send button ends the line of the selects');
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
  /** VFS-69 R1, R3: the model, and the question before changing it. */
  async 'model of search by meaning'(check) {
    await evaluate(`import('/ui/api.js').then(async ({ api }) => {
      await api.aiScopeSave({ include: ['/Users/ana/Documentos/Trabajo'], exclude: [], names: [], types: [] });
      await api.meaningSetEnabled(true);
    }).then(() => true)`);
    await evaluate(`document.getElementById('open-settings').click(); document.getElementById('stab-advanced').click()`);
    await until(`!document.getElementById('model-precise').disabled`, 'the choice');
    await evaluate(`document.getElementById('model-section').scrollIntoView({ block: 'end' })`);
    await check('choice');
    await evaluate(`document.getElementById('model-precise').click()`);
    await until(`document.getElementById('confirm-model').open`, 'the question');
    await check('question');
  },
  /** VFS-69 R2: disabled, with its reason. */
  async 'model without a card'(check) {
    await evaluate(`document.getElementById('open-settings').click(); document.getElementById('stab-advanced').click()`);
    await until(`!document.getElementById('model-why').hidden`, 'the reason');
    await evaluate(`document.getElementById('model-section').scrollIntoView({ block: 'end' })`);
    await check();
  },
  /** VFS-69 R3: the question names what this computer lacks. */
  async 'model with little memory and disk'(check) {
    await evaluate(`document.getElementById('open-settings').click(); document.getElementById('stab-advanced').click()`);
    await until(`!document.getElementById('model-precise').disabled`, 'the choice');
    await evaluate(`document.getElementById('model-precise').click()`);
    await until(`document.getElementById('confirm-model').open && !document.getElementById('model-ask-short').hidden`, 'what is short');
    await evaluate(`document.getElementById('model-ask-short').scrollIntoView({ block: 'nearest' })`);
    await check();
  },
};
/** More fake-backend options for a screen. */
const OPTIONS = { 'model without a card': '&meaning=on&graphics=missing', 'model with little memory and disk': '&meaning=on&short' };

/** VFS-62 AC-2: the window the app opens in (tauri.conf.json), one maximised on a wide screen
 *  and the minimum window; the themes alternate so that both are looked at in no more time. */
const VIEWS = [
  { name: 'default window', width: 1100, height: 720, text: 'normal text', theme: 'light' },
  { name: '1920x1040', width: 1920, height: 1040, text: 'large text', theme: 'dark' },
  { name: 'minimum window', width: 720, height: 480, text: 'normal text', theme: 'dark' },
  { name: 'minimum window', width: 720, height: 480, text: 'large text', theme: 'light' },
];
const TEXT = { 'normal text': '100%', 'large text': '125%' };

for (const view of VIEWS) {
  test(`no layout defects at ${view.name}, ${view.text}`, async () => {
    await page.send('Emulation.setDeviceMetricsOverride', { width: view.width, height: view.height, deviceScaleFactor: 1, mobile: false });
    const found = [];
    for (const [screen, open] of Object.entries(SCREENS)) {
      // `ai=partial`: Chat ready, with an answer that keeps its text and lists the closest documents.
      await page.load(`&ai=partial&bookmarks&content=on&still${OPTIONS[screen] ?? ''}`);
      // The last things to arrive: the tabs, and the line on reading documents (it follows the folders).
      await until(`!document.getElementById('views').hidden && !document.getElementById('content-line').hidden`, 'the page, complete');
      await steady(page, view.theme);
      await evaluate(`document.documentElement.style.fontSize = '${TEXT[view.text]}'`);
      // The app reopens on the tab it closed on (VFS-49 R1): start every screen on Buscador.
      await evaluate(`document.getElementById('view-search').click()`);
      await open(async (state) => {
        await evaluate(`new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`);
        const where = [screen, state, view.name, view.text, view.theme].filter(Boolean).join(', ');
        if (process.env.VFS_UI_SHOTS) {
          mkdirSync(process.env.VFS_UI_SHOTS, { recursive: true });
          await page.shot(join(process.env.VFS_UI_SHOTS, `${where.replace(/[^\p{L}\d]+/gu, '-')}.png`));
        }
        // After the picture: the check moves the focus around.
        for (const line of await lint(page)) found.push(`${line} [${where}]`);
      });
    }
    assert.deepEqual(found, []);
  });
}
