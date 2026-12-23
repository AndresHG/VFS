// A layout check for any screen of the app (0.6.1 feedback: margins, fields and lists that ran
// past their box shipped unnoticed). `LINT` is the source of a function that runs in the page
// and returns the problems it finds among the visible elements under a root, outermost
// element only:
// - `clipped`: an element runs past the side of an ancestor that clips or scrolls (a title
//   that pushes its row and buttons past a panel's edge). Text cut by its own ellipsis is fine.
// - `cut`: a box that hides overflow is too short for its content (text cut at the bottom).
// - `outside`: an in-flow element runs past the side of its own parent (a field wider than its
//   row).
// - `edge`: text sits less than 3 px from the side of the nearest box that draws an edge (a
//   border, or a background of its own that is not an inline highlight): text against a
//   separator or a field's edge. Fields keep at least 4 px of padding on each side.
// - `overlap`: two controls cover each other, as far as each is in sight. A panel laid over
//   the page on purpose carries `data-overlay`; a sticky bar covers what scrolls under it.
// - `room`: text cut by an ellipsis while its row has 24 px or more free beside it (VFS-60: chat
//   titles made room for buttons nobody could see).
// - `corner`: a box and the one it fills round a corner differently, so a square corner shows
//   behind a round shape or sticks out of it.
// - `ring`: a control's focus ring lies over another control (VFS-60: the search box's ring over
//   the filters). It focuses each control in turn, then gives the focus back.
// - `title`: an open window's title is out of its sight (VFS-63: the focused button scrolled the
//   confirmation past its question).
// Not covered: colour contrast, columns that do not line up, and WebKit-only layout (the tests
// run Chrome): the ui-critic agent looks for those (VFS-62).

/** Runs in the page: `(root) => [{ rule, el, detail }]`, `el` a short CSS-like path. */
export const LINT = `(root) => {
  const issues = [];
  const SLACK = 2; // px of rounding, also at large text
  const css = (el) => getComputedStyle(el);
  const shown = (el) => {
    if (el.closest('[hidden], dialog:not([open]), details:not([open]) > :not(summary), #dev-badge')) return false;
    for (let a = el; a; a = a.parentElement) {
      const s = css(a);
      if (s.display === 'none' || s.visibility === 'hidden' || s.opacity === '0') return false;
    }
    const r = el.getBoundingClientRect();
    return r.width > 1 || r.height > 1; // visually-hidden is 1x1
  };
  const name = (el) => {
    const parts = [];
    for (let e = el; e && parts.length < 3; e = e.parentElement) {
      parts.unshift(e.id ? '#' + e.id : e.tagName.toLowerCase() + (e.classList[0] ? '.' + e.classList[0] : ''));
      if (e.id || e === document.body) break;
    }
    return parts.join(' > ');
  };
  const clipsX = (el) => css(el).overflowX !== 'visible';
  const clipsY = (el) => css(el).overflowY !== 'visible';
  const placed = (el) => ['absolute', 'fixed'].includes(css(el).position);
  const all = [root, ...root.querySelectorAll('*')].filter((el) => !(el instanceof SVGElement && el.tagName !== 'svg') && shown(el));
  const reported = new Map(); // rule -> elements reported, to name only the outermost
  const report = (rule, el, detail) => {
    const done = reported.get(rule) ?? new Set();
    reported.set(rule, done);
    for (let a = el.parentElement; a; a = a.parentElement) if (done.has(a)) return;
    done.add(el);
    issues.push({ rule, el: name(el), detail });
  };
  const px = (n) => Math.round(n) + 'px';

  for (const el of all) {
    const r = el.getBoundingClientRect();
    const s = css(el);
    // clipped: against the nearest clipping ancestor; a fixed element only against the window.
    if (s.position !== 'fixed') {
      for (let a = el.parentElement; a && a !== document.documentElement; a = a.parentElement) {
        if (placed(el) && a === el.offsetParent) break;
        if (css(a).textOverflow === 'ellipsis') break; // its own text, cut on purpose
        if (!clipsX(a)) continue;
        const b = a.getBoundingClientRect();
        const left = b.left + a.clientLeft, right = left + a.clientWidth;
        const over = Math.max(left - r.left, r.right - right);
        if (over > SLACK) report('clipped', el, name(a) + ' ' + px(over));
        break;
      }
    }
    // cut: a box that hides overflow, too short for what it holds (scrolling boxes scroll).
    if (['hidden', 'clip'].includes(s.overflowY) && s.webkitLineClamp === 'none' && el.scrollHeight > el.clientHeight + SLACK) {
      report('cut', el, px(el.scrollHeight - el.clientHeight));
    }
    // outside: past its parent's border box, in-flow elements only (a clipping parent is "clipped").
    const p = el.parentElement;
    if (p && el !== root && !placed(el) && !clipsX(p) && shown(p) && css(p).display !== 'contents') {
      const b = p.getBoundingClientRect();
      const over = Math.max(b.left - r.left, r.right - b.right);
      if (over > SLACK) report('outside', el, name(p) + ' ' + px(over));
    }
    // edge, fields: their text needs room inside their border.
    if (el.matches('input:not([type=checkbox], [type=radio], [type=range], [type=color]), textarea, select')
      && (parseFloat(s.paddingLeft) < 4 || parseFloat(s.paddingRight) < 4) && parseFloat(s.borderLeftWidth) > 0) {
      report('edge', el, 'padding ' + s.paddingLeft + ' ' + s.paddingRight);
    }
  }

  // edge, text: each run of text against the nearest box that draws an edge on that side.
  const bg = (el) => { const c = css(el).backgroundColor; return c === 'rgba(0, 0, 0, 0)' || c === 'transparent' ? null : c; };
  const effectiveBg = (el) => { for (let a = el; a; a = a.parentElement) if (bg(a)) return bg(a); return null; };
  const drawsEdge = (a, side) => {
    const s = css(a);
    if (parseFloat(s['border' + side + 'Width']) > 0 && s['border' + side + 'Color'] !== 'rgba(0, 0, 0, 0)') return 'border';
    // An inline highlight (<mark>) hugs its text on purpose; a box with a background does not.
    if (bg(a) && s.display !== 'inline' && a.parentElement && bg(a) !== effectiveBg(a.parentElement)) return 'background';
    return null;
  };
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode: (n) => n.textContent.trim() && n.parentElement && shown(n.parentElement) && !n.parentElement.closest('svg, input, textarea, select, option')
      ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT,
  });
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const range = document.createRange();
    range.selectNodeContents(node);
    const t = range.getBoundingClientRect();
    if (!t.width) continue;
    for (const side of ['Left', 'Right']) {
      for (let a = node.parentElement; a && a !== document.documentElement; a = a.parentElement) {
        const kind = drawsEdge(a, side);
        if (!kind) continue;
        const b = a.getBoundingClientRect();
        const inner = kind === 'border'
          ? (side === 'Left' ? b.left + parseFloat(css(a).borderLeftWidth) : b.right - parseFloat(css(a).borderRightWidth))
          : (side === 'Left' ? b.left : b.right);
        const gap = side === 'Left' ? t.left - inner : inner - t.right;
        // Text cut by an ellipsis ends at the box on purpose; past the box is "clipped".
        if (gap < 3 && gap > -SLACK && css(node.parentElement).textOverflow !== 'ellipsis') {
          report('edge', node.parentElement, side.toLowerCase() + ' ' + px(gap) + ' from the ' + kind + ' of ' + name(a));
        }
        break;
      }
    }
  }

  // overlap: controls that cover each other, as far as each is in sight.
  const seen = (el) => {
    let { left, top, right, bottom } = el.getBoundingClientRect();
    for (let a = el.parentElement; a && a !== document.documentElement; a = a.parentElement) {
      if (!clipsX(a) && !clipsY(a)) continue;
      const b = a.getBoundingClientRect();
      top = Math.max(top, b.top + a.clientTop); bottom = Math.min(bottom, b.top + a.clientTop + a.clientHeight);
      left = Math.max(left, b.left + a.clientLeft); right = Math.min(right, b.left + a.clientLeft + a.clientWidth);
    }
    return { left: Math.max(left, 0), top: Math.max(top, 0), right: Math.min(right, innerWidth), bottom: Math.min(bottom, innerHeight) };
  };
  const layer = (el) => {
    const over = el.closest('[data-overlay]');
    if (over && placed(over)) return over;
    for (let a = el; a; a = a.parentElement) if (css(a).position === 'sticky') return a;
    return null;
  };
  const controls = all.filter((el) => el.matches('button, input, select, textarea, a[href], summary'));
  for (let i = 0; i < controls.length; i++) {
    for (let j = i + 1; j < controls.length; j++) {
      const a = controls[i], b = controls[j];
      if (a.contains(b) || b.contains(a) || layer(a) !== layer(b)) continue;
      const ra = seen(a), rb = seen(b);
      const w = Math.min(ra.right, rb.right) - Math.max(ra.left, rb.left);
      const h = Math.min(ra.bottom, rb.bottom) - Math.max(ra.top, rb.top);
      if (w > SLACK && h > SLACK) report('overlap', a, name(b) + ' ' + px(w) + 'x' + px(h));
    }
  }

  // room: the row is the tallest ancestor still about one line high; what is painted beside the
  // text in it takes room, what is transparent or hidden does not.
  const ROOM = 24;
  const paints = (el) => bg(el) || (parseFloat(css(el).borderTopWidth) > 0 && css(el).borderTopColor !== 'rgba(0, 0, 0, 0)');
  const inks = (el) => paints(el) || el.matches('svg, img, input, select, textarea, progress') || [...el.childNodes].some((n) => n.nodeType === Node.TEXT_NODE && n.textContent.trim());
  for (const el of all) {
    if (css(el).textOverflow !== 'ellipsis' || css(el).whiteSpace !== 'nowrap' || el.scrollWidth <= el.clientWidth + SLACK) continue;
    const r = el.getBoundingClientRect();
    let row = el;
    while (row.parentElement && row !== root && row.parentElement.getBoundingClientRect().height <= Math.max(3 * r.height, 56)) row = row.parentElement;
    if (row === el) continue;
    const s = css(row), b = row.getBoundingClientRect();
    let end = b.right - parseFloat(s.paddingRight) - parseFloat(s.borderRightWidth);
    for (const other of row.querySelectorAll('*')) {
      if (other.contains(el) || el.contains(other) || !shown(other) || !inks(other)) continue;
      const o = other.getBoundingClientRect();
      if (o.left >= r.right - SLACK && o.top < r.bottom && o.bottom > r.top) end = Math.min(end, o.left);
    }
    if (end - r.right >= ROOM) report('room', el, px(end - r.right) + ' free in ' + name(row));
  }

  // corner: along the diagonal, a corner of radius r starts 0.29 r inside its box.
  const CORNERS = [['TopLeft', 'left', 'top'], ['TopRight', 'right', 'top'], ['BottomLeft', 'left', 'bottom'], ['BottomRight', 'right', 'bottom']];
  for (const el of all) {
    const p = el.parentElement;
    if (!p || el === root || !all.includes(p) || !paints(el) || css(el).display === 'inline') continue;
    const r = el.getBoundingClientRect(), b = p.getBoundingClientRect();
    // A corner's radius as drawn: never more than half the box.
    const radius = (e, box, corner) => Math.min(parseFloat(css(e)['border' + corner + 'Radius']) || 0, box.width / 2, box.height / 2);
    const behind = bg(p) && p.parentElement && bg(p) !== effectiveBg(p.parentElement);
    for (const [corner, x, y] of CORNERS) {
      const dx = Math.abs(r[x] - b[x]), dy = Math.abs(r[y] - b[y]);
      if (dx > SLACK || dy > SLACK) continue;
      const diff = 0.29 * (radius(el, r, corner) - radius(p, b, corner)) + Math.max(dx, dy);
      if (behind && diff > SLACK) { report('corner', p, 'square behind ' + name(el)); break; }
      if (bg(el) && diff < -1 && !clipsX(p)) { report('corner', el, 'sticks out of ' + name(p)); break; }
    }
  }

  const titled = root.closest('dialog[open][aria-labelledby]');
  const title = titled && document.getElementById(titled.getAttribute('aria-labelledby'));
  if (title && shown(title)) {
    const t = title.getBoundingClientRect(), d = titled.getBoundingClientRect();
    if (t.top < d.top - SLACK || t.bottom > d.bottom + SLACK) report('title', title, 'out of sight');
  }

  // ring: last, because focus can change the page.
  const before = document.activeElement;
  for (const c of controls) {
    c.focus({ preventScroll: true, focusVisible: true });
    if (document.activeElement !== c) continue;
    let e = c;
    while (e && e !== root && (css(e).outlineStyle === 'none' || !parseFloat(css(e).outlineWidth))) e = e.parentElement;
    if (!e || e === root) continue;
    const reach = parseFloat(css(e).outlineWidth) + parseFloat(css(e).outlineOffset);
    const r = seen(e);
    // A field shows its ring on a click too, so it never touches a neighbour.
    const least = c.matches('input:not([type=checkbox], [type=radio]), textarea') ? 0 : SLACK;
    for (const other of controls) {
      if (e.contains(other) || other.contains(e) || layer(e) !== layer(other)) continue;
      const o = seen(other);
      const w = Math.min(r.right + reach, o.right) - Math.max(r.left - reach, o.left);
      const h = Math.min(r.bottom + reach, o.bottom) - Math.max(r.top - reach, o.top);
      if (w > least && h > least) { report('ring', e, 'over ' + name(other) + ' ' + px(w) + 'x' + px(h)); break; }
    }
  }
  if (before && before !== document.body) before.focus({ preventScroll: true }); else document.activeElement?.blur();
  return issues;
}`;

/** The topmost open modal window, else `selector`: the page under a modal cannot be reached. */
const ROOT = (selector) => `(() => {
  const modals = [...document.querySelectorAll('dialog')].filter((d) => d.matches(':modal'));
  const top = [...modals].reverse().find((d) => {
    const r = d.getBoundingClientRect();
    const hit = document.elementFromPoint(r.left + r.width / 2, r.top + Math.min(r.height / 2, 20));
    return hit && d.contains(hit);
  });
  return top ?? modals[0] ?? document.querySelector(${JSON.stringify(selector)});
})()`;

/** The problems under `selector` on the page `page` (browser.mjs), one line each. */
export async function lint(page, selector = 'body') {
  const issues = await page.evaluate(`(${LINT})(${ROOT(selector)})`);
  return issues.map((i) => `${i.rule}: ${i.el} (${i.detail})`);
}

/** Makes the page measure and look the same on every OS and at every moment: the given theme, no
 *  animations (they run behind `prefers-reduced-motion: no-preference`) and no blinking caret,
 *  fonts loaded. Call after each load. */
export async function steady(page, theme = 'light') {
  await page.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }, { name: 'prefers-color-scheme', value: theme }] });
  await page.evaluate(`(() => {
    const s = document.createElement('style');
    s.textContent = '*, ::before, ::after { caret-color: transparent !important; animation: none !important; transition: none !important; }';
    document.head.append(s);
    // Every font now: Chrome keeps the width a select got from the fallback font.
    return Promise.all([...document.fonts].map((f) => f.load())).then(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  })()`);
}
