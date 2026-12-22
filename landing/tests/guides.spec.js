// SPDX-License-Identifier: GPL-3.0-only
import { test, expect } from '@playwright/test';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);

test.beforeEach(async ({ page }) => {
  await page.route('https://api.github.com/**', route => route.fulfill({ json: { stargazers_count: 70 } }));
});

test('browser APK runner rejects oversized files and recovers when inspection stalls', async ({ page }) => {
  await page.clock.install();
  await page.route('**/release.json', route => route.fulfill({
    json: { version: '0.375.1', browser_runtime: { file: 'base/runtime.erofs', size: 1024 } }
  }));
  await page.route(/\/unkernel\/unkernel\.wasm\?v=[a-f0-9]{16}$/, route => route.abort());
  // Hold the inspector download until after the timeout, without allocating a large archive.
  let release;
  const stalled = new Promise(resolve => { release = resolve; });
  await page.route(/\/shiraz-assemble\.wasm\?v=[a-f0-9]{16}$/, async route => {
    await stalled;
    await route.abort().catch(() => {});
  });
  await page.goto('/run/');
  await page.waitForFunction(() => navigator.serviceWorker?.controller);
  expect(await page.evaluate(() => navigator.serviceWorker.controller.scriptURL)).toMatch(/\/sw\.js\?v=[a-f0-9]{16}$/);
  await page.reload();
  expect(await page.evaluate(() => crossOriginIsolated)).toBe(true);
  await expect(page.locator('.builder-base strong')).toContainText('aarch64');
  const input = page.locator('#runner-apk');
  const status = page.locator('#runner-status');
  await input.evaluate(node => {
    const file = new File(['PK00'], 'oversized.apk');
    Object.defineProperty(file, 'size', { value: 768 * 1024 * 1024 + 1 });
    Object.defineProperty(node, 'files', { configurable: true, value: [file] });
    node.dispatchEvent(new Event('change', { bubbles: true }));
    delete node.files;
  });
  await expect(status).toContainText('768 MiB');
  try {
    const inspecting = page.waitForRequest(/\/shiraz-assemble\.wasm\?v=[a-f0-9]{16}$/);
    await input.setInputFiles({ name: 'stalled.apk', mimeType: 'application/zip', buffer: Buffer.from('PK00') });
    await inspecting;
    await page.clock.fastForward(181000);
    await expect(status).toContainText('made no progress');
  } finally {
    release();
  }
  await expect(input).toBeEnabled();
  await input.setInputFiles({ name: 'invalid.apk', mimeType: 'application/zip', buffer: Buffer.from('bad') });
  await expect(status).toContainText('valid Android APK');
});

test('prerendered commands stay readable while Copy waits for its click handler', async ({ page }) => {
  const scripts = Promise.withResolvers();
  await page.route('**/_app/**/*.js', async route => {
    await scripts.promise;
    await route.continue();
  });
  const copy = page.getByRole('button', { name: 'Copy generated command' });
  try {
    await page.goto('/store/', { waitUntil: 'commit' });
    await expect(page.locator('.panel code').first()).toHaveText("./shiraz store search 'calculator'");
    await expect(copy).toBeDisabled({ timeout: 2000 });
  } finally {
    scripts.resolve();
  }
  await expect(copy).toBeEnabled();
});

test('the store builds commands locally, quotes search terms and keeps tags exact', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-write', 'clipboard-read']);
  const requests = [];
  page.on('request', request => {
    if (request.url().includes('github-store.org')) requests.push(request.url());
  });
  await page.goto('/store/');
  await page.getByLabel('Search term').fill("kid's $(date)");
  await page.getByLabel('Search the downloaded catalog').check();
  await page.getByRole('button', { name: 'Copy generated command' }).click();
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe("./shiraz store search 'kid'\\''s $(date)' --offline");
  await page.getByRole('combobox').selectOption('install');
  const repo = page.getByLabel('GitHub owner/repository');
  await repo.fill('test/foo; echo unsafe');
  await expect(page.getByRole('button', { name: 'Copy generated command' })).toHaveCount(0);
  await repo.fill('example/Project');
  await page.getByLabel('Exact release tag').fill('v2.1.0');
  await page.getByLabel('Use the ARM64 filename').check();
  await expect(page.locator('.panel code').first()).toHaveText("./shiraz-aarch64 store install example/Project --version 'v2.1.0'");
  expect(requests).toEqual([]);
});

test('release search and version pages point to their own GitHub assets and log', async ({ page, request }) => {
  await page.goto('/releases/');
  const rows = page.locator('.row-list li');
  const count = await rows.count();
  if (!count) {
    await expect(page.getByText('Browse releases on GitHub')).toBeVisible();
    return;
  }
  const first = rows.first().locator('.version a');
  const tag = await first.innerText();
  await page.getByLabel('Search releases').fill('unknown.version');
  await expect(page.getByRole('status')).toContainText('0 versions');
  await page.getByRole('button', { name: 'Clear search' }).click();
  await expect(rows).toHaveCount(count);
  await first.click();
  await expect(page).toHaveURL('/releases/' + tag + '/');
  await expect(page.getByRole('heading', { name: tag, level: 1, exact: true })).toBeVisible();
  const sitemap = await request.get('/releases/sitemap.xml');
  expect(await sitemap.text()).toContain('https://shiraz.foo/releases/' + tag + '/');
  for (const link of await page.locator('a.filename').all()) {
    const name = await link.textContent();
    await expect(link).toHaveAttribute('href', 'https://github.com/spectre-oss/shiraz/releases/download/' + tag + '/' + encodeURIComponent(name));
  }
  const log = page.getByRole('link', { name: 'Build log', exact: true });
  if (await log.count()) await expect(log).toHaveAttribute('href', /^https:\/\/github\.com\/spectre-oss\/shiraz\/actions\/runs\/\d+$/);
  const cli = page.getByRole('region', { name: 'Standalone downloads' });
  if (await cli.getByText('Verify and run').count()) {
    await cli.getByText('Verify and run').click();
    const architecture = cli.getByLabel('Architecture');
    const downloads = cli.locator('.platform a.button');
    for (const link of await downloads.all()) {
      const binary = (await link.getAttribute('href')).split('/').pop();
      if (await architecture.count()) await architecture.selectOption({ label: binary === 'shiraz' ? 'x86_64' : 'ARM64 (aarch64)' });
      await expect(cli.locator('.command code')).toHaveText('sha256sum -c ' + binary + '.sha256 && chmod +x ' + binary + ' && ./' + binary + ' --help');
      await expect(cli.getByLabel('SHA-256 checksum for ' + binary, { exact: true })).toHaveAttribute('href', (await link.getAttribute('href')) + '.sha256');
    }
  }
  if (count > 1) {
    await page.getByRole('link', { name: /Older ·/ }).click();
    await expect(page.getByRole('link', { name: 'Newer · ' + tag })).toBeVisible();
  }
});

test('mobile links and Escape work before scripts load', async ({ browser, baseURL }) => {
  const page = await browser.newPage({ baseURL, javaScriptEnabled: false, viewport: { width: 320, height: 640 } });
  try {
    await page.goto('/releases/');
    const nav = page.getByRole('navigation', { name: 'Main navigation' });
    const trigger = nav.getByRole('button', { name: 'Menu' });
    const store = nav.getByRole('link', { name: 'Store' });
    await trigger.click();
    await expect(store).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(store).not.toBeVisible();
    await expect(trigger).toBeFocused();
    await trigger.click();
    await store.click();
    await expect(page).toHaveURL('/store/');
  } finally {
    await page.close();
  }
});

test('mobile menu reaches storage and closes with Escape', async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 720 });
  await page.goto('/');
  const nav = page.getByRole('navigation', { name: 'Main navigation' });
  await nav.getByRole('button', { name: 'Menu' }).click();
  await expect(nav.getByRole('link', { name: 'Storage' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(nav.getByRole('link', { name: 'Storage' })).not.toBeVisible();
  await nav.getByRole('button', { name: 'Menu' }).click();
  await page.setViewportSize({ width: 1280, height: 720 });
  await expect(nav.getByRole('button', { name: 'Menu' })).not.toBeVisible();
  await expect(nav.locator(':popover-open')).toHaveCount(0);
  await page.setViewportSize({ width: 320, height: 720 });
  await nav.getByRole('button', { name: 'Menu' }).click();
  await nav.getByRole('link', { name: 'Storage' }).click();
  await expect(page.getByRole('heading', { name: 'App data and logs' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Camera and voice' })).toBeVisible();
  for (const key of ['DATA', 'STATE', 'CACHE', 'CONFIG']) await expect(page.getByText('XDG_' + key + '_HOME', { exact: true })).toBeVisible();
});

for (const path of ['/releases/', '/store/', '/storage/']) {
  test(path + ' is accessible and fits small windows', async ({ page }) => {
    await page.goto(path);
    await page.addScriptTag({ path: require.resolve('axe-core/axe.min.js') });
    for (const width of [1280, 390, 320]) {
      await page.setViewportSize({ width, height: 820 });
      await page.evaluate(() => document.fonts.ready);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
      const issues = await page.evaluate(async () =>
        (await window.axe.run(document, { runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'] } })).violations.map(v => [v.id, v.nodes[0].target])
      );
      expect(issues).toEqual([]);
    }
  });
}
