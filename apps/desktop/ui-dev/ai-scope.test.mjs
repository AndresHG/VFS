// «Qué puede leer la IA» in Ajustes (VFS-55 variant D). Run: node --test apps/desktop/ui-dev/ai-scope.test.mjs

import test from 'node:test';
import assert from 'node:assert/strict';

import { startBrowser } from './browser.mjs';
import { countLines, crumbsShown, shortPath, typesText } from '../ui/ai-scope.js';
import { FolderState, ScopeType } from '../ui/contract.js';
import { Lang, localeFor } from '../ui/strings.js';

const L = localeFor(Lang.ES, 'es-ES');
const { S } = L;

/** VFS-55 R7a: long paths and breadcrumbs keep the first folder and the last two. */
test('paths and breadcrumbs are shortened to first, …, last two', () => {
  assert.equal(shortPath(S, '/Users/ana/Documentos/2024/Facturas'), 'Users › … › 2024 › Facturas');
  assert.equal(shortPath(S, 'D:\\Archivo\\Fotos'), 'D: › Archivo › Fotos');
  const c = [1, 2, 3, 4, 5].map((id) => ({ id, name: `c${id}` }));
  assert.deepEqual(crumbsShown(c).map((x) => x?.id ?? null), [1, null, 4, 5]);
  assert.deepEqual(crumbsShown(c.slice(0, 3)), c.slice(0, 3));
});

/** VFS-55 AC-10 (R8): «X de Y documentos», the first preparation only while search by meaning
 *  is on, and the warning above 100,000 documents; types read «todos los tipos» when none is
 *  chosen. */
test('the summary says how much the AI reads and what it costs to prepare', () => {
  const off = countLines(L, { visible: 1200, total: 5000, many: false, secondsFast: null, secondsSlow: null });
  assert.equal(off.count, 'La IA puede leer 1.200 de 5.000 documentos.');
  assert.equal(off.prep, '');
  assert.equal(off.many, '');
  const on = countLines(L, { visible: 150_000, total: 400_000, many: true, secondsFast: 3_600, secondsSlow: 9_000 });
  assert.match(on.prep, /^Prepararlos para buscar por significado lleva entre 1 y 3 horas/);
  assert.equal(on.many, S.scopeMany);
  assert.equal(typesText(S, []), 'todos los tipos');
  assert.equal(typesText(S, [ScopeType.PDF, ScopeType.WORD, ScopeType.TEXT]), 'PDF, Word y Texto');
});

/* --------------------------------------------- the screen, on the fake backend (browser.mjs) */

const ROOT = '/Users/ana/Documentos';
const items = `[...document.querySelectorAll('#ai-scope-list .scope-item')].map((li) => li.innerText)`;

async function openScope(b) {
  await b.load('&ai=ok');
  await b.evaluate(`document.getElementById('open-settings').click()`);
  await b.until(`document.getElementById('settings').open`, 'Ajustes');
  await b.evaluate(`document.getElementById('stab-scope').click()`);
  await b.until(`!document.getElementById('ai-scope-section').hidden`, 'the scope section');
}

/** Opens the window on «Explorar carpetas» inside the root. */
async function exploreRoot(b) {
  await b.evaluate(`document.getElementById('ai-scope-add').click()`);
  await b.until(`document.getElementById('ai-scope-picker').open`, 'the window');
  await b.evaluate(`document.getElementById('scope-tab-explore').click()`);
  await b.until(`document.querySelectorAll('#scope-level .scope-row').length === 1`, 'the root');
}

/** Clicks the action of the row named `name` in `list` and waits for its state to become `to`. */
async function act(b, list, name, to) {
  const row = `[...document.querySelectorAll('#${list} .scope-row')].find((li) => li.querySelector('.scope-row-name')?.textContent === ${JSON.stringify(name)})`;
  await b.evaluate(`${row}.querySelector('button.btn').click()`);
  await b.until(`${row}?.dataset.state === ${JSON.stringify(to)}`, `${name} ${to}`);
}

/** VFS-55 AC-5, R7a: the window edits a draft; «Cancelar» leaves the list as it was, «Guardar»
 *  lists the root «excepto» the excluded subfolder, which «Incluirla también» brings back. */
test('the window edits a draft that only «Guardar» saves', async () => {
  const b = await startBrowser();
  try {
    await openScope(b);
    await exploreRoot(b);
    await act(b, 'scope-level', 'Documentos', FolderState.INCLUDED);
    await b.evaluate(`document.querySelector('#scope-level .scope-row-name').click()`);
    await b.until(`document.querySelectorAll('#scope-level .scope-row').length > 1`, 'the subfolders');
    await act(b, 'scope-level', 'Privado', FolderState.EXCLUDED);
    await b.evaluate(`document.getElementById('scope-cancel').click()`);
    await b.until(`!document.getElementById('ai-scope-picker').open`, 'the window closed');
    assert.deepEqual(await b.evaluate(items), []);

    await exploreRoot(b);
    await act(b, 'scope-level', 'Documentos', FolderState.INCLUDED);
    await b.evaluate(`document.querySelector('#scope-level .scope-row-name').click()`);
    await b.until(`document.querySelectorAll('#scope-level .scope-row').length > 1`, 'the subfolders');
    await act(b, 'scope-level', 'Privado', FolderState.EXCLUDED);
    await b.evaluate(`document.getElementById('scope-save').click()`);
    await b.until(`document.querySelectorAll('#ai-scope-list .scope-item').length === 1`, 'the saved list');
    const [item] = await b.evaluate(items);
    assert.match(item, /Documentos/);
    assert.match(item, new RegExp(`${S.scopeExcept} Privado`));
    await b.evaluate(`[...document.querySelectorAll('#ai-scope-list button')].find((x) => x.textContent === ${JSON.stringify(S.scopeIncludeToo)}).click()`);
    await b.until(`!document.querySelector('#ai-scope-list .scope-except')`, 'the exception gone');
  } finally {
    b.close();
  }
});

/** VFS-55 AC-16, R7a: a name several folders share offers «Todas las carpetas llamadas X»,
 *  saved as one rule; «Quitar» removes it and «Empezar de cero» asks first. */
test('a shared folder name is saved as one rule', async () => {
  const b = await startBrowser();
  try {
    await openScope(b);
    await b.evaluate(`document.getElementById('ai-scope-add').click()`);
    await b.until(`document.getElementById('ai-scope-picker').open`, 'the window');
    await b.evaluate(`(() => { const q = document.getElementById('scope-q'); q.value = 'facturas';
      q.dispatchEvent(new Event('input')); })()`);
    await b.until(`[...document.querySelectorAll('#scope-results li')].some((li) => li.innerText.includes(${JSON.stringify(S.scopeNamed('Facturas'))}))`, 'the name rule');
    await b.evaluate(`[...document.querySelectorAll('#scope-results li')].find((li) => li.innerText.includes(${JSON.stringify(S.scopeNamed('Facturas'))})).querySelector('button').click()`);
    await b.evaluate(`document.getElementById('scope-save').click()`);
    await b.until(`document.querySelectorAll('#ai-scope-list .scope-item').length === 1`, 'the rule saved');
    assert.match((await b.evaluate(items))[0], new RegExp(S.scopeNamed('Facturas')));

    await b.evaluate(`document.getElementById('ai-scope-reset').click()`);
    await b.until(`document.getElementById('confirm-scope-reset').open`, 'the confirm');
    await b.evaluate(`document.querySelector('#confirm-scope-reset button[value=cancel]').click()`);
    assert.equal((await b.evaluate(items)).length, 1);
    await b.evaluate(`[...document.querySelectorAll('#ai-scope-list button')].find((x) => x.textContent === ${JSON.stringify(S.scopeRemove)}).click()`);
    await b.until(`document.querySelectorAll('#ai-scope-list .scope-item').length === 0`, 'the rule removed');
  } finally {
    b.close();
  }
});

/** VFS-55 R1, VFS-56 R7: with nothing chosen, the Chat's error offers «Elegir carpetas», which
 *  opens Ajustes on «Qué puede leer la IA». */
test('the Chat sends an empty scope to the folder choice', async () => {
  const b = await startBrowser();
  try {
    await b.load('&ai=noscope');
    await b.until(`!document.getElementById('views').hidden`, 'the tabs');
    await b.evaluate(`document.getElementById('view-chat').click()`);
    await b.evaluate(`(() => { document.getElementById('chat-input').value = '¿Dónde está la escritura?';
      document.getElementById('chat-form').requestSubmit(); })()`);
    const choose = `[...document.querySelectorAll('button')].find((x) => x.textContent === ${JSON.stringify(S.chatScopeOpen)})`;
    await b.until(`document.getElementById('ai-notice').open || Boolean(${choose})`, 'the notice or the answer');
    if (await b.evaluate(`document.getElementById('ai-notice').open`)) {
      await b.evaluate(`document.querySelector('#ai-notice button[value=ok]').click()`);
    }
    await b.until(`Boolean(${choose})`, 'the button');
    await b.evaluate(`${choose}.click()`);
    await b.until(`document.getElementById('settings').open`, 'Ajustes');
    assert.equal(await b.evaluate(`document.querySelector('#settings-tabs [aria-selected="true"]').id`), 'stab-scope');
  } finally {
    b.close();
  }
});

/** VFS-56 AC-5 (R8): every type starts checked; unchecking one saves `types` without it and the
 *  count line names the types, out of the folders' documents; unchecking the last one is refused:
 *  it stays checked, the screen says why, nothing is saved. All checked again: the plain line. */
test('unchecking a type saves the others; the last one is refused', async () => {
  const b = await startBrowser();
  try {
    await b.load('&ai=ok');
    await b.evaluate(`import('/ui/api.js').then(({ api }) => api.aiScopeSave({ include: [${JSON.stringify(ROOT)}], exclude: [], names: [], types: [] }))`);
    await b.evaluate(`document.getElementById('open-settings').click()`);
    await b.until(`document.getElementById('settings').open`, 'Ajustes');
    await b.evaluate(`document.getElementById('stab-scope').click()`);
    await b.until(`!document.getElementById('ai-scope-section').hidden`, 'the scope section');
    const count = `document.getElementById('ai-scope-count').textContent`;
    const preview = (types) => b.evaluate(`import('/ui/api.js').then(({ api }) => api.aiScopePreview({ include: [${JSON.stringify(ROOT)}], exclude: [], names: [], types: ${JSON.stringify(types)} }))`);
    const boxes = `[...document.querySelectorAll('#ai-scope-type-boxes input')]`;
    const savedTypes = `import('/ui/api.js').then(({ api }) => api.aiScopeGet()).then((v) => v.scope.types)`;
    await b.until(`${boxes}.length === ${Object.values(ScopeType).length} && ${boxes}.every((x) => x.checked)`, 'every type checked');
    await b.evaluate(`${boxes}.find((x) => x.value === ${JSON.stringify(ScopeType.PDF)}).click()`);
    await b.until(`${savedTypes}.then((t) => t.length === ${Object.values(ScopeType).length - 1} && !t.includes(${JSON.stringify(ScopeType.PDF)}))`, 'saved without PDF');
    const noPdf = Object.values(ScopeType).filter((x) => x !== ScopeType.PDF);
    const [some, all] = [await preview(noPdf), await preview([])];
    const named = S.scopeCountTypes(typesText(S, noPdf), L.N.count(some.visible), L.N.count(all.visible));
    await b.until(`${count} === ${JSON.stringify(named)}`, 'the count naming the types');
    assert.ok(some.visible < all.visible, 'fewer documents with fewer types');
    for (const t of Object.values(ScopeType).filter((x) => x !== ScopeType.PDF && x !== ScopeType.RTF)) {
      await b.evaluate(`${boxes}.find((x) => x.value === ${JSON.stringify(t)}).click()`);
      await b.until(`${savedTypes}.then((s) => !s.includes(${JSON.stringify(t)}))`, `saved without ${t}`);
    }
    assert.deepEqual(await b.evaluate(savedTypes), [ScopeType.RTF]);
    await b.evaluate(`${boxes}.find((x) => x.value === ${JSON.stringify(ScopeType.RTF)}).click()`);
    assert.equal(await b.evaluate(`${boxes}.find((x) => x.value === ${JSON.stringify(ScopeType.RTF)}).checked`), true);
    assert.equal(await b.evaluate(`document.getElementById('ai-scope-types-msg').textContent`), S.scopeTypesNeedOne);
    assert.deepEqual(await b.evaluate(savedTypes), [ScopeType.RTF]);
    for (const t of noPdf.filter((x) => x !== ScopeType.RTF).concat(ScopeType.PDF)) {
      await b.evaluate(`${boxes}.find((x) => x.value === ${JSON.stringify(t)}).click()`);
      await b.until(`${savedTypes}.then((s) => s.length === 0 || s.includes(${JSON.stringify(t)}))`, `saved with ${t}`);
    }
    assert.deepEqual(await b.evaluate(savedTypes), [], 'all checked is saved as every type');
    await b.until(`${count} === ${JSON.stringify(countLines(L, all).count)}`, 'the plain count line');
  } finally {
    b.close();
  }
});
