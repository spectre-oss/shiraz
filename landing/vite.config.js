// SPDX-License-Identifier: GPL-3.0-only
import { sveltekit } from '@sveltejs/kit/vite';
import adapter from '@sveltejs/adapter-static';
import { defineConfig } from 'vite';
import { existsSync, readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';

export default defineConfig(() => {
  // These assets also ship with fixed filenames in the offline kit. A
  // changed file must get a fresh CDN URL even if VERSION has not bumped yet.
  const asset = name => {
    const file = new URL('./static/' + name, import.meta.url);
    if (!existsSync(file)) return name; // svelte-kit sync can run before prebuild.
    const revision = createHash('sha256').update(readFileSync(file)).digest('hex').slice(0, 16);
    return name + '?v=' + revision;
  };
  const snapshot = new URL('./node_modules/.cache/shiraz/releases.json', import.meta.url);
  const { stars, archive } = existsSync(snapshot) ? JSON.parse(readFileSync(snapshot, 'utf8')) : { stars: null, archive: [] };
  const tag = archive[0]?.tag ?? null;
  // prepare-assets.mjs has already checked these bytes, or left the files out.
  const media = JSON.parse(readFileSync(new URL('./src/lib/media.json', import.meta.url), 'utf8'));
  const film = [media.video, media.poster].every(({ file }) => existsSync(new URL(`./static/media/${file}`, import.meta.url)));
  return {
    define: {
      __SHIRAZ_CLIENT_ASSETS__: JSON.stringify({
        serviceWorker: asset('sw.js'),
        inspector: asset('shiraz-assemble.wasm'),
        go: asset('wasm_exec.js'),
        kernel: asset('unkernel/unkernel.wasm'),
        virgl: asset('unkernel/virgl.mjs'),
        virglWasm: asset('unkernel/virgl.wasm')
      }),
      __SHIRAZ_VERSION__: JSON.stringify(readFileSync(new URL('../VERSION', import.meta.url), 'utf8').trim()),
      __SHIRAZ_STARS__: JSON.stringify(stars),
      __SHIRAZ_RELEASE_TAG__: JSON.stringify(tag),
      __SHIRAZ_RELEASES__: JSON.stringify(archive),
      __SHIRAZ_FILM__: JSON.stringify(film)
    },
    plugins: [
      sveltekit({
        adapter: adapter({ fallback: '404.html' }),
        paths: { base: process.env.BASE_PATH === '/shiraz' ? '' : process.env.BASE_PATH || '' }
      })
    ]
  };
});
