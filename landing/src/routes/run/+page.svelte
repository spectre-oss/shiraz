<script>
  // SPDX-License-Identifier: GPL-3.0-only
  // Client-side Android APK runner in the browser: Shiraz aarch64 runtime on pithings/unkernel.
  // Zero telemetry, zero external runtime dependencies; all APK bytes stay on this device.
  import { onMount } from 'svelte';
  import { browser } from '$app/environment';
  import { resolve } from '$app/paths';
  import Footer from '#lib/Footer.svelte';
  import SiteNav from '#lib/SiteNav.svelte';
  import { initIcons } from '#lib/icons.js';
  import { ROBOTS_INDEX, runFaqs, runJsonLd, serializeJsonLd } from '#lib/seo.js';
  import {
    applyDocumentAppIdentity,
    clearSavedAppPwas,
    formatAppPwaName,
    loadAppApkRecord,
    publishPerAppPwa,
    saveAppApkRecord
  } from '#lib/pwa-app.js';
  import {
    checkBrowserSupport,
    clearPersistentStorage,
    disposeWarmVm,
    getIsolationCapabilities,
    inspectApkForBrowser,
    localDiskWorkerSupported,
    prepareKernel,
    resolveCpuCount,
    keyboardEventToLiveCommands,
    startShirazBrowserSession
  } from '#lib/unkernel-runner.js';
  import { exitMessage } from '#lib/runner-activity.js';
  import '../../styles.css';

  const base = resolve('/').replace(/\/$/, '');
  const home = `${base}/`;

  const LOAD_STEPS = [
    { id: 'inspect', label: 'Inspect APK & ABIs' },
    { id: 'kernel', label: 'Boot Linux 7.3 kernel' },
    { id: 'mount', label: 'Mount Shiraz runtime' },
    { id: 'art', label: 'Start ARM64 ART & paint' }
  ];

  let canvasEl = $state(null);
  let phoneHostEl = $state(null);
  let phoneFrameEl = $state(null);
  let apkInput = $state(null);
  let viewportApkInput = $state(null);
  let localRuntimeInput = $state(null);

  let supportState = $state({ checked: false, ok: true, problems: [] });
  let releaseManifest = $state(null);
  let runtimeVersion = $state(__SHIRAZ_VERSION__);
  let runtimeBadge = $state('Checking runtime…');
  let runtimeDetail = $state('Looking for the published aarch64 browser runtime.');

  let apkFile = $state(null);
  let apkInfo = $state(null);
  let appIconUrl = $state('');
  let appPwaMeta = $state(null);
  let localRuntimeFile = $state(null);
  let dragging = $state(false);

  let artMode = $state('auto');
  let cpuCount = $state('auto');
  let fastBootMode = $state('snapshot'); // snapshot | warm | cold
  let memoryMiB = $state(768);
  let orientation = $state('portrait');
  let persistData = $state(true);
  let precompileApk = $state(false);
  let enableGpu = $state(false);
  let muted = $state(false);

  let isolation = $state({
    isolated: false,
    sharedArrayBuffer: false,
    hardwareConcurrency: 1,
    smpReady: false,
    recommendedCpus: 1
  });
  let swReadyForReload = $state(false);
  let runtimeTelemetry = $state(null);

  let phase = $state('idle'); // idle | inspecting | booting | running | stopped | error
  let statusMessage = $state('Drop an Android™ APK or pick a file to run it locally in your browser.');
  let errorMessage = $state('');
  let frameCount = $state(0);
  let screenWidth = $state(360);
  let screenHeight = $state(640);
  let logText = $state('');
  let logsOpen = $state(false);
  let clearingData = $state(false);

  // Structured loading progress shown inside the phone viewport until frame #1 paints.
  let loadStep = $state('idle'); // idle | inspect | kernel | mount | art
  let loadPercent = $state(0);
  let loadDetail = $state('');
  let bootElapsedSec = $state(0);

  // Pop-out window (Document Picture-in-Picture with popup fallback) & PWA install state.
  function detectInstalledMode() {
    if (!browser) return false;
    return Boolean(
      window.matchMedia('(display-mode: standalone)').matches ||
        window.matchMedia('(display-mode: window-controls-overlay)').matches ||
        navigator.standalone === true
    );
  }
  function detectStandaloneMode() {
    if (!browser) return false;
    return new URLSearchParams(window.location.search).get('standalone') === '1' || detectInstalledMode();
  }
  let poppedOut = $state(false);
  let isStandalone = $state(detectStandaloneMode());
  let isInstalledPwa = $state(detectInstalledMode());
  let deferredInstallPrompt = $state(null);
  let installPromptSlug = $state('');
  let installBusy = $state(false);
  let installHint = $state('');

  const isMinimalWindow = $derived(poppedOut || isStandalone);
  const minimalAppTitle = $derived(
    apkInfo ? formatAppPwaName(apkInfo.label, apkInfo.package) : appPwaMeta?.pwaName || 'Shiraz'
  );

  let session = null;
  let launchController = null;
  let booting = null;
  let stopping = Promise.resolve();
  let pipWindow = null;
  let publishedRuntimeReady = Promise.resolve();
  let activePointerId = null;
  let lastSentMove = null;
  let pendingMove = null;
  let moveRaf = 0;
  let activeRunId = 0;
  let bootTimerId = 0;
  let bootStartedAt = 0;
  let lastProgressAt = 0;

  function appendLog(chunk) {
    logText = (logText + chunk).slice(-32000);
  }

  function formatSize(bytes) {
    if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
    if (bytes >= 1048576) return `${(bytes / 1048576).toFixed(1)} MiB`;
    if (bytes >= 1024) return `${(bytes / 1024).toFixed(0)} KiB`;
    return `${bytes} B`;
  }

  function formatElapsed(sec) {
    const mins = Math.floor(sec / 60);
    const rem = sec % 60;
    return `${String(mins).padStart(2, '0')}:${String(rem).padStart(2, '0')}`;
  }

  function stepState(stepId) {
    const currentIdx = LOAD_STEPS.findIndex(s => s.id === loadStep);
    const idx = LOAD_STEPS.findIndex(s => s.id === stepId);
    if (currentIdx === -1 || idx === -1) return 'pending';
    if (idx < currentIdx) return 'done';
    if (idx === currentIdx) return 'active';
    return 'pending';
  }

  function startBootTimer() {
    stopBootTimer();
    bootStartedAt = lastProgressAt = Date.now();
    bootElapsedSec = 0;
    bootTimerId = window.setInterval(() => {
      const now = Date.now();
      bootElapsedSec = Math.max(0, Math.floor((now - bootStartedAt) / 1000));
      // The activity has its own first-frame timeout once spawned. Cover
      // stalled inspection, kernel, mount and staging before it exists.
      if (document.hidden) lastProgressAt = now;
      if (!session && now - lastProgressAt >= 180000) {
        const step = LOAD_STEPS.find(item => item.id === loadStep)?.label || 'Startup';
        void stopSession(true, false);
        showLaunchError(`${step} made no progress for 3 minutes. Check the connection and try again.`);
      }
    }, 500);
  }

  function stopBootTimer() {
    if (bootTimerId) {
      window.clearInterval(bootTimerId);
      bootTimerId = 0;
    }
  }

  function updateLoadProgress(step, detail, percent) {
    lastProgressAt = Date.now();
    if (step) loadStep = step;
    if (detail) loadDetail = detail;
    if (typeof percent === 'number' && Number.isFinite(percent)) {
      loadPercent = Math.max(loadPercent, Math.min(100, Math.round(percent)));
    }
  }

  function paintFrame(frame) {
    if (!canvasEl) return;
    screenWidth = frame.width;
    screenHeight = frame.height;
    if (canvasEl.width !== frame.width || canvasEl.height !== frame.height) {
      canvasEl.width = frame.width;
      canvasEl.height = frame.height;
    }
    const ctx = canvasEl.getContext('2d', { alpha: false });
    if (!ctx) return;
    ctx.putImageData(new ImageData(frame.data, frame.width, frame.height), 0, 0);
    frameCount = frame.seq;
    if (phase === 'booting' || phase === 'inspecting') {
      phase = 'running';
      loadPercent = 100;
      stopBootTimer();
      statusMessage = `${apkInfo?.label || apkInfo?.package || 'App'} is running locally in your browser.`;
    }
  }

  function drawGpuScanout(gpu) {
    if (!canvasEl || !gpu?.scanout) return false;
    const { width, height } = gpu.scanout;
    if (!(width > 0 && height > 0)) return false;
    screenWidth = width;
    screenHeight = height;
    if (canvasEl.width !== width || canvasEl.height !== height) {
      canvasEl.width = width;
      canvasEl.height = height;
    }
    const ctx = canvasEl.getContext('2d', { alpha: false });
    if (!ctx) return false;
    const drew = gpu.drawFrame(ctx);
    if (drew) {
      frameCount += 1;
      if (phase === 'booting' || phase === 'inspecting') {
        phase = 'running';
        loadPercent = 100;
        stopBootTimer();
        statusMessage = `${apkInfo?.label || apkInfo?.package || 'App'} is running locally in your browser.`;
      }
    }
    return Boolean(drew);
  }

  async function loadPublishedRuntime() {
    try {
      const response = await fetch(`${base}/release.json`, { cache: 'no-store', signal: AbortSignal.timeout(15000) });
      if (!response.ok) throw new Error('No published release manifest.');
      const data = await response.json();
      if (!/^\d+\.\d+\.\d+$/.test(data.version || '')) throw new Error('Invalid release manifest.');
      runtimeVersion = data.version;
      const arm = data.architectures?.aarch64;
      const appImageFallback = arm?.base_file
        ? {
            kind: 'http-appimage',
            url: `${base}/${arm.base_file}`,
            size: arm.base_size,
            sha256: arm.base_sha256,
            version: data.version
          }
        : null;
      if (data.browser_runtime?.file) {
        releaseManifest = {
          kind: 'http-image',
          url: `${base}/${data.browser_runtime.file}`,
          format: data.browser_runtime.format || 'erofs',
          size: data.browser_runtime.size,
          sha256: data.browser_runtime.sha256,
          version: data.version,
          features: Array.isArray(data.browser_runtime.features) ? data.browser_runtime.features : [],
          fallback: appImageFallback
        };
        runtimeBadge = `v${data.version} · aarch64 ${releaseManifest.format.toUpperCase()}`;
        runtimeDetail = `${formatSize(releaseManifest.size)} total. Your browser streams and caches the parts it needs.`;
        return;
      }
      if (appImageFallback) {
        releaseManifest = appImageFallback;
        runtimeBadge = `v${data.version} · aarch64 AppImage base`;
        runtimeDetail = `${formatSize(arm.base_size)} fallback base · verified by SHA-256 before launch.`;
        return;
      }
      throw new Error('No aarch64 runtime published in release.json.');
    } catch {
      releaseManifest = null;
      runtimeBadge = 'Local runtime required';
      runtimeDetail =
        'No published aarch64 browser runtime was found at this origin. Select a local Shiraz runtime image (.erofs, .img) or aarch64 base AppImage below.';
    }
  }

  function resolveRuntimeSource() {
    if (localRuntimeFile) {
      const name = localRuntimeFile.name.toLowerCase();
      if (name.endsWith('.erofs')) {
        return { kind: 'local-image', file: localRuntimeFile, format: 'erofs' };
      }
      if (name.endsWith('.img') || name.endsWith('.ext4')) {
        return { kind: 'local-image', file: localRuntimeFile, format: 'ext4' };
      }
      if (name.endsWith('.appimage')) {
        return { kind: 'local-appimage', file: localRuntimeFile };
      }
      throw new Error('Select a .erofs, .img/.ext4 runtime disk image, or an aarch64 .AppImage.');
    }
    if (releaseManifest) return releaseManifest;
    throw new Error(
      'No published aarch64 runtime is available here yet. Open "Runtime image override" and choose a local Shiraz runtime (.erofs, .img, or aarch64 .AppImage).'
    );
  }

  function handleApkSelected(file) {
    if (!file) return;
    if (clearingData) return;
    apkFile = file;
    apkInfo = null;
    appIconUrl = '';
    appPwaMeta = null;
    errorMessage = '';
    installHint = '';
    statusMessage = `Loading ${file.name} (${formatSize(file.size)})…`;
    void launchApk();
  }

  function onApkInputChange(event) {
    const file = event.currentTarget.files?.[0] || null;
    event.currentTarget.value = '';
    handleApkSelected(file);
  }

  function pickApkFile() {
    (viewportApkInput || apkInput)?.click();
  }

  function onRuntimeInputChange(event) {
    const file = event.currentTarget.files?.[0] || null;
    localRuntimeFile = file;
    if (file) {
      const match = /(\d+\.\d+\.\d+)/.exec(file.name);
      if (match) runtimeVersion = match[1];
    }
  }

  function onDrop(event) {
    event.preventDefault();
    dragging = false;
    const file = event.dataTransfer?.files?.[0];
    if (!file) return;
    if (file.name.toLowerCase().endsWith('.apk')) {
      handleApkSelected(file);
    } else {
      errorMessage = 'Please drop an Android .apk file.';
      if (!session && !launchController) phase = 'error';
    }
  }

  function stopSession(quiet = false, keepWarm = fastBootMode !== 'cold') {
    const stopId = ++activeRunId;
    launchController?.abort();
    launchController = null;
    stopBootTimer();
    const current = session;
    const starting = booting;
    booting = null;
    session = null;
    activePointerId = pendingMove = lastSentMove = null;
    cancelAnimationFrame(moveRaf);
    moveRaf = 0;
    frameCount = 0;
    if (!quiet) {
      phase = 'stopped';
      loadStep = 'idle';
      loadPercent = 0;
      loadDetail = '';
      errorMessage = '';
      statusMessage = 'Stopping the app…';
    }

    // A replacement may arrive during inspection, VM startup or a previous
    // Stop. Finish tearing down that owner before another launch mounts /data.
    stopping = stopping.then(async () => {
      const owner = current || await starting?.catch(() => null);
      if (owner) return owner.stop({ keepWarm: keepWarm && !!current });
      if (!keepWarm) await disposeWarmVm();
      return false;
    }).then(kept => {
      if (!quiet && stopId === activeRunId) {
        statusMessage = kept ? 'Session stopped. The runtime is ready for a quick restart.' : 'Session stopped.';
      }
    }).catch(error => {
      if (stopId === activeRunId) {
        phase = 'error';
        errorMessage = error.message || 'The runtime could not stop cleanly.';
      }
    });
    return stopping;
  }

  function showLaunchError(message) {
    stopBootTimer();
    phase = 'error';
    loadStep = 'idle';
    errorMessage = message;
    statusMessage = 'Launch did not complete.';
    appendLog(`\n[error] ${message}\n`);
  }

  async function launchApk() {
    if (!apkFile) {
      errorMessage = 'Select or drop an Android .apk file first.';
      phase = 'error';
      return;
    }
    if (supportState.checked && !supportState.ok) {
      errorMessage = `This browser lacks required WebAssembly features: ${supportState.problems.join('; ')}`;
      phase = 'error';
      return;
    }

    if (!isMinimalWindow && phoneHostEl) {
      const rect = phoneHostEl.getBoundingClientRect();
      if (rect.top < 0 || rect.bottom > window.innerHeight) {
        phoneHostEl.scrollIntoView({ block: 'start', behavior: 'instant' });
      }
    }
    const previous = stopSession(true);
    const runId = activeRunId;
    const file = apkFile;
    const controller = new AbortController();
    const { signal } = controller;
    launchController = controller;
    errorMessage = '';
    logText = '';
    loadPercent = 0;
    loadStep = 'inspect';
    phase = 'inspecting';
    startBootTimer();
    statusMessage = 'Reading the APK on this device…';
    updateLoadProgress('inspect', statusMessage, 6);
    runtimeTelemetry = null;

    const targetW = orientation === 'landscape' ? 640 : 360;
    const targetH = orientation === 'landscape' ? 360 : 640;
    screenWidth = targetW;
    screenHeight = targetH;

    try {
      // Reject oversized selections before the inspector allocates the
      // archive buffer. The Go manifest reader also bounds expanded data.
      if (file.size > 768 * 1024 * 1024) throw new Error('The browser runner accepts APKs up to 768 MiB.');
      const [header] = await Promise.all([file.slice(0, 4).arrayBuffer(), previous]);
      signal.throwIfAborted();
      const zip = new Uint8Array(header);
      if (zip.length < 4 || zip[0] !== 80 || zip[1] !== 75) {
        throw new Error('Select a valid Android APK (ZIP archive).');
      }

      // Overlap kernel download and compilation with the local manifest
      // inspection. Selecting a file is the first point we fetch the VM.
      const useWorker = !localRuntimeFile || /\.appimage$/i.test(localRuntimeFile.name) || await localDiskWorkerSupported();
      signal.throwIfAborted();
      const cpuTotal = resolveCpuCount(cpuCount, useWorker);
      const kernel = prepareKernel(base, cpuTotal, signal, progress => {
        if (runId !== activeRunId || !progress.total || phase !== 'booting') return;
        const percent = Math.min(100, Math.round(100 * progress.loaded / progress.total));
        updateLoadProgress('kernel', `Loading the browser kernel (${percent}%)…`, 24 + Math.round(percent * 0.24));
      });
      if (!localRuntimeFile) await publishedRuntimeReady;
      signal.throwIfAborted();
      const runtimeSource = resolveRuntimeSource();
      updateLoadProgress('inspect', 'Checking the manifest and Android libraries…', 10);
      statusMessage = 'Inspecting the APK locally in WebAssembly…';
      const { prepared, apkBytes } = await inspectApkForBrowser(base, file, runtimeVersion, signal);
      signal.throwIfAborted();
      apkInfo = prepared;
      if (persistData) {
        const pwaMeta = await publishPerAppPwa({
          base,
          pkg: prepared.package,
          label: prepared.label || prepared.package,
          iconBase64: prepared.icon_base64 || '',
          iconMime: prepared.icon_mime || ''
        });
        if (runId !== activeRunId) return;
        if (deferredInstallPrompt && installPromptSlug !== pwaMeta.slug) {
          deferredInstallPrompt = null;
          installPromptSlug = '';
        }
        appPwaMeta = pwaMeta;
        appIconUrl = pwaMeta.iconDataUrl;
        syncPipIdentity(pwaMeta.pwaName, pwaMeta.iconDataUrl);
        if (isStandalone && new URLSearchParams(window.location.search).get('app') !== pwaMeta.slug) {
          window.history.replaceState(null, '', pwaMeta.standaloneUrl);
        }
        // Persist APK locally in IndexedDB so an installed per-app PWA launches directly.
        void saveAppApkRecord({
          pkg: prepared.package,
          label: prepared.label || prepared.package,
          fileName: file.name || `${pwaMeta.slug}.apk`,
          iconDataUrl: pwaMeta.iconDataUrl,
          bytes: file
        });
      } else {
        appPwaMeta = null;
        appIconUrl = '';
      }
      updateLoadProgress('inspect', `Verified ${prepared.label || prepared.package}`, 18);
      appendLog(
        `[shiraz] package=${prepared.package} activity=${prepared.activity} native=${prepared.native} (${prepared.native_libs.length} arm64-v8a libs)\n`
      );

      phase = 'booting';
      runtimeTelemetry = null;
      const startWithSource = source =>
        startShirazBrowserSession({
          base,
          kernel,
          signal,
          runtimeSource: source,
          apkBytes,
          prepared,
          width: targetW,
          height: targetH,
          artMode,
          cpuCount,
          memoryMiB: Number(memoryMiB),
          persistData,
          enableSnapshot: fastBootMode === 'snapshot',
          precompileApk,
          enableGpu,
          enableAudio: true,
          onStage: msg => {
            if (runId === activeRunId && phase === 'booting') statusMessage = msg;
          },
          onProgress: progress => {
            if (runId !== activeRunId) return;
            updateLoadProgress(progress.step, progress.detail, progress.percent);
          },
          onFrame: frame => {
            if (runId === activeRunId) paintFrame(frame);
          },
          onGpuDraw: gpu => (runId === activeRunId ? drawGpuScanout(gpu) : false),
          onRuntimeInfo: info => {
            if (runId === activeRunId) runtimeTelemetry = info;
          },
          onLog: chunk => {
            if (runId === activeRunId) appendLog(chunk);
          },
          onExit: info => {
            if (runId !== activeRunId) return;
            void stopSession(true, false);
            errorMessage = exitMessage(info);
            if (errorMessage) {
              phase = 'error';
              logsOpen = true;
            } else {
              phase = 'stopped';
              statusMessage = 'App exited cleanly.';
            }
          }
        });

      let started;
      try {
        booting = startWithSource(runtimeSource);
        started = await booting;
      } catch (err) {
        if (err?.code === 'EROFS_LZ4_UNSUPPORTED' && runtimeSource.fallback && runId === activeRunId) {
          appendLog(
            '[shiraz] Published EROFS uses LZ4 compression (unsupported in unkernel); falling back to verified aarch64 AppImage base…\n'
          );
          updateLoadProgress('kernel', 'Switching to verified aarch64 AppImage fallback…', 20);
          booting = startWithSource(runtimeSource.fallback);
          started = await booting;
        } else {
          throw err;
        }
      }

      if (runId !== activeRunId) return;
      booting = null;
      session = started;
      session.setMuted(muted);
      session.resumeAudio();
    } catch (error) {
      if (runId !== activeRunId) return;
      controller.abort();
      launchController = null;
      booting = null;
      showLaunchError(error?.message || String(error));
    }
  }

  function mapCanvasCoords(event) {
    if (!canvasEl) return null;
    const rect = canvasEl.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    const x = Math.max(0, Math.min(screenWidth - 1, Math.round(((event.clientX - rect.left) * screenWidth) / rect.width)));
    const y = Math.max(0, Math.min(screenHeight - 1, Math.round(((event.clientY - rect.top) * screenHeight) / rect.height)));
    return { x, y };
  }

  function onCanvasPointerDown(event) {
    if (!session || frameCount === 0 || event.button !== 0 || activePointerId !== null) return;
    session.resumeAudio();
    canvasEl?.focus({ preventScroll: true });
    const pt = mapCanvasCoords(event);
    if (!pt) return;
    activePointerId = event.pointerId;
    lastSentMove = pt;
    pendingMove = null;
    canvasEl?.setPointerCapture?.(event.pointerId);
    session.sendCommand(`down ${pt.x} ${pt.y}`);
  }

  function flushMove() {
    moveRaf = 0;
    if (!session || activePointerId === null || !pendingMove) return;
    const pt = pendingMove;
    pendingMove = null;
    if (lastSentMove?.x === pt.x && lastSentMove.y === pt.y) return;
    lastSentMove = pt;
    session.sendCommand(`move ${pt.x} ${pt.y}`);
  }

  function onCanvasPointerMove(event) {
    if (!session || frameCount === 0 || activePointerId !== event.pointerId) return;
    pendingMove = mapCanvasCoords(event);
    if (!moveRaf) moveRaf = requestAnimationFrame(flushMove);
  }

  function onCanvasPointerUp(event) {
    if (!session || activePointerId !== event.pointerId) return;
    cancelAnimationFrame(moveRaf);
    const pt = mapCanvasCoords(event) || pendingMove || lastSentMove;
    if (pendingMove?.x === pt?.x && pendingMove?.y === pt?.y) pendingMove = null;
    flushMove();
    activePointerId = pendingMove = lastSentMove = null;
    if (pt) session.sendCommand(`up ${pt.x} ${pt.y}`);
  }

  // This surface can move to another document. Bind directly on the
  // elements so their events never depend on the original document root.
  function canvasInput(node) {
    const controller = new AbortController();
    const options = { signal: controller.signal };
    node.addEventListener('pointerdown', onCanvasPointerDown, options);
    node.addEventListener('pointermove', onCanvasPointerMove, options);
    for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) {
      node.addEventListener(type, onCanvasPointerUp, options);
    }
    node.addEventListener('wheel', onCanvasWheel, { ...options, passive: false });
    node.addEventListener('keydown', event => onCanvasKey(event, true), options);
    node.addEventListener('keyup', event => onCanvasKey(event, false), options);
    return { destroy: () => controller.abort() };
  }

  function windowButton(node, handler) {
    node.addEventListener('click', handler);
    return { destroy: () => node.removeEventListener('click', handler) };
  }

  function onCanvasWheel(event) {
    if (!session || frameCount === 0 || event.ctrlKey) return;
    const pt = mapCanvasCoords(event);
    if (!pt) return;
    event.preventDefault();
    const units = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? screenHeight : 1;
    const dx = Math.max(-12, Math.min(12, -event.deltaX * units / 40));
    const dy = Math.max(-12, Math.min(12, -event.deltaY * units / 40));
    session.sendCommand(`wheel ${pt.x} ${pt.y} ${dx.toFixed(2)} ${dy.toFixed(2)}`);
  }

  function onCanvasKey(event, isDown) {
    if (!session || frameCount === 0) return;
    const cmds = keyboardEventToLiveCommands(event, isDown);
    if (!cmds.length) return;
    event.preventDefault();
    for (const cmd of cmds) session.sendCommand(cmd);
  }

  function sendBack() {
    if (!session) return;
    session.sendCommand('keydown "AC Back"');
    session.sendCommand('keyup "AC Back"');
  }

  function sendForward() {
    if (!session) return;
    session.sendCommand('keydown "Left Alt"');
    session.sendCommand('keydown "Right"');
    session.sendCommand('keyup "Right"');
    session.sendCommand('keyup "Left Alt"');
  }

  function syncPipIdentity(title, iconHref) {
    if (!pipWindow || pipWindow.closed) return;
    if (title) pipWindow.document.title = title;
    if (iconHref) {
      let icon = pipWindow.document.querySelector('link[rel="icon"]');
      if (!icon) {
        icon = pipWindow.document.createElement('link');
        icon.rel = 'icon';
        icon.type = 'image/png';
        pipWindow.document.head.append(icon);
      }
      icon.href = iconHref;
    }
  }

  function toggleRotate() {
    if (phase === 'booting' || phase === 'inspecting' || activePointerId !== null) return;
    orientation = orientation === 'portrait' ? 'landscape' : 'portrait';
    const nextW = orientation === 'landscape' ? 640 : 360;
    const nextH = orientation === 'landscape' ? 360 : 640;
    if (session) {
      session.sendCommand(`resize ${nextW} ${nextH}`);
    } else {
      screenWidth = nextW;
      screenHeight = nextH;
    }
  }

  function toggleMute() {
    muted = !muted;
    session?.setMuted(muted);
  }

  function saveScreenshot() {
    if (!canvasEl || frameCount === 0) return;
    const link = document.createElement('a');
    link.href = canvasEl.toDataURL('image/png');
    link.download = `${apkInfo?.package || 'shiraz-app'}-browser.png`;
    link.click();
  }

  function copyDocumentStyles(targetDoc) {
    const scheme = targetDoc.createElement('meta');
    scheme.name = 'color-scheme';
    scheme.content = 'dark';
    targetDoc.head.append(scheme);
    for (const node of document.querySelectorAll('link[rel="stylesheet"], style')) {
      if (node.tagName === 'LINK') {
        const link = targetDoc.createElement('link');
        link.rel = 'stylesheet';
        link.href = node.href;
        targetDoc.head.append(link);
      } else {
        const style = targetDoc.createElement('style');
        style.textContent = node.textContent;
        targetDoc.head.append(style);
      }
    }
  }

  function dockBack() {
    if (phoneHostEl && phoneFrameEl && phoneFrameEl.parentNode !== phoneHostEl) {
      phoneHostEl.append(phoneFrameEl);
    }
    const win = pipWindow;
    pipWindow = null;
    poppedOut = false;
    if (win && !win.closed) {
      try {
        win.close();
      } catch {
        // Already closing.
      }
    }
  }

  function openInstallPopup(appSlug) {
    const w = Math.max(384, screenWidth + 24);
    const h = Math.max(690, screenHeight + 54);
    const query = `?standalone=1&install=1&app=${encodeURIComponent(appSlug)}`;
    const popup = window.open(
      `${base}/run/${query}`,
      `shiraz-install-${appSlug}`,
      `popup=yes,width=${w},height=${h},resizable=yes`
    );
    if (!popup) {
      statusMessage = 'Pop-out window was blocked by the browser. Allow pop-ups or open the standalone app view.';
      return null;
    }
    popup.focus?.();
    return popup;
  }

  async function togglePopout() {
    if (poppedOut) {
      dockBack();
      return;
    }
    // Move the same surface in both cases. Launching another runner would
    // lose transient app state and compete for the same IndexedDB disk.
    const width = Math.min(Math.max(screenWidth + 24, 384), 760);
    const height = Math.min(Math.max(screenHeight + 54, 520), 860);
    let pip;
    try {
      pip = await window.documentPictureInPicture?.requestWindow({ width, height });
    } catch {
      // A regular same-origin window also works without Document PiP.
    }
    pip ||= window.open('', '_blank', `popup=yes,width=${width},height=${height},resizable=yes`);
    if (!pip) {
      statusMessage = 'Allow pop-ups in your browser to open the app in a separate window.';
      return;
    }
    if (!phoneFrameEl || poppedOut) {
      pip.close();
      return;
    }
    pip.document.title = minimalAppTitle;
    pip.document.documentElement.classList.add('is-pip-window');
    pip.document.documentElement.style.background = '#000';
    pip.document.body.style.background = '#000';
    copyDocumentStyles(pip.document);
    pip.document.body.classList.add('pip-body');
    pip.document.body.append(phoneFrameEl);
    pipWindow = pip;
    poppedOut = true;
    syncPipIdentity(minimalAppTitle, appIconUrl);
    pip.addEventListener('pagehide', dockBack, { once: true });
  }

  async function installWebApp() {
    if (installBusy) return;
    // In Document PiP, Chromium does not show an omnibox install icon and may not
    // have re-fired beforeinstallprompt for the newly loaded per-APK manifest yet.
    if (poppedOut && appPwaMeta?.slug && !deferredInstallPrompt) {
      openInstallPopup(appPwaMeta.slug);
      installHint = 'Use Install in the opened app window';
      return;
    }
    if (!deferredInstallPrompt) {
      if (appPwaMeta?.slug && !isStandalone) {
        openInstallPopup(appPwaMeta.slug);
      } else {
        installHint = 'Use your browser menu → Install app';
      }
      return;
    }
    installBusy = true;
    installHint = '';
    try {
      await deferredInstallPrompt.prompt();
      const choice = await deferredInstallPrompt.userChoice;
      if (choice?.outcome === 'accepted') {
        deferredInstallPrompt = null;
        statusMessage = `${minimalAppTitle} installed as a web app.`;
      }
    } catch {
      if (appPwaMeta?.slug) {
        openInstallPopup(appPwaMeta.slug);
      }
    } finally {
      installBusy = false;
    }
  }

  async function resetStorage() {
    clearingData = true;
    try {
      await stopSession(true, false);
      await clearPersistentStorage();
      await clearSavedAppPwas();
      runtimeTelemetry = null;
      apkFile = apkInfo = null;
      errorMessage = '';
      appPwaMeta = null;
      appIconUrl = '';
      statusMessage = 'Cleared IndexedDB app storage, saved PWAs, OPFS warm snapshots, and cached runtime blocks.';
      phase = 'idle';
    } catch (error) {
      errorMessage = error?.message || String(error);
      phase = 'error';
    } finally {
      clearingData = false;
    }
  }

  onMount(() => {
    const stopIcons = initIcons();
    publishedRuntimeReady = loadPublishedRuntime();
    isolation = getIsolationCapabilities();

    // Detect standalone pop-out (?standalone=1) or installed PWA display mode.
    const searchParams = new URLSearchParams(window.location.search);
    const standaloneParam = searchParams.get('standalone') === '1';
    const requestedApp = searchParams.get('app') || '';
    const displayMq = window.matchMedia('(display-mode: standalone)');
    const wcoMq = window.matchMedia('(display-mode: window-controls-overlay)');
    const syncDisplayMode = () => {
      const installed = Boolean(displayMq.matches || wcoMq.matches || navigator.standalone === true);
      isInstalledPwa = installed;
      isStandalone = standaloneParam || installed;
      document.documentElement.classList.toggle('is-standalone-app', isStandalone);
      document.body.classList.toggle('is-standalone-app', isStandalone);
    };
    syncDisplayMode();
    displayMq.addEventListener?.('change', syncDisplayMode);
    wcoMq.addEventListener?.('change', syncDisplayMode);

    if (requestedApp) {
      loadAppApkRecord(requestedApp)
        .then(record => {
          if (!record?.bytes || apkFile || activeRunId !== 0) return;
          const pwaName = formatAppPwaName(record.label, record.pkg);
          appPwaMeta = {
            slug: record.slug,
            pwaName,
            iconDataUrl: record.iconDataUrl || '',
            manifestUrl: `${base}/run/pwa/${encodeURIComponent(record.slug)}/manifest.webmanifest`,
            standaloneUrl: `${base}/run/?standalone=1&app=${encodeURIComponent(record.slug)}`
          };
          if (record.iconDataUrl) appIconUrl = record.iconDataUrl;
          applyDocumentAppIdentity({
            title: pwaName,
            iconDataUrl: record.iconDataUrl || '',
            themeColor: '#000000'
          });
          if (searchParams.get('install') === '1') {
            installHint = 'Use your browser’s Install option to add this app.';
            return;
          }
          const restoredFile = new File([record.bytes], record.fileName || `${record.slug}.apk`, {
            type: 'application/vnd.android.package-archive'
          });
          handleApkSelected(restoredFile);
        })
        .catch(() => {});
    }

    // Capture browser PWA installability prompt (no telemetry, strictly local browser API).
    const onBeforeInstall = event => {
      event.preventDefault();
      deferredInstallPrompt = event;
      installPromptSlug = appPwaMeta?.slug || requestedApp || '';
    };
    const onAppInstalled = () => {
      deferredInstallPrompt = null;
      installPromptSlug = '';
      isInstalledPwa = true;
      isStandalone = true;
    };
    window.addEventListener('beforeinstallprompt', onBeforeInstall);
    window.addEventListener('appinstalled', onAppInstalled);

    // Register minimal zero-telemetry same-origin service worker for PWA installability,
    // Cross-Origin Isolation (/run/ only -> SMP multi-core), and runtime Range block caching.
    const onSwController = () => {
      isolation = getIsolationCapabilities();
      if (!isolation.smpReady) swReadyForReload = true;
    };
    if ('serviceWorker' in navigator) {
      navigator.serviceWorker.addEventListener('controllerchange', onSwController);
      navigator.serviceWorker
        .register(`${base}/sw.js`, { scope: `${base}/` })
        .then(() => navigator.serviceWorker.ready)
        .then(() => {
          isolation = getIsolationCapabilities();
          if (!isolation.smpReady && navigator.serviceWorker.controller) {
            swReadyForReload = true;
          }
        })
        .catch(() => {});
    }

    // Support opening .apk files directly via installed PWA OS file_handlers.
    if ('launchQueue' in window && typeof window.launchQueue?.setConsumer === 'function') {
      window.launchQueue.setConsumer(async launchParams => {
        const handle = launchParams?.files?.[0];
        if (!handle) return;
        try {
          const file = await handle.getFile();
          if (file && file.name.toLowerCase().endsWith('.apk')) {
            handleApkSelected(file);
          }
        } catch {
          // Ignore file-handle permission errors.
        }
      });
    }

    checkBrowserSupport()
      .then(result => {
        supportState = { checked: true, ok: result.ok, problems: result.problems || [] };
      })
      .catch(error => {
        supportState = { checked: true, ok: false, problems: [error?.message || String(error)] };
      });

    return () => {
      cancelAnimationFrame(moveRaf);
      stopBootTimer();
      dockBack();
      document.documentElement.classList.remove('is-standalone-app');
      document.body.classList.remove('is-standalone-app');
      displayMq.removeEventListener?.('change', syncDisplayMode);
      wcoMq.removeEventListener?.('change', syncDisplayMode);
      window.removeEventListener('beforeinstallprompt', onBeforeInstall);
      window.removeEventListener('appinstalled', onAppInstalled);
      navigator.serviceWorker?.removeEventListener?.('controllerchange', onSwController);
      stopIcons();
      void stopSession(true, false);
    };
  });
</script>

<svelte:head>
  <title>Run Android™ APKs in your browser — Shiraz + unkernel</title>
  <meta
    name="description"
    content="Drop a supported Android™ APK and run it 100% client-side in your browser tab using Shiraz aarch64 and pithings/unkernel Linux on WebAssembly. Zero backend compute, zero telemetry."
  />
  <meta name="robots" content={ROBOTS_INDEX} />
  <link rel="canonical" href="https://shiraz.foo/run/" />
  <meta property="og:type" content="website" />
  <meta property="og:locale" content="en_US" />
  <meta property="og:site_name" content="Shiraz" />
  <meta property="og:title" content="Run Android™ APKs in your browser — Shiraz + unkernel" />
  <meta
    property="og:description"
    content="Run supported Android™ APKs directly inside your browser tab with zero backend servers and zero telemetry — Shiraz standalone ARM64 ART running inside pithings/unkernel."
  />
  <meta property="og:url" content="https://shiraz.foo/run/" />
  <meta property="og:image" content="https://shiraz.foo/social-card.png" />
  <meta name="twitter:card" content="summary_large_image" />
  <meta name="twitter:title" content="Run Android™ APKs in your browser — Shiraz + unkernel" />
  <meta
    name="twitter:description"
    content="100% client-side Android™ APK runner in WebAssembly powered by Shiraz + pithings/unkernel. Zero telemetry."
  />
  <meta name="twitter:image" content="https://shiraz.foo/social-card.png" />
  {@html serializeJsonLd(runJsonLd(__SHIRAZ_VERSION__))}
</svelte:head>

{#if !isStandalone}
  <a class="skip-link" href="#main">Skip to content</a>

  <header id="top" class="compat-header wrap">
    <a class="brand" href={home} aria-label="Shiraz home">
      <img src="{home}spectre.svg" width="42" height="42" alt="Spectre" />
      <span>shiraz</span>
    </a>
    <SiteNav />
  </header>
{/if}

<main id="main" class={isStandalone ? 'runner-page is-standalone' : 'wrap runner-page'}>
  {#if isStandalone}
    <h1 class="visually-hidden">{minimalAppTitle}</h1>
  {:else}
    <nav class="breadcrumbs" aria-label="Breadcrumb">
      <ol>
        <li><a href={home}>Home</a></li>
        <li><span aria-current="page">Run in browser</span></li>
      </ol>
    </nav>

    <section class="runner-hero" aria-labelledby="runner-title">
      <h1 id="runner-title">Run an APK. <span>Right in this tab.</span></h1>
      <p class="runner-intro">
        Choose a trusted APK or drop it on the phone. The app runs on your device.
        The first launch downloads the runtime and can take a while.
        For faster starts on Linux, <a class="inline-accent" href={resolve('/releases/')}>get the standalone CLI</a>.
      </p>
    </section>
  {/if}

  {#if !isStandalone && supportState.checked && !supportState.ok}
    <div class="runner-alert" role="alert">
      <strong>This browser is missing required WebAssembly support.</strong>
      <p>{supportState.problems.join(' ')}</p>
      <p>
        Client-side execution via unkernel requires WebAssembly JSPI: Chrome or Edge 137+, Firefox 153+, or Safari 27+.
      </p>
    </div>
  {/if}

  <section class="runner-workspace" class:is-standalone-workspace={isStandalone} aria-label="In-browser Android runner">
    <div class="runner-stage-col" class:is-standalone-stage={isStandalone}>
      <!-- Dedicated host wrapper with no conditional siblings so live DOM transfer to/from Document PiP stays clean. -->
      <div class="phone-host" bind:this={phoneHostEl} hidden={poppedOut}>
        <div
          bind:this={phoneFrameEl}
          class="phone-frame"
          class:is-minimal={isMinimalWindow}
          class:is-landscape={screenWidth > screenHeight}
          class:is-dragging={dragging}
          style="--screen-w: {screenWidth}; --screen-h: {screenHeight}; --screen-ratio: {screenWidth / screenHeight};"
          role="region"
          aria-label="Android app screen"
          ondragover={event => {
            event.preventDefault();
            dragging = true;
          }}
          ondragleave={() => {
            dragging = false;
          }}
          ondrop={onDrop}
        >
          <input
            bind:this={viewportApkInput}
            type="file"
            accept=".apk"
            class="visually-hidden"
            tabindex="-1"
            aria-hidden="true"
            onchange={onApkInputChange}
          />

          {#if !isMinimalWindow}
            <div class="phone-topbar">
              <span class="phone-pill" data-phase={phase}>
                <i aria-hidden="true"></i>
                {#if phase === 'running'}
                  Live · {frameCount} {frameCount === 1 ? 'frame' : 'frames'}
                {:else if phase === 'booting'}
                  Starting · {loadPercent}%
                {:else if phase === 'inspecting'}
                  Inspecting…
                {:else if phase === 'error'}
                  Error
                {:else if phase === 'stopped'}
                  Stopped
                {:else}
                  Ready
                {/if}
              </span>
              <div class="phone-topbar-right">
                <span class="phone-dims">{screenWidth}×{screenHeight}</span>
                <button
                  type="button"
                  class="phone-popout-icon"
                  onclick={togglePopout}
                  aria-label={poppedOut ? 'Dock app back into page' : 'Pop out app into floating window'}
                  title={poppedOut ? 'Dock back' : 'Pop out window'}
                >
                  {#if poppedOut}
                    <svg class="icon" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
                      <path d="M9 14 4 9l5-5" /><path d="M20 20v-7a4 4 0 0 0-4-4H4" />
                    </svg>
                  {:else}
                    <svg class="icon" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
                      <path d="M15 3h6v6" /><path d="M10 14 21 3" /><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
                    </svg>
                  {/if}
                </button>
              </div>
            </div>
          {/if}

          <div class="phone-viewport" style="aspect-ratio: {screenWidth} / {screenHeight};">
            <canvas
              bind:this={canvasEl}
              class="phone-canvas"
              class:is-visible={frameCount > 0}
              width="360"
              height="640"
              tabindex="0"
              aria-label="Interactive Android application canvas. Click or drag to interact; focus and type for keyboard input."
              use:canvasInput
            ></canvas>

            {#if frameCount === 0}
              {#if phase === 'booting' || phase === 'inspecting'}
                <div class="phone-loading" role="status" aria-live="polite">
                  <div class="loader-emblem" aria-hidden="true">
                    <span class="loader-ring"></span>
                    <img
                      src={appIconUrl || `${home}spectre.svg`}
                      class:has-app-icon={Boolean(appIconUrl)}
                      width="34"
                      height="34"
                      alt=""
                    />
                  </div>

                  <div class="loader-heading">
                    <p class="loader-app">{apkInfo?.label || apkFile?.name || 'Starting APK'}</p>
                    {#if apkInfo?.package}
                      <p class="loader-pkg">{apkInfo.package}</p>
                    {/if}
                  </div>

                  <div class="loader-progress">
                    <div
                      class="loader-bar"
                      role="progressbar"
                      aria-label="Application startup progress"
                      aria-valuemin="0"
                      aria-valuemax="100"
                      aria-valuenow={loadPercent}
                    >
                      <div class="loader-fill" style="width: {Math.max(6, loadPercent)}%;"></div>
                    </div>
                    <div class="loader-meta">
                      <span>{loadPercent}%</span>
                      <span>Elapsed {formatElapsed(bootElapsedSec)}</span>
                    </div>
                  </div>

                  <p class="loader-detail">{loadDetail || statusMessage}</p>

                  <ol class="loader-steps" aria-label="Startup steps">
                    {#each LOAD_STEPS as step (step.id)}
                      {@const state = stepState(step.id)}
                      <li data-state={state}>
                        <span class="loader-dot" aria-hidden="true">
                          {#if state === 'done'}
                            <svg viewBox="0 0 16 16" width="11" height="11" focusable="false">
                              <path d="M3.2 8.4 6.4 11.4 12.8 4.8" />
                            </svg>
                          {/if}
                        </span>
                        <span>{step.label}</span>
                      </li>
                    {/each}
                  </ol>

                  <p class="loader-footer">100% local in WebAssembly · Zero telemetry</p>
                </div>
              {:else}
                <div class="phone-placeholder">
                  {#if errorMessage}
                    <p class="placeholder-error" role="alert">{errorMessage}</p>
                  {/if}
                  {#if !errorMessage}
                    <p class="placeholder-title">{phase === 'stopped' ? 'App stopped' : installHint || 'Drop an .apk here'}</p>
                    <p class="placeholder-sub">
                      Experimental support for pure DEX and <code>arm64-v8a</code> apps. Your APK stays on this device.
                    </p>
                  {/if}
                  <button
                    type="button"
                    class="button secondary placeholder-pick"
                    use:windowButton={pickApkFile}
                  >
                    Choose an APK file
                  </button>
                </div>
              {/if}
            {/if}
          </div>

          {#if isMinimalWindow}
            <div class="minimal-footer" role="toolbar" aria-label="App navigation">
              <div class="minimal-footer-nav">
                <button
                  type="button"
                  class="minimal-nav-btn"
                  use:windowButton={sendBack}
                  disabled={phase !== 'running'}
                  aria-label="Back"
                  title="Back"
                >
                  <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" focusable="false">
                    <path d="M10.2 3.2 5.4 8l4.8 4.8" />
                  </svg>
                </button>
                <button
                  type="button"
                  class="minimal-nav-btn"
                  use:windowButton={sendForward}
                  disabled={phase !== 'running'}
                  aria-label="Forward"
                  title="Forward"
                >
                  <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" focusable="false">
                    <path d="M5.8 3.2 10.6 8l-4.8 4.8" />
                  </svg>
                </button>
              </div>

              <div class="minimal-footer-title" title={installHint || minimalAppTitle}>
                {#if appIconUrl}
                  <img class="minimal-footer-icon" src={appIconUrl} width="14" height="14" alt="" />
                {/if}
                <span class="minimal-footer-text">
                  {#if installHint}
                    {installHint}
                  {:else if phase === 'booting' || phase === 'inspecting'}
                    {`${minimalAppTitle} · ${loadPercent}%`}
                  {:else if phase === 'error'}
                    {`${minimalAppTitle} · Error`}
                  {:else}
                    {minimalAppTitle}
                  {/if}
                </span>
              </div>

              <div class="minimal-footer-actions">
                {#if !isInstalledPwa}
                  <button
                    type="button"
                    class="minimal-install-btn"
                    use:windowButton={installWebApp}
                    disabled={installBusy}
                    aria-label={`Install ${minimalAppTitle}`}
                    title={`Install ${minimalAppTitle}`}
                  >
                    {installBusy ? '…' : 'Install'}
                  </button>
                {/if}
                {#if poppedOut}
                  <button
                    type="button"
                    class="minimal-nav-btn"
                    use:windowButton={dockBack}
                    aria-label="Dock back into page"
                    title="Dock back"
                  >
                    <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" focusable="false">
                      <path d="M6.5 10.5 3 7l3.5-3.5" /><path d="M13 13v-3a3 3 0 0 0-3-3H3" />
                    </svg>
                  </button>
                {/if}
              </div>
            </div>
          {:else}
            <div class="phone-controls" role="toolbar" aria-label="App screen controls">
              <button type="button" class="control-btn" onclick={sendBack} disabled={phase !== 'running'}>
                Back
              </button>
              <button type="button" class="control-btn" onclick={toggleRotate} disabled={phase === 'booting' || phase === 'inspecting'}>
                Rotate
              </button>
              <button type="button" class="control-btn" onclick={toggleMute} aria-pressed={muted}>
                {muted ? 'Unmute' : 'Mute'}
              </button>
              <button type="button" class="control-btn" onclick={saveScreenshot} disabled={frameCount === 0}>
                Screenshot
              </button>
              <button
                type="button"
                class="control-btn control-popout"
                onclick={togglePopout}
                aria-pressed={poppedOut}
              >
                {poppedOut ? 'Dock back' : 'Pop out'}
              </button>
              {#if deferredInstallPrompt && !isInstalledPwa}
                <button
                  type="button"
                  class="control-btn control-install"
                  onclick={installWebApp}
                  disabled={installBusy}
                >
                  {installBusy ? 'Installing…' : 'Install app'}
                </button>
              {/if}
              <button
                type="button"
                class="control-btn control-stop"
                onclick={() => stopSession(false)}
                disabled={phase !== 'running' && phase !== 'booting' && phase !== 'inspecting'}
              >
                Stop
              </button>
            </div>
          {/if}
        </div>
      </div>

      {#if poppedOut && !isStandalone}
        <div class="phone-popped-card" role="status">
          <p class="placeholder-title">{apkInfo?.label || 'App'} is popped out</p>
          <p class="placeholder-sub">
            The live Android screen is running in a floating window. Close it or click below to bring it back here.
          </p>
          <button type="button" class="button secondary" onclick={dockBack}>
            Bring window back
          </button>
        </div>
      {/if}

      {#if !isStandalone}
        <details class="runner-logs" bind:open={logsOpen}>
          <summary>
            <span>Runtime console</span>
            <span class="disclosure-icon" aria-hidden="true">
              <svg class="icon" data-icon="plus" viewBox="0 0 24 24" focusable="false">
                <path d="M5 12h14" /><path d="M12 5v14" />
              </svg>
            </span>
          </summary>
          <div class="runner-log-body">
            <pre><code>{logText || 'No runtime output yet. Start an APK to stream standalone ART and Shiraz logs here.'}</code></pre>
          </div>
        </details>
      {/if}
    </div>

    {#if !isStandalone}
      <form
        class="builder-panel runner-panel"
      onsubmit={event => {
        event.preventDefault();
        launchApk();
      }}
      aria-busy={phase === 'inspecting' || phase === 'booting'}
    >
      <fieldset disabled={phase === 'inspecting' || phase === 'booting' || clearingData}>
        <legend class="visually-hidden">Browser APK runner configuration</legend>

        <label class="runner-file" for="runner-apk">
          <span class="runner-file-action">{apkFile ? 'Change APK' : 'Choose APK'}</span>
          <span class="runner-file-name">
            {apkFile ? `${apkFile.name} · ${formatSize(apkFile.size)}` : 'Android™ APK from this device'}
          </span>
          <input
            id="runner-apk"
            bind:this={apkInput}
            type="file"
            accept=".apk"
            onchange={onApkInputChange}
          />
        </label>

        <div class="builder-base">
          <strong>{localRuntimeFile ? `Local: ${localRuntimeFile.name}` : runtimeBadge}</strong>
          <p>{localRuntimeFile ? `${formatSize(localRuntimeFile.size)} · read locally in browser` : runtimeDetail}</p>
          <div class="runner-accel-strip" aria-label="Local acceleration status">
            {#if isolation.smpReady}
              <span class="runner-chip" data-active="true">
                SMP · up to {Math.min(4, isolation.hardwareConcurrency)} CPUs
              </span>
            {:else}
              <span class="runner-chip" data-active="false">1 CPU</span>
              {#if swReadyForReload && phase !== 'running' && phase !== 'booting' && phase !== 'inspecting'}
                <button
                  type="button"
                  class="runner-chip-btn"
                  onclick={() => window.location.reload()}
                >
                  Reload for multi-core SMP
                </button>
              {/if}
            {/if}
            {#if runtimeTelemetry}
              <span class="runner-chip" data-active="true">
                {runtimeTelemetry.transport === 'virgl+fb0'
                  ? 'WebGL2 virgl'
                  : runtimeTelemetry.transport === 'fb0'
                    ? 'Zero-copy /dev/fb0'
                    : 'PPM fallback'}
              </span>
              <span class="runner-chip" data-active={runtimeTelemetry.hasBootArt ? 'true' : 'false'}>
                {runtimeTelemetry.artMode.toUpperCase()}{runtimeTelemetry.hasBootArt ? ' + boot.art' : ''}
              </span>
              {#if runtimeTelemetry.bootKind !== 'cold'}
                <span class="runner-chip" data-active="true">
                  {runtimeTelemetry.bootKind === 'warm-reuse' ? 'Warm VM' : 'OPFS snapshot'}
                </span>
              {/if}
            {/if}
          </div>
        </div>

        {#if apkInfo}
          <dl class="apk-summary">
            <div>
              <dt>Package</dt>
              <dd><code>{apkInfo.package}</code></dd>
            </div>
            <div>
              <dt>Activity</dt>
              <dd><code>{apkInfo.activity}</code></dd>
            </div>
            <div>
              <dt>Native ABI</dt>
              <dd>
                {#if apkInfo.native}
                  <code>arm64-v8a</code> ({apkInfo.native_libs.length} {apkInfo.native_libs.length === 1 ? 'library' : 'libraries'})
                {:else}
                  Pure DEX (no native libraries)
                {/if}
              </dd>
            </div>
          </dl>
        {/if}

        <div class="runner-option-grid">
          <div>
            <label for="runner-art-mode">ART execution</label>
            <select id="runner-art-mode" bind:value={artMode}>
              <option value="auto">Auto with crash recovery</option>
              <option value="aot">Boot AOT (hybrid)</option>
              <option value="interpreter">Interpreter</option>
              <option value="jit">ART JIT (exp.)</option>
            </select>
          </div>
          <div>
            <label for="runner-memory">Guest RAM</label>
            <select id="runner-memory" bind:value={memoryMiB}>
              <option value={512}>512 MiB</option>
              <option value={768}>768 MiB (rec.)</option>
              <option value={1024}>1024 MiB</option>
              <option value={1536}>1536 MiB</option>
            </select>
          </div>
          <div>
            <label for="runner-cpus">Virtual CPUs</label>
            <select id="runner-cpus" bind:value={cpuCount}>
              <option value="auto">
                {isolation.smpReady ? `Auto (${isolation.recommendedCpus} CPUs · SMP)` : 'Auto (1 CPU)'}
              </option>
              <option value="1">1 CPU</option>
              <option value="2" disabled={!isolation.smpReady}>2 CPUs (SMP)</option>
              <option value="4" disabled={!isolation.smpReady}>4 CPUs (SMP)</option>
            </select>
          </div>
          <div>
            <label for="runner-fast-boot">VM fast boot</label>
            <select id="runner-fast-boot" bind:value={fastBootMode}>
              <option value="snapshot">Warm VM + OPFS snapshot</option>
              <option value="warm">Warm VM reuse only</option>
              <option value="cold">Cold boot each run</option>
            </select>
          </div>
        </div>

        <label class="builder-checkbox" for="runner-persist">
          <input id="runner-persist" type="checkbox" bind:checked={persistData} />
          <span>Keep this APK and its app data in this browser (IndexedDB)</span>
        </label>

        <details class="runner-override">
          <summary>
            <span>Experimental acceleration (APK OAT cache &amp; WebGL2 GPU)</span>
            <span class="disclosure-icon" aria-hidden="true">
              <svg class="icon" data-icon="plus" viewBox="0 0 24 24" focusable="false">
                <path d="M5 12h14" /><path d="M12 5v14" />
              </svg>
            </span>
          </summary>
          <label class="builder-checkbox" for="runner-precompile-apk">
            <input
              id="runner-precompile-apk"
              type="checkbox"
              bind:checked={precompileApk}
              disabled={!persistData}
            />
            <span>Pre-compile APK on /data (quicken OAT cache for faster repeat launches)</span>
          </label>
          <label class="builder-checkbox" for="runner-gpu">
            <input id="runner-gpu" type="checkbox" bind:checked={enableGpu} />
            <span>Experimental WebGL2 GPU (virglrenderer; requires runtime built with --keep-gpu)</span>
          </label>
        </details>

        <details class="runner-override">
          <summary>
            <span>Runtime image override (.erofs, .img, or aarch64 .AppImage)</span>
            <span class="disclosure-icon" aria-hidden="true">
              <svg class="icon" data-icon="plus" viewBox="0 0 24 24" focusable="false">
                <path d="M5 12h14" /><path d="M12 5v14" />
              </svg>
            </span>
          </summary>
          <label for="runner-runtime-file">Local Shiraz aarch64 runtime</label>
          <input
            id="runner-runtime-file"
            bind:this={localRuntimeInput}
            type="file"
            accept=".erofs,.img,.ext4,.AppImage"
            onchange={onRuntimeInputChange}
          />
          <p class="builder-note">
            Build a trimmed runtime locally with <code>python3 scripts/make_browser_runtime.py</code> or select a
            <code>Shiraz-Browser-Base-*-aarch64.AppImage</code> from GitHub Releases.
          </p>
        </details>

        <div class="runner-submit-row">
          <button
            class="button primary"
            id="runner-launch"
            type="submit"
            disabled={supportState.checked && !supportState.ok}
          >
            {#if phase === 'inspecting'}
              Inspecting APK…
            {:else if phase === 'booting'}
              Starting app…
            {:else if phase === 'running'}
              Restart APK
            {:else}
              Run APK in browser
            {/if}
            <svg class="icon" data-icon="arrow" viewBox="0 0 24 24" aria-hidden="true">
              <path d="M13.5 4.5 21 12m0 0-7.5 7.5" /><path d="M21 12H3" />
            </svg>
          </button>

          <button
            type="button"
            class="button secondary runner-clear-btn"
            onclick={resetStorage}
            disabled={clearingData}
          >
            {clearingData ? 'Clearing…' : 'Clear saved data'}
          </button>
        </div>
      </fieldset>

      <p
        class="builder-status"
        id="runner-status"
        data-state={phase === 'error' ? 'error' : phase === 'running' ? 'success' : ''}
        role="status"
        aria-live="polite"
      >
        {errorMessage || statusMessage}
      </p>

      <p class="builder-note">
        Experimental client-side execution. Runs software-composited Android apps locally inside your browser tab
        (offline by default, zero telemetry; no Google Play Services; 32-bit-only APKs are rejected). Only run APKs you
        trust.
      </p>
      </form>
    {/if}
  </section>

  {#if !isStandalone}
    <section class="unkernel-credit" aria-labelledby="unkernel-credit-title">
      <div class="unkernel-credit-head">
        <p class="eyebrow">Powered by open source</p>
        <h2 id="unkernel-credit-title">Built on <span>unkernel</span>.</h2>
      </div>
      <div class="unkernel-credit-body">
        <p>
          This in-browser runner is made possible by
          <a href="https://github.com/pithings/unkernel"><strong>unkernel</strong></a> by
          <strong>Pooya Parsa (pi0)</strong> — an open-source project that compiles a real Linux 7.3 kernel with a real
          MMU directly to WebAssembly and runs unmodified <code>aarch64</code> user-space binaries via
          <code>kwemu</code> (an ARM64 CPU emulator and WebAssembly JIT).
        </p>
        <p>
          Shiraz uses only the local self-hosted <code>unkernel</code> WebAssembly bundle and SDK over standard Linux
          syscalls — offline by default, with zero telemetry, no Wisp relay connections, and no requests to
          <code>unkernel.dev</code>.
        </p>
        <div class="unkernel-links">
          <a class="button secondary" href="https://github.com/pithings/unkernel">
            pithings/unkernel on GitHub
            <svg class="icon" data-icon="external" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
              <path d="m4.5 19.5 15-15m0 0H8.25m11.25 0v11.25" />
            </svg>
          </a>
          <a class="button secondary" href="https://unkernel.dev/">
            unkernel.dev
            <svg class="icon" data-icon="external" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
              <path d="m4.5 19.5 15-15m0 0H8.25m11.25 0v11.25" />
            </svg>
          </a>
          <a class="guide-link" href="{home}licenses/unkernel.txt">
            unkernel license &amp; third-party notices (MIT / GPL-2.0)
            <svg class="icon" data-icon="external" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
              <path d="m4.5 19.5 15-15m0 0H8.25m11.25 0v11.25" />
            </svg>
          </a>
        </div>
      </div>
    </section>

    <section class="faq-subpage" aria-labelledby="run-faq-title">
      <div class="faq-block faq-wide">
        <p class="eyebrow">Frequently asked</p>
        <h2 id="run-faq-title">How in-browser execution works.</h2>
        {#each runFaqs as item (item.q)}
          <details class="source-build faq-item">
            <summary>
              {item.q}
              <span class="disclosure-icon" aria-hidden="true">
                <svg class="icon" data-icon="plus" viewBox="0 0 24 24" focusable="false">
                  <path d="M5 12h14" /><path d="M12 5v14" />
                </svg>
              </span>
            </summary>
            <div class="build-content"><p>{item.a}</p></div>
          </details>
        {/each}
      </div>
    </section>
  {/if}
</main>

{#if !isStandalone}
  <Footer />
{/if}
