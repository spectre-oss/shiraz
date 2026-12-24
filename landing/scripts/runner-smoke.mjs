// SPDX-License-Identifier: GPL-3.0-only
// Run against the packaged site, including the actual aarch64 EROFS,
// WebAssembly inspector, service worker and Web Worker. No mocked VM.
import assert from 'node:assert/strict';
import { access } from 'node:fs/promises';
import { createServer } from 'node:http';
import { resolve } from 'node:path';
import { chromium } from '@playwright/test';
import sirv from 'sirv';

const [site, apk] = process.argv.slice(2);
if (!site || !apk) throw new Error('Expected the packaged site directory and tap fixture APK');
await access(resolve(site, 'release.json'));
await access(apk);
const serve = sirv(resolve(site), {
  dev: true,
  // The same disk served from two Pages deployments can have two ETags.
  // Reproduce this on every launch, including the first framework.jar read.
  setHeaders(res, name) {
    if (name.endsWith('.erofs')) {
      res.setHeader('ETag', res.req.headers.range?.startsWith('bytes=0-') ? '"earlier"' : '"redeployed"');
    }
  }
});
const faults = [];
let ranges = 0;
let runtimePath;
let probes = 0;
const server = createServer((req, res) => {
  if (req.method !== 'GET' && req.method !== 'HEAD') {
    faults.push('Unexpected request method ' + req.method);
    res.writeHead(405).end();
    return;
  }
  if (req.headers.range && req.url.includes('.erofs')) {
    ranges++;
    runtimePath = req.url.split('?')[0];
    if (req.headers.range === 'bytes=1024-1027') probes++;
  }
  serve(req, res);
});
await new Promise((ok, fail) => server.once('error', fail).listen(0, '127.0.0.1', ok));
const origin = 'http://127.0.0.1:' + server.address().port;
let browser;
let page;
async function waitForScreen(width, color, timeout = 30000) {
  const result = await page.waitForFunction(
    ([w, rgb]) => {
      const error = document.querySelector('.placeholder-error');
      if (error) return error.textContent;
      const canvas = document.querySelector('.phone-canvas.is-visible');
      if (!canvas || canvas.width !== w || canvas.height !== (w === 360 ? 640 : 360)) return false;
      if (!rgb) return true;
      const [r, g, b] = canvas.getContext('2d').getImageData(w / 2, canvas.height / 2, 1, 1).data;
      // Android can draw a translucent focus highlight after keyboard input.
      if (rgb === 'orange') return r > 210 && g > 110 && g < 200 && b < 160;
      return r === rgb[0] && g === rgb[1] && b === rgb[2];
    },
    [width, color],
    { timeout, polling: 100 }
  );
  assert.equal(await result.jsonValue(), true);
}

try {
  browser = await chromium.launch();
  const context = await browser.newContext({ viewport: { width: 1280, height: 850 } });
  await context.route(/^https?:/, route => {
    const req = route.request();
    if (new URL(req.url()).origin === origin) return route.continue();
    if (req.method() !== 'GET' || !req.url().startsWith('https://api.github.com/repos/spectre-oss/shiraz')) {
      faults.push('Unexpected external request to ' + new URL(req.url()).origin);
    }
    return route.abort();
  });
  page = await context.newPage();
  page.on('pageerror', e => faults.push(e.message));
  page.setDefaultTimeout(30000);
  await page.goto(origin + '/run/');
  await page.waitForFunction(() => navigator.serviceWorker?.controller && document.querySelector('#runner-status'));
  await page.waitForFunction(() => !document.body.textContent.includes('Checking runtime…'));
  assert.ok(page.url().startsWith(origin + '/run/'));

  const canvas = page.locator('.phone-canvas');
  const controls = label => page.getByRole('button', { name: label, exact: true }).first();
  const start = Date.now();
  await page.locator('#runner-apk').setInputFiles(resolve(apk));
  await waitForScreen(360, [19, 100, 171], 180000);
  const cold = Date.now() - start;
  assert.doesNotMatch(await page.locator('.runner-log-body').textContent(), /Fatal signal|Retrying once/);
  assert.ok(ranges > 0, 'The fixture never read the packaged EROFS image');
  assert.match(await page.locator('.runner-file-name').innerText(), /tap\.apk/);
  await canvas.click();
  await waitForScreen(360, [41, 189, 92]);
  // The first directional key can switch Android from touch to keyboard focus.
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('ArrowRight');
  await waitForScreen(360, 'orange');
  await page.keyboard.type('a');
  for (const width of [640, 360]) {
    await controls('Rotate').click();
    await waitForScreen(width, null);
  }
  await controls('Stop').click();
  await page.waitForFunction(() => document.querySelector('#runner-status')?.textContent.includes('Session stopped'));
  const restart = Date.now();
  await page.locator('#runner-launch').click();
  await waitForScreen(360, [19, 100, 171], 90000);
  const warm = Date.now() - restart;
  assert.match(await page.locator('.runner-accel-strip').innerText(), /Warm VM/);
  await canvas.click();
  await waitForScreen(360, [41, 189, 92]);
  await controls('Stop').click();
  await page.waitForFunction(() => document.querySelector('#runner-status')?.textContent.includes('Session stopped'));
  // Read the EROFS magic at a nonzero offset. The second request should
  // receive the same partial response without another network round trip.
  const range = 'bytes=1024-1027';
  const readMagic = () =>
    page.evaluate(
      async ({ path, range }) => {
        const response = await fetch(path, { headers: { range } });
        return [response.status, response.headers.get('content-range'), [...new Uint8Array(await response.arrayBuffer())]];
      },
      { path: runtimePath, range }
    );
  const magic = await readMagic();
  assert.equal(magic[0], 206);
  assert.match(magic[1], /^bytes 1024-1027\/\d+$/);
  assert.deepEqual(magic[2], [0xe2, 0xe1, 0xf5, 0xe0]);
  await page.waitForFunction(
    async ({ path, range }) => {
      const key = new URL(path, location.href);
      key.search = '?__range=' + encodeURIComponent(range);
      return !!(await caches.match(key));
    },
    { path: runtimePath, range }
  );
  assert.deepEqual(await readMagic(), magic);
  assert.equal(probes, 1, 'Repeat Range request went to the network');

  // A second visit goes through the service worker and uses the isolated
  // document policy. Exercise the saved File and worker after navigation.
  const saved = origin + '/run/?app=org.shiraz.browserfixture';
  const reload = Date.now();
  await page.goto(saved);
  assert.ok(await page.evaluate(() => crossOriginIsolated), 'Missing isolation on a repeat visit');
  await waitForScreen(360, [19, 100, 171], 180000);
  const restored = Date.now() - reload;
  await canvas.click();
  await waitForScreen(360, [41, 189, 92]);
  const peer = await context.newPage();
  try {
    await peer.goto(saved);
    await peer.waitForFunction(() => document.querySelector('#runner-status')?.textContent.includes('storage is in use'));
  } finally {
    await peer.close();
  }
  await controls('Stop').click();
  await page.waitForFunction(() => document.querySelector('#runner-status')?.textContent.includes('Session stopped'));
  await controls('Clear saved data').click();
  await page.waitForFunction(() => document.querySelector('#runner-status')?.textContent.includes('Cleared IndexedDB'));
  assert.ok(!(await page.evaluate(async () => (await indexedDB.databases()).some(db => db.name === 'shiraz-pwa-apks-v1'))));
  assert.deepEqual(faults, []);
  console.log('BROWSER_APK_OK', { coldMs: cold, warmMs: warm, restoredMs: restored, ranges });
} catch (error) {
  if (page && !page.isClosed()) {
    console.error(
      await page
        .locator('#runner-status')
        .textContent({ timeout: 1500 })
        .catch(() => null)
    );
    console.error(
      (
        await page
          .locator('.runner-log-body')
          .textContent({ timeout: 1500 })
          .catch(() => '')
      )?.slice(-2500)
    );
  }
  throw error;
} finally {
  await browser?.close();
  server.closeAllConnections();
  server.close();
}
