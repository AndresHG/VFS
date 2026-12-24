// VFS-45: Ajustes as a centered window with sections, the version and «Acerca de», and the
// quieter results (the selected row and «Mostrar en carpeta» on document hits), on the real page
// in a headless Chrome against the development fake backend (browser.mjs).
// Run: node --test apps/desktop/ui-dev/settings.test.mjs   (needs Google Chrome or Chromium)

import test from 'node:test';
import assert from 'node:assert/strict';

import { startBrowser } from './browser.mjs';
import { CATALOGS, Lang, localeFor } from '../ui/strings.js';
import { ResultsTab } from '../ui/choices.js';
import { modelLines, modelQuestion } from '../ui/model.js';
import { Graphics, MeaningModel, ProjectPage, Refusal, ScopeType } from '../ui/contract.js';

const S = CATALOGS[Lang.ES];
const { N } = localeFor(Lang.ES, 'es-ES');

let page;

test.before(async () => {
  page = await startBrowser();
  await page.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
});

test.after(() => page?.close());

const evaluate = (expression) => page.evaluate(expression);
const until = (expression, what) => page.until(expression, what);
const calls = `(async () => (await import('/ui/api.js')).api.fakeCalls)()`;
const chosen = `document.querySelector('#settings-tabs [aria-selected="true"]').id`;
const panelShown = (id) => `(document.getElementById(${JSON.stringify(id)}).offsetParent !== null)`;

async function key(name, keyCode) {
  for (const type of ['keyDown', 'keyUp']) {
    await page.send('Input.dispatchKeyEvent', { type, key: name, code: name, windowsVirtualKeyCode: keyCode });
  }
}

async function openSettings() {
  await evaluate(`document.getElementById('open-settings').click()`);
  await until(`document.getElementById('settings').open`, 'Ajustes');
  await until(`document.getElementById('settings').getAnimations().every((a) => a.playState === 'finished')`, 'the fade-in');
}

async function closeSettings() {
  await key('Escape', 27);
  await until(`!document.getElementById('settings').open`, 'Ajustes closed');
}

/** VFS-45 AC-1 (R1): Ajustes opens centered in the window, not as a side panel. */
test('Ajustes opens centered', async () => {
  await page.load();
  await openSettings();
  const r = await evaluate(`(() => { const r = document.getElementById('settings').getBoundingClientRect();
    return { left: r.left, right: innerWidth - r.right, top: r.top, bottom: innerHeight - r.bottom }; })()`);
  assert.ok(Math.abs(r.left - r.right) <= 2, `left ${r.left}, right ${r.right}`);
  assert.ok(r.left > 100, 'not full width');
  assert.ok(Math.abs(r.top - r.bottom) <= 2, `top ${r.top}, bottom ${r.bottom}`);
  await closeSettings();
});

/** VFS-45 AC-2 (R2): the sections in order, «General» chosen; Down, End and Home move and
 *  choose; Ajustes opens on «General» again. */
test('the sections are a vertical tablist', async () => {
  await page.load();
  await until(`!document.getElementById('stab-ai').hidden`, 'the AI section');
  await openSettings();
  assert.deepEqual(await evaluate(`[...document.querySelectorAll('#settings-tabs [role="tab"]')].map((t) => [t.textContent, t.tabIndex])`),
    [[S.settingsTabGeneral, 0], [S.settingsTabDocuments, -1], [S.settingsTabAi, -1], [S.scopeTitle, -1], [S.advancedTitle, -1], [S.settingsTabAbout, -1]]);
  assert.equal(await evaluate(`document.getElementById('settings-tabs').getAttribute('aria-orientation')`), 'vertical');
  assert.equal(await evaluate(panelShown('language')), true, '«General» holds the language');
  await evaluate(`document.getElementById('stab-general').focus()`);
  await key('ArrowDown', 40);
  assert.equal(await evaluate(chosen), 'stab-documents');
  assert.equal(await evaluate(`document.activeElement.id`), 'stab-documents');
  assert.equal(await evaluate(panelShown('content-on')), true, '«Documentos» holds the content switch');
  assert.equal(await evaluate(panelShown('language')), false);
  await key('End', 35);
  assert.equal(await evaluate(chosen), 'stab-about');
  await key('Home', 36);
  assert.equal(await evaluate(chosen), 'stab-general');
  await key('ArrowUp', 38);
  assert.equal(await evaluate(chosen), 'stab-about', 'the arrows wrap');
  await closeSettings();
  await openSettings();
  assert.equal(await evaluate(chosen), 'stab-general', 'opens on «General»');
  await closeSettings();
});

/** VFS-56 AC-4 (R7): with the Chat off, «Qué puede leer la IA» is the tab after «Preguntar (IA)»
 *  in the arrow-key order, named in full, and shows the folder choice. «Preguntar (IA)» sums it
 *  up in one line, and its «Elegir…» selects and focuses that tab. */
test('«Qué puede leer la IA» is a tab of its own, Chat off too', async () => {
  await page.load();
  await evaluate(`import('/ui/api.js').then(({ api }) => api.aiScopeSave({ include: ['/Users/ana/Documentos'], exclude: [], names: [], types: [] }))`);
  await until(`!document.getElementById('stab-scope').hidden`, 'the scope tab');
  await openSettings();
  assert.equal(await evaluate(`document.getElementById('ai-on').checked`), false, 'the Chat is off');
  await evaluate(`document.getElementById('stab-ai').focus()`);
  await key('ArrowDown', 40);
  assert.equal(await evaluate(chosen), 'stab-scope');
  assert.equal(await evaluate(`document.activeElement.id`), 'stab-scope');
  assert.equal(await evaluate(`document.getElementById('stab-scope').textContent`), S.scopeTitle);
  await until(panelShown('ai-scope-add'), '«Añadir carpetas…»');
  const c = (await evaluate(`import('/ui/api.js').then(({ api }) => api.aiScopeGet())`)).counts;
  await evaluate(`document.getElementById('stab-ai').click()`);
  assert.equal(await evaluate(`document.getElementById('ai-scope-summary').textContent`),
    S.scopeSummary(S.scopeFolders(N.count(1)), N.count(c.visible), N.count(c.total), S.scopeTypesAll));
  await evaluate(`document.getElementById('ai-scope-open').click()`);
  assert.equal(await evaluate(chosen), 'stab-scope');
  assert.equal(await evaluate(`document.activeElement.id`), 'stab-scope');
  await closeSettings();
});

/** VFS-56 AC-3 (R6): «Qué tipos lee» lists the AI's type groups (`ai_scope::TYPE_GROUPS`, from
 *  the shell), each with its extensions. «Progreso»: «Leídos» are the processed documents less
 *  the unread ones, the bar as wide as that share, then «Pendientes» and each unread reason. */
test('«Qué tipos lee» lists the AI type groups', async () => {
  await page.load('&content=on');
  await evaluate(`import('/ui/api.js').then(({ api }) => api.contentSetPaused(true))`); // the counts hold still
  await until(`import('/ui/api.js').then(({ api }) => api.contentStatus()).then((st) => st.settings.paused)`, 'paused');
  await openSettings();
  await evaluate(`document.getElementById('stab-documents').click()`);
  await until(`document.querySelectorAll('#content-types li').length > 0`, 'the types');
  const shown = await evaluate(`[...document.querySelectorAll('#content-types li')].map((li) => [li.dataset.type, li.lastChild.textContent])`);
  const groups = await evaluate(`import('/ui/api.js').then(({ api }) => api.contentTypeGroups())`);
  assert.deepEqual(shown, groups.map(([t, exts]) => [t, exts.map((x) => `.${x}`).join(' ')]));
  assert.deepEqual(shown.map(([t]) => t).sort(), Object.values(ScopeType).sort());

  const st = await evaluate(`import('/ui/api.js').then(({ api }) => api.contentStatus())`);
  const counts = await evaluate(`import('/ui/api.js').then(({ api }) => api.contentUnreadCounts())`);
  const read = st.done - counts.byReason.reduce((a, [, n]) => a + n, 0);
  await until(`document.getElementById('content-read').textContent === ${JSON.stringify(S.contentReadOf(N.count(read), N.count(st.total)))}`, '«Leídos»');
  const width = await evaluate(`parseFloat(document.getElementById('content-bar').style.inlineSize)`);
  assert.ok(Math.abs(width - (100 * read) / st.total) < 0.01, `bar ${width}%`);
  const cap = (t) => t.charAt(0).toLocaleUpperCase() + t.slice(1);
  assert.deepEqual(await evaluate(`[...document.querySelectorAll('#content-unread-list li')].map((li) => [li.firstChild.textContent, li.lastChild.textContent])`),
    [[S.contentPending, N.count(counts.pending)], ...counts.byReason.map(([r, n]) => [cap(S.contentUnread[r]), N.count(n)])]);
  await closeSettings();
});

/** VFS-45 AC-2 (R2): without the `ai` feature the AI section is not listed and the arrows skip
 *  it. */
test('without the ai feature there is no AI section', async () => {
  await page.load('&ai=off');
  await openSettings();
  assert.equal(await evaluate(`document.getElementById('stab-ai').hidden`), true);
  assert.equal(await evaluate(`document.getElementById('stab-scope').hidden`), true);
  await evaluate(`document.getElementById('stab-documents').focus()`);
  await key('ArrowDown', 40);
  assert.equal(await evaluate(chosen), 'stab-advanced');
  await closeSettings();
});

/** VFS-45 AC-3 (R3): a switch's label and the switch share one row, the switch at its end. */
test('a switch sits at the end of its row', async () => {
  await page.load();
  await openSettings();
  const r = await evaluate(`(() => {
    const box = document.getElementById('updates-on').getBoundingClientRect();
    const text = document.querySelector('#updates-on + span').getBoundingClientRect();
    const card = document.getElementById('updates-on').closest('.setting').getBoundingClientRect();
    return { boxLeft: box.left, boxRight: box.right, textRight: text.right, boxMid: box.top + box.height / 2,
      textTop: text.top, textBottom: text.bottom, cardRight: card.right };
  })()`);
  assert.ok(r.boxLeft > r.textRight, 'the switch after the label');
  assert.ok(r.cardRight - r.boxRight < 40, 'at the row end');
  assert.ok(r.boxMid > r.textTop && r.boxMid < r.textBottom, 'on the same row');
  assert.equal(await evaluate(`document.getElementById('updates-on').type`), 'checkbox', 'still a native checkbox');
  await closeSettings();
});

/** VFS-45 AC-4 (R4): the section list ends with the version from the shell. */
test('the version shows under the sections', async () => {
  await page.load();
  await openSettings();
  await until(`document.getElementById('settings-version').textContent !== ''`, 'the version');
  assert.equal(await evaluate(`document.getElementById('settings-version').textContent`), S.appVersion('0.6.2'));
  assert.equal(await evaluate(`document.querySelector('.settings-nav').lastElementChild.id`), 'settings-version');
  await closeSettings();
});

/** VFS-45 AC-5, AC-6 (R5, R6): «Acerca de» shows the version, the author, the license and
 *  «Código fuente»; «Buscar actualizaciones» says it is up to date; with an update it offers
 *  «Actualizar»; with the setting off it offers nothing. The license name and «Ver en GitHub»
 *  each ask the shell to open their project page once, by name. */
test('«Acerca de» shows the version, the update state and the credits', async () => {
  await page.load();
  await openSettings();
  await evaluate(`document.getElementById('stab-about').click()`);
  const text = await evaluate(`document.getElementById('spanel-about').innerText`);
  for (const s of [S.aboutVersion('0.6.2'), S.aboutAuthor, S.aboutLicenseName, S.aboutSourceOpen]) assert.ok(text.includes(s), s);
  assert.equal(await evaluate(`document.getElementById('about-update-action').textContent`), S.aboutCheck);
  await evaluate(`document.getElementById('about-update-action').click()`);
  await until(`document.getElementById('about-update').textContent === ${JSON.stringify(S.aboutUpToDate)}`, '«Está al día»');
  assert.equal(await evaluate(`document.getElementById('about-update-action').hidden`), true);

  await evaluate(`document.getElementById('about-source').click()`);
  await until(`${calls}.then((c) => c.openProjectPage === 1)`, 'the project page opened');
  assert.equal((await evaluate(calls)).lastProjectPage, ProjectPage.SOURCE);
  await evaluate(`document.getElementById('about-license').click()`);
  await until(`${calls}.then((c) => c.openProjectPage === 2)`, 'the license opened');
  assert.equal((await evaluate(calls)).lastProjectPage, ProjectPage.LICENSE);

  await evaluate(`document.getElementById('stab-general').click()`);
  await evaluate(`document.getElementById('updates-on').click()`);
  await until(`!document.getElementById('updates-on').checked`, 'the setting off');
  await evaluate(`document.getElementById('stab-about').click()`);
  assert.equal(await evaluate(`document.getElementById('about-update').textContent`), S.aboutUpdatesOff);
  assert.equal(await evaluate(`document.getElementById('about-update-action').hidden`), true, 'nothing to press');
  await closeSettings();

  await page.load('&update');
  await openSettings();
  await evaluate(`document.getElementById('stab-about').click()`);
  await evaluate(`document.getElementById('about-update-action').click()`);
  await until(`document.getElementById('about-update').textContent === ${JSON.stringify(S.aboutUpdateFound('0.9.0'))}`, 'the update');
  assert.equal(await evaluate(`document.getElementById('about-update-action').textContent`), S.updateInstall);
  await closeSettings();
});

/** VFS-45 AC-7 (R7): on «Documentos», «Mostrar en carpeta» is faded out until the hit is under
 *  the pointer or holds the focus, stays reachable with Tab, and a double click reveals the hit.
 *  On «Nombres», the selected row's button has no accent fill. */
test('«Mostrar en carpeta» shows on the hit in use', async () => {
  await page.load('&content=on');
  // Headless Chrome reports no hover, where the button always shows; the desktop shells have a
  // mouse. Check that rule, then take it out to test the pointer and focus rules.
  assert.equal(await evaluate(`(() => {
    const sheet = [...document.styleSheets].find((x) => x.href?.endsWith('styles.css'));
    const i = [...sheet.cssRules].findIndex((r) => r.conditionText === '(hover: none)' && r.cssText.includes('.chit .btn'));
    if (i < 0) return false;
    sheet.deleteRule(i);
    return true;
  })()`), true, 'always shown without hover');
  await until(`document.getElementById('content-on').checked`, 'the content status');
  await page.type('foto');
  await until(`document.querySelectorAll('#results .row[aria-selected="true"] .reveal').length > 0`, 'a selected name hit');
  const fill = await evaluate(`(() => {
    const b = getComputedStyle(document.querySelector('#results .row[aria-selected="true"] .reveal')).backgroundColor;
    const accent = getComputedStyle(document.documentElement).getPropertyValue('--accent').trim();
    const probe = document.createElement('i'); probe.style.color = accent; document.body.append(probe);
    const a = getComputedStyle(probe).color; probe.remove();
    return { b, a };
  })()`);
  assert.notEqual(fill.b, fill.a, 'no accent fill on the selected row');

  await page.tab(ResultsTab.DOCUMENTS);
  await until(`document.querySelectorAll('#content-list .chit').length > 1`, 'the content hits');
  const opacity = (i) => `getComputedStyle(document.querySelectorAll('#content-list .chit .btn')[${i}]).opacity`;
  await page.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 1, y: 1 });
  await until(`${opacity(0)} === '0' && ${opacity(1)} === '0'`, 'faded out');
  const at = await evaluate(`(() => { const r = document.querySelectorAll('#content-list .chit')[1].getBoundingClientRect(); return [r.left + 60, r.top + r.height / 2]; })()`);
  await page.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: at[0], y: at[1] });
  await until(`${opacity(1)} === '1'`, 'shown under the pointer');
  assert.equal(await evaluate(opacity(0)), '0', 'not on the other hits');
  await page.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 1, y: 1 });
  await evaluate(`document.querySelectorAll('#content-list .chit .btn')[0].focus()`);
  await until(`${opacity(0)} === '1'`, 'shown with the focus');
  assert.equal(await evaluate(`document.querySelectorAll('#content-list .chit .btn')[0].tabIndex`), 0, 'in the tab order');

  await evaluate(`(async () => { const c = (await import('/ui/api.js')).api.fakeCalls; c.reveal = 0; })()`);
  for (const [type, clickCount] of [['mousePressed', 1], ['mouseReleased', 1], ['mousePressed', 2], ['mouseReleased', 2]]) {
    await page.send('Input.dispatchMouseEvent', { type, x: at[0], y: at[1], button: 'left', clickCount });
  }
  await until(`${calls}.then((c) => c.reveal === 1)`, 'the double click revealed the hit');
});

/** VFS-64 AC-4 (R4), AC-5 (R5): a notice given while Ajustes is open is drawn over it, not
 *  behind; switching off document search says that search by meaning went off with it, and the
 *  delete prompt says it beforehand. */
test('notices show over Ajustes, and meaning going off is said', async () => {
  await page.load('&content=on&meaning=on');
  await openSettings();
  await evaluate(`document.getElementById('stab-documents').click()`);
  await until(`document.getElementById('content-on').checked && document.getElementById('meaning-on').checked`, 'both on');
  await evaluate(`document.getElementById('content-delete').click()`);
  await until(`document.getElementById('confirm-content-delete').open`, 'the delete prompt');
  assert.match(await evaluate(`document.getElementById('confirm-content-desc').textContent`), new RegExp(S.contentDeleteMeaning));
  await evaluate(`document.getElementById('confirm-content-delete').close('cancel')`);
  await evaluate(`document.getElementById('content-on').click()`);
  await until(`document.getElementById('toast').textContent === ${JSON.stringify(S.meaningOffToo)}`, 'the notice');
  const onTop = await evaluate(`(() => { const t = document.getElementById('toast'); const r = t.getBoundingClientRect();
    return r.width > 0 && document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) === t; })()`);
  assert.equal(onTop, true, 'drawn over Ajustes');
  await closeSettings();
});

/** VFS-64 AC-6 (R6): no name matches, and the words may be inside a document: a button goes to
 *  the documents tab. */
test('no name matches offers to search inside documents', async () => {
  await page.load('&content=on');
  await until(`document.getElementById('content-on').checked`, 'the content status');
  await page.type('zzqqxx');
  const button = `[...document.querySelectorAll('#empty button')].find((x) => x.textContent === ${JSON.stringify(S.searchDocuments)})`;
  await until(`Boolean(${button})`, 'the button');
  await evaluate(`${button}.click()`);
  await until(`document.getElementById('tab-documents').getAttribute('aria-selected') === 'true'`, 'the documents tab');
});

/** VFS-64 AC-7 (R7): «Progreso» follows the reading while Ajustes stays open. */
test('«Progreso» follows the reading', async () => {
  await page.load('&content=on');
  await openSettings();
  await evaluate(`document.getElementById('stab-documents').click()`);
  const read = `document.getElementById('content-read').textContent`;
  await until(`${read} !== ''`, 'the count');
  const first = await evaluate(read);
  await until(`${read} !== ${JSON.stringify(first)}`, 'a later count');
  await closeSettings();
});

/** VFS-64 AC-4 (R4): «Reintentar» starts search by meaning again after a failed run. */
test('a failed search by meaning is tried again', async () => {
  await page.load('&content=on&meaning=failed');
  await openSettings();
  await evaluate(`document.getElementById('stab-documents').click()`);
  const action = `document.getElementById('meaning-action')`;
  await until(`${action}.textContent === ${JSON.stringify(S.contentRetry)}`, '«Reintentar»');
  await evaluate(`${action}.click()`);
  await until(`globalThis.vfsFakeMeaningOn === true && ${action}.dataset.action !== 'retry'`, 'started again');
  await closeSettings();
});

const inModelSection = async (query) => {
  await page.load(query);
  await openSettings();
  await evaluate(`document.getElementById('stab-advanced').click()`);
};
const checked = `document.querySelector('[name="meaning-model"]:checked').id`;
const textOf = (id) => evaluate(`document.getElementById(${JSON.stringify(id)}).textContent`);

/** VFS-69 AC-1, AC-3 (R1, R3): the light model is chosen; picking the other one asks first, with
 *  the cursor on the button that changes nothing; closing the question leaves it as it was. */
test('the more precise model asks before anything changes', async () => {
  await inModelSection('&content=on&meaning=on');
  await until(`!document.getElementById('model-precise').disabled`, 'the choice');
  assert.equal(await evaluate(checked), 'model-light');
  // Both options in sight and no more, where the line on how it goes would be cut.
  await evaluate(`document.getElementById('model-precise-text').scrollIntoView({ block: 'end' })`);
  const ask = async (id) => {
    await evaluate(`document.getElementById('${id}').click()`);
    await until(`document.getElementById('confirm-model').open`, 'the question');
  };
  await ask('model-precise');
  assert.equal(await textOf('confirm-model-title'), S.modelAskPrecise);
  assert.equal(await evaluate(`document.activeElement.id`), 'model-ask-no');
  await evaluate(`document.getElementById('model-ask-no').click()`);
  await until(`!document.getElementById('confirm-model').open && ${checked} === 'model-light'`, 'unchanged');
  assert.equal(await evaluate(`globalThis.vfsFakeModel`), undefined);
  await ask('model-precise');
  await evaluate(`document.getElementById('model-ask-yes').click()`);
  await until(`globalThis.vfsFakeModel === ${JSON.stringify(MeaningModel.PRECISE)} && ${checked} === 'model-precise'`, 'changed');
  await until(`(() => { const r = document.getElementById('model-status').getBoundingClientRect();
    return r.height > 0 && document.elementFromPoint(r.left + 5, r.bottom - 5)?.id === 'model-status'; })()`, 'how it goes, in sight');
  // R6: the light set still serves, so going back prepares nothing.
  await ask('model-light');
  assert.equal(await textOf('model-ask-lead'), S.modelAskReady);
  assert.equal(await textOf('model-ask-yes'), S.modelBackToLight);
  await evaluate(`document.getElementById('model-ask-yes').click()`);
  await until(`${checked} === 'model-light'`, 'back');
  await closeSettings();
});

/** VFS-69 AC-2 (R2), and with search by meaning off: disabled, saying why. */
test('without a graphics card the more precise model says why', async () => {
  await inModelSection('&content=on&meaning=on&graphics=missing');
  await until(`!document.getElementById('model-why').hidden`, 'the reason');
  assert.equal(await textOf('model-why'), S.modelNoCard);
  assert.equal(await evaluate(`document.getElementById('model-precise').disabled`), true);
  await closeSettings();
  await inModelSection('&content=on');
  await until(`document.getElementById('model-status').textContent === ${JSON.stringify(S.modelNeedsMeaning)}`, 'what it needs');
  assert.equal(await evaluate(`document.getElementById('model-light').disabled`), true);
  await closeSettings();
});

/** VFS-69 AC-3b (R3), AC-4 (R4): the question names what is short with both figures; a refusal is
 *  said in the section. */
test('the question names what this computer lacks', () => {
  const L = localeFor(Lang.ES, 'es-ES');
  const MB = 2 ** 20;
  const o = { ready: false, chunks: 1000, secondsFast: 120, secondsSlow: 150, downloadBytes: 240 * MB, diskBytes: 60 * MB,
    ramBytes: 460 * MB, searchRamBytes: 150 * MB, freeRamBytes: 8000 * MB, freeDiskBytes: 9000 * MB };
  assert.deepEqual(modelQuestion(L, o, MeaningModel.PRECISE).short, []);
  assert.deepEqual(modelQuestion(L, { ...o, freeRamBytes: null, freeDiskBytes: null }, MeaningModel.PRECISE).short, []);
  const { short } = modelQuestion(L, { ...o, freeRamBytes: 200 * MB, freeDiskBytes: 250 * MB }, MeaningModel.PRECISE);
  assert.deepEqual(short, [S.modelShortMemory('460 MB', '200 MB'), S.modelShortDisk('300 MB', '250 MB')]);
  const st = { settings: { enabled: true, model: MeaningModel.LIGHT, refused: Refusal.TOO_SLOW }, phase: { kind: 'finished' } };
  assert.equal(modelLines(L, st, null).status, S.modelRefused[Refusal.TOO_SLOW]);
  // R2: without a card, turning search by meaning on is not the way to it.
  const off = { settings: { enabled: false }, phase: { kind: 'off' } };
  assert.deepEqual(modelLines(L, off, Graphics.UNSUPPORTED), { why: S.modelNoSystem, status: '' });
  assert.equal(modelLines(L, off, Graphics.USABLE).status, S.modelNeedsMeaning);
});
