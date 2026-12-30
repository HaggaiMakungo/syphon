import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import { createRequire } from 'node:module';
const { JSDOM } = createRequire(new URL('../.tools/extension-test/package.json', import.meta.url))('jsdom');
const read = path => fs.readFile(new URL(`../tauri/${path}`, import.meta.url), 'utf8');
const tick = () => new Promise(resolve => setTimeout(resolve, 10));

/** A window with the app's side of Tauri replaced; `copied` collects what goes to the clipboard. */
function open(html, answers) {
  const copied = [], calls = [];
  const dom = new JSDOM(html, { url: 'http://tauri.localhost/', runScripts: 'outside-only' }), { window } = dom;
  window.__TAURI__ = { core: { invoke: async (name, args) => { calls.push(name); return answers(name, args); } }, event: { listen() {} } };
  window.navigator.clipboard = { writeText: async text => { copied.push(text); } };
  const button = text => [...window.document.querySelectorAll('button')].find(b => !b.closest('[hidden]') && b.textContent === text);
  return { window, copied, calls, button, async click(text) { const b = button(text); assert.ok(b, `no button ${text}`); b.click(); await tick(); } };
}

/** Help's window. */
async function help() {
  const html = await read('src/connect.html');
  const page = open(html.replace(/<script[\s\S]*?<\/script>|<link[^>]*>/g, ''), (name, args) => name === 'engine_call' ? JSON.stringify({ ok: true, result: JSON.parse(args.line).cmd === 'extension' ? { folder: 'C:\\Syphon\\extensions' } : null }) : null);
  page.window.popupFit = () => () => {};
  page.window.syphonPopupReady = ready => ready();
  page.window.eval(html.match(/<script>([\s\S]*?)<\/script>/)[1]);
  await tick();
  return page;
}

/** Setup, taken to its browser instructions. */
async function setup() {
  const html = await read('setup/ui/index.html');
  const info = { folder: 'C:\\Syphon', folderAll: 'C:\\All', version: '1', copies: [], broken: [], package: true, need: 1 };
  const page = open(html.replace(/<script[\s\S]*?<\/script>|<link[^>]*>/g, ''), name => name === 'begin' ? info : name === 'install' ? { end: 'done', root: 'C:\\Syphon', connected: false } : 1);
  page.window.play = () => null;
  page.window.eval(await read('setup/ui/setup.js'));
  await tick();
  await page.click('Continue'); await page.click('Install'); await page.click('Review browser instructions');
  return page;
}

const steps = page => [...page.window.document.querySelectorAll('.stp')].filter(s => !s.closest('[hidden]') && !s.closest('[inert]')).map(s => s.textContent.replace(/\s+/g, ' ').trim());
const field = (page, label) => [...page.window.document.querySelectorAll(`input[aria-label="${label}"]`)].find(i => !i.closest('[inert]')).value;

for (const [name, load, store] of [['Help', help, 'extension-store'], ['Setup', setup, 'open_store']]) {
  test(`${name} walks people through Chrome, Edge and Opera`, async () => {
    const page = await load();
    try {
      const picks = [...page.window.document.querySelectorAll('.seg button')].map(b => b.textContent);
      assert.deepEqual(picks, ['Chrome', 'Edge', 'Opera']);

      const chrome = steps(page);
      assert.equal(chrome.length, 4);
      assert.equal(field(page, 'Extensions page'), 'chrome://extensions');
      await page.click('Copy address');

      await page.click('Opera');
      assert.equal(page.button('Opera').getAttribute('aria-pressed'), 'true');
      assert.equal(page.button('Chrome').getAttribute('aria-pressed'), 'false');
      assert.match(page.window.document.body.textContent, /Opera setup/);
      assert.deepEqual(steps(page), chrome, 'Opera loads the extension the same way as Chrome');
      assert.equal(field(page, 'Extensions page'), 'opera://extensions');
      assert.equal(field(page, 'Extension folder'), 'C:\\Syphon\\extensions');
      await page.click('Copy address');

      await page.click('Edge');
      assert.equal(steps(page).length, 3);
      assert.ok(page.button('Open store page'), `Edge keeps its store page (${store})`);

      await page.click('Chrome');
      assert.equal(field(page, 'Extensions page'), 'chrome://extensions');
      await page.click('Copy address');
      assert.deepEqual(page.copied, ['chrome://extensions', 'opera://extensions', 'chrome://extensions']);
    } finally { page.window.close(); }
  });
}
