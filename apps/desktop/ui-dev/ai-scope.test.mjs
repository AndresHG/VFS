// «Qué puede leer la IA» in Ajustes (VFS-55 variant D). Run: node --test apps/desktop/ui-dev/ai-scope.test.mjs

import test from 'node:test';
import assert from 'node:assert/strict';

import { countLines, crumbsShown, folderName, shortPath, typesText } from '../ui/ai-scope.js';
import { ScopeType } from '../ui/contract.js';
import { Lang, localeFor } from '../ui/strings.js';

const L = localeFor(Lang.ES, 'es-ES');
const { S } = L;

/** VFS-55 R7a: long paths and breadcrumbs keep the first folder and the last two. */
test('paths and breadcrumbs are shortened to first, …, last two', () => {
  assert.equal(shortPath(S, '/Users/ana/Documentos/2024/Facturas'), 'Users › … › 2024 › Facturas');
  assert.equal(shortPath(S, 'D:\\Archivo\\Fotos'), 'D: › Archivo › Fotos');
  assert.equal(folderName('C:\\Archivo\\Fotos\\'), 'Fotos');
  const c = [1, 2, 3, 4, 5].map((id) => ({ id, name: `c${id}` }));
  assert.deepEqual(crumbsShown(c).map((x) => x?.id ?? null), [1, null, 4, 5]);
  assert.deepEqual(crumbsShown(c.slice(0, 3)), c.slice(0, 3));
});

/** VFS-55 AC-10 (R8): «X de Y documentos», the first preparation only while search by meaning
 *  is on, and the warning above 100,000 documents; types read «todos» when none is chosen. */
test('the summary says how much the AI reads and what it costs to prepare', () => {
  const off = countLines(L, { visible: 1200, total: 5000, many: false, secondsFast: null, secondsSlow: null });
  assert.equal(off.count, 'La IA puede leer 1.200 de 5.000 documentos.');
  assert.equal(off.prep, '');
  assert.equal(off.many, '');
  const on = countLines(L, { visible: 150_000, total: 400_000, many: true, secondsFast: 3_600, secondsSlow: 9_000 });
  assert.match(on.prep, /^Prepararlos para buscar por significado lleva entre 1 y 3 horas/);
  assert.equal(on.many, S.scopeMany);
  assert.equal(typesText(S, []), 'todos');
  assert.equal(typesText(S, [ScopeType.PDF, ScopeType.WORD]), 'PDF, Word');
});
