<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/vfs-logo-dark.svg">
    <img src="docs/brand/vfs-logo.svg" alt="VFS logo: a folder holding a small graph" height="72">
  </picture>
</p>

<p align="center">
  <b>Find any file in a huge personal archive, by name or folder, as you type.</b><br>
  Local desktop app for Windows and macOS · designed for 5 million files · Spanish and English interface
</p>

# VFS: local file search for huge personal archives

VFS finds any file in a huge personal archive by its name or by the folders it sits in. It
is a desktop app for Windows 10+ and macOS that works offline, in Spanish and English (the
system language by default, changeable in Settings). It connects to the internet only to check
for a new version when it opens, which can be turned off in Settings, and, once you turn on
«Preguntar a sus documentos» with your own OpenAI or Anthropic key, to send each question and
the passages it uses to that provider.

It is a fast, effective file finder for archives of millions of files (designed for 5 million),
meant for anyone. It is tuned to stay fast and light even on a slow Windows PC whose 4–5 TB
archive sits on one spinning disk shared with a busy sync client, and runs just as well on
ordinary or fast machines. The product spec is
[`specs/vfs-1-core-search/spec.md`](specs/vfs-1-core-search/spec.md).

## What it does

- Indexes only the folders the user chooses ("carpetas"), in the background, at low CPU
  priority, pausing while the disk is busy; small updates use very-low disk priority.
  Closing the app and opening it again resumes the scan where it stopped.
- Reads names, sizes and dates from the directory listing. It never opens, moves or changes
  a user file.
- Searches as the user types. Every word must appear in the file name or in the folder path,
  ignoring case and accents ("notaria" finds "Notaría"; NFC and NFD names match). Results
  are gathered best first: names that start with the first word, names holding every word,
  then files whose folders and name together hold them, then typos.
- Tolerates one typo in words of 6 to 64 letters, when the exact search finds fewer than
  20 results. Shorter words match exactly.
- Shows folders as results too, marked as folders.
- Filters by type (documento, foto, vídeo, audio, carpeta, otro), date, size and folder.
  The filter line holds "Tipo", "Fecha" and "Más filtros", which opens size, folder and the
  bookmark source. Filters in use show as removable chips below it, with "Quitar filtros"
  (spec [VFS-38](specs/vfs-38-search-modes/spec.md)).
- Two tabs head the results: "Nombres" (every launch) searches file and folder names and
  folder paths and never the text inside documents; "Documentos" runs only the search inside
  documents, or, while that is off, explains it with a button that turns it on (spec
  [VFS-42](specs/vfs-42-scope-tabs/spec.md)). The tab is not a filter and is not remembered.
- "Orden", beside the result count on "Nombres", sorts by relevance (the default), newest,
  oldest, name or size, applied before the 2,000-result cap (spec
  [VFS-12](specs/vfs-12-sort/spec.md)). The source and the order are remembered across
  restarts; filters start empty.
- "Mostrar en carpeta" opens Finder or Explorer with the file or folder selected, on Windows
  also for paths over 259 characters; only if the Shell cannot address one does the nearest
  folder open.
- Optionally includes browser bookmarks from Firefox, Chrome and Brave, one switch per browser
  found ("Incluir marcadores de Chrome" in the "Carpetas" panel, off by default; specs
  [VFS-6](specs/vfs-6-bookmarks/spec.md), [VFS-44](specs/vfs-44-sources/spec.md)). Bookmarks are found by
  title, address, folder path, tags and keyword with the same rules as files; bookmark
  folders are results and can be chosen as the "Carpeta" filter; "Origen" in "Más filtros"
  picks files, bookmarks or both, and "Orden" adds files first, then bookmarks. "Abrir en Chrome"
  opens a bookmarked page in the browser it came from; one address kept in two browsers is
  one result. Firefox's files are only ever copied and read: never opened in place, never
  written, and only bookmark tables are read; Chrome's and Brave's `Bookmarks` files are
  only read (no history, passwords or cookies).
- Follows changes: a live watcher while the app runs; at each start, a replay of what
  changed while closed from the NTFS change journal (Windows) or FSEvents (macOS), or a
  catch-up re-walk (resumable, searchable meanwhile) when that history is gone; and a
  re-walk every 7 days while running. Full re-walks run one at a time; a folder that fails
  to list is retried. System, Synology and temporary files are skipped by both the walker
  and the watcher.

## What it deliberately does not do

- Search inside documents unless you turn it on. It is offered once after the first scan
  and switched in "Ajustes" (spec [VFS-27](specs/vfs-27-content-in-app/spec.md)).
- Understand photos, audio or video. They are found by name, folder and filters only.
- Open files or show previews. (A bookmark's web page is opened in its browser on request.)
- Change anything in a source: no file, and nothing in a browser (bookmarks are never edited,
  moved or reorganised).
- Index network drives, a NAS or removable disks. The app warns when a chosen folder is on
  one.
- Need administrator rights, read the NTFS master file table, or install a service.
- Use an LLM, OCR or code signing (today; see where it is heading below).
- Connect to the internet for anything but the update check (see "Updates" below).

## Where it is heading

The aim is one all-in-one way for non-technical Windows and Mac users to reach the
knowledge they already have: files, bookmarks and chat exports. Find anything across every
source by name, content or meaning, and ask questions over it with answers that cite the
original files (RAG). VFS gives access to knowledge; it does not grow or learn it (no
knowledge graph, memory or notes: those belong to the author's other project). The data
stays on the user's computer; language models are reached through an API the user
configures (Anthropic, OpenAI or another). Sources stay read-only throughout. The direction,
principles and future lines of work are in [`docs/vision.md`](docs/vision.md).

## Repository layout

| Path | What it is |
|---|---|
| `crates/vfs-core` | Rust library: schema, folding, indexer, watcher, search. No UI dependency. |
| `crates/vfs-bookmarks` | Browser bookmarks (Firefox, Chrome, Brave) as a second source: profile finders, read-only readers, `bookmarks.db`, merged search. |
| `crates/vfs-ai` | Ask your archive (VFS-28): model providers, API keys, error mapping, cost, `ai.db`, and the ask flow (retrieval rounds, passages, citation checks, chat messages with their earlier turns; chats kept in `ai.db`, VFS-49). In the app behind the desktop crate's `ai` feature, on by default from 0.4. |
| `crates/vfs-content` | Document content search engine (VFS-2): isolated extraction worker `vfs-extract`, `content.db`, Spanish BM25 search, and the app's background content indexer. Its interface in the app is VFS-27. |
| `crates/vfs-semantic` | Search by meaning (VFS-29): `vectors.db` beside `content.db`, the resumable embedding run, the ranker `retrieve` fuses with BM25, and the embedding worker `vfs-embed` (ONNX Runtime and the tokenizer only with its `embedder` feature, never in the app). |
| `crates/vfs-mcp` | Local, read-only MCP server (VFS-54): JSON-RPC on stdio with five search and read tools over the indexes; the app's executable serves it with `--mcp` ([`docs/mcp.md`](docs/mcp.md)). |
| `crates/vfs-cli` | `vfs` command line: `index`, `run` (the app's indexer and watcher), `search` (`--source`, `--sort`, `--names-only`), `bookmarks`, `gen-db`, `bench`; with the `content` feature, `content-index`, `content-search`, `content-off`, `ask` (a real provider, key in `VFS_AI_KEY`) and `embed-index` (the local embedding model, VFS-29; `content-search --meaning-model-dir` then fuses meaning hits). |
| `bench/` | Standalone evaluation and measurement tools for content search (extractors, engines, corpus); outside the workspace. |
| `apps/desktop/src-tauri` | Tauri 2 shell: commands, events, "mostrar en carpeta", "Abrir en Firefox" / "en Chrome". |
| `apps/desktop/ui` | The screen, in Spanish and English (`strings.es.js`, `strings.en.js`): static HTML, CSS and JavaScript, no npm build. |
| `apps/desktop/ui-dev` | A fake backend for working on the UI in a browser; never bundled. |
| `specs/` | Specs with acceptance criteria (`VFS-<n>`); tests cite them. |
| `docs/` | [Vision](docs/vision.md), [brand assets](docs/brand/README.md), [architecture](docs/architecture.md), [decisions](docs/decisions.md), [content-search design](docs/content-search-design.md). |

## Build, test and run

You need `rustup`: `rust-toolchain.toml` pins the Rust version (with `rustfmt` and
`clippy`), and rustup installs it on the first `cargo` command, and Node.js for the Tauri CLI. Tauri's own platform
prerequisites apply: Xcode command-line tools on macOS; on Windows, the Microsoft C++ build
tools and WebView2.

The commands are the same on both systems. Run them from the repository root unless noted.

```sh
cargo build --workspace                                   # build everything
cargo test --workspace                                    # all tests
cargo test -p vfs-core                                    # one crate
cargo fmt --all -- --check                                # format check
cargo clippy --workspace --all-targets -- -D warnings     # lint
python3 scripts/claude_md_budget.py                       # CLAUDE.md size budget
```

If `cargo` is not on your `PATH` after installing Rust, run `source "$HOME/.cargo/env"`
first (macOS).

### Desktop app

```sh
cd apps/desktop/src-tauri
npx --yes @tauri-apps/cli@2.12.6 dev                    # run with live reload
npx --yes @tauri-apps/cli@2.12.6 build --bundles app    # macOS: build VFS.app
```

The app window is titled "VFS — Buscador de archivos" ("VFS — File Finder" in English). Use
"Añadir carpeta…" ("Add folder…") to choose a folder; the scan starts at once and you can search while it runs.

### Command line

The CLI uses its own index file, given with `--db`:

```sh
cargo run -p vfs-cli -- index --db /tmp/vfs.db ~/Documents     # scan to completion
cargo run -p vfs-cli -- search --db /tmp/vfs.db notaria         # search
cargo run -p vfs-cli -- search --db /tmp/vfs.db --kind folder ano
cargo run -p vfs-cli -- search --help                           # all filters
cargo run -p vfs-cli -- bookmarks --db /tmp/vfs.db on           # read Firefox bookmarks
cargo run -p vfs-cli -- bookmarks --db /tmp/vfs.db on --browser chrome   # and Chrome's
cargo run -p vfs-cli -- search --db /tmp/vfs.db --source bookmarks recetas
cargo run -p vfs-cli -- bookmarks --db /tmp/vfs.db off          # forget them again
```

`vfs bookmarks on|off|refresh|status` keeps its store in `bookmarks.db` next to the `--db`
file; `--browser firefox|chrome|brave` picks the switch `on` and `off` turn (Firefox by
default), and `--firefox-root <dir>` points it at another folder holding `profiles.ini`.

`gen-db` writes a synthetic index shaped like a Spanish personal archive, and `bench` runs
the fixed query set of acceptance criterion AC-9 (p95 under 150 ms and under 300 MB of
memory at 2 million files) and prints PASS or FAIL:

```sh
cargo run --release -p vfs-cli -- gen-db --files 2000000 --out /tmp/vfs-2m.db
cargo run --release -p vfs-cli -- bench --db /tmp/vfs-2m.db
```

`bench` measures with warm and with cold SQLite page caches; it cannot drop the operating
system's file cache, so it does not show cold-disk latency on an HDD. The 2 M-file index is
670 MiB at schema version 4 (889 at version 2, measured, VFS-4 and VFS-7); see the status below for
the results.

## Windows installer

The installer is built by the `release` GitHub Actions workflow
([`.github/workflows/release.yml`](.github/workflows/release.yml)). It runs on Windows and
macOS runners and produces:

- `vfs-windows-installer`: an NSIS `*-setup.exe` in Spanish or English (from the system
  language), per-user install (no administrator rights), with the WebView2 bootstrapper embedded (the PC needs internet
  while installing if WebView2 is missing). It is unsigned, so Windows SmartScreen warns on
  first run and the user has to choose to run it anyway.
- `vfs-macos`: a zipped `VFS.app` signed with the stable self-signed identity (`docs/updates.md`), and `VFS.app.tar.gz`, the updater's
  macOS payload.
- `vfs-embed-Windows`, `vfs-embed-macOS`: the embedding worker for search by meaning
  (`vfs-embed-windows-x86_64.exe`, `vfs-embed-macos-aarch64`) with its updater signature
  (`.sig`). It is not in the installer: the app downloads it with the model when search by
  meaning is turned on (VFS-29 D21). `vfs-embed-graphics-*` are the worker of the more precise
  model and its libraries, downloaded only by who chooses it (VFS-69 R8).
- `vfs-release`: every release asset together, the updater signatures (`.sig`),
  `latest.json` for the updater and one combined `SHA256SUMS.txt`. On a tag, the workflow
  also creates a draft GitHub release with these files; publishing it is what makes installed
  apps offer the update.

The installer and macOS artifacts carry a `SHA256SUMS.txt`, and `vfs-release`'s covers every
asset, the embedding workers included; check a download with `sha256sum -c` (or
`shasum -a 256 -c` on macOS). Build provenance attestation is not published: for a private
repository GitHub offers it only on Enterprise Cloud.

To run it, either push a tag that starts with `v`:

```sh
git tag v0.1.0
git push origin v0.1.0
```

or start it by hand with `gh workflow run release.yml --ref <branch>` (or "Run workflow" on
the Actions tab). GitHub only offers the manual start once the workflow file is on the
default branch, `main`. Then download the artifact from the run page, or with
`gh run download <run-id> -n vfs-windows-installer`.

## Updates

From v0.2.0 on, VFS checks once each time it opens whether a newer version is published on
GitHub (it downloads `latest.json` from the latest release, about 1 KB, and sends nothing
about your files). If there is one it offers "Actualizar"; one click downloads it, checks its
signature against the public key built into the app, installs it and reopens VFS. Nothing is
downloaded or installed without that click. The check can be turned off in Settings ("Ajustes") →
"Check for updates when opening"; then VFS makes no connection unless you ask your
documents with your own AI key (VFS-28). v0.1.1 has no
updater: install v0.2.0 by hand once. How it is built, the signing key and the manual test:
[`docs/updates.md`](docs/updates.md); spec: [VFS-21](specs/vfs-21-updates/spec.md).

## Where the index lives

The app keeps one SQLite database, `index.db`, in the per-user local app data folder of its
identifier `app.vfs.desktop`:

| System | Folder |
|---|---|
| macOS | `~/Library/Application Support/app.vfs.desktop/` |
| Windows | `%LOCALAPPDATA%\app.vfs.desktop\` (never the roaming folder) |

On Windows the roaming folder can be synced or backed up with the user profile, and a
multi-GB index must not travel to the NAS. An index that an earlier build left in
`%APPDATA%\app.vfs.desktop\` is moved to the local folder once, at start.

Next to it are SQLite's `index.db-wal` and `index.db-shm`, the `index.db.session/` folder
that marks an open session, `logs/vfs.log` (warnings, errors and the indexer's diagnostic
records without file names, at most about 22 MB; "Enviar comentarios" packs it into a
report, see `docs/diagnostic-report.md`),
and, after a recovery, `index.db.bad` until the rebuild has finished (and `index.db.new` while a recovery runs).
With browser bookmarks
included, `bookmarks.db` (with its `-wal` and `-shm`) holds the setting and the bookmarks
read, and `bookmarks.db.snapshot/` exists only for the moment a copy of Firefox's database
is being read. Deleting the folder while the app is closed resets VFS: the folders have to
be added again and are scanned from scratch, and the bookmark setting is off again. The indexer never indexes this folder, even when it lies inside a chosen folder.

The index has schema version 7 (version 2 added a per-file path index; versions 3 and 4 make the
index about a sixth smaller, VFS-4; version 5 adds the table of shortcuts and links, VFS-18;
version 6 records why a folder could not be read, VFS-10; version 7 records cloud folders that
were never filled in and each root's cloud-only files and links at its last full walk, VFS-37). An index written by an older
build is upgraded in place when the app opens it, without a rescan; one older than version
4 is then compacted once. One written by a newer build is refused, never overwritten.

## Status: what has and has not been run

- On macOS (the development Mac): `cargo build`, `cargo test --workspace`, `cargo fmt
  --check` and `cargo clippy` pass, and the CLI indexes and searches a real folder. The
  Windows target passes `cargo xwin clippy` (cross-compiled lint, not run).
- The app built with `tauri build` has been started on that Mac: it upgraded a version-1
  index to version 2, its catch-up re-walk at start picked up a file added and a file
  deleted while it was closed, and the watcher indexed a new folder within seconds. Its
  window was not inspected.
- AC-9 benchmark, measured on the 2 M-file synthetic index on an Apple Silicon Mac with an
  SSD, warm OS file cache: peak RSS about 123 MB at schema version 2 (138 MB at version 3
  with 16 KB pages, VFS-4). The warm p95 sits close to the 150 ms
  limit: before the no-hit probe two of three runs passed and the worst failed by under
  10 ms on two query classes; with it three of three passed, the slowest class at 114–133
  ms per run, while other work kept the load average at 4.4–5.1. Treat it as marginal.
- `cargo audit` (RustSec database of 2026-11-20, rerun after adding `lz4_flex` for VFS-6):
  no vulnerabilities. Six warnings, all in
  crates that come with Tauri: `chrono` (unmaintained; locked but not compiled),
  `proc-macro-error` and `glib` 0.18 (unmaintained and unsound, RUSTSEC-2024-0429; the Linux
  GTK stack, not built for Windows or macOS), and `zbus_names`, `zvariant`,
  `zvariant_derive` (unmaintained; the Linux D-Bus side of the single-instance plugin).
  None has a fix VFS can apply short of a Tauri update.
- **Run on Windows only on a GitHub runner** (VFS-8, Windows Server 2025, SSD; results in
  `docs/research/windows-e2e-results.md`): the NSIS installer installs and uninstalls per
  user, the window opens, the watcher follows create, rename and delete, the catch-up at start
  works, and "Mostrar en carpeta" leaves the file or folder selected in Explorer
  (`apps/desktop/src-tauri/tests/windows_shell.rs`, issue 107). Never run on Windows: for VFS-6, the copy of a `places.sqlite` that Firefox
  holds open, the Microsoft Store profile folder and "Abrir en Firefox" (`ShellExecuteW`).
- Measured on Windows only on that runner (first scan, memory, latency); nothing on an HDD or
  on the reference machine (slow 8 TB HDD). Milestone Fase 2 exists for that.

## Phases

Work is tracked as GitHub issues grouped in milestones:

| Phase | Scope |
|---|---|
| [Fase 0 · Cimientos](https://github.com/AndresHG/VFS/milestone/1) | Spec, research, engineering system, repository. |
| [Fase 1 · Búsqueda por nombre y ruta](https://github.com/AndresHG/VFS/milestone/2) | Core, indexer, watcher, app, UI, CI, Windows installer (spec VFS-1). |
| [Fase 2 · Validación en el PC real](https://github.com/AndresHG/VFS/milestone/3) | Install on the reference machine; measure first scan, cold-cache latency, memory; live alongside Synology sync. |
| [Fase 3 · Contenido de documentos](https://github.com/AndresHG/VFS/milestone/4) | Text extraction from Word/PDF and Spanish full-text search. |
| [Fase 4 · Pulido y distribución](https://github.com/AndresHG/VFS/milestone/5) | Code signing, optional OCR and embeddings (updates shipped in v0.2.0, VFS-21). |

## FAQ

**What is VFS?**
An offline desktop app for Windows 10+ and macOS that finds any file in a very large
personal archive by its name or by the names of the folders it sits in. Results appear as you
type, and "Mostrar en carpeta" opens Explorer or Finder with the file selected.

**How many files can it handle?**
It is designed for 5 million files (a 4–5 TB archive) and tuned to stay light on a slow
Windows PC with a spinning disk.

**Does it search inside documents?**
Only if you turn it on. VFS finds files by name, folder, type, date and size. Searching inside
documents is off by default; the app offers it once after the first scan, and "Ajustes" turns
it on or off ([spec](specs/vfs-27-content-in-app/spec.md)).

**Does it send my data anywhere?**
Not unless you ask it to. VFS works offline: no account, no cloud service. It makes two kinds
of connection. The update check when it opens downloads a small file from GitHub, sends
nothing about your files, and can be turned off. «Preguntar a sus documentos» (from 0.4) is off
until you turn it on with your own OpenAI or Anthropic key; then each question sends the
question and the few passages used to answer it, with their file names and pages, to that
provider, and the app shows which ones. It never moves or changes your files; see
[`docs/vision.md`](docs/vision.md).

**Does it need administrator rights?**
No. It installs per user and does not read the NTFS master file table or install a service,
so it works the same way on Windows and macOS.

**Does it find files with typos or without accents?**
Yes. Case and accents are ignored ("notaria" finds "Notaría"), and one typo is tolerated in
longer words when the exact search finds few results.

**Can it search browser bookmarks?**
Yes, optionally, from Firefox, Chrome and Brave. Turn on "Incluir marcadores de Firefox" (or
of Chrome, of Brave) in the "Carpetas" panel; bookmarks are found by title, address, folder,
tags and keyword, and the browsers are only ever read.

**Can it index a NAS or external disk?**
No, only internal disks. The app warns when a chosen folder is on a network or removable
drive.

**Where is it heading?**
Toward one local place to search and ask over files, bookmarks and chat exports: find by
name, content or meaning, and ask questions with answers that cite the original files.
See [`docs/vision.md`](docs/vision.md).

## License

VFS is source-available under the [PolyForm Shield License 1.0.0](LICENSE.md). Anyone may
use it for free, at home or at work, read the code, change it and share it. What
the license does not allow is using VFS to provide a product that competes with it, even a
free one. Anyone who passes on a copy, changed or not, passes on the license and its
`Required Notice:` line. This is not an OSI open-source license.

## Contributing

Read [`CLAUDE.md`](CLAUDE.md) first: specs before code, tests cite acceptance criteria
(`/// VFS-1 AC-10: …`), branches `feat/vfs-<n>-<slug>`, squash-merged pull requests. Code,
comments and docs are in English; everything the user sees is in both string catalogs,
Spanish and English.

By opening a pull request you agree that your contribution is licensed under the same
[PolyForm Shield License 1.0.0](LICENSE.md) as the rest of VFS, and that the author may
relicense future versions of VFS, your contribution included.
