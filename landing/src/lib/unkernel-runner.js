// SPDX-License-Identifier: GPL-3.0-only
// Client-side browser Android APK runner powered by Shiraz (aarch64 Linux runtime)
// running inside pithings/unkernel (Linux 7.3 + kwemu aarch64 on WebAssembly).
// Nothing is uploaded: the APK stays in browser memory and runs locally.

import { followDisplay } from './runner-display.js';
import { finishWithin, launchActivity } from './runner-activity.js';

let unkernelPromise = null;
function loadUnkernel() {
  unkernelPromise ??= import('unkernel/web').catch(error => {
    unkernelPromise = null;
    throw error;
  });
  return unkernelPromise;
}

export const DATA_DISK_NAME = 'shiraz-data';
export const DATA_DISK_VERSION = 'v1';
const OPFS_SNAPSHOT_DIR = 'shiraz-vm-snapshots';
const SNAPSHOT_SCHEMA = 'v2';

const encoder = new TextEncoder();
const decoder = new TextDecoder();

// Only reuse a mounted VM for the same APK, runtime and settings.
let warmPool = null;

/** Check whether this browser supports WebAssembly JSPI required by unkernel. */
export async function checkBrowserSupport() {
  const { checkSupport } = await loadUnkernel();
  return await checkSupport();
}

/** Report Cross-Origin Isolation / SMP multi-core capability for this tab. */
export function getIsolationCapabilities() {
  const isolated = Boolean(globalThis.crossOriginIsolated);
  const sab = typeof SharedArrayBuffer === 'function';
  const cores = Math.max(1, Number(globalThis.navigator?.hardwareConcurrency) || 1);
  const smpReady = isolated && sab;
  const recommendedCpus = smpReady ? Math.min(4, Math.max(1, Math.floor(cores / 2))) : 1;
  return { isolated, sharedArrayBuffer: sab, hardwareConcurrency: cores, smpReady, recommendedCpus };
}

/** Resolve effective vCPU count given user preference and worker/isolation availability. */
export function resolveCpuCount(cpuSetting, useWorker) {
  if (!useWorker) return 1;
  const caps = getIsolationCapabilities();
  if (!caps.smpReady) return 1;
  if (cpuSetting === 'auto' || cpuSetting === undefined || cpuSetting === null) {
    return caps.recommendedCpus;
  }
  const parsed = Number.parseInt(String(cpuSetting), 10);
  if (!Number.isFinite(parsed) || parsed <= 1) return 1;
  return Math.min(4, Math.max(1, parsed));
}

// The published EROFS packs startup libraries near the front of the disk.
// Coalesce the first reads on fast links. Keep metered, unknown, low-memory
// and custom images on demand, without fetching a speculative prefix.
export function runtimeReadPlan(source, { connection, deviceMemory } = navigator) {
  const mib = 1024 * 1024;
  const demand = { chunkSize: mib / 4, prefetch: false };
  if (
    source.format !== 'erofs' || !(source.size >= 80 * mib) ||
    !connection || connection.saveData ||
    (connection.effectiveType && connection.effectiveType !== '4g') ||
    !(connection.downlink >= 5) || (deviceMemory && deviceMemory < 4)
  ) return demand;
  return connection.downlink >= 10
    ? { chunkSize: mib / 2, prefetch: 64 * mib }
    : { chunkSize: mib / 4, prefetch: 36 * mib };
}

// GitHub Pages derives ETags from the deployment time. Cached and fresh
// ranges of the very same release can therefore have different ETags.
// Only the site's immutable, versioned disk can use the release identity.
// unkernel still checks the requested offsets and total size on each read.
export function publishedDiskIdentity(source, url, origin) {
  const { version, sha256, size, format } = source;
  const ext = format === 'erofs' ? 'erofs' : format === 'ext4' ? 'img' : '';
  if (
    !ext || !/^\d+\.\d+\.\d+$/.test(version) || !/^[a-f0-9]{64}$/.test(sha256) ||
    !Number.isSafeInteger(size) || size <= 0 ||
    !['http:', 'https:'].includes(url.protocol) || url.origin !== origin ||
    url.username || url.password || url.search || url.hash ||
    !url.pathname.endsWith(`/base/Shiraz-Browser-Runtime-${version}-aarch64.${ext}`)
  ) return {};
  return { ignoreValidator: true, sha256 };
}

function semverAtLeast(version, major, minor, patch = 0) {
  const match = /^(\d+)\.(\d+)\.(\d+)$/.exec(String(version || ''));
  if (!match) return false;
  const [a, b, c] = [Number(match[1]), Number(match[2]), Number(match[3])];
  if (a !== major) return a > major;
  if (b !== minor) return b > minor;
  return c >= patch;
}

/** True when a runtime source is known to include direct /dev/fb0 presentation support. */
export function runtimeSupportsDirectFb(runtimeSource) {
  if (!runtimeSource) return false;
  if (Array.isArray(runtimeSource.features) && runtimeSource.features.includes('fb0')) {
    return true;
  }
  return semverAtLeast(runtimeSource.version, 0, 367, 0);
}

/**
 * Decode a binary P6 PPM buffer directly into a reusable RGBA ImageData-compatible buffer.
 * Returns null if the buffer is incomplete or malformed.
 */
export function decodePpmToRgba(bytes, reuseBuffer) {
  if (!bytes || bytes.length < 11 || bytes[0] !== 0x50 || bytes[1] !== 0x36) return null;
  let offset = 2;
  const tokens = [];
  while (tokens.length < 3 && offset < bytes.length) {
    while (offset < bytes.length && bytes[offset] <= 0x20) offset++;
    if (offset < bytes.length && bytes[offset] === 0x23) {
      while (offset < bytes.length && bytes[offset] !== 0x0a) offset++;
      continue;
    }
    const start = offset;
    while (offset < bytes.length && bytes[offset] > 0x20 && bytes[offset] !== 0x23) offset++;
    if (offset === start) return null;
    tokens.push(decoder.decode(bytes.subarray(start, offset)));
  }
  if (tokens.length !== 3) return null;
  // Exactly one whitespace separator byte follows maxval in P6 PPM.
  if (offset >= bytes.length || bytes[offset] > 0x20) return null;
  offset++;
  const width = Number.parseInt(tokens[0], 10);
  const height = Number.parseInt(tokens[1], 10);
  const maxVal = Number.parseInt(tokens[2], 10);
  if (!Number.isSafeInteger(width) || !Number.isSafeInteger(height) || width < 1 || height < 1 || maxVal !== 255) {
    return null;
  }
  const pixelCount = width * height;
  if (offset + pixelCount * 3 > bytes.length) return null;
  const rgba =
    reuseBuffer && reuseBuffer.length === pixelCount * 4
      ? reuseBuffer
      : new Uint8ClampedArray(pixelCount * 4);
  for (let i = 0, s = offset, d = 0; i < pixelCount; i++, s += 3, d += 4) {
    rgba[d] = bytes[s];
    rgba[d + 1] = bytes[s + 1];
    rgba[d + 2] = bytes[s + 2];
    rgba[d + 3] = 255;
  }
  return { width, height, data: rgba };
}

// A local object URL lets the kernel worker read ranges without copying the
// image through the UI thread. Probe a two-byte Blob first. Browsers without
// support keep the read-only sliced File adapter.
let rangeSupport;
export function localDiskWorkerSupported() {
  rangeSupport ??= (async () => {
    let url;
    try {
      url = URL.createObjectURL(new Blob(['ab']));
      const response = await fetch(url, { headers: { range: 'bytes=1-1' } });
      return response.status === 206 && response.headers.get('content-range') === 'bytes 1-1/2' &&
        await response.text() === 'b';
    } catch {
      return false;
    } finally {
      if (url) URL.revokeObjectURL(url);
    }
  })();
  return rangeSupport;
}

/**
 * Wrap a local browser File/Blob as a read-only unkernel BlockDevice.
 * Only the 4 KiB sectors actually read by Linux/ART are sliced from the File.
 */
export function createBlobBlockDevice(file, readOnlyFlag = 1) {
  const alignedSize = Math.floor(file.size / 512) * 512;
  return {
    size: alignedSize,
    blockSize: 4096,
    flags: readOnlyFlag,
    readOnly: true,
    async read(off, views) {
      let total = 0;
      for (const view of views) total += view.length;
      const chunk = new Uint8Array(await file.slice(off, off + total).arrayBuffer());
      let cursor = 0;
      for (const view of views) {
        const end = Math.min(cursor + view.length, chunk.length);
        if (end > cursor) view.set(chunk.subarray(cursor, end));
        if (end - cursor < view.length) view.fill(0, end - cursor);
        cursor += view.length;
      }
    },
    write() {
      throw new Error('Read-only runtime disk');
    }
  };
}

async function sha256Hex(bytes) {
  const digest = await crypto.subtle.digest('SHA-256', bytes);
  return [...new Uint8Array(digest)].map(b => b.toString(16).padStart(2, '0')).join('');
}

// Compile the browser kernel while Go inspects the APK. The result can be
// cloned to new workers without downloading or compiling again on restart.
let kernelCache;
export function prepareKernel(base, cpuCount, signal, onProgress) {
  const smp = cpuCount > 1;
  const url = new URL(`${base}/${__SHIRAZ_CLIENT_ASSETS__.kernel}`, location.href).href;
  if (kernelCache?.url === url && kernelCache.smp === smp && !kernelCache.signal?.aborted) {
    return kernelCache.promise;
  }
  const promise = loadUnkernel().then(({ loadKernelModule }) => {
    signal.throwIfAborted();
    return loadKernelModule(url, { smp, signal, onProgress });
  });
  kernelCache = { url, smp, promise, signal };
  promise.then(() => {
    if (kernelCache?.promise === promise) kernelCache.signal = null;
  }, () => {
    if (kernelCache?.promise === promise) kernelCache = null;
  });
  return promise;
}

/** Resolve a DOM KeyboardEvent into a Shiraz SHIRAZ_LIVE_INPUT command line, if supported. */
export function keyboardEventToLiveCommands(event, isDown) {
  if (event.isComposing || event.ctrlKey || event.metaKey || event.altKey) return [];
  const special = {
    Escape: 'Escape',
    Enter: 'Return',
    Backspace: 'Backspace',
    Delete: 'Delete',
    ArrowUp: 'Up',
    ArrowDown: 'Down',
    ArrowLeft: 'Left',
    ArrowRight: 'Right',
    Home: 'Home',
    End: 'End',
    PageUp: 'PageUp',
    PageDown: 'PageDown',
    ' ': 'Space'
  };
  const sdlName = Object.hasOwn(special, event.key) && special[event.key];
  if (sdlName) {
    return [`${isDown ? 'keydown' : 'keyup'} "${sdlName}"`];
  }
  // The writer supplies the newline. A second one is an empty command
  // that terminates the guest input parser. Leave Tab for browser focus.
  if (isDown && typeof event.key === 'string' && /^[^\p{Cc}\p{Cs}]$/u.test(event.key)) {
    const escaped = event.key.replaceAll('\\', '\\\\').replaceAll('"', '\\"');
    return [`text "${escaped}"`];
  }
  return [];
}

// --- OPFS Warm VM Snapshot storage (strictly local, zero telemetry) ---

async function openSnapshotDir(create = false) {
  if (typeof navigator === 'undefined' || typeof navigator.storage?.getDirectory !== 'function') {
    return null;
  }
  try {
    const root = await navigator.storage.getDirectory();
    return await root.getDirectoryHandle(OPFS_SNAPSHOT_DIR, { create });
  } catch {
    return null;
  }
}

async function makeSnapshotFilename(descriptor) {
  const hex = await sha256Hex(encoder.encode(JSON.stringify(descriptor)));
  return `vm-${SNAPSHOT_SCHEMA}-${hex.slice(0, 24)}.snap`;
}

async function loadOpfsSnapshot(filename) {
  const dir = await openSnapshotDir(false);
  if (!dir) return null;
  try {
    const handle = await dir.getFileHandle(filename);
    const file = await handle.getFile();
    if (!file || file.size < 64) return null;
    return new Uint8Array(await file.arrayBuffer());
  } catch {
    return null;
  }
}

async function deleteOpfsSnapshot(filename) {
  const dir = await openSnapshotDir(false);
  if (!dir) return;
  try {
    await dir.removeEntry(filename);
  } catch {
    // Ignore missing entry.
  }
}

async function saveOpfsSnapshot(filename, bytes) {
  const dir = await openSnapshotDir(true);
  if (!dir) return false;
  try {
    // Keep only the current snapshot so OPFS storage remains bounded.
    if (typeof dir.keys === 'function') {
      for await (const name of dir.keys()) {
        if (name !== filename) {
          await dir.removeEntry(name).catch(() => {});
        }
      }
    }
    const handle = await dir.getFileHandle(filename, { create: true });
    const writable = await handle.createWritable();
    await writable.write(bytes);
    await writable.close();
    return true;
  } catch {
    return false;
  }
}

/** Remove all locally stored OPFS warm VM snapshots. */
export async function clearVmSnapshots() {
  if (typeof navigator === 'undefined' || typeof navigator.storage?.getDirectory !== 'function') {
    return;
  }
  try {
    const root = await navigator.storage.getDirectory();
    await root.removeEntry(OPFS_SNAPSHOT_DIR, { recursive: true });
  } catch {
    // Ignore if directory does not exist.
  }
}

async function clearServiceWorkerBlockCache() {
  if (typeof caches !== 'undefined') {
    await caches.delete('shiraz-runtime-blocks-v1').catch(() => {});
  }
  if (typeof navigator !== 'undefined' && navigator.serviceWorker?.controller) {
    try {
      navigator.serviceWorker.controller.postMessage({ type: 'CLEAR_RUNTIME_CACHE' });
    } catch {
      // Ignore if controller is not ready.
    }
  }
}

// The IndexedDB data disk requires a single writer, including during
// snapshot restore and clear. Release the lock when the worker goes away.
function lockDataDisk() {
  if (!navigator.locks) return Promise.resolve(() => {});
  return new Promise((resolve, reject) => {
    navigator.locks.request(DATA_DISK_NAME, { ifAvailable: true }, lock => {
      if (!lock) {
        reject(new Error('Shiraz app storage is in use. Close the other runner tab or turn off persistence.'));
        return;
      }
      return new Promise(release => resolve(release));
    }).catch(reject);
  });
}

async function disposePool(pool) {
  if (!pool) return;
  if (pool === warmPool) warmPool = null;
  pool.alive = false;
  pool.display?.stop();
  pool.display = null;
  pool.onExit = null;
  try {
    pool.vm?.stop();
    if (pool.vm) await finishWithin(pool.vm.exited, 1200);
  } finally {
    if (pool.diskUrl) URL.revokeObjectURL(pool.diskUrl);
    pool.diskUrl = null;
    pool.unlock?.();
    pool.unlock = null;
    // Some browsers reject close() on an already closed AudioContext.
    try {
      await pool.audio?.close?.();
    } catch {
      // The VM and its storage have already been released.
    }
  }
}

export function disposeWarmVm() {
  return disposePool(warmPool);
}

export async function clearPersistentStorage() {
  await disposeWarmVm();
  const { resetDataDisk } = await loadUnkernel();
  const release = await lockDataDisk();
  try {
    await Promise.all([
      resetDataDisk({ name: DATA_DISK_NAME, version: DATA_DISK_VERSION }),
      clearVmSnapshots(),
      clearServiceWorkerBlockCache()
    ]);
  } finally {
    release();
  }
}

/** Stream arbitrary bytes into a guest path via sh stdin (requires zero 9p mounts). */
async function writeGuestFile(vm, guestPath, bytes) {
  const data = typeof bytes === 'string' ? encoder.encode(bytes) : bytes;
  const proc = await vm.spawn('sh', ['-c', 'cat > "$1"', '--', guestPath], { pty: false });
  proc.stdout.cancel().catch(() => {});
  proc.stderr.cancel().catch(() => {});
  const writer = proc.stdin.getWriter();
  const CHUNK = 256 * 1024;
  try {
    for (let offset = 0; offset < data.byteLength; offset += CHUNK) {
      await writer.write(data.subarray(offset, Math.min(offset + CHUNK, data.byteLength)));
    }
    await writer.close();
  } catch (error) {
    writer.abort().catch(() => {});
    throw error;
  }
  const ended = await proc.ended;
  if (ended.code !== 0) {
    throw new Error(`Failed staging ${guestPath} inside guest (exit ${ended.code})`);
  }
}

/** Probe mounted Shiraz runtime capabilities inside the guest (fast single exec). */
async function probeGuestRuntimeCapabilities(vm, knownFb) {
  const probe = await vm.exec('sh', [
    '-c',
    `
AOT=0
if [ -f /opt/shiraz/usr/art/framework/arm64/boot.art ] && [ -f /opt/shiraz/usr/share/shiraz/oat/arm64/shiraz-framework.odex ]; then
  AOT=1
elif [ -f /tmp/shiraz/usr/art/framework/arm64/boot.art ] && [ -f /tmp/shiraz/usr/share/shiraz/oat/arm64/shiraz-framework.odex ]; then
  AOT=1
fi
if [ -f /tmp/shiraz/shiraz-browser-features ]; then
  cat /tmp/shiraz/shiraz-browser-features
else
  # Older disks and AppImages predate the build-time feature list.
  if [ "${knownFb ? '1' : '0'}" = 1 ] || grep -Fqa SHIRAZ_PRESENT_FB /tmp/shiraz/usr/lib/libshiraz-jni.so 2>/dev/null; then
    echo FB=1
  fi
  if grep -Fqa SHIRAZ_ART_INIT_HEAP_MB /tmp/shiraz/usr/bin/shiraz-app 2>/dev/null; then
    echo AOT_MODE=1
  fi
  if grep -Fqa SHIRAZ_BROWSER_RUNTIME /tmp/shiraz/usr/bin/shiraz-app 2>/dev/null; then
    echo CONSOLE=1
  fi
fi
DRI=0
if [ -f /tmp/shiraz/usr/lib/swrast_dri.so ] || [ -f /tmp/shiraz/usr/lib/dri/virtio_gpu_dri.so ]; then
  DRI=1
fi
echo "AOT=$AOT DRI=$DRI"
`
  ]);
  const text = probe.stdout || '';
  return {
    hasBootArt: text.includes('AOT=1'),
    hasDirectFb: text.includes('FB=1'),
    hasAotLauncher: text.includes('AOT_MODE=1'),
    hasMesaDri: text.includes('DRI=1'),
    directConsole: text.includes('CONSOLE=1')
  };
}

/**
 * Boot (or reuse / OPFS-restore) unkernel + Shiraz aarch64 runtime entirely in the browser
 * and launch the prepared APK.
 *
 * Supported runtime sources:
 *   - { kind: 'http-image', url, format: 'erofs' | 'ext4', version?, sha256?, features? }
 *       Streams aligned byte ranges on demand inside a Web Worker (SW block-cached).
 *   - { kind: 'local-image', file, format: 'erofs' | 'ext4' }
 *       Reads a local File in the worker, falling back to BlobBlockDevice if needed.
 *   - { kind: 'http-appimage', url, sha256, size }
 *       Fallback for releases shipping only Shiraz-Browser-Base-*-aarch64.AppImage.
 *   - { kind: 'local-appimage', file }
 *       Fallback when the user selects a local Shiraz-Browser-Base-*-aarch64.AppImage.
 */
export async function startShirazBrowserSession(options) {
  const signal = options.signal ?? new AbortController().signal;
  signal.throwIfAborted();
  let owned;
  const abort = () => owned?.vm?.stop();
  signal.addEventListener('abort', abort, { once: true });
  try {
    const session = await openSession({ ...options, signal }, pool => { owned = pool; });
    signal.throwIfAborted();
    return session;
  } catch (error) {
    await disposePool(owned);
    throw error;
  } finally {
    signal.removeEventListener('abort', abort);
  }
}

async function openSession({
  signal,
  kernel,
  base,
  runtimeSource,
  apkBytes,
  prepared,
  width = 360,
  height = 640,
  artMode = 'auto',
  cpuCount = 'auto',
  memoryMiB = 768,
  persistData = true,
  enableSnapshot = true,
  precompileApk = false,
  enableGpu = false,
  enableAudio = true,
  onStage = () => {},
  onProgress = () => {},
  onFrame = () => {},
  onGpuDraw = null,
  onRuntimeInfo = () => {},
  onLog = () => {},
  onExit = () => {}
}, own) {
  const report = (step, label, detail = '', percent = null) => {
    onStage(detail || label);
    onProgress({ step, label, detail: detail || label, percent });
  };

  const {
    F_RO,
    MemoryFs,
    checkSupport,
    createAudioOut,
    createKernel,
    decodeSnapshot,
    encodeSnapshot
  } = await loadUnkernel();
  signal.throwIfAborted();
  const support = await checkSupport();
  signal.throwIfAborted();
  if (!support.ok) {
    throw new Error(`This browser cannot run unkernel yet: ${support.problems.join('; ')}`);
  }

  // Strictly same-origin unkernel & optional virgl WebGL2 renderer bundles.
  // We never connect to unkernel.dev or pass `net`, so zero telemetry occurs.
  const gl = {
    module: new URL(`${base}/${__SHIRAZ_CLIENT_ASSETS__.virgl}`, location.href).href,
    wasm: new URL(`${base}/${__SHIRAZ_CLIENT_ASSETS__.virglWasm}`, location.href).href
  };

  let useWorker = false;
  let runtimeMode = 'disk';
  let fsType = 'ext4';
  let runtimeId = '';
  const disks = [];

  if (runtimeSource.kind === 'http-image') {
    useWorker = true;
    fsType = runtimeSource.format === 'erofs' ? 'erofs' : 'ext4';
    const url = new URL(runtimeSource.url, window.location.href);
    const fullUrl = url.href;
    runtimeId = `http:${fullUrl}:${runtimeSource.sha256 || runtimeSource.version || ''}`;
    disks.push({
      kind: 'http',
      url: fullUrl,
      readOnly: true,
      ...publishedDiskIdentity(runtimeSource, url, window.location.origin),
      ...runtimeReadPlan(runtimeSource)
    });
  } else if (runtimeSource.kind === 'local-image') {
    useWorker = await localDiskWorkerSupported();
    fsType = runtimeSource.format === 'erofs' ? 'erofs' : 'ext4';
    runtimeId = `local:${runtimeSource.file.name}:${runtimeSource.file.size}:${runtimeSource.file.lastModified}`;
    if (!useWorker) disks.push(createBlobBlockDevice(runtimeSource.file, F_RO));
  } else if (runtimeSource.kind === 'http-appimage' || runtimeSource.kind === 'local-appimage') {
    runtimeMode = 'appimage';
    useWorker = true;
    runtimeId =
      runtimeSource.kind === 'local-appimage'
        ? `local-appimage:${runtimeSource.file.name}:${runtimeSource.file.size}:${runtimeSource.file.lastModified}`
        : `http-appimage:${runtimeSource.url}:${runtimeSource.sha256 || ''}`;
  } else {
    throw new Error('No Shiraz aarch64 runtime selected.');
  }

  if (persistData) {
    disks.push({
      kind: 'data',
      template: 'bundled',
      name: DATA_DISK_NAME,
      version: DATA_DISK_VERSION,
      mode: 'persistent'
    });
  }

  const effectiveMemoryMiB =
    runtimeMode === 'appimage' ? Math.max(memoryMiB, 1024) : Math.max(memoryMiB, 512);
  const effectiveCpus = resolveCpuCount(cpuCount, useWorker);
  const useZeroMounts = runtimeSource.kind === 'http-image' && runtimeSupportsDirectFb(runtimeSource);
  const canUseOpfsSnapshot = enableSnapshot && useZeroMounts && !enableGpu;

  const poolKey = JSON.stringify({
    runtimeId,
    effectiveMemoryMiB,
    effectiveCpus,
    persistData,
    enableGpu,
    enableAudio,
    useZeroMounts,
    apk: prepared.sha256
  });

  const snapshotFilename = canUseOpfsSnapshot
    ? await makeSnapshotFilename({
        runtimeId,
        effectiveMemoryMiB,
        effectiveCpus,
        persistData,
        enableAudio,
        apk: prepared.sha256
      })
    : null;

  signal.throwIfAborted();
  let bootKind = 'cold';
  let pool = warmPool;
  if (pool?.key === poolKey && pool.alive && pool.localFile === runtimeSource.file) {
    own(pool);
    bootKind = 'warm-reuse';
    report('mount', 'Reusing warm Linux VM', 'Reusing the running Linux kernel and mounted runtime…', 70);
    onLog('[unkernel] Reusing warm Linux VM.\n');
  } else {
    await disposeWarmVm();
    signal.throwIfAborted();
    pool = { key: poolKey, alive: true, localFile: runtimeSource.file };
    own(pool);
    if (useWorker && runtimeSource.kind === 'local-image') {
      pool.diskUrl = URL.createObjectURL(runtimeSource.file);
      disks.unshift({ kind: 'http', url: pool.diskUrl, readOnly: true, prefetch: false });
    }
    if (persistData) pool.unlock = await lockDataDisk();
    signal.throwIfAborted();
    let vm;
    let audio;
    let sessionFs;
    if (enableAudio) {
      try {
        audio = pool.audio = createAudioOut();
      } catch {
        audio = null;
      }
    }

    let mounts = undefined;
    if (!useZeroMounts) {
      sessionFs = new MemoryFs();
      mounts = { '/mnt/session': sessionFs };
    }

    if (runtimeMode === 'appimage') {
      report('kernel', 'Preparing Linux kernel', 'Loading aarch64 Shiraz base AppImage…', 18);
      let appImageBytes;
      if (runtimeSource.kind === 'local-appimage') {
        appImageBytes = new Uint8Array(await runtimeSource.file.arrayBuffer());
      } else {
        const resp = await fetch(runtimeSource.url, { signal });
        if (!resp.ok) throw new Error(`Runtime AppImage download failed: HTTP ${resp.status}`);
        const totalBytes = runtimeSource.size || Number(resp.headers.get('content-length') || 0);
        let buf;
        if (resp.body && totalBytes > 0) {
          const reader = resp.body.getReader();
          const chunks = [];
          let received = 0;
          for (;;) {
            const { done, value } = await reader.read();
            if (done) break;
            chunks.push(value);
            received += value.byteLength;
            const dlPct = Math.min(100, Math.round((100 * received) / totalBytes));
            report(
              'kernel',
              'Downloading Shiraz runtime',
              `Downloading aarch64 Shiraz base (${dlPct}%)…`,
              18 + Math.round(dlPct * 0.22)
            );
          }
          const merged = new Uint8Array(received);
          let offset = 0;
          for (const chunk of chunks) {
            merged.set(chunk, offset);
            offset += chunk.byteLength;
          }
          buf = merged.buffer;
        } else {
          buf = await resp.arrayBuffer();
        }
        if (runtimeSource.size && buf.byteLength !== runtimeSource.size) {
          throw new Error('Runtime AppImage download is incomplete.');
        }
        if (runtimeSource.sha256) {
          report('kernel', 'Verifying runtime integrity', 'Verifying SHA-256 checksum locally…', 42);
          const digest = await sha256Hex(buf);
          if (digest !== runtimeSource.sha256) throw new Error('Runtime AppImage checksum mismatch.');
        }
        appImageBytes = new Uint8Array(buf);
      }
      const appImageFs = new MemoryFs();
      appImageFs.writeFile('/base.AppImage', appImageBytes, { mode: 0o755 });
      mounts = { ...(mounts || {}), '/mnt/appimage': appImageFs };
    }

    report('kernel', 'Booting Linux kernel', 'Preparing the WebAssembly kernel…', 24);
    const baseKernelOptions = {
      kernel: await (kernel ?? prepareKernel(base, effectiveCpus, signal)),
      signal,
      worker: useWorker,
      memoryMiB: effectiveMemoryMiB,
      cpus: effectiveCpus,
      disks,
      display: { width: Math.round(width), height: Math.round(height) },
      onDisplay: mode => {
        pool.attached = Boolean(mode);
        pool.display?.mode(mode);
      },
      ...(mounts ? { mounts } : {}),
      ...(audio ? { sound: audio } : {}),
      ...(enableGpu ? { gpu: true, gl } : {})
    };

    signal.throwIfAborted();
    // Try fast OPFS warm snapshot restore before cold booting when eligible.
    if (snapshotFilename) {
      const snapBytes = await loadOpfsSnapshot(snapshotFilename);
      signal.throwIfAborted();
      if (snapBytes) {
        const restoreStarted = performance.now();
        report('kernel', 'Restoring VM snapshot', 'Restoring warm Linux snapshot from OPFS…', 45);
        try {
          const decoded = decodeSnapshot(snapBytes);
          vm = pool.vm = await createKernel({
            ...baseKernelOptions,
            restore: decoded
          });
          bootKind = 'opfs-snapshot';
          const restoreMs = Math.round(performance.now() - restoreStarted);
          onLog(
            `[unkernel] Restored warm Linux snapshot from OPFS in ${restoreMs} ms (${effectiveMemoryMiB} MiB RAM, ${effectiveCpus} CPU${effectiveCpus > 1 ? 's' : ''}, offline)\n`
          );
        } catch (err) {
          signal.throwIfAborted();
          // Disk generation or kernel mismatch — delete stale snapshot and cold boot cleanly.
          await deleteOpfsSnapshot(snapshotFilename);
          onLog(`[unkernel] Saved OPFS snapshot invalidated (${err?.message || 'disk changed'}); cold booting…\n`);
          vm = null;
        }
      }
    }

    if (!vm) {
      const bootStarted = performance.now();
      report('kernel', 'Booting Linux kernel', 'Loading local unkernel WebAssembly Linux 7.3 kernel…', 24);
      // Notice: `net` is deliberately omitted so the guest stays offline and unkernel
      // never opens WebSockets to any external Wisp relay or telemetry endpoint.
      vm = pool.vm = await createKernel({
        ...baseKernelOptions,
        onProgress: p => {
          if (p.stage === 'download' && p.total) {
            const pct = Math.min(100, Math.round((100 * p.loaded) / p.total));
            report(
              'kernel',
              'Booting Linux kernel',
              `Downloading unkernel Linux kernel (${pct}%)…`,
              24 + Math.round(pct * 0.24)
            );
          } else if (p.stage === 'compile') {
            report('kernel', 'Booting Linux kernel', 'Compiling WebAssembly Linux kernel…', 52);
          } else if (p.stage === 'start') {
            report('kernel', 'Booting Linux kernel', 'Linux 7.3 (aarch64) kernel started…', 60);
          }
        }
      });
      const bootMs = Math.round(performance.now() - bootStarted);
      onLog(
        `[unkernel] Linux aarch64 booted in ${bootMs} ms (${effectiveMemoryMiB} MiB RAM, ${effectiveCpus} CPU${effectiveCpus > 1 ? 's' : ''}, ${useWorker ? 'Web Worker' : 'inline'}, offline${enableGpu ? ', virgl WebGL2' : ''})\n`
      );

      // Mount Shiraz runtime once per VM lifetime (reused across runs and OPFS snapshots).
      const mountScript =
        runtimeMode === 'disk'
          ? `
set -e
mkdir -p /opt/shiraz /tmp/ov/upper /tmp/ov/work /tmp/shiraz /tmp/home
mount -t ${fsType} -o ro /dev/wda /opt/shiraz 2>/dev/null || mount -t ext4 -o ro /dev/wda /opt/shiraz || mount -t erofs -o ro /dev/wda /opt/shiraz
if ! cat /opt/shiraz/usr/bin/shiraz-app /opt/shiraz/usr/lib/ld-linux-aarch64.so.1 >/dev/null 2>&1; then
  if dmesg 2>/dev/null | grep -qi 'failed to decompress (lz4)'; then
    echo "SHIRAZ_EROFS_LZ4_UNSUPPORTED" >&2
    exit 42
  fi
  echo "Runtime binary read failed after mount" >&2
  exit 43
fi
mount -t overlay overlay -o lowerdir=/opt/shiraz,upperdir=/tmp/ov/upper,workdir=/tmp/ov/work /tmp/shiraz
`
          : `
set -e
mount -t tmpfs -o size=${Math.max(700, Math.min(900, Math.round(effectiveMemoryMiB * 0.8)))}M tmpfs /tmp 2>/dev/null || true
mkdir -p /tmp/work /tmp/home
cd /tmp/work
/mnt/appimage/base.AppImage --appimage-extract >/dev/null
if [ "${enableGpu ? '1' : '0'}" != "1" ]; then
  rm -rf /tmp/work/squashfs-root/usr/lib/libLLVM* /tmp/work/squashfs-root/usr/lib/libgallium* /tmp/work/squashfs-root/usr/lib/*dri.so /tmp/work/squashfs-root/usr/lib/libpython*
else
  rm -rf /tmp/work/squashfs-root/usr/lib/libpython*
fi
ln -sfn /tmp/work/squashfs-root /tmp/shiraz
`;
      report(
        'mount',
        'Mounting Shiraz runtime',
        runtimeMode === 'disk'
          ? 'Mounting Shiraz aarch64 runtime…'
          : 'Unpacking aarch64 runtime inside guest (one-time per session)…',
        66
      );
      const mounted = await vm.exec('sh', ['-c', mountScript]);
      signal.throwIfAborted();
      if (mounted.exitCode !== 0) {
        const detail = (mounted.stderr || mounted.stdout || '').trim();
        if (mounted.exitCode === 42 || detail.includes('SHIRAZ_EROFS_LZ4_UNSUPPORTED')) {
          const err = new Error(
            'This EROFS runtime image uses LZ4/LZ4HC compression, which fails with -ENOMEM in unkernel. Rebuild with zstd compression (--erofs-compress zstd,level=9) or ext4.'
          );
          err.code = 'EROFS_LZ4_UNSUPPORTED';
          throw err;
        }
        throw new Error(`Runtime mount failed (exit ${mounted.exitCode})${detail ? `: ${detail}` : ''}`);
      }

      // Save an initial clean OPFS snapshot for pure read-only sessions right after mount.
      if (snapshotFilename && !persistData) {
        try {
          const snap = await vm.snapshot({ stop: false, dropCaches: true });
          const encoded = encodeSnapshot(snap);
          saveOpfsSnapshot(snapshotFilename, encoded).catch(() => {});
        } catch {
          // Snapshot is a pure acceleration cache; ignore failures cleanly.
        }
      }
    }

    pool.runtimeCaps = await probeGuestRuntimeCapabilities(vm, useZeroMounts);
    pool.sessionFs = sessionFs;
    const exited = () => {
      const notify = pool.alive && pool.onExit;
      pool.alive = false;
      if (notify) notify({ message: 'The browser runtime stopped unexpectedly.' });
      pool.unlock?.();
      pool.unlock = null;
    };
    void vm.exited.then(exited, exited);
    warmPool = pool;
  }

  signal.throwIfAborted();
  const { vm, audio, runtimeCaps, sessionFs } = pool;
  // Stage APK + launch metadata via stdin stream (no /mnt/apk 9p mount needed).
  report('mount', 'Staging APK', `Staging ${prepared.label || prepared.package}…`, 74);
  const staged = await vm.exec('sh', [
    '-c',
    'rm -rf /tmp/home/.cache/shiraz-apps /tmp/home/.local/state/shiraz-apps /tmp/shiraz/usr/android-lib /tmp/shiraz/usr/share/shiraz/oat/arm64/original.* && mkdir -p /tmp/shiraz/usr/android-lib /tmp/home && : > /tmp/input.txt'
  ]);
  if (staged.exitCode !== 0) throw new Error('Unable to prepare the Android app directory.');
  signal.throwIfAborted();
  await Promise.all([
    writeGuestFile(vm, '/tmp/shiraz/usr/share/shiraz/original.apk', apkBytes),
    writeGuestFile(vm, '/tmp/shiraz/usr/share/shiraz/launch.properties', prepared.launch_properties),
    writeGuestFile(vm, '/tmp/shiraz/usr/share/shiraz/application.properties', prepared.application_properties)
  ]);

  signal.throwIfAborted();
  if (prepared.native) {
    const unzipRes = await vm.exec('sh', [
      '-c',
      'unzip -jo /tmp/shiraz/usr/share/shiraz/original.apk "lib/arm64-v8a/*.so" -d /tmp/shiraz/usr/android-lib >/dev/null'
    ]);
    if (unzipRes.exitCode !== 0) {
      throw new Error(`Failed extracting arm64-v8a native libraries (exit ${unzipRes.exitCode})`);
    }
  }

  // Resolve effective ART execution mode and heap settings based on runtime capabilities.
  let effectiveArtMode = artMode;
  if (effectiveArtMode === 'auto') {
    effectiveArtMode = runtimeCaps.hasBootArt && runtimeCaps.hasAotLauncher && !pool.interpret ? 'aot' : 'interpreter';
  } else if (effectiveArtMode === 'aot' && !runtimeCaps.hasAotLauncher) {
    effectiveArtMode = 'interpreter';
  } else if (effectiveArtMode !== 'jit' && effectiveArtMode !== 'aot' && effectiveArtMode !== 'interpreter') {
    effectiveArtMode = 'interpreter';
  }

  const heapMiB = effectiveMemoryMiB >= 1024 ? 384 : 256;
  const initHeapMiB = effectiveMemoryMiB >= 1024 ? 96 : 64;
  const useVirgl = Boolean(enableGpu && runtimeCaps.hasMesaDri);
  if (enableGpu && !runtimeCaps.hasMesaDri) {
    onLog(
      '[shiraz] WebGL2 GPU requested, but this runtime image was built without Mesa DRI (build with --keep-gpu); using software /dev/fb0.\n'
    );
  }

  const runtimeInfo = {
    bootKind,
    cpus: effectiveCpus,
    transport: runtimeCaps.hasDirectFb ? (useVirgl ? 'virgl+fb0' : 'fb0') : 'ppm',
    artMode: effectiveArtMode,
    hasBootArt: runtimeCaps.hasBootArt,
    hasDirectFb: runtimeCaps.hasDirectFb,
    useVirgl
  };
  onRuntimeInfo(runtimeInfo);

  // Optional persistent per-APK dex2oat quicken cache on /data/shiraz/oat/<sha256>/.
  const apkSha = String(prepared.sha256 || '').replace(/[^0-9a-f]/gi, '');
  if (persistData && effectiveArtMode !== 'interpreter' && runtimeCaps.hasBootArt && apkSha.length === 64) {
    const oatKey = await sha256Hex(encoder.encode(runtimeId));
    const cacheScript = `
OAT_DIR="/data/shiraz/oat/${oatKey}/${apkSha}"
TARGET_DIR="/tmp/shiraz/usr/share/shiraz/oat/arm64"
if [ -d /data ]; then
  if [ -f "$OAT_DIR/original.odex" ] && [ -f "$OAT_DIR/original.vdex" ]; then
    mkdir -p "$TARGET_DIR"
    ln -sfn "$OAT_DIR/original.odex" "$TARGET_DIR/original.odex"
    ln -sfn "$OAT_DIR/original.vdex" "$TARGET_DIR/original.vdex"
    echo "APK_OAT_HIT"
  elif [ "${precompileApk ? '1' : '0'}" = "1" ] && [ -x /tmp/shiraz/usr/bin/dex2oat ]; then
    mkdir -p "$OAT_DIR" "$TARGET_DIR" /tmp/dex2oat-work/android-data/dalvik-cache
    FW=/tmp/shiraz/usr/art/framework
    SH=/tmp/shiraz/usr/share/shiraz
    BCP="$FW/core-oj-hostdex.jar:$FW/core-libart-hostdex.jar:$FW/okhttp-hostdex.jar:$FW/bouncycastle-hostdex.jar:$FW/wolfssljni-hostdex.jar"
    BLOC="/shiraz/boot/core-oj-hostdex.jar:/shiraz/boot/core-libart-hostdex.jar:/shiraz/boot/okhttp-hostdex.jar:/shiraz/boot/bouncycastle-hostdex.jar:/shiraz/boot/wolfssljni-hostdex.jar"
    ANDROID_ROOT=/tmp/shiraz/usr/art ANDROID_DATA=/tmp/dex2oat-work/android-data BOOTCLASSPATH="$BCP" \
    /tmp/shiraz/usr/bin/dex2oat \
      --runtime-arg -Xms32m --runtime-arg -Xmx256m \
      --runtime-arg "-Xbootclasspath:$BCP" \
      --runtime-arg "-Xbootclasspath-locations:$BLOC" \
      --instruction-set=arm64 --instruction-set-features=-a53,-crc,-lse,-fp16,-dotprod \
      --boot-image="$FW/boot.art" \
      --dex-file="$SH/original.apk" \
      --dex-location=original.apk \
      --oat-file="$OAT_DIR/original.odex" \
      --compiler-filter=quicken \
      --no-generate-debug-info \
      --host \
      --class-loader-context="PCL[shiraz-framework.jar]" \
      --classpath-dir="$SH" >/dev/null 2>&1 \
      && ln -sfn "$OAT_DIR/original.odex" "$TARGET_DIR/original.odex" \
      && ln -sfn "$OAT_DIR/original.vdex" "$TARGET_DIR/original.vdex" \
      && echo "APK_OAT_COMPILED" \
      || { rm -rf "$OAT_DIR"; echo "APK_OAT_SKIP"; }
  fi
fi
`;
    if (precompileApk) {
      report('art', 'Optimizing APK cache', 'Checking / compiling local per-APK OAT cache on /data…', 78);
    }
    const oatRes = await vm.exec('sh', ['-c', cacheScript]);
    if ((oatRes.stdout || '').includes('APK_OAT_HIT')) {
      onLog('[shiraz] Loaded cached per-APK OAT code from /data.\n');
    } else if ((oatRes.stdout || '').includes('APK_OAT_COMPILED')) {
      onLog('[shiraz] Compiled & cached per-APK OAT code on /data for faster repeat launches.\n');
    } else if (precompileApk) {
      onLog('[shiraz] APK optimization unavailable. Loading the original DEX instead.\n');
    }
  }

  report(
    'art',
    'Starting ARM64 ART',
    `Starting ${prepared.label || prepared.package} (${effectiveArtMode.toUpperCase()}${runtimeCaps.hasBootArt ? ' + boot.art' : ''})…`,
    82
  );

  signal.throwIfAborted();
  let closed = false;
  let frameSeq = 0;
  let directFbActive = false;
  let unsubscribeSessionFs;
  let ppmBuffer;
  let bootHint = 0;

  const frameReady = () => {
    frameSeq++;
    if (frameSeq === 1) {
      report('art', 'Running', `${prepared.label || prepared.package} painted its first frame.`, 100);
    }
  };

  const display = followDisplay(vm, {
    draw(frame) {
      directFbActive = true;
      frameReady();
      onFrame({ ...frame, seq: frameSeq, transport: 'fb0' });
    },
    drawGpu: useVirgl && onGpuDraw ? gpu => {
      if (!onGpuDraw(gpu)) return;
      directFbActive = true;
      frameReady();
    } : null
  });
  pool.display = display;
  display.mode(pool.attached);

  if (sessionFs) {
    unsubscribeSessionFs = sessionFs.onChange(change => {
      if (closed || directFbActive || change.type !== 'rename' || change.to !== '/frame.ppm') return;
      const decoded = decodePpmToRgba(sessionFs.readFile('/frame.ppm'), ppmBuffer);
      if (decoded) {
        ppmBuffer = decoded.data;
        frameReady();
        onFrame({ ...decoded, seq: frameSeq, transport: 'ppm' });
      }
    });
  }

  function detach() {
    closed = true;
    pool.display = null;
    pool.onExit = null;
    display.stop();
    unsubscribeSessionFs?.();
  }

  function ended(info) {
    if (closed) return;
    detach();
    onLog(`\n[shiraz] process ended (${info.type || 'error'} ${info.code ?? info.signal ?? ''})\n`);
    onExit(info);
  }
  pool.onExit = ended;

  const activity = await launchActivity(vm, {
    mode: effectiveArtMode,
    auto: artMode === 'auto',
    signal,
    runtimeCaps, audio, useVirgl, persistData, sessionFs,
    heapMiB, initHeapMiB, width, height,
    // Large APKs and busy machines need more time than a small pure-DEX app.
    timeout: Math.min(300_000, 90_000 + Math.ceil(apkBytes.length / 1048576) * 1200),
    hasFrame: () => frameSeq !== 0,
    onRetry() {
      pool.interpret = true;
      bootHint = 0;
      onRuntimeInfo({ ...runtimeInfo, artMode: 'interpreter' });
      onLog('[shiraz] Compiled ARM64 code crashed before the first frame. Retrying once in the interpreter.\n');
      report('art', 'Retrying', 'Restarting Android in interpreter mode…', 82);
    },
    onLog(text) {
      onLog(text);
      if (frameSeq !== 0) return;
      if (bootHint < 1 && /[IW]\/dalvikvm|AndroidRuntime|SHIRAZ_RUNTIME/.test(text)) {
        bootHint = 1;
        report('art', 'Starting Android', 'Loading Android framework classes…', 87);
      }
      if (bootHint < 2 && /SHIRAZ_(?:FB|WINDOW|CANVAS|DISPLAY)|onCreate|onResume/.test(text)) {
        bootHint = 2;
        report('art', 'Starting Android', 'Rendering the first frame…', 94);
      }
    },
    onExit: ended
  });

  return {
    sendCommand(line) {
      if (closed) return;
      display.wake();
      activity.sendCommand(line);
    },
    resumeAudio() {
      audio?.resume?.();
    },
    setMuted(muted) {
      if (audio) audio.muted = muted;
    },
    async stop({ keepWarm = true } = {}) {
      if (!closed) detach();
      await activity.stop();
      if (persistData && pool.alive) {
        if (!await finishWithin(vm.sync(), 3000)) {
          await disposePool(pool);
          throw new Error('Android could not confirm that app data was saved.');
        }
      }
      if (!keepWarm || !persistData || !pool.alive) {
        await disposePool(pool);
        return false;
      }
      if (snapshotFilename && persistData && frameSeq > 0) {
        try {
          const snap = await vm.snapshot({ stop: false, dropCaches: true });
          await saveOpfsSnapshot(snapshotFilename, encodeSnapshot(snap));
        } catch {
          // A snapshot is optional. The synced data disk remains authoritative.
        }
      }
      return true;
    }
  };
}
