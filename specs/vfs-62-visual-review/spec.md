# VFS-62 — A visual review before a UI change ships

- **Status**: implemented (PR pending)
- **Size**: M (development harness only; nothing in the app or its installer changes)
- **Links**: PR 272 (the layout check), VFS-60 (the last defects the owner found), rubric R14

## Problem

UI changes work and pass every test, and the owner still finds something wrong at first sight:
chat names cut although their row had room, the search box's focus ring over the filters. The
layout check measured neither, the pr-critic reads the diff and never sees the screen, and R14
leaves looking at the pictures to the agent that made the change. The tests also draw with
Chrome, while the macOS app draws with WebKit.

## Requirements (EARS)

- R1. THE layout check SHALL report text cut by an ellipsis while its row has room, corners of
  nested boxes that do not match, and a focus ring that lies over another control.
- R2. THE layout check SHALL cover the window the app opens in, and both themes, with no more
  screens than before.
- R3. WHEN a branch changes `apps/desktop/ui`, THE `gh pr create` guard SHALL also wait for the
  ui-critic, an agent that did not make the change, looks at every changed screen before and
  after, walks the user story and records its verdict against its own checks (U1–U6).
- R4. THE ui-critic SHALL be able to take a picture in WebKit on the development Mac.
- R5. WHILE the UI files are the ones it judged, THE ui-critic's verdict SHALL stand for later
  commits, so a fix elsewhere does not repeat the review.

## Acceptance scenarios

- AC-1 (R1) Each rule fires on a fixture with the defect and stays quiet on its sound twin; with
  the style sheet from before VFS-60 the check fails on the chat names and on the search ring.
- AC-2 (R2) The check runs at the default window, 1920×1040 and the minimum window, light and dark.
- AC-3 (R3) A UI change with only the pr-critic's pass is refused; with both it opens; a change
  outside the UI needs only the pr-critic.
- AC-4 (R5) The ui-critic's pass survives a commit outside the UI and not one that changes it.

## Cost

CI: the same four passes over the same screens; about 12 s on a quiet Mac. Per
UI PR on the development Mac: one more agent run and two rounds of pictures. App: none.

## Non-goals

- Comparing pictures pixel by pixel in CI: every intended change would fail it, and fonts differ
  between Windows and macOS.
- Running the screens in WebKit in CI. The critic takes single pictures by hand.
- Contrast and column alignment as automatic rules: the ui-critic judges them.

## Pre-mortem

- The critic passes everything: its blocks are counted per check
  (`pr_critic_verdict.py report --critic ui`), and a defect the owner finds later adds a rule or a
  check line (R14).
- The critic blocks on taste: only the listed checks block, each with a picture.
- Slow PC, long paths, antivirus, user files: n/a, development tools only.

## Decisions

| # | Question | Choice | Who | Date |
|---|----------|--------|-----|------|
| D1 | One critic or two | Two: the pr-critic judges code from the diff, the ui-critic judges pictures. | Claude | 2026-12-22 |
| D2 | WebKit pictures | `WKWebView` through a small Swift script; Playwright would add npm packages. | Claude | 2026-12-22 |

## Open questions

None blocking.
