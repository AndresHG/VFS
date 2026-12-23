# Pre-PR review rubric

The pr-critic agent reviews every diff against this list before a PR opens.
Each line is a check that a writer has actually gotten wrong. When the user corrects a
PR for something this list misses, add the check here in the same PR — one line, ending
with the spec or PR that earned it. A blocker keeps its `R<n>` id for life; a removed id
is never reused, because the verdict log counts blocks by id.

The seed lines below were earned in an earlier repository this harness was ported
from; they are stack-agnostic.

## Blockers — the PR does not open until each is fixed or rebutted

- **R1. No hard-coded categorical values.** File types, index states, filter kinds and similar
  closed sets live in an enum or a named constant — never as string literals repeated across
  branches, comparisons or map keys (Rust `match` on strings, TS string unions duplicated
  across files) (inherited).
- **R2. No module-level mutable globals.** No `static mut`, no global `Mutex`/`RefCell`/
  `lazy_static`/`OnceLock` holding state mutated at runtime, no mutable module-level JS
  objects; state goes through a parameter or an owned struct (Tauri managed state counts
  as owned) (inherited).
- **R3. Every new behavior has a test**, and tests cite the `VFS-<n> AC-<m>` ids they prove
  when the spec has acceptance criteria. No `#[ignore]`, `.skip`, `.only`, `todo!()`,
  `unimplemented!()`, stub tests or TODO placeholders (inherited).
- **R4. No test pins a config constant to a hard-coded copy**; tests assert behavior
  (inherited).
- **R5. A `CLAUDE.md`, spec or doc the change makes wrong is edited in the same PR**,
  replacing the rule rather than appending; an implemented spec is not edited — a new spec
  supersedes it (inherited).
- **R6. Committed text is fit for a public repo.** No details about the authors,
  their relatives or their private life in code, docs, specs, fixtures, mockups, commit
  messages or the PR body; users are "the user" / "they", and sample data is invented.
  `scripts/personal_refs.py` catches the obvious phrases and `scripts/denylist_scan.py` the
  owner's private denylist (kept outside the repo) and non-noreply commit emails; judge the
  rest (#121).
- **R7. A change to how much a search reads** (read caps, extra tiers or queries per search)
  carries `vfs bench` numbers on 2 M synthetic files for every affected order
  (`--sort`), before and after, in the spec or PR body (VFS-12).
- **R8. Redaction tests feed free text, not only the formats the code writes**: panic
  payloads (Rust's own messages quote values in backticks), bare names and search terms, and
  names holding delimiters or line breaks; a fixture of today's `warn!` formats alone misses
  them (VFS-30).
- **R9. A command added to `NO_CORE`** (`apps/desktop/ui/coregate.js`) never reads
  `AppState::vfs()` or the content service: those reject while the index opens, so the UI
  sends them only after `wait_core` (VFS-39 R2).
- **R10. A rule that throttles background work** (pace, back-off, idle detection) is checked
  on a fast machine as well as the slow target PC: its spec gives the expected rate on both,
  and the PR carries a measured rate on the dev machine before and after (VFS-27 T2).
- **R11. A change that adds weight** (a dependency, background work, a stored table or index,
  a resident cache, a larger installer) states its cost in the PR: binary or installer bytes,
  memory, disk and index bytes, CPU or I/O. It measures them where it can, or gives an estimate
  with its method; a cost with no figure is a blocker (CLAUDE.md «Lightweight first»).
- **R12. A UI change to anything `scripts/e2e/` drives** (an element id or class it finds,
  the step a user takes to reach a view, what a view shows) updates `scripts/e2e/journey.py`
  in the same PR, and the PR body says the journey ran locally or the e2e workflow was
  dispatched on the branch (`gh workflow run e2e.yml --ref <branch>`): e2e does not run on
  pull requests (VFS-42: the journey still waited for content under «Todo»).

- **R13. Reuse before writing.** New code does not duplicate logic an existing function or
  module already covers: it calls it, or generalizes it to serve both callers. Hand-rolled
  code for a job a mature, widely used library does well (parsers, formats, protocols,
  algorithms) needs a stated reason in the PR, normally a measurement on the target; a new
  dependency is an established one, not a little-adopted single-author package (owner's
  standing instruction: reuse our code and the state of the art, never reinvent).
- **R14. A UI change keeps the layout check green and covers what it adds.** A new screen,
  panel, dialog, tab or state joins `SCREENS` in `apps/desktop/ui-dev/lint.test.mjs`. How it
  looks is the ui-critic's to judge, from pictures (VFS-62). A visual defect the owner finds gets
  a rule with a fixture in `ui-dev/lint.mjs`, or a line in `.claude/agents/ui-critic.md` when no
  rule can measure it (0.6.1 feedback: margins, cut names, a focus ring over the filters).

## Worth flagging — not blocking

- Error handling for impossible cases, speculative configuration, abstractions with one caller.
- Changes outside the spec's scope.
