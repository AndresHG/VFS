# VFS-69 — A more precise model for search by meaning, for powerful computers

- **Status**: approved (owner, 2026-12-23)
- **Size**: L (a second model and worker with graphics support, a new download, several PRs)
- **Links**: VFS-29 (search by meaning), VFS-61 (its memory), VFS-63 (its confirmation);
  figures in `docs/research/embed-review-2026-12.md`

## Problem

Search by meaning uses multilingual-e5-small, chosen to suit a slow PC. EmbeddingGemma 2 finds
more: 65 of 78 Spanish test searches in the top 5 against 47, and 27 of 30 English against 24.
It costs 6–12× the processor time, but almost none on a graphics card (13 ms per text on an M1
Pro). Someone with a powerful computer cannot choose it today. The light model stays the
default, and nobody should end up with the heavy one without knowing its cost.

## Requirements (EARS)

- R1. THE «Avanzado» section SHALL offer «Modelo de la búsqueda por significado»: «Ligero
  (predeterminado)» and «Más preciso», the second described as recommended only for powerful
  computers with a graphics card. No other screen SHALL suggest the change.
- R2. IF the computer has no graphics card the model can use (none, an emulated one, or a system
  the runtime does not support), THEN «Más preciso» SHALL be disabled and say why.
- R3. WHEN the user picks «Más preciso», THE app SHALL ask first, giving the download, the time
  for the chosen folders, the memory and the disk space, beside what this computer has: whether
  its graphics card serves, its memory and its free disk space. IF one of them falls short, THEN
  the question SHALL say which. Nothing is downloaded before the yes.
- R4. WHEN the model is downloaded, THE worker SHALL time a few of the user's texts on this
  computer before preparing any. IF the graphics path fails, or preparing would take over 3× the
  time confirmed, THEN the app SHALL keep the light model and say so.
- R5. WHILE the vectors of the newly chosen model are incomplete, THE app SHALL search with the
  previous set and its own model. WHEN they are complete, THE app SHALL switch and delete the
  old set, and the old model's files.
- R6. WHEN the user goes back to «Ligero», THE same rules (R3 without the graphics check, R5)
  SHALL apply. Cancelling half way SHALL keep the set in use and delete the partial one.
- R7. THE precise model SHALL answer searches on the processor, one text at a time, so a search
  never waits for the graphics card, and its memory is released as VFS-29 does.
- R8. WHILE «Más preciso» was never chosen, THE app SHALL add no download, process, memory or
  start-up work. The graphics runtime ships in a separate worker.
- R9. IF the graphics card stops working later, THEN preparing SHALL pause with a message and
  searches SHALL go on with the vectors there are.

## Acceptance scenarios

- AC-1 (R1, R8) On a new install «Ligero» is selected, and no request for the precise worker or
  model is made.
- AC-2 (R2) With no usable card, «Más preciso» is disabled with its reason. A software
  renderer counts as no card.
- AC-3 (R3) Picking it shows the figures; closing the question leaves «Ligero» selected and
  downloads nothing.
- AC-3b (R3) With less free memory or disk than it needs, the question names what is short and
  gives both figures.
- AC-4 (R4) A worker that fails its trial, or is too slow, leaves the light set in use and a
  message.
- AC-5 (R5) Half way through, a search embeds its query with the old set's model and returns
  its results; after the last text, with the new one, and one set is left on disk.
- AC-6 (R5, R6) The app closed half way resumes; going back half way deletes the partial set.
- AC-7 (R7) The compact vocabulary gives the same tokens as the `tokenizers` crate on the
  benchmark's texts and queries.
- AC-8 (R9) A worker that fails after a complete set leaves searches by meaning working.

## Cost

| | Light | More precise |
|---|---|---|
| Download | 151 MB | 242 MB on a Mac; about 255 MB on Windows **[estimate]** |
| First pass of 334,000 chunks | about 8 h | 11–14 h on an M1 Pro **[estimate]**, from 116 ms measured per chunk |
| Memory while preparing | 85 MB | 450 MB on an M1 Pro, vocabulary included |
| Memory while searching | 60 MB | 145 MB; 27 ms per query with one thread |
| Vectors on disk, 334,000 chunks | about 145 MB | about 290 MB **[estimate]** |

Checked end to end on an M1 Pro with the real files: download, signatures, trial, 60 texts on the
card, the switch, and a search in 71 ms. Unknown: any speed with a real graphics card on Windows.
R4 measures it on each computer.

## Non-goals

- Choosing it automatically, or recommending it when a fast card is found.
- Running it on the processor alone; Intel Macs; Windows on ARM.
- A third model: a list with more is on the roadmap (D6).

## Pre-mortem

- Slow PC with a spinning disk: it has no usable card, or fails R4's trial; nothing changes.
- Paths, Unicode names, folder permissions, million-hit queries: n/a, the texts and the search
  are VFS-29's.
- Antivirus: the second worker is signed and checked as the first is (VFS-29 R16).
- Killed mid-way: batches are stored whole (VFS-29 R7); the old set serves until the switch.
- User files: only the app data folder is written.
- Already shipped? No: `LOCAL_MODEL` is fixed in `vfs-semantic`, the worker and the app.
- Screen stutter or battery drain while preparing: the pace of VFS-27 R7 applies between
  batches; check on the Mac before release.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | Offer it at all | Yes, selectable, findable but not prominent, the light one by default | owner | 2026-12-23 |
| D2 | Where | «Avanzado», as in the mockup | owner | 2026-12-23 |
| D3 | Without a graphics card | Disabled, with the reason: 6–12× the processor time means days | owner | 2026-12-23 |
| D4 | Vector size | 768: 256 loses 5 of the 18 Spanish hits it gains | agent | 2026-12-23 |
| D5 | Graphics runtime | ONNX Runtime's WebGPU: one path for both systems, proven on both; DirectML is Windows only | agent | 2026-12-23 |
| D6 | More models to choose from | Two now; more, in a list, in a later version (`docs/roadmap.md`). The owner left the timing open | agent | 2026-12-23 |
| D8 | Vocabulary | Our own compact BPE list beside VFS-61's: 43 MB once loaded, peak included, where the `tokenizers` crate takes 255 MB in 0.22 and 118 MB in 1.0; the same tokens on the benchmark's texts and queries | agent | 2026-12-23 |
| D9 | The model's files | The published 4-bit files, unchanged and pinned; the worker marks their layers as int8 itself (`graph.rs`), so nothing of ours is hosted. Not converted as VFS-61 does: the graphics runtime fails on that format, and here it saved 4 MB | agent | 2026-12-23 |
| D7 | Shape of the code | One table of models (files, prefixes, vector size, needs) that the worker, the download and Ajustes read, so another model is one more row | agent | 2026-12-23 |

## Delivery

1. The model becomes a choice in `vfs-semantic`, from one table (D7); each vector set is searched with its own model.
2. The compact BPE vocabulary (AC-7).
3. The graphics worker, its trial, its release asset, and the option in Ajustes.

## Open questions

None blocking. Code starts after VFS-63 and the performance PR (VFS-65 to VFS-67)
  merge, which touch the same service.
