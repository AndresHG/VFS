// The Chat tab (VFS-49): the chats on the left, a threaded conversation that always answers
// from the user's documents, the composer with the sources and model selectors, and the setup
// page while AI cannot answer. Answers are drawn with numbered markers and a small Markdown
// subset (VFS-28 R7a, R8, VFS-59): nothing here builds HTML from answer, passage or title text;
// every string goes through textContent or a text node.

import { SettingsTab } from './choices.js';
import { relatedBox, relatedToggle } from './related.js';
import { AiErrorCode, KeyState, Provider } from './contract.js';
import { aiErrorText, formatUsd, providerName } from './ai.js';
import { answerSource, parseMarkdown, plainText, renderMarkdown } from './markdown.js';

/** What the chat needs before it can answer, each done or with the tab of Ajustes that does it
 *  (VFS-28 R5, VFS-49 R12, VFS-64 R2): [{done, tab}], the AI and its key, search inside
 *  documents, and the folders the AI may read. */
export function chatNeeds(status) {
  return [
    { done: Boolean(status?.settings.enabled && status.key.state === KeyState.SAVED), tab: SettingsTab.AI },
    { done: Boolean(status?.store), tab: SettingsTab.DOCUMENTS },
    { done: Boolean(status?.foldersChosen), tab: SettingsTab.SCOPE },
  ];
}

export function chatReady(status) {
  return chatNeeds(status).every((n) => n.done);
}

/** VFS-47: the answer tier the model selector picks. UI-only (the shell stores it as
 *  `AiSettings.cheap`), so it lives here, not in contract.js, which mirrors Rust enums. */
export const ModelTier = Object.freeze({ CHEAP: 'cheap', MID: 'mid' });

/** Each provider's answer models by tier, as the providers name them (VFS-47 D2). */
export const MODEL_NAMES = Object.freeze({
  [Provider.ANTHROPIC]: Object.freeze(['Haiku', 'Sonnet']),
  [Provider.OPENAI]: Object.freeze(['Luna', 'Sol']),
});

/** The answer models the selector offers (VFS-47 R1, D2), cheap first, each with its tier.
 *  Names are the providers' own; the hints come from the catalog. */
export function modelChoices(S, provider) {
  const [cheap, mid] = MODEL_NAMES[provider === Provider.OPENAI ? Provider.OPENAI : Provider.ANTHROPIC];
  return [
    { tier: ModelTier.CHEAP, label: S.aiModelCheap(cheap) },
    { tier: ModelTier.MID, label: S.aiModelMid(mid) },
  ];
}

/** `Scope.kind` of the shell's `vfs_ai::ask::Scope` (VFS-49 R6), a tagged object:
 *  `{kind: 'all'}`, `{kind: 'folder', path}` or `{kind: 'document', fileId, name}`. */
export const ScopeKind = Object.freeze({ ALL: 'all', FOLDER: 'folder', DOCUMENT: 'document' });

/** «claude-haiku-5-5» → «Haiku»: an answer's model as the selector names it; any other id as
 *  it came (VFS-49 R8). */
export function modelName(id) {
  const known = Object.values(MODEL_NAMES).flat();
  return known.find((n) => String(id).toLowerCase().includes(n.toLowerCase())) || id;
}

/** What the sources selector says for `scope` (VFS-49 R6). */
export function scopeLabel(S, scope) {
  switch (scope?.kind) {
    case ScopeKind.FOLDER: return S.chatScopeFolder(lastSegment(scope.path));
    case ScopeKind.DOCUMENT: return S.chatScopeOnly(scope.name);
    default: return S.chatScopeAll;
  }
}

function lastSegment(path) {
  const parts = String(path).split(/[\\/]+/).filter(Boolean);
  return parts[parts.length - 1] || path;
}

/** The selector's choices (VFS-49 R6): every document, each of the user's folders, and the
 *  chat's own document when it is limited to one. */
export function scopeChoices(S, folders, current) {
  const choices = [{ kind: ScopeKind.ALL }, ...folders.map((path) => ({ kind: ScopeKind.FOLDER, path }))];
  if (current?.kind === ScopeKind.DOCUMENT) choices.push(current);
  if (current?.kind === ScopeKind.FOLDER && !folders.includes(current.path)) choices.push(current);
  return choices.map((scope) => ({ scope, label: scopeLabel(S, scope) }));
}

export function sameScope(a, b) {
  if ((a?.kind ?? ScopeKind.ALL) !== (b?.kind ?? ScopeKind.ALL)) return false;
  if (a?.kind === ScopeKind.FOLDER) return a.path === b.path;
  if (a?.kind === ScopeKind.DOCUMENT) return a.fileId === b.fileId;
  return true;
}

/** Text compared after case and accent folding, for the chat list filter (VFS-49 R2). */
function fold(text) {
  return String(text).normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
}

/** The chats whose title contains `text`, folded; all of them for a blank filter. */
export function filterChats(chats, text) {
  const needle = fold(text.trim());
  return needle ? chats.filter((c) => fold(c.title).includes(needle)) : chats;
}

/** `ChatGroup`: the list's headings (VFS-49 R2). */
export const ChatGroup = Object.freeze({ TODAY: 'today', WEEK: 'week', OLDER: 'older' });

/** The chats under «Hoy», «Últimos 7 días» and «Anteriores», by their last activity in local
 *  time, in the order given (newest first); empty groups are left out. */
export function groupChats(chats, now = new Date()) {
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const weekAgo = startOfToday - 6 * 24 * 3600 * 1000;
  const groups = new Map([[ChatGroup.TODAY, []], [ChatGroup.WEEK, []], [ChatGroup.OLDER, []]]);
  for (const c of chats) {
    const t = Date.parse(c.updatedAt);
    const g = t >= startOfToday ? ChatGroup.TODAY : t >= weekAgo ? ChatGroup.WEEK : ChatGroup.OLDER;
    groups.get(g).push(c);
  }
  return [...groups].filter(([, list]) => list.length).map(([group, list]) => ({ group, chats: list }));
}

/** A passage's title as the model saw it (VFS-28 D11): the file name and its page or pages. */
export function sourceTitle(S, source) {
  const p = source.pages;
  if (!p.length) return source.name;
  if (p.length === 1) return S.aiPassageTitle(source.name, p[0]);
  return S.aiPagesTitle(source.name, p[0], p[p.length - 1]);
}

/** An answer as runs: `{text}`, and after each block its markers, each passage once (R8). */
export function answerRuns(blocks) {
  const runs = [];
  for (const b of blocks) {
    if (b.text) runs.push({ text: b.text });
    const seen = new Set();
    for (const c of b.citations) {
      if (seen.has(c.marker)) continue;
      seen.add(c.marker);
      runs.push({ marker: c.marker, passage: c.passage });
    }
  }
  return runs;
}

/** The cited sources of an answer, once each, by marker: the chips under it (VFS-49 R8). */
export function citedSources(turn) {
  const cited = new Map();
  for (const c of turn.blocks.flatMap((b) => b.citations)) {
    if (!cited.has(c.marker) && turn.sources[c.passage]) cited.set(c.marker, turn.sources[c.passage]);
  }
  return [...cited].sort(([a], [b]) => a - b).map(([marker, source]) => ({ marker, source }));
}

/** Whether a turn shows answer text: found, or partial (VFS-57 R2). */
export function showsAnswer(turn) {
  return !turn.notFound || Boolean(turn.partial);
}

/** «Copiar» (VFS-28 R9): the answer with its markers, then its numbered sources. */
export function copyText(S, turn) {
  if (!showsAnswer(turn)) return S.aiNotFound;
  const text = answerRuns(turn.blocks).map((r) => (r.text ?? ` [${r.marker}]`)).join('');
  const lines = citedSources(turn).map(({ marker, source }) => `[${marker}] ${sourceTitle(S, source)}`);
  return lines.length ? `${text.trim()}\n\n${S.aiSources}\n${lines.join('\n')}` : text.trim();
}

/** One bibliography line (VFS-28 R12): `Autor (Año). Título. Ruta`, with «s. a.», the file
 *  name and «(fecha del archivo)» standing in for what the metadata lacks. */
export function bibLine(S, e) {
  const author = e.authors.length ? e.authors.join('; ') : S.aiAnon;
  const year = e.yearFromFile ? `${e.year}, ${S.aiFileDate}` : String(e.year);
  return `${author} (${year}). ${e.title || e.fileName}. ${e.path}`;
}

/**
 * Wires the Chat tab. `aiStatus()` gives the latest AiStatus, `updateAi(status)` hands a newer
 * one to Ajustes and `refreshAi()` reads it again; `folders()` the user's folder paths;
 * `showChat()` brings the Chat tab forward; `openAiSettings(tab)` opens Ajustes at the AI section,
 * or at the tab named.
 * Returns `setStatus(status)` for Ajustes to call, `newChat(scope)`, `askNew(text)` and
 * `askAboutDocument(fileId, name)`.
 */
export function setupChat({
  api, S, lang, $, el, aiStatus, updateAi, refreshAi, setCheap, revealFile, toast, folders,
  showChat, openAiSettings, relatedOn = () => false,
}) {
  const input = $('chat-input');
  const form = $('chat-form');
  const turnsEl = $('chat-turns');
  const model = $('ai-model');
  const scopeSel = $('chat-scope');
  const send = $('chat-send');
  const cancel = $('chat-cancel');
  let askId = 0;
  let running = 0; // the ask id in flight, 0 when idle
  let stream = null; // the element the streamed text goes into
  let streamed = ''; // the text streamed so far
  let frame = 0; // the pending redraw of the stream
  let chats = [];
  let current = { id: null, scope: { kind: ScopeKind.ALL }, turns: [] };
  let choices = [];

  // VFS-59 R5: the streamed text is drawn formatted, at most once per frame.
  api.onAnswerText(({ askId: id, text }) => {
    if (id !== running || !stream) return;
    streamed += text;
    frame ||= requestAnimationFrame(() => {
      frame = 0;
      stream?.replaceChildren(...renderMarkdown(parseMarkdown(plainText(streamed)), el));
    });
  }).catch(() => {});

  /* ------------------------------------------------------------ status and setup page */

  function setStatus(status) {
    const ready = chatReady(status);
    $('chat-setup').hidden = ready;
    $('chat-body').hidden = !ready;
    if (!status) return;
    // VFS-64 R2: each step says it is done, or opens the tab that does it; the first one left
    // is the main button.
    const needs = chatNeeds(status);
    const next = needs.findIndex((n) => !n.done);
    $('chat-setup-steps').replaceChildren(...needs.map((need, i) => {
      const [text, action] = S.chatSetupSteps[need.tab];
      const li = el('li', 'chat-setup-step');
      li.append(el('span', null, text));
      if (need.done) {
        li.append(el('span', 'chat-setup-done', S.chatSetupDone));
      } else {
        const open = el('button', i === next ? 'btn btn-primary' : 'btn', action);
        open.type = 'button';
        open.addEventListener('click', () => openAiSettings(need.tab));
        li.append(open);
      }
      return li;
    }));
    // VFS-47 R1, R2, R5: the active provider's models, the saved tier selected.
    model.replaceChildren(...modelChoices(S, status.settings.provider).map((c) => {
      const o = el('option', null, c.label);
      o.value = c.tier;
      return o;
    }));
    model.value = status.settings.cheap ? ModelTier.CHEAP : ModelTier.MID;
  }

  model.addEventListener('change', () => setCheap(model.value === ModelTier.CHEAP));

  /* ------------------------------------------------------------ the chat list */

  async function loadChats() {
    try {
      chats = await api.aiChats();
    } catch {
      chats = [];
    }
    drawList();
  }

  function drawList() {
    const list = $('chat-list');
    const shown = filterChats(chats, $('chat-filter').value);
    const heading = { [ChatGroup.TODAY]: S.chatToday, [ChatGroup.WEEK]: S.chatWeek, [ChatGroup.OLDER]: S.chatOlder };
    const parts = [];
    for (const { group, chats: items } of groupChats(shown)) {
      parts.push(el('h3', 'chat-group', heading[group]));
      const ul = el('ul', 'chat-items');
      ul.setAttribute('role', 'list');
      for (const c of items) ul.append(chatItem(c));
      parts.push(ul);
    }
    if (!parts.length) parts.push(el('p', 'chat-none', chats.length ? S.chatNoMatch : S.chatNone));
    list.replaceChildren(...parts);
  }

  function chatItem(c) {
    const li = el('li', 'chat-item');
    if (c.id === current.id) li.classList.add('is-current');
    const open = el('button', 'chat-open');
    open.type = 'button';
    // VFS-60 R3: a title that does not fit slides on hover, for longer the longer it is; with
    // reduced motion the tooltip holds it.
    const name = el('span', 'chat-name');
    name.append(el('span', null, c.title));
    name.style.setProperty('--chars', c.title.length);
    open.append(name);
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) open.title = c.title;
    if (c.id === current.id) open.setAttribute('aria-current', 'true');
    open.addEventListener('click', () => openChat(c.id));
    const rename = el('button', 'icon-btn chat-act');
    rename.type = 'button';
    rename.setAttribute('aria-label', S.chatRenameLabel(c.title));
    rename.title = S.chatRename;
    rename.append(iconUse('i-edit'));
    rename.addEventListener('click', () => startRename(li, c));
    const del = el('button', 'icon-btn chat-act');
    del.type = 'button';
    del.setAttribute('aria-label', S.chatDeleteLabel(c.title));
    del.title = S.chatDelete;
    del.append(iconUse('i-trash'));
    del.addEventListener('click', () => deleteChat(c));
    const acts = el('div', 'chat-acts');
    acts.append(rename, del);
    li.append(open, acts);
    return li;
  }

  function iconUse(id) {
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('aria-hidden', 'true');
    const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
    use.setAttribute('href', `#${id}`);
    svg.append(use);
    return svg;
  }

  /** «Renombrar» in place (VFS-49 R2): Intro saves, Escape keeps the old title. */
  function startRename(li, c) {
    const field = el('input', 'chat-rename');
    field.value = c.title;
    field.maxLength = 120;
    field.setAttribute('aria-label', S.chatRename);
    li.replaceChildren(field);
    field.focus();
    field.select();
    let done = false;
    const finish = async (save) => {
      if (done) return;
      done = true;
      if (save && field.value.trim() && field.value.trim() !== c.title) {
        try { await api.aiChatRename(c.id, field.value); } catch (err) { toast(aiErrorText(S, err)); }
      }
      await loadChats();
    };
    field.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') { e.preventDefault(); finish(true); }
      if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); finish(false); }
    });
    field.addEventListener('blur', () => finish(true));
  }

  // Each showModal ends in exactly one `close` event, dispatched a task after the dialog
  // closes. A prompt reopened before that (a second click at once) must not take the old
  // event as its answer: asks queue per dialog, each event settles the oldest, and an ask
  // whose dialog was reopened keeps the answer it had at that moment.
  const asks = new Map();
  function confirm(dialogId, text) {
    const d = $(dialogId);
    let queue = asks.get(dialogId);
    if (!queue) {
      queue = [];
      asks.set(dialogId, queue);
      d.addEventListener('close', () => {
        const ask = queue.shift();
        if (ask) ask.resolve(ask.answer ?? d.returnValue === 'ok');
      });
    }
    const last = queue[queue.length - 1];
    if (last && last.answer === undefined) last.answer = d.returnValue === 'ok';
    if (text !== undefined) $(`${dialogId}-desc`).textContent = text;
    d.returnValue = '';
    d.showModal();
    return new Promise((resolve) => queue.push({ resolve, answer: undefined }));
  }

  async function deleteChat(c) {
    if (!(await confirm('confirm-chat-delete', S.chatDeleteBody(c.title)))) return;
    try { await api.aiChatDelete(c.id); } catch (err) { toast(aiErrorText(S, err)); return; }
    if (current.id === c.id) newChat();
    await loadChats();
  }

  $('chat-filter').addEventListener('input', drawList);
  // A message still streaming is stopped first: a new chat never runs an old one's answer.
  $('chat-new').addEventListener('click', () => {
    if (running) api.aiCancel(running).catch(() => {});
    newChat();
    input.focus();
  });
  $('chat-side-toggle').addEventListener('click', () => {
    const open = $('chat').classList.toggle('side-open');
    $('chat-side-toggle').setAttribute('aria-expanded', String(open));
  });

  /** «Borrar todos los chats» in Ajustes (VFS-49 R10). */
  $('ai-chats-clear').addEventListener('click', async () => {
    if (!(await confirm('confirm-chats-clear'))) return;
    try { await api.aiChatsClear(); } catch (err) { toast(aiErrorText(S, err)); return; }
    newChat();
    await loadChats();
    toast(S.chatClearedAll);
  });

  /* ------------------------------------------------------------ one chat */

  function drawScope() {
    choices = scopeChoices(S, folders(), current.scope);
    scopeSel.replaceChildren(...choices.map((c, i) => {
      const o = el('option', null, c.label);
      o.value = String(i);
      return o;
    }));
    scopeSel.value = String(Math.max(0, choices.findIndex((c) => sameScope(c.scope, current.scope))));
  }
  scopeSel.addEventListener('change', () => {
    current.scope = choices[Number(scopeSel.value)]?.scope ?? { kind: ScopeKind.ALL };
    if (!current.turns.length) drawEmpty();
  });

  function drawEmpty() {
    const doc = current.scope.kind === ScopeKind.DOCUMENT;
    $('chat-empty').hidden = current.turns.length > 0;
    $('chat-empty-title').textContent = doc ? S.chatDocTitle(current.scope.name) : S.chatEmptyTitle;
    $('chat-empty-body').textContent = S.chatEmptyBody;
    const examples = doc ? S.chatDocExamples : S.chatExamples;
    $('chat-examples').replaceChildren(...examples.map((text) => {
      const b = el('button', 'chat-example', text);
      b.type = 'button';
      b.addEventListener('click', () => { input.value = text; input.focus(); });
      return b;
    }));
  }

  function newChat(scope = { kind: ScopeKind.ALL }) {
    current = { id: null, scope, turns: [] };
    turnsEl.replaceChildren();
    input.value = '';
    $('chat-meta').textContent = '';
    drawScope();
    drawEmpty();
    drawList();
  }

  async function openChat(id) {
    if (running) return;
    try {
      const chat = await api.aiChat(id);
      current = { id: chat.id, scope: chat.scope, turns: chat.turns };
    } catch (err) {
      toast(aiErrorText(S, err, aiStatus()?.settings.provider));
      await loadChats();
      return;
    }
    turnsEl.replaceChildren(...current.turns.map((t, ord) => {
      const item = questionItem(t.question);
      drawAnswer(item.body, t, ord);
      return item.li;
    }));
    $('chat').classList.remove('side-open');
    $('chat-side-toggle').setAttribute('aria-expanded', 'false');
    drawScope();
    drawEmpty();
    drawList();
    turnsEl.lastElementChild?.scrollIntoView({ block: 'start' });
  }

  function questionItem(question) {
    const li = el('li', 'chat-turn');
    const body = el('div', 'chat-answer');
    li.append(el('p', 'chat-question', question), body);
    return { li, body };
  }

  function sourcePanel(source) {
    const box = el('div', 'ai-source');
    const reveal = el('button', 'btn btn-quiet', S.aiReveal);
    reveal.type = 'button';
    reveal.addEventListener('click', () => revealFile(source.fileId, false));
    box.append(el('p', 'ai-source-title', sourceTitle(S, source)), el('p', 'ai-source-text', source.text), reveal);
    // VFS-53 R4: «Ver relacionados» on a cited document while search by meaning serves.
    if (relatedOn()) {
      box.append(relatedToggle({
        label: S.relatedOpen,
        el,
        open: () => box.appendChild(relatedBox({ api, S, el, revealFile, fileId: source.fileId, dir: source.dir })),
      }));
    }
    return box;
  }

  /** The closest documents, folded under their count (VFS-57): closed under a partial
   *  answer, where they are a side note; open when nothing was found, where they are all
   *  there is. Each shows its name and a «Mostrar en carpeta» icon. */
  function closestDocuments(turn) {
    const box = el('details', 'ai-closest');
    box.open = !turn.partial;
    const docs = turn.documents.slice(0, 5);
    const summary = el('summary', null);
    summary.append(iconUse('i-chevron'), el('span', null, S.aiClosest), ' ', el('span', 'ai-closest-count', String(docs.length)));
    const list = el('ul', 'ai-closest-list');
    for (const d of docs) {
      const li = el('li');
      const reveal = el('button', 'icon-btn');
      reveal.type = 'button';
      reveal.title = S.aiReveal;
      reveal.setAttribute('aria-label', `${S.aiReveal}: ${d.name}`);
      reveal.append(iconUse('i-reveal'));
      reveal.addEventListener('click', () => revealFile(d.fileId, false));
      li.append(iconUse('i-document'), el('span', 'ai-closest-name', d.name), reveal);
      li.title = d.name;
      list.append(li);
    }
    box.append(summary, list);
    return box;
  }

  /** Draws an answered turn (VFS-49 R8, VFS-58): paragraphs with marker buttons, then one
   *  row with «Copiar», the folded «N fuentes», «Bibliografía» and the model and cost. */
  function drawAnswer(target, turn, ord) {
    const detail = el('div', 'ai-source-slot');
    let shown = null;
    const toggle = (source) => {
      shown = shown === source ? null : source;
      detail.replaceChildren(...(shown ? [sourcePanel(shown)] : []));
    };
    const parts = [];
    // A second press on the marker or source row of the open source closes it.
    const cited = showsAnswer(turn) ? citedSources(turn) : [];
    if (showsAnswer(turn)) {
      // VFS-58 R1, VFS-59: the answer in paragraphs, lists and headings; markers stay where
      // they fall.
      const box = el('div', 'ai-answer-text');
      const { src, markers } = answerSource(answerRuns(turn.blocks));
      const marker = (i) => {
        const r = markers[i];
        const source = turn.sources[r.passage];
        const m = el('button', 'ai-marker', String(r.marker));
        m.type = 'button';
        m.title = `${sourceTitle(S, source)}\n${source.text}`;
        m.setAttribute('aria-label', S.aiMarkerLabel(r.marker, sourceTitle(S, source)));
        m.addEventListener('click', () => toggle(source));
        return m;
      };
      box.append(...renderMarkdown(parseMarkdown(src), el, marker));
      parts.push(box);
    }
    if (turn.notFound) {
      if (turn.partial) {
        // VFS-58 R3: a partial answer stays; the partial note and the closest documents
        // share one quiet box under it.
        const note = el('div', 'ai-callout');
        const head = el('p', 'ai-not-found ai-note');
        head.append(iconUse('i-info'), el('span', null, S.aiPartial));
        note.append(head);
        if (turn.documents.length) note.append(closestDocuments(turn));
        parts.push(note);
      } else {
        parts.push(el('p', 'ai-not-found', S.aiNotFound));
        if (turn.documents.length) parts.push(closestDocuments(turn));
      }
    }
    const meta = el('div', 'chat-turn-meta');
    const tools = el('div', 'chat-turn-tools');
    if (showsAnswer(turn)) {
      const copy = el('button', 'chat-tool');
      copy.type = 'button';
      copy.append(iconUse('i-copy'), el('span', null, S.chatCopy));
      copy.addEventListener('click', async () => {
        try {
          await navigator.clipboard.writeText(copyText(S, turn));
          toast(S.aiCopied);
        } catch { /* clipboard refused */ }
      });
      tools.append(copy);
    }
    // VFS-58 R2: the cited sources fold behind «N fuentes», as the owner chose; the markers in the
    // text still open each one.
    let list = null;
    if (cited.length) {
      const btn = el('button', 'chat-tool');
      btn.type = 'button';
      btn.setAttribute('aria-expanded', 'false');
      btn.append(iconUse('i-document'), el('span', null, S.aiSourcesN(cited.length)), iconUse('i-chevron'));
      list = el('ul', 'chat-sources');
      list.hidden = true;
      for (const { marker, source } of cited) {
        const li = el('li');
        const row = el('button', 'chat-source');
        row.type = 'button';
        row.append(el('b', null, String(marker)), el('span', null, sourceTitle(S, source)));
        row.addEventListener('click', () => toggle(source));
        li.append(row);
        list.append(li);
      }
      btn.addEventListener('click', () => {
        list.hidden = !list.hidden;
        btn.setAttribute('aria-expanded', String(!list.hidden));
      });
      tools.append(btn);
    }
    const bib = el('button', 'chat-tool', S.aiBibOpen);
    bib.type = 'button';
    bib.addEventListener('click', () => openBib(ord));
    tools.append(bib);
    meta.append(tools, el('span', 'chat-turn-cost', S.chatTurnCost(modelName(turn.model), formatUsd(turn.costNano, lang))));
    parts.push(meta);
    if (list) parts.push(list);
    parts.push(detail);
    target.replaceChildren(...parts);
  }


  /* ------------------------------------------------------------ asking */

  function busy(id) {
    running = id;
    cancel.hidden = !id;
    send.hidden = Boolean(id);
    model.disabled = Boolean(id); // VFS-47 R4
    scopeSel.disabled = Boolean(id);
  }

  /** Asks the user once, the first time ever (VFS-28 R6, VFS-49 R9). */
  function noticeAccepted() {
    if (aiStatus()?.settings.noticeSeen) return Promise.resolve(true);
    const d = $('ai-notice');
    $('ai-notice-body').textContent = S.aiNoticeBody(providerName(S, aiStatus()?.settings.provider));
    d.returnValue = '';
    d.showModal();
    return new Promise((resolve) => {
      d.addEventListener('close', async () => {
        if (d.returnValue !== 'ok') { resolve(false); return; }
        try { updateAi(await api.aiNoticeSeen()); } catch { /* asked again next time */ }
        resolve(true);
      }, { once: true });
    });
  }

  /** The cap prompt (VFS-28 R10): resolves true when the user asks anyway. */
  function capConfirmed() {
    const s = aiStatus();
    const d = $('confirm-ai-cap');
    $('confirm-ai-cap-desc').textContent = S.aiCapAsk(formatUsd(s?.monthNano ?? 0, lang), formatUsd(s?.capNano ?? 0, lang));
    d.returnValue = '';
    d.showModal();
    return new Promise((resolve) => {
      d.addEventListener('close', () => resolve(d.returnValue === 'ask'), { once: true });
    });
  }

  async function ask(question) {
    if (!question || running || !chatReady(aiStatus()) || !(await noticeAccepted())) return;
    input.value = '';
    $('chat-empty').hidden = true;
    const item = questionItem(question);
    stream = el('div', 'ai-stream');
    streamed = '';
    item.body.replaceChildren(el('p', 'ai-status', S.aiAsking), stream);
    turnsEl.append(item.li);
    item.li.scrollIntoView({ block: 'start' });
    const id = ++askId;
    busy(id);
    const chatId = current.id;
    const scope = current.scope;
    try {
      let confirmed = false;
      for (;;) {
        try {
          const sent = await api.aiChatSend(id, chatId, scope, question, confirmed, lang);
          if (current.id !== chatId || !item.li.isConnected) return; // the user moved on
          current.id = sent.chatId;
          current.turns.push(sent.turn);
          drawAnswer(item.body, sent.turn, current.turns.length - 1);
          $('chat-meta').textContent = S.chatMonth(formatUsd(sent.monthNano, lang), formatUsd(sent.capNano, lang));
          refreshAi(); // the month's spend, for the next cap prompt
          await loadChats();
          return;
        } catch (err) {
          if (err?.code === AiErrorCode.CAP_REACHED && !confirmed && await capConfirmed()) {
            confirmed = true;
            stream.textContent = '';
            streamed = '';
            continue;
          }
          throw err;
        }
      }
    } catch (err) {
      item.body.replaceChildren(el('p', 'ai-error', aiErrorText(S, err, aiStatus()?.settings.provider)));
      if (item.li.isConnected) input.value ||= question; // VFS-64 R3: not typed twice, nor put in another chat
      if (err?.code === AiErrorCode.SCOPE_EMPTY) { // VFS-55 R1: straight to choosing the folders
        const choose = el('button', 'btn', S.chatScopeOpen);
        choose.type = 'button';
        choose.addEventListener('click', () => openAiSettings(SettingsTab.SCOPE)); // VFS-56 R7
        item.body.append(choose);
      }
      if (err?.code === AiErrorCode.NO_CHAT) { await loadChats(); }
    } finally {
      busy(0);
      stream = null;
    }
  }

  form.addEventListener('submit', (e) => {
    e.preventDefault();
    ask(input.value.trim());
  });
  // VFS-49 R5: Intro sends, Mayús+Intro starts a new line.
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      form.requestSubmit();
    }
  });
  cancel.addEventListener('click', () => { if (running) api.aiCancel(running).catch(() => {}); });

  /* ------------------------------------------------------------ «Bibliografía» (VFS-28 R12) */

  const bibDialog = $('ai-bib');
  let bibOrd = 0;
  let entries = [];
  async function drawBib() {
    try {
      entries = await api.aiChatBibliography(current.id, bibOrd, $('ai-bib-all').checked);
    } catch (err) {
      entries = [];
      toast(aiErrorText(S, err, aiStatus()?.settings.provider));
    }
    $('ai-bib-empty').hidden = entries.length > 0;
    $('ai-bib-list').replaceChildren(...entries.map((e) => el('li', 'ai-bib-entry', bibLine(S, e))));
  }
  async function openBib(ord) {
    if (current.id == null) return;
    bibOrd = ord;
    $('ai-bib-all').checked = false;
    await drawBib();
    bibDialog.showModal();
  }
  $('ai-bib-all').addEventListener('change', drawBib);
  $('ai-bib-copy').addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(entries.map((e) => bibLine(S, e)).join('\n'));
      toast(S.aiBibCopied);
    } catch { /* clipboard refused */ }
  });
  $('ai-bib-export').addEventListener('click', async () => {
    try {
      const path = await api.aiChatExportRis(current.id, bibOrd, $('ai-bib-all').checked);
      if (path) toast(S.aiBibSaved(path));
    } catch (err) {
      toast(aiErrorText(S, err, aiStatus()?.settings.provider));
    }
  });

  /* ------------------------------------------------------------ from the search (R13) */

  /** A new chat limited to one document, in the Chat tab (VFS-49 R13, D4). */
  function askAboutDocument(fileId, name) {
    if (running) return;
    showChat();
    newChat({ kind: ScopeKind.DOCUMENT, fileId, name });
    input.focus();
  }

  /** A new chat over every document whose first message is `text` (VFS-49 R13). */
  function askNew(text) {
    if (running) return;
    showChat();
    newChat();
    ask(text);
  }

  newChat();
  loadChats();
  return { setStatus, newChat, askAboutDocument, askNew, refreshScopes: drawScope, focus: () => input.focus() };
}
