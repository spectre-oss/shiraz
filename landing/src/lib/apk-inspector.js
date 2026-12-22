// SPDX-License-Identifier: GPL-3.0-only
// Bundle the small worker with the page. A Blob worker inherits isolation
// from this document even while a previous service worker is being replaced.
import ApkInspector from './apk-inspector.worker.js?worker&inline';

/** Discard the worker and its Go heap on completion, failure or Stop. */
export async function inspectApkForBrowser(base, file, runtimeVersion, signal) {
  signal.throwIfAborted();
  const worker = new ApkInspector();
  let cancel;
  try {
    return await new Promise((resolve, reject) => {
      cancel = () => reject(signal.reason);
      signal.addEventListener('abort', cancel, { once: true });
      worker.onmessage = ({ data }) => (data.error ? reject(new Error(data.error)) : resolve(data));
      worker.onerror = event => reject(new Error(event.message || 'Could not start the APK inspector.'));
      // Resolve on the page. Relative paths cannot resolve against a blob URL.
      const url = name => new URL(`${base}/${name}`, location.href).href;
      worker.postMessage({
        inspector: url(__SHIRAZ_CLIENT_ASSETS__.inspector),
        goScript: url(__SHIRAZ_CLIENT_ASSETS__.go),
        file,
        runtimeVersion
      });
    });
  } finally {
    signal.removeEventListener('abort', cancel);
    worker.terminate();
  }
}
