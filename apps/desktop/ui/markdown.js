// The small Markdown subset of a Chat answer (VFS-59): paragraphs, bullet and numbered lists,
// nested by indentation, headings, **bold**, *italic* and `code`. Everything else (links,
// images, HTML, tables) stays literal text. `parseMarkdown` turns text into a tree of plain
// objects; `renderMarkdown` draws that tree with a fixed set of tags and text nodes only, so
// no answer text ever becomes markup or an attribute (VFS-28 R7a). Citation markers travel
// through the text as private-use characters and come back as the nodes `marker(i)` makes.

const PUA = /[-]/g;
const MARK_BASE = 0xe000;
const MARK_RUN = /^[ \t]*([-](?:[ \t]*[-])*)/;
const ITEM = /^( *)([-*+•]|\d{1,3}[.)])[ \t]+(\S.*)$/;
const HEADING = /^ {0,3}#{1,6}[ \t]+(.*?)[ \t#]*$/;
const ESCAPABLE = /[!-/:-@[-`{-~]/;

/** A block's `type`; lists use their tag names. */
export const BlockType = Object.freeze({ P: 'p', HEADING: 'h', UL: 'ul', OL: 'ol' });
/** An inline node's `type`, each its tag name. */
export const InlineType = Object.freeze({ STRONG: 'strong', EM: 'em', CODE: 'code' });

/** Text without the private-use characters that stand for markers. */
export function plainText(text) {
  return String(text).replace(PUA, '');
}

/** An answer's runs (`{text}` or a marker) as one string, each marker a placeholder
 *  character, and the markers in order (R4). Placeholders the model wrote itself are dropped. */
export function answerSource(runs) {
  let src = '';
  const markers = [];
  for (const r of runs) {
    if (r.text !== undefined) {
      src += plainText(r.text);
    } else {
      src += String.fromCharCode(MARK_BASE + markers.length);
      markers.push(r);
    }
  }
  return { src, markers };
}

/** Blocks: `{type: 'p' | 'h', text}` and `{type: 'ul' | 'ol', start, items: [{text, lists}]}`,
 *  `text` still raw for `parseInline`. */
export function parseMarkdown(src) {
  const lines = String(src).replace(/\r\n?/g, '\n').split('\n')
    .map((l) => l.replace(/^\t+/, (t) => '    '.repeat(t.length)));
  // R4: markers that open a line close the line before it (the model's block ended with the
  // break); a line left with only spaces goes, so no paragraph splits where none was.
  for (let i = 1; i < lines.length; i++) {
    const m = MARK_RUN.exec(lines[i]);
    if (!m) continue;
    let j = i - 1;
    while (j >= 0 && !lines[j].trim()) j--;
    if (j < 0) continue;
    lines[j] += m[1].replace(/[ \t]/g, '');
    const rest = lines[i].slice(m[0].length);
    if (rest.trim()) {
      lines[i] = rest;
    } else {
      lines.splice(i, 1);
      i--;
    }
  }

  const blocks = [];
  let para = null; // the open paragraph
  let stack = []; // the open lists, outermost first: {list, indent}
  let blank = false; // a blank line since the last line of the open list
  const newList = (marker) => {
    const ordered = /\d/.test(marker);
    return { type: ordered ? BlockType.OL : BlockType.UL, start: ordered ? parseInt(marker, 10) : 1, items: [] };
  };

  for (const line of lines) {
    if (!line.trim()) {
      para = null;
      blank = stack.length > 0;
      continue;
    }
    const h = HEADING.exec(line);
    if (h) {
      para = null;
      stack = [];
      blocks.push({ type: BlockType.HEADING, text: h[1] });
      continue;
    }
    const it = ITEM.exec(line);
    // An ordered item interrupts a paragraph only from 1, as in CommonMark.
    if (it && !(para && /\d/.test(it[2]) && parseInt(it[2], 10) !== 1)) {
      para = null;
      blank = false;
      const indent = it[1].length;
      const type = /\d/.test(it[2]) ? BlockType.OL : BlockType.UL;
      const item = { text: it[3], lists: [] };
      while (stack.length && indent < stack[stack.length - 1].indent) stack.pop();
      const top = stack[stack.length - 1];
      if (top && indent >= top.indent + 2) {
        const list = newList(it[2]);
        top.list.items[top.list.items.length - 1].lists.push(list);
        stack.push({ list, indent });
      } else if (top && top.list.type === type) {
        top.list.items.push(item);
        continue;
      } else {
        if (top) stack.pop();
        const parent = stack[stack.length - 1];
        const list = newList(it[2]);
        (parent ? parent.list.items[parent.list.items.length - 1].lists : blocks).push(list);
        stack.push({ list, indent });
      }
      stack[stack.length - 1].list.items.push(item);
      continue;
    }
    if (stack.length && (!blank || /^ {2}/.test(line))) {
      const items = stack[stack.length - 1].list.items;
      items[items.length - 1].text += `\n${line.trim()}`;
      blank = false;
      continue;
    }
    stack = [];
    blank = false;
    if (para) {
      para.text += `\n${line}`;
    } else {
      para = { type: BlockType.P, text: line };
      blocks.push(para);
    }
  }
  return blocks;
}

/** Inline runs: strings and `{type: 'strong' | 'em' | 'code', children}`. Emphasis needs a
 *  closing delimiter and no space just inside; a single `_` is never emphasis (file names). */
export function parseInline(s) {
  const out = [];
  let buf = '';
  const flush = () => {
    if (buf) out.push(buf);
    buf = '';
  };
  let i = 0;
  while (i < s.length) {
    const ch = s[i];
    if (ch === '\\' && i + 1 < s.length && ESCAPABLE.test(s[i + 1])) {
      buf += s[i + 1];
      i += 2;
      continue;
    }
    if (ch === '`') {
      const end = s.indexOf('`', i + 1);
      if (end > i + 1) {
        flush();
        out.push({ type: InlineType.CODE, children: [s.slice(i + 1, end)] });
        i = end + 1;
        continue;
      }
    }
    if (ch === '*' || ch === '_') {
      const d = s[i + 1] === ch ? ch + ch : ch;
      const close = d === '_' ? -1 : closing(s, i, d);
      if (close > -1) {
        flush();
        out.push({ type: d.length === 2 ? InlineType.STRONG : InlineType.EM, children: parseInline(s.slice(i + d.length, close)) });
        i = close + d.length;
        continue;
      }
      buf += d;
      i += d.length;
      continue;
    }
    buf += ch;
    i += 1;
  }
  flush();
  return out;
}

/** Where the delimiter `d` opened at `at` closes, or -1. */
function closing(s, at, d) {
  const from = at + d.length;
  const word = (c) => c !== undefined && /[\p{L}\p{N}]/u.test(c);
  if (from >= s.length || /\s/.test(s[from])) return -1;
  if (d === '__' && word(s[at - 1])) return -1;
  for (let j = s.indexOf(d, from + 1); j !== -1; j = s.indexOf(d, j + 1)) {
    if (/\s/.test(s[j - 1])) continue;
    if (d === '*' && (s[j - 1] === '*' || s[j + 1] === '*')) continue; // part of a `**`
    if (d === '**' && s[j + 2] === '*') j += 1; // `***x***`: the outer pair is the strong one
    if (d === '__' && word(s[j + 2])) continue;
    return j;
  }
  return -1;
}

/** Draws `blocks` as DOM nodes: `el(tag, cls)` makes an element, `marker(i)` the node for the
 *  i-th marker (none while streaming). Only `p`, `h3`, `ul`, `ol`, `li`, `strong`, `em`,
 *  `code` and text nodes are made (R3). */
export function renderMarkdown(blocks, el, marker = () => null) {
  const text = (target, s) => {
    for (const part of s.split(/([-])/)) {
      if (!part) continue;
      const code = part.charCodeAt(0);
      if (part.length === 1 && code >= MARK_BASE && code <= 0xf8ff) {
        const m = marker(code - MARK_BASE);
        if (m) target.append(m);
      } else {
        target.append(document.createTextNode(part));
      }
    }
  };
  const inline = (target, s) => {
    const walk = (t, nodes) => {
      for (const n of nodes) {
        if (typeof n === 'string') {
          text(t, n);
        } else {
          const e = el(n.type); // InlineType values are tag names
          walk(e, n.children);
          t.append(e);
        }
      }
    };
    walk(target, parseInline(s));
    return target;
  };
  const list = (b) => {
    const e = el(b.type);
    if (b.type === BlockType.OL && b.start !== 1) e.start = b.start;
    for (const item of b.items) {
      const li = inline(el('li'), item.text);
      for (const sub of item.lists) li.append(list(sub));
      e.append(li);
    }
    return e;
  };
  return blocks.map((b) => {
    if (b.type === BlockType.P) return inline(el('p'), b.text);
    if (b.type === BlockType.HEADING) return inline(el('h3', 'ai-heading'), b.text);
    return list(b);
  });
}
