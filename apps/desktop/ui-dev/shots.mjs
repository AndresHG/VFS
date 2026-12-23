// Pictures of every main screen before and after a change, for the ui-critic (VFS-62 R3): runs the
// layout check of the base commit and of this checkout with VFS_UI_SHOTS, into <folder>/before and
// <folder>/after, and lists which pictures changed, so only those need looking at. Both sides use
// this checkout's checks; each UI has the fake backend written for it.
// Run: node apps/desktop/ui-dev/shots.mjs <folder> [base]   (base: where the branch left origin/main)

import { execFileSync, spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { startBrowser } from './browser.mjs';

const REPO = fileURLToPath(new URL('../../..', import.meta.url));
const git = (...args) => execFileSync('git', ['-C', REPO, ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();

/** Takes the pictures of the checkout `repo` into `folder`; true when its layout check passed. */
function shoot(repo, folder) {
  rmSync(folder, { recursive: true, force: true });
  const run = spawnSync(process.execPath, ['--test', join(repo, 'apps/desktop/ui-dev/lint.test.mjs')], {
    env: { ...process.env, VFS_UI_SHOTS: folder }, encoding: 'utf8',
  });
  if (!existsSync(folder)) throw new Error(`no pictures from ${repo}:\n${run.stdout}${run.stderr}`);
  return run.status === 0;
}

const [out, base = git('merge-base', 'origin/main', 'HEAD')] = process.argv.slice(2);
if (!out) throw new Error('usage: node apps/desktop/ui-dev/shots.mjs <folder> [base]');
const [before, after] = [resolve(out, 'before'), resolve(out, 'after')];

const temp = mkdtempSync(join(tmpdir(), 'vfs-shots-'));
const old = join(temp, 'base');
git('worktree', 'add', '--detach', old, base);
try {
  const tools = join(old, 'apps/desktop/ui-dev');
  rmSync(tools, { recursive: true });
  cpSync(join(REPO, 'apps/desktop/ui-dev'), tools, { recursive: true });
  // This checkout's fake backend may import what the older UI lacks, and then no page loads.
  execFileSync('git', ['-C', old, 'checkout', '--', 'apps/desktop/ui-dev/fake-backend.js']);
  shoot(old, before);
} finally {
  git('worktree', 'remove', '--force', old);
  rmSync(temp, { recursive: true, force: true });
}
const passed = shoot(REPO, after);

const [was, is] = [readdirSync(before), readdirSync(after)];
const page = await startBrowser();
const url = (...path) => JSON.stringify(`data:image/png;base64,${readFileSync(join(...path)).toString('base64')}`);
/** Whether the two pictures of `f` look the same: Chrome rounds edges a few levels apart between runs. */
const looksSame = (f) => page.evaluate(`Promise.all([${url(before, f)}, ${url(after, f)}].map(async (src) => {
  const img = new Image();
  img.src = src;
  await img.decode();
  const ctx = new OffscreenCanvas(img.width, img.height).getContext('2d');
  ctx.drawImage(img, 0, 0);
  return ctx.getImageData(0, 0, img.width, img.height).data;
})).then(([a, b]) => a.length === b.length && a.every((v, i) => Math.abs(v - b[i]) <= 8))`);
const same = [];
try {
  for (const f of is) if (was.includes(f) && await looksSame(f)) same.push(f);
} finally {
  page.close();
}
const list = (title, files) => files.length && console.log(`${title}:\n${files.map((f) => `  ${f}`).join('\n')}`);
list('changed (look at before/ and after/)', is.filter((f) => was.includes(f) && !same.includes(f)));
list('new (after/)', is.filter((f) => !was.includes(f)));
list('gone (before/)', was.filter((f) => !is.includes(f)));
console.log(`same: ${same.length}. Layout check on this checkout: ${passed ? 'passed' : 'FAILED, run lint.test.mjs'}`);
