// SPDX-License-Identifier: GPL-3.0-only
// Reading, hashing and parsing an APK can hold the UI thread for seconds.
// The worker owns the Go heap for one inspection and transfers the original
// bytes back to the page for the local VM. Only Shiraz assets are fetched.
async function sha256Hex(bytes) {
  const digest = await crypto.subtle.digest('SHA-256', bytes);
  return [...new Uint8Array(digest)].map(b => b.toString(16).padStart(2, '0')).join('');
}

async function prepare(apkBytes, runtimeVersion) {
  const version = /^\d+\.\d+\.\d+$/.test(runtimeVersion || '') ? runtimeVersion : '0.363.0';
  if (typeof globalThis.shirazPrepareBrowserApk === 'function') {
    const raw = globalThis.shirazPrepareBrowserApk(apkBytes, version);
    if (raw && typeof raw === 'object' && raw.error) throw new Error(raw.error);
    return JSON.parse(raw);
  }
  const raw = globalThis.shirazInspectApk(apkBytes, version, 'aarch64');
  if (raw && typeof raw === 'object' && raw.error) throw new Error(raw.error);
  const meta = JSON.parse(raw);
  const digest = await sha256Hex(apkBytes);
  const launchProperties =
    [`activity=${meta.activity}`, 'aot=false', `application=${meta.application}`, 'digitalis=false', 'native=false', `package=${meta.package}`, `sha256=${digest}`, `version=${version}`].join('\n') +
    '\n';
  return {
    architecture: 'aarch64',
    package: meta.package,
    label: meta.label || meta.package,
    application: meta.application,
    activity: meta.activity,
    version,
    sha256: digest,
    native: false,
    native_libs: [],
    launch_properties: launchProperties,
    application_properties: meta.application_properties
  };
}

self.onmessage = async ({ data: { base, file, runtimeVersion } }) => {
  try {
    const [response, buffer] = await Promise.all([fetch(`${base}/shiraz-assemble.wasm`), file.arrayBuffer(), import(/* @vite-ignore */ `${base}/wasm_exec.js`)]);
    if (!response.ok) throw new Error(`Inspector WASM download failed: HTTP ${response.status}`);
    const go = new globalThis.Go();
    const { instance } = response.headers.get('content-type')?.startsWith('application/wasm')
      ? await WebAssembly.instantiateStreaming(response, go.importObject)
      : await WebAssembly.instantiate(await response.arrayBuffer(), go.importObject);
    go.run(instance).catch(error => self.postMessage({ error: error.message }));
    if (!globalThis.shirazPrepareBrowserApk && !globalThis.shirazInspectApk) {
      throw new Error('Shiraz APK inspector did not initialize.');
    }
    const apkBytes = new Uint8Array(buffer);
    const prepared = await prepare(apkBytes, runtimeVersion);
    self.postMessage({ apkBytes, prepared }, [buffer]);
  } catch (error) {
    self.postMessage({ error: error?.message || String(error) });
  }
};
