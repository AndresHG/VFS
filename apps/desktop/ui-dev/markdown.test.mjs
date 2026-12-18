// The Markdown subset of a Chat answer (VFS-59). Run:
// node --test apps/desktop/ui-dev/markdown.test.mjs

import test from 'node:test';
import assert from 'node:assert/strict';

import { answerSource, parseInline, parseMarkdown } from '../ui/markdown.js';

const M = (i) => String.fromCharCode(0xe000 + i); // the placeholder of the i-th marker

/** VFS-59 AC-1 (R1): a paragraph, then a list whose first item has bold and its marker. */
test('a paragraph and a bullet list with bold', () => {
  const { src, markers } = answerSource([
    { text: 'Dos pagos:\n- **Fianza**: 1.200 €' }, { marker: 1, passage: 0 }, { text: '\n- Mes: 600 €' },
  ]);
  assert.equal(markers.length, 1);
  assert.deepEqual(parseMarkdown(src), [
    { type: 'p', text: 'Dos pagos:' },
    { type: 'ul', start: 1, items: [{ text: `**Fianza**: 1.200 €${M(0)}`, lists: [] }, { text: 'Mes: 600 €', lists: [] }] },
  ]);
  assert.deepEqual(parseInline(`**Fianza**: 1.200 €${M(0)}`), [{ type: 'strong', children: ['Fianza'] }, `: 1.200 €${M(0)}`]);
  // A marker inside the bold stays inside it.
  assert.deepEqual(parseInline(`**Fianza${M(0)}** y *mes*`), [
    { type: 'strong', children: [`Fianza${M(0)}`] }, ' y ', { type: 'em', children: ['mes'] },
  ]);
});

/** VFS-59 AC-2 (R1): numbered lists keep their first number; indentation nests; a loose list
 *  stays one list; `#` is a heading; a year opening a line inside a paragraph is no list. */
test('numbered, nested and loose lists, and headings', () => {
  assert.deepEqual(parseMarkdown('# Pagos\n3. a\n4) b\n   - b1\n\n5. c'), [
    { type: 'h', text: 'Pagos' },
    { type: 'ol', start: 3, items: [
      { text: 'a', lists: [] },
      { text: 'b', lists: [{ type: 'ul', start: 1, items: [{ text: 'b1', lists: [] }] }] },
      { text: 'c', lists: [] },
    ] },
  ]);
  assert.deepEqual(parseMarkdown('Lo firmó en\n2021. Luego\n- x\nsigue x\n\nfin'), [
    { type: 'p', text: 'Lo firmó en\n2021. Luego' },
    { type: 'ul', start: 1, items: [{ text: 'x\nsigue x', lists: [] }] },
    { type: 'p', text: 'fin' },
  ]);
});

/** VFS-59 AC-3 (R2): links, images, HTML, tables, quotes and fences stay literal text. */
test('everything outside the subset stays text', () => {
  for (const s of ['[a](https://x)', '![x](https://x/y.png)', '<img src="https://x">', '| a | b |', '> cita', '```']) {
    assert.deepEqual(parseMarkdown(s), [{ type: 'p', text: s }], s);
    assert.deepEqual(parseInline(s), [s], s);
  }
  assert.deepEqual(parseInline('\\*no\\* y `a*b*`'), ['*no* y ', { type: 'code', children: ['a*b*'] }]);
});

/** VFS-59 AC-4 (R4): a marker that opens a line joins the line before it, so it stays in its
 *  item and the next line still starts an item; a line of markers alone splits nothing. */
test('a marker at the start of a line joins the line before', () => {
  const { src } = answerSource([{ text: '- a\n' }, { marker: 1, passage: 0 }, { text: '- b\nc\n' }, { marker: 2, passage: 1 }, { text: '\nd' }]);
  assert.deepEqual(parseMarkdown(src), [
    { type: 'ul', start: 1, items: [{ text: `a${M(0)}`, lists: [] }, { text: `b\nc${M(1)}\nd`, lists: [] }] },
  ]);
  // Placeholders the model wrote itself are dropped.
  assert.equal(answerSource([{ text: `x${M(0)}y` }]).src, 'xy');
});

/** VFS-59 AC-5 (R1): no emphasis without a closing delimiter or with space inside, and a
 *  single `_` is never emphasis. */
test('stray asterisks and underscores stay text', () => {
  for (const s of ['snake_case_name.pdf', '2 * 3 * 4', '**sin cierre', 'a ** b ** c', '_x_']) {
    assert.deepEqual(parseInline(s), [s], s);
  }
  assert.deepEqual(parseInline('***ambos***'), [{ type: 'strong', children: [{ type: 'em', children: ['ambos'] }] }]);
});
