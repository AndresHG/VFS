# Embedding models, review of December 2026

Is multilingual-e5-small (VFS-29 D16) still the right local model? Same harness as
[embed-eval-29b.md](embed-eval-29b.md) (`bench/embed-eval/`), run on 2026-12-22 on the
development Mac (M1 Pro, 16 GB). Figures are **[measured]** unless marked.

## The answer

- **One model is clearly better at finding: EmbeddingGemma 2** (Google, October 2026,
  Apache-2.0). In the top 5 it finds 65 of 78 Spanish and 27 of 30 English meaning-only
  targets, against 47 and 24 for e5-small, with no keyword loss.
- **It costs 6–12× the CPU per text and more memory**, so it does not fit the slow target PC:
  the first pass over 60,000 documents would go from 29–35 h to about 7–17 days **[estimate]**.
- **No other candidate beats e5-small**: it stays the best light model.

## Quality

Search as the app does it: 1-bit rows centred on the set's mean, int8 rescore, and BM25 left
out of the fusion when no document has every word (VFS-29 D17, D19). Expected document in the
top 5. 29b's 36 meaning-only queries plus 72 new ones, two more per target, written before any
candidate was run; two of them were reworded afterwards for the public-repo wording check.
The harness scales the int8 rows per dimension and the app per vector: scored the app's way,
e5-small keeps its figures and EmbeddingGemma 2 finds 66 instead of 65.

| Model | Spanish (of 78) | English (of 30) | Keyword (of 45) | Gains / losses against e5-small | Sign test |
|---|---|---|---|---|---|
| **multilingual-e5-small int8** (shipped) | 47 | 24 | 45 | | |
| **EmbeddingGemma 2, q4** (text part) | **65** | **27** | 45 | 27 / 6 | p = 0.0003 |
| the same, cut to 256 dimensions | 60 | 27 | 45 | 22 / 6 | p = 0.004 |
| multilingual-e5-base int8 | 46 | 22 | 45 | 10 / 13 | no difference |
| Horizon multilingual-embedding-small int8 | 43 | 24 | 45 | 15 / 19 | no difference |
| bekko-embedding-v1-a25m | 41 | 26 | 45 | 11 / 15 | no difference |
| granite-embedding-97m-multilingual-r2 int8 | 28 | 16 | 44 | 5 / 33 | worse |
| bekko-embedding-v1-a8m | 26 | 19 | 45 | 6 / 32 | worse |

e5-small repeats its 29b and 29c figures exactly on the old queries (9/4 and 16/6). The larger
set changes one conclusion: bekko-a8m, 29b's fallback, is far behind. The queries are
synthetic and share 36 targets; real searches may differ (`private_cases.py`).

## Cost

In the runtime VFS ships (`ort` 2.0.0-rc.15, model converted to ORT format and mapped, VFS-61),
40 chunks of at least 1,800 characters, 2 threads. Memory is macOS `phys_footprint`, without the
tokenizer. The Mac was busy, so CPU time per chunk is the figure to compare; e5-small was run
beside each candidate and took 162–218 ms.

| Model | CPU per chunk | Against e5-small | Memory while embedding | Download | Vocabulary | Licence |
|---|---|---|---|---|---|---|
| multilingual-e5-small int8 | 165 ms | 1× | 69 MB | 129 MiB | Unigram | MIT |
| EmbeddingGemma 2, q4 | 1,970–2,090 ms | 10–12× | 196 MB | 197 MiB | BPE | Apache-2.0 |
| the same, int8 arithmetic (`accuracy_level` 4) | 1,270 ms | 6× | 230 MB | 197 MiB | BPE | Apache-2.0 |
| multilingual-e5-base int8 | 390 ms | 2.4× | 135 MB | 282 MiB | Unigram | MIT |
| Horizon small int8 | 600 ms | 3.6× | 207 MB | 290 MiB | BPE | Apache-2.0 |
| bekko-a25m | 345 ms | 2.1× | 132 MB | 223 MiB | BPE | MIT |
| granite-97m-r2 int8 | 176 ms | 1.1× | 81 MB | 118 MiB | BPE | Apache-2.0 |
| bekko-a8m | 107 ms | 0.6× | 63 MB | 157 MiB | BPE | MIT |

The int8-arithmetic build finds the same as q4: see the next section.

What a move to EmbeddingGemma 2 would need:

- **A compact BPE vocabulary.** VFS-61's list serves Unigram only. The `tokenizers` crate's own
  takes about 380 MB for this one, which would undo that spec's saving.
- **New vectors for every archive**, at 768 dimensions twice the size of today's; 256
  dimensions would be smaller than today's and keep most of the gain.
- **Its use policy.** The licence is Apache-2.0, and the model card also asks deployments to
  follow Google's Gemma Prohibited Use Policy.

## EmbeddingGemma 2 on the graphics card

Studied as an opt-in "more precise" model for fast computers; nothing is built. The
int8-arithmetic build on ONNX Runtime's WebGPU provider (`onnxruntime-webgpu` 1.27.0, Python),
on the same M1 Pro, one text at a time.

| | Graphics card | Processor, 2 threads |
|---|---|---|
| Quality, top 5 (es / en / keyword) | 65 / 27 / 45, same as q4 (not in the results file) | cosine with q4 ≥ 0.9998 on 12 texts |
| Quality at 256 dimensions | 60 / 27 / 45 (not in the results file) | not run |
| Time per text | 85 ms over the 3,640-text corpus (mean 1,000 characters); 175 ms on full chunks with the Mac busy | 1,270 ms CPU on full chunks |
| CPU per text | 8–18 ms | 1,270 ms |
| Memory, without tokenizer | about 430 MB, 34 MB of it Python | 230 MB |
| First pass on the M1 Pro, a real archive of 334,000 chunks | 13–16 h **[estimate]** | 2–4 days **[estimate]** |

- **The processor alone is not a fair fallback**: 6× the work of e5-small.
- **The graphics card frees the processor, not the memory**: about 6× e5-small's 69 MB.
- **`ort` 2.0.0-rc.15 lists prebuilt WebGPU runtimes for Apple Silicon and for Windows and
  Linux on x64** (`ort-sys`, `dist.tsv`), none for Intel Macs or Windows on ARM. The Python
  provider's library is 38.8 MB against 35.3 MB for the plain one (different versions).
- **Through the Rust crate it works too**: 147 ms and 13 ms of CPU per full chunk, 433 MB, cosine
  with the processor's vectors ≥ 0.9998.
- **Not known:** the speed on integrated graphics; the effect on the screen's smoothness and on
  battery while it runs.

## On Windows

A temporary GitHub Actions trial on 2026-12-23 (its code is in the history of this review's
PR): the Rust crate, 40 full chunks, standard Windows Server 2025 runners with 2 cores and no
graphics card. Memory is private commit; the first two rows ran on an AMD EPYC 9V74.

| | CPU per text, 2 threads | Private memory | Cosine with the Mac's vectors |
|---|---|---|---|
| multilingual-e5-small int8 | 126 ms | 78 MB; 89 MB for the shipped worker, tokenizer included | ≥ 0.998 |
| EmbeddingGemma 2, int8 arithmetic | 1,447 ms (11×) | 252 MB, without tokenizer | ≥ 0.9998 |
| the same on WebGPU, emulated graphics, 5 texts | not meaningful (28 s wall) | 511 MB | ≥ 0.9994 |

- **The shipped model's memory on Windows matches the Mac's** (89 MB
  against 85 on the M1 Pro, the shipped worker with its tokenizer in both, after its first
  start); its first start peaks at 372 MB while it converts the model, and gives it back.
- **WebGPU loads and gives the right vectors on Windows** through Direct3D 12's software
  renderer. That proves the path, not its speed. It adds two libraries, 23 MB.
- **The path also starts without a graphics card**, 28 s a text: an option would have to detect
  a real card first and refuse otherwise.
- **DirectML refuses to start without a real card**, so nothing is known about it.
- **Still not known:** speed, memory and responsiveness with a real card on Windows.

## Not run

| Model | Why |
|---|---|
| Jina embeddings v5 (nano, small) | CC BY-NC: non-commercial use only; no ONNX file |
| voyage-4-nano | 12 layers of width 1,024, 661 MiB, no ONNX file |
| OmniDeBERTa embedders | English text only |
| granite-311m-r2, arctic-embed-m-v2, Qwen3-Embedding-0.6B | about 300 MiB or more in int8 |
| EmbeddingGemma 300M (2025) | replaced by version 2; older Gemma licence |

## What remains

- No figure comes from the slow target PC or from a Windows PC with a graphics card.
- Before building the option: its speed on a Windows PC with ordinary graphics, and a compact BPE
  vocabulary, about 10–15 MB **[estimate]**. Whether to go on is a product decision.
