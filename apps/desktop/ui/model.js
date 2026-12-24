// «Modelo de la búsqueda por significado», at the end of Ajustes › Avanzado (VFS-69 R1–R6): the
// light model or the more precise one, which needs a graphics card. Changing asks first, with
// what it takes beside what this computer has.

import { meaningOn, meaningStatusLine, roughTime } from './content.js';
import { Graphics, MeaningModel, MeaningPhase } from './contract.js';

/**
 * The question before changing to `model` (R3, R6): {title, lead, facts: [[label, text, lines]],
 * short, note, yes, no}; `short` names what this computer lacks. `o` is `meaning_offer`'s answer.
 */
export function modelQuestion({ S, N }, o, model) {
  const precise = model === MeaningModel.PRECISE;
  const title = precise ? S.modelAskPrecise : S.modelAskLight;
  const no = precise ? S.modelKeepLight : S.modelKeepPrecise;
  if (o.ready) return { title, lead: S.modelAskReady, facts: [], short: [], note: '', yes: precise ? S.modelBackToPrecise : S.modelBackToLight, no };
  let time = S.modelTimeUnknown;
  if (o.chunks) {
    const t = roughTime(o.secondsFast, o.secondsSlow);
    time = S.meaningOfferTimeText(S.timeRange[t.unit](N.count(t.lo), N.count(t.hi)));
  }
  const free = (bytes) => (bytes == null ? [] : [S.modelFree(N.size(bytes))]);
  const disk = o.downloadBytes + o.diskBytes;
  const lacks = (has, needs) => has != null && has < needs;
  return {
    title,
    lead: precise ? S.modelAskPreciseLead : S.modelAskLightLead,
    facts: [
      [S.meaningOfferDownload, o.downloadBytes ? S.meaningOfferDownloadText(N.size(o.downloadBytes)) : S.meaningOfferDownloadDone, []],
      [S.meaningOfferTime, time, precise && o.chunks ? [S.modelTimeMeasured] : []],
      [S.meaningOfferMemory, S.modelMemory(N.size(o.ramBytes), N.size(o.searchRamBytes)), free(o.freeRamBytes)],
      [S.modelDisk, (o.downloadBytes ? S.modelDiskDownload : S.modelDiskText)(N.size(disk)), free(o.freeDiskBytes)],
    ],
    short: [
      lacks(o.freeRamBytes, o.ramBytes) ? S.modelShortMemory(N.size(o.ramBytes), N.size(o.freeRamBytes)) : '',
      lacks(o.freeDiskBytes, disk) ? S.modelShortDisk(N.size(disk), N.size(o.freeDiskBytes)) : '',
    ].filter(Boolean),
    note: S.modelAskNote,
    yes: o.downloadBytes ? S.modelDownload : S.modelChange,
    no,
  };
}

/** The lines of the section for status `st` and card `graphics` (null until known): why «Más
 *  preciso» cannot be chosen, or '', and how the change goes, or '' (R2, R4). */
export function modelLines(L, st, graphics) {
  const { S } = L;
  const why = graphics === Graphics.MISSING ? S.modelNoCard : graphics === Graphics.UNSUPPORTED ? S.modelNoSystem : '';
  const { refused, model } = st?.settings ?? {};
  let status = '';
  if (refused) status = S.modelRefused[refused];
  else if (!meaningOn(st)) status = why ? '' : S.modelNeedsMeaning; // not the way to a card
  else if (model && st.phase.kind !== MeaningPhase.FINISHED) status = meaningStatusLine(L, st)?.text ?? '';
  else if (model === MeaningModel.PRECISE) status = S.modelInUse;
  return { why, status };
}

/** `el` builds elements; `onStatus` takes the status after a change. */
export function setupModel({ api, L, $, el, onStatus, onError }) {
  const { S } = L;
  const radios = { [MeaningModel.LIGHT]: $('model-light'), [MeaningModel.PRECISE]: $('model-precise') };
  const dialog = $('confirm-model');
  let status = null;
  let graphics = null;
  let asked = null; // the model the open question is about

  function render() {
    const on = meaningOn(status);
    const chosen = status?.settings.model === MeaningModel.PRECISE ? MeaningModel.PRECISE : MeaningModel.LIGHT;
    for (const [model, radio] of Object.entries(radios)) radio.checked = model === (asked ?? chosen);
    radios[MeaningModel.LIGHT].disabled = !on;
    radios[MeaningModel.PRECISE].disabled = !on || graphics !== Graphics.USABLE;
    const { why, status: line } = modelLines(L, status, graphics);
    $('model-why').textContent = why;
    $('model-why').hidden = !why;
    $('model-status').textContent = line;
    $('model-status').hidden = !line;
  }

  async function ask(model) {
    if (asked) return render(); // a second choice while the first question is on its way
    asked = model;
    try {
      const view = modelQuestion(L, await api.meaningOffer(model), model);
      $('confirm-model-title').textContent = view.title;
      $('model-ask-lead').textContent = view.lead;
      $('model-ask-facts').hidden = !view.facts.length;
      $('model-ask-facts').replaceChildren(...view.facts.flatMap(([label, text, lines]) => {
        const dd = el('dd', null, text);
        dd.append(...lines.map((l) => el('span', null, l)));
        return [el('dt', null, label), dd];
      }));
      $('model-ask-short').replaceChildren(...view.short.map((t) => el('span', null, t)));
      $('model-ask-short').hidden = !view.short.length;
      $('model-ask-note').textContent = view.note;
      $('model-ask-note').hidden = !view.note;
      $('model-ask-no').textContent = view.no;
      $('model-ask-yes').textContent = view.yes;
      dialog.returnValue = '';
      dialog.showModal();
    } catch (err) {
      asked = null;
      render();
      onError(err);
    }
  }

  for (const [model, radio] of Object.entries(radios)) radio.addEventListener('change', () => ask(model));
  dialog.addEventListener('close', async () => {
    const model = asked;
    const changed = dialog.returnValue === 'change';
    if (changed) {
      try { onStatus(await api.meaningSetModel(model)); } catch (err) { onError(err); }
    }
    asked = null;
    render();
    radios[radios[model].checked ? model : Object.keys(radios).find((m) => radios[m].checked)].focus();
    // The line that says how it goes is new, below what was in sight.
    if (changed) $('model-status').scrollIntoView({ block: 'nearest' });
  });

  return {
    /** «Avanzado» is shown: only now is the card looked for (R8). */
    async shown() {
      if (graphics) return;
      try { graphics = await api.meaningGraphics(); } catch (err) { onError(err); }
      render();
    },
    setStatus(st) {
      status = st;
      render();
    },
  };
}
