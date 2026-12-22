# VFS-61 — Search by meaning in a tenth of the memory

- **Status**: approved
- **Size**: M
- **Links**: VFS-29 (R1a, R15, R16; supersedes the memory figures of D18), VFS-41 (memory
  footprint), `docs/research/embed-eval-29b.md`

## Problem

Anyone who turns on search by meaning is told it needs about 700 MB of memory while it
prepares and 570 MB while they search, and it does: 634–649 MB measured on the Mac. On the
slow target PC that competes with the browser and the sync client, and the confirmation puts
people off. Almost none of it is needed. The `tokenizers` crate holds the 250,002-piece
vocabulary as one hash map per byte of its trie, 336 MB, and ONNX Runtime copies the 118 MB
model into memory and optimizes the copy, 285–295 MB.

## Requirements (EARS)

- R1. THE worker SHALL split texts into the same tokens as the `tokenizers` crate with the
  model's own `tokenizer.json`, keeping the vocabulary in a compact form.
- R2. WHEN the worker first starts with a downloaded model, IT SHALL write the model in ONNX
  Runtime's own format, replace the download with it, and from then on use the weights in
  place from the mapped file, so the system can drop those pages at any time.
- R3. THE worker SHALL take at most 100 MB while embedding on two threads and 60 MB while
  answering queries, not counting pages of the mapped file; the confirmation (VFS-29 R1a)
  SHALL show those figures.
- R4. Vectors SHALL be those of the previous worker, so an archive already prepared is not
  prepared again: the set's key does not change.
- R5. WHEN a new version of the app installs its worker, THE app SHALL keep the converted
  model, without downloading or converting it again.
- R6. IF the converted model cannot be loaded, THEN THE worker SHALL delete it, which leaves
  the install incomplete, and the app downloads the model again. A conversion cut short
  SHALL leave the download in place, and a later start SHALL delete its partial file.

## Acceptance scenarios

- AC-1 (R1) Given a small vocabulary with ties, multi-byte pieces and unknown characters, when
  every short text over its letters is split, then ids, pieces and offsets equal those of the
  crate's own Unigram model. Test in `pieces.rs`.
- AC-2 (R2, R3, R4) Given the real model and 468 texts (Spanish and English chunks, emoji,
  CJK, special tokens in the text, an empty text), when both workers embed them, then every
  pair of vectors has a cosine of at least 0.9999, and memory is within R3. Checked by hand:
  CI does not download the model. Result under Measurements.
- AC-3 (R5) Given an installed and converted model, when the next version installs its worker,
  then the model is not downloaded and the install is complete; without the converted file, it
  is not. Test in `tests/install.rs`.
- AC-4 (R3) Given an archive, when the confirmation is asked for, then the memory while
  searching is below the memory while preparing. Test in `meaning.rs`.
- AC-5 (R6) Given a damaged converted model, when the worker starts, then it fails and the file
  is gone, with any partial file old enough to be nobody's; given a damaged download, it fails
  and the folder is as it was. Test in `worker.rs`.

## Measurements

On the development Mac (Apple silicon), release build, macOS `phys_footprint`, which leaves
out clean pages of mapped files. Resident memory, which counts them, is in parentheses.

| | Before | After |
|---|---|---|
| Vocabulary | 336 MB | part of the 53 MB below |
| After loading, and after a query | 634 MB | 53–59 MB (89–98 MB) |
| Embedding 468 texts, two threads | 649 MB | 87–94 MB (129–156 MB) |
| CPU for 32 long texts, two threads | 3.81–3.84 s | 3.55–3.58 s |
| CPU to load | not measured | 0.18 s |
| First start only, converting | – | peak 496 MB, given back with the first batch |
| Lowest cosine against the previous worker, those texts and one query | – | 0.999999 |

Disk is unchanged: the converted model replaces the download, at the same 118 MB; during the
conversion both exist. The worker binary goes from 22.4 to 22.3 MB. The one new dependency,
`memmap2`, is in the worker only. Windows is not measured yet: the same code runs there, but
the figures come from the Mac.

## Non-goals

- Another model. multilingual-e5-small stays the best on our Spanish set (VFS-29 D16);
  changing it trades quality and is a product decision.
- How fast an archive is prepared, and what each run reads from disk: later specs.

## Pre-mortem

- Slow PC, HDD: the first start reads and writes 118 MB once, in the background band when it is
  the preparing worker. Later starts read the model through the file cache.
- Long paths, case: n/a, one file in the app's own folder.
- NFC/NFD: the crate's normalizer still runs before the vocabulary (R1).
- Antivirus: a locked file fails the rename, the partial file is removed and the download
  stays; the next start tries again.
- Killed mid-write: the converted model is written under another name, synced and renamed
  (R6); a killed one's partial file goes at a later start. A new worker gets 300 s to
  start, not 120, for a first start on a busy HDD. Two workers may convert at once: each writes its own file and either result serves.
- A million hits: n/a, no query path changes.
- Denied folders, links, cloud files: n/a, no user file is read here.
- User files: none is touched.
- Already shipped: no; `grep` finds no mapped model or own tokenizer.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | Vocabulary | Our own sorted list with binary search behind the crate's `Model` trait. `tokenizers` 0.22 and 1.0 keep a hash map per trie node, so upgrading changes nothing; the `yada` double array took 0.8 s of CPU to build at every start. The normalizer, pre-tokenizer and post-processor stay the crate's (rubric R13) | agent | 2026-12-22 |
| D2 | Model in memory | ONNX Runtime's own format, mapped, with weights used in place: 285 MB fell to 29 MB. Turning off the arena, prepacking or graph optimization on the ONNX file saved under 25 MB | agent | 2026-12-22 |
| D3 | Where to convert | In the worker's first start. Publishing a converted file would add a second download to host, sign and keep in step with the runtime | agent | 2026-12-22 |
| D4 | Memory cap | Stays at 1 GB: the conversion peaks at 496 MB, and the cap only stops a runaway worker | agent | 2026-12-22 |

## Open questions

None.
