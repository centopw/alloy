#!/usr/bin/env node
// Loads the production build (run `pnpm build` first) with Object.prototype frozen, as the Tauri
// webview does under `app.security.freezePrototype`, and fails when the page throws at startup.
// A dependency that assigns `exports.toString = ...` passes every other gate and ships a blank app.
import puppeteer from 'puppeteer-core';
import http from 'node:http';
import fs from 'node:fs';
import { resolve, extname, join, delimiter } from 'node:path';

function findChrome() {
  const explicit = process.env.CHROME_PATH?.trim();
  if (explicit) return explicit;

  const candidates = [];
  if (process.platform === 'darwin') {
    candidates.push(
      '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
      '/Applications/Chromium.app/Contents/MacOS/Chromium',
      '/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary',
      '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
      '/Applications/Brave Browser.app/Contents/MacOS/Brave Browser',
    );
  } else if (process.platform === 'win32') {
    const roots = [process.env.PROGRAMFILES, process.env['PROGRAMFILES(X86)'], process.env.LOCALAPPDATA].filter(Boolean);
    for (const dir of roots) {
      candidates.push(
        join(dir, 'Google', 'Chrome', 'Application', 'chrome.exe'),
        join(dir, 'Chromium', 'Application', 'chrome.exe'),
        join(dir, 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
      );
    }
  } else {
    candidates.push(
      '/usr/bin/google-chrome',
      '/usr/bin/google-chrome-stable',
      '/usr/bin/chromium',
      '/usr/bin/chromium-browser',
      '/snap/bin/chromium',
    );
  }

  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) return candidate;
  }

  const binNames = process.platform === 'win32'
    ? ['chrome.exe', 'chromium.exe', 'msedge.exe']
    : ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser'];
  for (const dir of (process.env.PATH ?? '').split(delimiter).filter(Boolean)) {
    for (const bin of binNames) {
      const candidate = join(dir, bin);
      if (fs.existsSync(candidate)) return candidate;
    }
  }

  console.error('Could not find a Chrome or Chromium executable. Install Chrome/Chromium or set CHROME_PATH.');
  process.exit(1);
}

const executablePath = findChrome();
const root = resolve(import.meta.dirname, '../build');
const types = { '.js': 'text/javascript', '.css': 'text/css', '.html': 'text/html', '.json': 'application/json', '.png': 'image/png', '.svg': 'image/svg+xml' };
const server = http.createServer((req, res) => {
  let p = resolve(root, '.' + req.url.split('?')[0]);
  if (!p.startsWith(root) || !fs.existsSync(p) || fs.statSync(p).isDirectory()) p = resolve(root, 'index.html');
  res.setHeader('content-type', types[extname(p)] ?? 'application/octet-stream');
  res.end(fs.readFileSync(p));
}).listen(0);
const url = `http://127.0.0.1:${server.address().port}/`;
const launchArgs = process.platform === 'linux' ? ['--no-sandbox', '--disable-setuid-sandbox'] : [];
const browser = await puppeteer.launch({ executablePath, headless: true, args: launchArgs });
const page = await browser.newPage();
const errors = [];
page.on('pageerror', (e) => errors.push('pageerror: ' + (e.stack ?? e.message ?? e)));
page.on('console', (m) => m.type() === 'error' && errors.push('console: ' + m.text()));
await page.evaluateOnNewDocument(() => Object.freeze(Object.prototype));
await page.goto(url, { waitUntil: 'networkidle0' });
// Outside Tauri the booted app lands on its "no engine" notice; a crashed one shows SvelteKit's 500.
const booted = await page.waitForSelector('main.splash.no-engine', { timeout: 5000 }).catch(() => null);
await browser.close();
server.close();
if (!booted || errors.length) {
  console.error('UI did not boot with a frozen Object.prototype:\n' + errors.join('\n'));
  process.exit(1);
}
console.log('ok: UI boots with a frozen Object.prototype');
