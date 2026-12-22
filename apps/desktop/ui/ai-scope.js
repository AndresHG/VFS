// «Qué puede leer la IA» in Ajustes (VFS-55 R7, R7a, R8, variant D; VFS-56 R7, R8: its own
// section, with the document types): the folders the AI reads, and a window that finds folders
// by name or level by level. The window edits a draft; only «Guardar» writes it. The panel's own
// actions («Quitar», «Incluirla también», types, «Empezar de cero») save at once. What each folder's action does is decided by the shell
// (`ai_scope_toggle`), so the screen and the MCP server agree. Everything is drawn with
// textContent.

import { FolderState, ScopeFile } from './contract.js';
import { roughTime } from './content.js';
import { baseName } from './format.js';

/** Typing pause before a folder search runs. */
const SEARCH_DELAY_MS = 150;
/** «Pruebe:» suggestions shown. */
const TRY_NAMES = 4;

/** The parts of a path, `/` or `\` separated. */
function parts(path) {
  return String(path).split(/[\\/]+/).filter(Boolean);
}

/** A path as «first › … › last two» when longer than three folders (R7a). */
export function shortPath(S, path) {
  const p = parts(path);
  return (p.length > 3 ? [p[0], S.scopeMore, ...p.slice(-2)] : p).join(' › ');
}

/** The breadcrumb's folders, with `null` for the «…» between the first and the last two. */
export function crumbsShown(crumbs) {
  return crumbs.length > 3 ? [crumbs[0], null, ...crumbs.slice(-2)] : crumbs;
}

/** «todos los tipos», or the chosen types by name. */
export function typesText(S, types) {
  return types.length ? S.scopeTypeList(...types.map((t) => S.scopeTypeNames[t] || t)) : S.scopeTypesAll;
}

/**
 * The `types` a change of the type boxes saves (VFS-56 R8): `[]` (every type) when all are
 * checked, `null` when none is, which is refused so an empty list never means «every type» by
 * accident.
 */
function typesToSave(all, checked) {
  if (!checked.length) return null;
  return checked.length === all.length ? [] : all.filter((t) => checked.includes(t));
}

/** The summary lines (R8): {count, prep, many}; prep is '' while search by meaning is off. */
export function countLines({ S, N }, c) {
  let prep = '';
  if (c.secondsFast != null && c.visible > 0) {
    const t = roughTime(c.secondsFast, c.secondsSlow);
    prep = S.scopePrep(S.timeRange[t.unit](N.count(t.lo), N.count(t.hi)));
  }
  return { count: S.scopeCount(N.count(c.visible), N.count(c.total)), prep, many: c.many ? S.scopeMany : '' };
}

const emptyScope = () => ({ include: [], exclude: [], names: [], types: [] });

export function setupAiScope({ api, S, N, $, el, toast, onError }) {
  let saved = emptyScope();
  let groups = []; // [type, extensions] from the shell (VFS-56 R8)
  let rendered = 0; // drops a count line meant for an older render
  let shown = null; // the last view drawn
  const listeners = [];

  /* ------------------------------------------------------------------ the panel (R7, R8) */

  async function save(scope) {
    try {
      render(await api.aiScopeSave(scope));
      return true;
    } catch (err) {
      onError(err);
      return false;
    }
  }

  async function act(fn) {
    try {
      await save(await fn());
    } catch (err) {
      onError(err);
    }
  }

  function render(view) {
    saved = view.scope;
    shown = view;
    $('ai-scope-section').hidden = false;
    const lines = countLines({ S, N }, view.counts);
    const chosen = view.items.length > 0;
    $('ai-scope-none').textContent = view.file === ScopeFile.UNREADABLE ? S.scopeUnreadable : S.scopeNone;
    $('ai-scope-none').hidden = chosen;
    $('ai-scope-count').hidden = !chosen;
    rendered += 1;
    if (chosen && saved.types.length) countWithTypes(view.counts.visible, rendered, lines.count);
    else $('ai-scope-count').textContent = lines.count;
    $('ai-scope-prep').textContent = lines.prep;
    $('ai-scope-prep').hidden = !chosen || !lines.prep;
    $('ai-scope-many').textContent = lines.many;
    $('ai-scope-many').hidden = !lines.many;
    $('ai-scope-reset').hidden = !chosen;
    $('ai-scope-list').replaceChildren(...view.items.map(itemEl));
    for (const box of $('ai-scope-type-boxes').querySelectorAll('input')) {
      box.checked = !saved.types.length || saved.types.includes(box.value);
    }
    // VFS-56 R7: the IA section's one line about it.
    $('ai-scope-link').hidden = false;
    $('ai-scope-summary').textContent = chosen
      ? S.scopeSummary(S.scopeFolders(N.count(view.items.length)), N.count(view.counts.visible),
        N.count(view.counts.total), typesText(S, saved.types))
      : $('ai-scope-none').textContent;
    for (const cb of listeners) cb();
  }

  /** VFS-56 R8: with some types only, the count names them, out of the folders' documents. */
  async function countWithTypes(visible, n, fallback) {
    let text = fallback;
    try {
      const all = await api.aiScopePreview({ ...saved, types: [] });
      text = S.scopeCountTypes(typesText(S, saved.types), N.count(visible), N.count(all.visible));
    } catch {
      // the plain line
    }
    if (n === rendered) $('ai-scope-count').textContent = text;
  }

  function itemEl(item) {
    const li = el('li', 'scope-item');
    const head = el('div', 'scope-item-head');
    const title = el('div', 'scope-item-title');
    if (item.path) {
      title.append(el('span', 'scope-item-name', baseName(item.path)), el('span', 'scope-item-path', shortPath(S, item.path)));
    } else {
      title.append(el('span', 'scope-item-name', S.scopeNamed(item.label || item.name)),
        el('span', 'scope-item-path', S.scopeFolders(N.count(item.folders))));
    }
    const docs = el('span', 'scope-item-docs', S.scopeDocs(N.count(item.docs)));
    const remove = el('button', 'btn btn-quiet', S.scopeRemove);
    remove.type = 'button';
    remove.addEventListener('click', () => act(() => (item.path
      ? api.aiScopeToggle(saved, item.path) : api.aiScopeToggleName(saved, item.name))));
    head.append(title, docs, remove);
    li.append(head);
    for (const ex of item.exceptions) {
      const line = el('p', 'scope-except');
      const again = el('button', 'btn btn-quiet', S.scopeIncludeToo);
      again.type = 'button';
      again.addEventListener('click', () => act(() => api.aiScopeToggle(saved, ex)));
      line.append(`${S.scopeExcept} `, el('span', 'scope-except-name', baseName(ex)), ' ', again);
      li.append(line);
    }
    return li;
  }

  /** VFS-56 R8: a box per type group, its extensions under its name; a change saves at once. */
  function drawTypes() {
    const boxes = groups.map(([type, exts]) => {
      const label = el('label', 'chip scope-type');
      const box = el('input');
      box.type = 'checkbox';
      box.value = type;
      box.checked = !saved.types.length || saved.types.includes(type);
      box.addEventListener('change', () => {
        const all = groups.map(([t]) => t);
        const checked = all.filter((t) => $('ai-scope-type-boxes').querySelector(`input[value="${t}"]`).checked);
        const types = typesToSave(all, checked);
        $('ai-scope-types-msg').textContent = types ? '' : S.scopeTypesNeedOne;
        if (!types) {
          box.checked = true; // the last type stays
          return;
        }
        save({ ...saved, types });
      });
      const text = el('span', 'scope-type-text');
      text.append(el('span', null, S.scopeTypeNames[type] || type), el('span', 'scope-type-exts', exts.map((x) => `.${x}`).join(' ')));
      label.append(box, text);
      return label;
    });
    $('ai-scope-type-boxes').replaceChildren(...boxes);
    $('ai-scope-types').hidden = !boxes.length;
  }

  const resetDialog = $('confirm-scope-reset');
  $('ai-scope-reset').addEventListener('click', () => {
    resetDialog.returnValue = '';
    resetDialog.showModal();
  });
  resetDialog.addEventListener('close', () => {
    if (resetDialog.returnValue === 'ok') save({ ...emptyScope(), types: saved.types });
  });

  /* ------------------------------------------------------------------ the window (R7a) */

  const picker = $('ai-scope-picker');
  const query = $('scope-q');
  let draft = emptyScope();
  let level = null; // the explored folder's id; null: the roots
  let searchTimer = 0;
  let asked = 0; // drops answers to older requests
  const docsOf = new Map(); // path -> documents, for this window

  function actionButton(row) {
    const b = el('button', row.state === FolderState.OUT ? 'btn' : 'btn btn-quiet', S.scopeAct[row.state]);
    b.type = 'button';
    b.addEventListener('click', async () => {
      try {
        draft = await api.aiScopeToggle(draft, row.path);
      } catch (err) {
        onError(err);
        return;
      }
      changed();
    });
    return b;
  }

  function rowEl(row, enter) {
    const li = el('li', 'scope-row');
    li.dataset.state = row.state;
    const name = el(enter && row.hasChildren ? 'button' : 'span', 'scope-row-name', row.name);
    if (enter && row.hasChildren) {
      name.type = 'button';
      name.setAttribute('aria-label', S.scopeOpen(row.name));
      name.addEventListener('click', () => explore(row.id));
    }
    const text = el('div', 'scope-row-text');
    text.append(name, el('span', 'scope-row-path', shortPath(S, row.path)));
    const docs = el('span', 'scope-row-docs', docsOf.has(row.path) ? S.scopeDocs(N.count(docsOf.get(row.path))) : '');
    docs.dataset.path = row.path;
    li.append(text, el('span', 'scope-row-state', S.scopeState[row.state]), docs, actionButton(row));
    return li;
  }

  /** Fills the document counts of the rows just drawn (R9: the rows come from folders alone). */
  async function fillDocs(list) {
    const missing = [...list.querySelectorAll('.scope-row-docs[data-path]')]
      .map((d) => d.dataset.path).filter((p) => !docsOf.has(p));
    if (missing.length) {
      try {
        const counts = await api.aiScopeFolderDocs(missing);
        missing.forEach((p, i) => docsOf.set(p, counts[i]));
      } catch {
        return;
      }
    }
    for (const d of list.querySelectorAll('.scope-row-docs[data-path]')) {
      if (docsOf.has(d.dataset.path)) d.textContent = S.scopeDocs(N.count(docsOf.get(d.dataset.path)));
    }
  }

  function nameRuleEl(rule) {
    const li = el('li', 'scope-row scope-row-rule');
    li.dataset.state = rule.on ? FolderState.INCLUDED : FolderState.OUT;
    const text = el('div', 'scope-row-text');
    text.append(el('span', 'scope-row-name', S.scopeNamed(rule.label)),
      el('span', 'scope-row-path', S.scopeFolders(N.count(rule.folders))));
    const b = el('button', rule.on ? 'btn btn-quiet' : 'btn', rule.on ? S.scopeAct[FolderState.INCLUDED] : S.scopeAct[FolderState.OUT]);
    b.type = 'button';
    b.addEventListener('click', async () => {
      try {
        draft = await api.aiScopeToggleName(draft, rule.name);
      } catch (err) {
        onError(err);
        return;
      }
      changed();
    });
    li.append(text, el('span', 'scope-row-state', rule.on ? S.scopeState[FolderState.INCLUDED] : ''),
      el('span', 'scope-row-docs', S.scopeDocs(N.count(rule.docs))), b);
    return li;
  }

  async function search() {
    const q = query.value.trim();
    const n = ++asked;
    const list = $('scope-results');
    if (!q) {
      list.replaceChildren();
      $('scope-none').hidden = true;
      return;
    }
    let found;
    try {
      found = await api.aiScopeFolders(q, draft);
    } catch (err) {
      onError(err);
      return;
    }
    if (n !== asked) return;
    const rows = found.rows.map((r) => rowEl(r, false));
    if (found.nameRule) rows.unshift(nameRuleEl(found.nameRule));
    list.replaceChildren(...rows);
    $('scope-none').hidden = rows.length > 0;
    fillDocs(list);
  }

  async function explore(dirId) {
    level = dirId;
    const n = ++asked;
    let found;
    try {
      found = await api.aiScopeChildren(dirId, draft);
    } catch (err) {
      onError(err);
      return;
    }
    if (n !== asked) return;
    const nav = $('scope-crumbs');
    const top = el('button', 'scope-crumb', S.scopeTop);
    top.type = 'button';
    top.addEventListener('click', () => explore(null));
    const crumbs = [top];
    for (const c of crumbsShown(found.crumbs)) {
      crumbs.push(el('span', 'scope-crumb-sep', '›'));
      if (!c) {
        crumbs.push(el('span', 'scope-crumb', S.scopeMore));
        continue;
      }
      const b = el('button', 'scope-crumb', c.name);
      b.type = 'button';
      if (c.id === dirId) b.setAttribute('aria-current', 'location');
      b.addEventListener('click', () => explore(c.id));
      crumbs.push(b);
    }
    nav.replaceChildren(...crumbs);
    const list = $('scope-level');
    list.replaceChildren(...found.rows.map((r) => rowEl(r, true)));
    fillDocs(list);
  }

  /** After the draft changed: the rows' states and the counter. */
  async function changed() {
    if ($('scope-pane-search').hidden) explore(level);
    else search();
    try {
      const c = await api.aiScopePreview(draft);
      $('scope-draft').textContent = S.scopeDraft(N.count(c.visible));
    } catch (err) {
      onError(err);
    }
  }

  function showPane(search) {
    $('scope-tab-search').setAttribute('aria-selected', String(search));
    $('scope-tab-explore').setAttribute('aria-selected', String(!search));
    $('scope-pane-search').hidden = !search;
    $('scope-pane-explore').hidden = search;
    if (search) {
      query.focus();
    } else {
      explore(level);
    }
  }
  $('scope-tab-search').addEventListener('click', () => showPane(true));
  $('scope-tab-explore').addEventListener('click', () => showPane(false));

  query.addEventListener('input', () => {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(search, SEARCH_DELAY_MS);
  });

  /** «Pruebe:» the folders inside the first indexed folder. */
  async function fillTry() {
    const line = $('scope-try');
    try {
      const roots = await api.aiScopeChildren(null, draft);
      const first = roots.rows[0];
      const inside = first ? (await api.aiScopeChildren(first.id, draft)).rows : [];
      const names = [...new Set(inside.map((r) => r.name))].slice(0, TRY_NAMES);
      line.replaceChildren(...(names.length ? [S.scopeTry] : []), ...names.map((name) => {
        const b = el('button', 'chip scope-try-chip', name);
        b.type = 'button';
        b.addEventListener('click', () => {
          query.value = name;
          search();
        });
        return b;
      }));
    } catch {
      line.replaceChildren();
    }
  }

  /** Opens the window over whatever shows; `onChange` tells when a choice was saved. */
  function choose() {
    draft = structuredClone(saved);
    level = null;
    docsOf.clear();
    query.value = '';
    $('scope-results').replaceChildren();
    $('scope-none').hidden = true;
    picker.showModal();
    showPane(true);
    fillTry();
    changed();
  }
  $('ai-scope-add').addEventListener('click', choose);
  $('scope-cancel').addEventListener('click', () => picker.close());
  $('scope-save').addEventListener('click', async () => {
    if (await save(draft)) {
      picker.close();
      toast(S.scopeSaved);
    }
  });

  /** Reads the scope again (when Ajustes opens); without the AI commands the section stays hidden. */
  async function refresh() {
    try {
      if (!groups.length) {
        groups = await api.contentTypeGroups();
        drawTypes();
      }
      render(await api.aiScopeGet());
    } catch {
      // A build without AI has no scope commands (VFS-28).
    }
  }
  return {
    refresh,
    choose,
    onChange(cb) { listeners.push(cb); },
    /** VFS-63 R1: the chosen folders, named as the list names them. */
    folders: () => (shown?.items ?? []).map((i) => (i.path ? shortPath(S, i.path) : S.scopeNamed(i.label || i.name))),
    unreadable: () => shown?.file === ScopeFile.UNREADABLE,
  };
}
