// SPDX-License-Identifier: GPL-3.0-only
import { readFileSync, existsSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
const root = fileURLToPath(new URL('../../', import.meta.url));
const data = JSON.parse(readFileSync(`${root}landing/src/lib/compatibility.json`, 'utf8'));
if (data.schemaVersion !== 1 || !Array.isArray(data.applications)) throw Error('Invalid compatibility catalog');
const ids = new Set();
for (const app of data.applications) {
  for (const key of ['id','name','framework','status','observed','limitations','source']) {
    if (typeof app[key] !== 'string' || !app[key].trim()) throw Error(`Missing ${key} in compatibility record`);
  }
  if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(app.id) || ids.has(app.id)) throw Error(`Invalid or duplicate app id: ${app.id}`);
  ids.add(app.id);
  if (!['Partial','Blocked','Historical'].includes(app.status)) throw Error(`Unsupported status: ${app.status}`);
  const source = resolve(root, 'docs', app.source);
  if (!source.startsWith(resolve(root,'docs') + '/') || !source.endsWith('.md') || !existsSync(source)) throw Error(`Invalid evidence source: ${app.source}`);
}
console.log(`Validated ${ids.size} compatibility records`);

const inventory = JSON.parse(readFileSync(`${root}landing/src/lib/android-inventory.json`, 'utf8'));
const support = JSON.parse(readFileSync(`${root}landing/src/lib/android-support.json`, 'utf8'));
const integer = n => Number.isSafeInteger(n) && n >= 0;
if (inventory.schemaVersion !== 1 || !/^\d{4}-\d{2}-\d{2}$/.test(inventory.updated) || !/^[a-f0-9]{40}$/.test(inventory.sourceCommit)) throw Error('Invalid inventory provenance');
const classes = inventory.inventory;
if (classes.apiLevel !== 35 || !/^[a-f0-9]{64}$/.test(classes.referenceJarSha256) || !integer(classes.present) || !integer(classes.reference) || !classes.reference || classes.present > classes.reference) throw Error('Invalid class inventory');
const packages = new Set();
for (const row of classes.packages) {
  if (packages.has(row.package) || !/^android(?:\.[a-zA-Z0-9_]+)*$/.test(row.package) || !integer(row.present) || !integer(row.reference) || row.present > row.reference) throw Error('Invalid class package counts');
  packages.add(row.package);
}
for (const key of ['present','reference']) if (classes.packages.reduce((sum,row) => sum + row[key],0) !== classes[key]) throw Error('Class inventory totals disagree');
const planned = inventory.probeCatalog;
const plannedNames = new Set(); let plannedTotal = 0;
for (const row of planned.categories) {
  if (plannedNames.has(row.name) || !integer(row.automatic) || !integer(row.manual)) throw Error('Invalid planned assertion counts');
  plannedNames.add(row.name); plannedTotal += row.automatic + row.manual;
}
if (!integer(planned.total) || plannedTotal !== planned.total) throw Error('Planned assertion totals disagree');
// The static website can publish a versioned snapshot without the runtime tree.
const catalogPath = `${root}tests/api-probe/catalog.json`;
if (existsSync(catalogPath)) {
  const definitions = JSON.parse(readFileSync(catalogPath, 'utf8'));
  const categories = new Map();
  for (const item of definitions) {
    if (!['automatic','manual'].includes(item.mode)) throw Error('Invalid probe mode');
    const row = categories.get(item.category) || {name:item.category,automatic:0,manual:0};
    row[item.mode]++; categories.set(item.category,row);
  }
  const expected = [...categories.values()].sort((a,b)=>a.name.localeCompare(b.name));
  if (planned.total !== definitions.length || JSON.stringify(expected) !== JSON.stringify(planned.categories)) throw Error('Probe catalog changed: run make landing-compatibility-data');
}
if (support.schemaVersion !== 1 || !Array.isArray(support.areas) || !support.areas.length) throw Error('Missing subsystem support notes');
const areaIds = new Set();
for (const area of support.areas) {
  for (const key of ['id','name','scope','status','verification','notes','evidence']) if (typeof area[key] !== 'string' || !area[key].trim()) throw Error(`Missing subsystem ${key}`);
  if (!/^[a-z0-9-]+$/.test(area.id) || areaIds.has(area.id) || !['Partial','Unsupported','Unverified'].includes(area.status)) throw Error('Invalid subsystem identity/status');
  areaIds.add(area.id);
  const file = resolve(root,area.evidence);
  if (!/^(docs|java|native|tests)\//.test(area.evidence) || !file.startsWith(root) || (area.evidence.startsWith('docs/') && !existsSync(file))) throw Error('Invalid subsystem evidence path');
}
const snapshot = inventory.probeSnapshot;
if (snapshot) {
  const allowed = ['label','suiteVersion','suiteFingerprint','catalogSize','host','note','categories'];
  if (Object.keys(snapshot).some(key=>!allowed.includes(key)) || !/^[a-f0-9]{64}$/.test(snapshot.suiteFingerprint) || !integer(snapshot.catalogSize)) throw Error('Invalid or unsanitized probe snapshot');
  const states = ['PASS','FAIL','UNSUPPORTED','SKIPPED','TIMEOUT','NOT_RUN'];
  const names = new Set(); let total = 0;
  for (const row of snapshot.categories) {
    if (Object.keys(row).sort().join(',') !== 'counts,name' || names.has(row.name) || Object.keys(row.counts).length !== states.length || states.some(state=>!integer(row.counts[state]))) throw Error('Invalid recorded assertion counts');
    names.add(row.name); total += states.reduce((sum,state)=>sum+row.counts[state],0);
  }
  if (total !== snapshot.catalogSize) throw Error('Recorded assertions do not sum to the snapshot catalog');
}
const ndk = JSON.parse(readFileSync(`${root}landing/src/lib/ndk-inventory.json`, 'utf8'));
if (
  ndk.schemaVersion !== 1 ||
  !/^\d{4}-\d{2}-\d{2}$/.test(ndk.updated) ||
  ndk.apiLevel !== 35 ||
  !integer(ndk.librariesPresent) ||
  !integer(ndk.librariesTotal) ||
  !ndk.librariesTotal ||
  ndk.librariesPresent > ndk.librariesTotal ||
  !integer(ndk.symbolsPresent) ||
  !integer(ndk.symbolsReference) ||
  !ndk.symbolsReference ||
  ndk.symbolsPresent > ndk.symbolsReference ||
  !Array.isArray(ndk.libraries) ||
  ndk.libraries.length !== ndk.librariesTotal
) {
  throw Error('Invalid NDK inventory');
}
const ndkLibs = new Set();
for (const row of ndk.libraries) {
  if (
    ndkLibs.has(row.library) ||
    !/^lib[a-zA-Z0-9_]+\.so$/.test(row.library) ||
    !integer(row.present) ||
    !integer(row.reference) ||
    !row.reference ||
    row.present > row.reference ||
    !Array.isArray(row.families) ||
    !row.families.length
  ) {
    throw Error(`Invalid NDK library row: ${row.library}`);
  }
  ndkLibs.add(row.library);
}
if (
  ndk.libraries.reduce((sum, row) => sum + row.present, 0) !== ndk.symbolsPresent ||
  ndk.libraries.reduce((sum, row) => sum + row.reference, 0) !== ndk.symbolsReference
) {
  throw Error('NDK inventory totals disagree');
}
const hosts = JSON.parse(readFileSync(`${root}landing/src/lib/host-platforms.json`, 'utf8'));
if (
  hosts.schemaVersion !== 1 ||
  !/^\d{4}-\d{2}-\d{2}$/.test(hosts.updated) ||
  typeof hosts.note !== 'string' ||
  !hosts.note.trim() ||
  !Array.isArray(hosts.platforms) ||
  hosts.platforms.length < 3 ||
  !Array.isArray(hosts.layers) ||
  !hosts.layers.length
) {
  throw Error('Invalid host platforms matrix');
}
const hostIds = new Set();
for (const platform of hosts.platforms) {
  for (const key of ['id', 'name', 'architectures', 'maturity', 'summary', 'evidence']) {
    if (typeof platform[key] !== 'string' || !platform[key].trim()) throw Error(`Missing host platform ${key}`);
  }
  if (!/^[a-z0-9-]+$/.test(platform.id) || hostIds.has(platform.id)) throw Error(`Invalid host platform id: ${platform.id}`);
  hostIds.add(platform.id);
  const file = resolve(root, platform.evidence);
  if (!platform.evidence.startsWith('docs/') || !file.startsWith(root) || !existsSync(file)) {
    throw Error(`Invalid host platform evidence path: ${platform.evidence}`);
  }
  const prog = platform.progress;
  if (
    !prog ||
    typeof prog.label !== 'string' ||
    !prog.label.trim() ||
    typeof prog.note !== 'string' ||
    !prog.note.trim() ||
    !integer(prog.verified) ||
    !integer(prog.partial) ||
    !integer(prog.open) ||
    prog.verified + prog.partial + prog.open === 0 ||
    !Array.isArray(prog.areas) ||
    !prog.areas.length
  ) {
    throw Error(`Invalid host platform progress: ${platform.id}`);
  }
  let vSum = 0;
  let pSum = 0;
  let oSum = 0;
  for (const area of prog.areas) {
    if (typeof area.name !== 'string' || !area.name.trim() || !integer(area.verified) || !integer(area.partial) || !integer(area.open) || area.verified + area.partial + area.open === 0) {
      throw Error(`Invalid host platform progress area in ${platform.id}`);
    }
    vSum += area.verified;
    pSum += area.partial;
    oSum += area.open;
  }
  if (vSum !== prog.verified || pSum !== prog.partial || oSum !== prog.open) {
    throw Error(`Host platform progress area totals disagree for ${platform.id}`);
  }
}
const layerIds = new Set();
const layerStates = new Set(['ready', 'partial', 'progress']);
for (const row of hosts.layers) {
  for (const key of ['id', 'layer', 'linux', 'macos', 'windows']) {
    if (typeof row[key] !== 'string' || !row[key].trim()) throw Error(`Missing host matrix ${key}`);
  }
  if (!row.status || !['linux', 'macos', 'windows'].every(os => layerStates.has(row.status[os]))) {
    throw Error(`Invalid host matrix status for ${row.id}`);
  }
  if (!/^[a-z0-9-]+$/.test(row.id) || layerIds.has(row.id)) throw Error(`Invalid host matrix layer id: ${row.id}`);
  layerIds.add(row.id);
}
console.log(
  `Validated ${support.areas.length} subsystem notes, ${hosts.platforms.length} host platforms (${hosts.layers.length} layers), ${classes.reference} reference classes, ${ndk.librariesTotal} NDK libraries (${ndk.symbolsPresent}/${ndk.symbolsReference} symbols) and ${planned.total} planned assertions`
);

// Verify SEO, GEO and AEO static discovery assets.
const robots = readFileSync(`${root}landing/static/robots.txt`, 'utf8');
if (!robots.includes('Sitemap: https://shiraz.foo/sitemap.xml')) throw Error('robots.txt missing canonical Sitemap directive');
const sitemap = readFileSync(`${root}landing/static/sitemap.xml`, 'utf8');
for (const loc of ['https://shiraz.foo/', 'https://shiraz.foo/compatibility/', 'https://shiraz.foo/compare/', 'https://shiraz.foo/store/', 'https://shiraz.foo/storage/', 'https://shiraz.foo/releases/']) {
  if (!sitemap.includes(`<loc>${loc}</loc>`)) throw Error(`sitemap.xml missing ${loc}`);
}
if (!/<lastmod>\d{4}-\d{2}-\d{2}<\/lastmod>/.test(sitemap)) throw Error('sitemap.xml missing ISO lastmod dates');
for (const manifestFile of ['manifest.webmanifest', 'run-manifest.webmanifest']) {
  const manifest = JSON.parse(readFileSync(`${root}landing/static/${manifestFile}`, 'utf8'));
  if (
    !manifest.name ||
    !manifest.short_name ||
    manifest.display !== 'standalone' ||
    !manifest.start_url ||
    !Array.isArray(manifest.icons) ||
    manifest.icons.length < 2 ||
    !Array.isArray(manifest.file_handlers) ||
    !manifest.file_handlers.length
  ) {
    throw Error(`Invalid web app manifest: ${manifestFile}`);
  }
}
if (!existsSync(`${root}landing/static/sw.js`)) throw Error('Missing PWA service worker sw.js');
for (const file of ['llms.txt', 'llms-full.txt']) {
  const text = readFileSync(`${root}landing/static/${file}`, 'utf8');
  if (!text.startsWith('# Shiraz\n') || !text.includes('4,445') || !text.includes('887')) throw Error(`Invalid or stale ${file}`);
}
console.log('Validated SEO/GEO/AEO assets (robots.txt, sitemap.xml, manifest.webmanifest, llms.txt, llms-full.txt)');
