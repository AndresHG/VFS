// Pictures of the app in WebKit, the engine of the macOS app, for the ui-critic (VFS-62 R4). Only
// on macOS with the Xcode command line tools; not part of CI.

import { execFile } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const SWIFT = fileURLToPath(new URL('webkit.swift', import.meta.url));

/** Saves `path`, a PNG of the app served by `page` (browser.mjs) with the URL `options`, after
 *  `script`, the body of an async function that runs in the page. */
export async function webkitShot(page, path, { options = '', script = '', width = 1100, height = 720, theme = 'light' } = {}) {
  const locale = options.includes('locale=') ? '' : '&locale=es-ES';
  const ready = `for (let i = 0; i < 100 && !document.getElementById('open-folders').textContent.trim(); i++) await new Promise((r) => setTimeout(r, 50));`;
  const settle = `await document.fonts.ready; await new Promise((r) => setTimeout(r, 400));`;
  await promisify(execFile)('swift', [SWIFT, `${page.base}${options}${locale}`, String(width), String(height), theme, path, `${ready}\n${script}\n${settle}`]);
}
