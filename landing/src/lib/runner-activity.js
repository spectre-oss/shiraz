// SPDX-License-Identifier: GPL-3.0-only

// Older published runtimes redirect ART output. Both state and cache have
// run-* directories, but only one contains the logs. Start with a fresh
// work area so an earlier launch can never supply the next app's output.
const legacyConsole = `
APP=$$
# Use fresh paths even on fallback, after the previous run wrote a crash log.
tmp=$(mktemp -d /tmp/home/attempt-XXXXXX) || exit 1
export XDG_STATE_HOME="$tmp/state" XDG_CACHE_HOME="$tmp/cache"
mkdir -p "$XDG_STATE_HOME" "$XDG_CACHE_HOME" || exit 1
(
  while kill -0 "$APP" 2>/dev/null; do
    for log in "$XDG_STATE_HOME"/shiraz-apps/*/runs/run-*/stderr.log "$XDG_CACHE_HOME"/shiraz-apps/*/runs/run-*/stderr.log; do
      if [ -f "$log" ]; then
        tail -n +1 -f "$log" "$(dirname "$log")/stdout.log" &
        watcher=$!
        while kill -0 "$APP" 2>/dev/null; do sleep 0.2; done
        kill "$watcher" 2>/dev/null || true
        wait "$watcher" 2>/dev/null || true
        exit
      fi
    done
    sleep 0.2
  done
) &
`;

export function guestCommand({ runtimeCaps, persistData, useVirgl, audio, sessionFs, heapMiB, initHeapMiB, width, height }, mode) {
  // The guest takes input from the browser. SDL's evdev console restoration
  // hooks re-raise SIGSEGV and SIGBUS, losing the fault address ART needs
  // for implicit null checks. Leave signal handling and the virtual tty alone.
  const renderer = useVirgl
    ? 'export GALLIUM_DRIVER=virpipe LIBGL_ALWAYS_SOFTWARE=1 SHIRAZ_RENDERER=auto SHIRAZ_CANVAS=auto'
    : 'export SDL_VIDEODRIVER=dummy SDL_RENDER_DRIVER=software SHIRAZ_RENDERER=software SHIRAZ_CANVAS=software';
  const launch = `/tmp/shiraz/usr/lib/ld-linux-aarch64.so.1 --library-path /tmp/shiraz/usr/lib /tmp/shiraz/usr/bin/shiraz-app --no-sandbox --width ${Math.round(width)} --height ${Math.round(height)}`;
  return `
export HOME=/tmp/home
export XDG_DATA_HOME=${persistData ? '/data/shiraz/.local/share' : '/tmp/home/.local/share'}
export XDG_CACHE_HOME=/tmp/home/.cache
export XDG_STATE_HOME=/tmp/home/.local/state
mkdir -p "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME" || exit 1
${renderer}
export SHIRAZ_BROWSER_RUNTIME=1
export SHIRAZ_APPDIR=/tmp/shiraz
export SDL_NO_SIGNAL_HANDLERS=1 SDL_INPUT_LINUX_KEEP_KBD=1
export SHIRAZ_ART_MODE=${mode}
export SHIRAZ_ART_HEAP_MB=${heapMiB}
${runtimeCaps.hasAotLauncher ? `export SHIRAZ_ART_INIT_HEAP_MB=${initHeapMiB}` : ''}
export SHIRAZ_PRESENT_FB=/dev/fb0
${sessionFs ? 'export SHIRAZ_PRESENT_SNAPSHOT=/mnt/session/frame.ppm' : ''}
export SHIRAZ_LIVE_INPUT=/tmp/input.txt
${audio ? '' : 'export SHIRAZ_AUDIO_DEVICE=null'}
${runtimeCaps.directConsole ? '' : legacyConsole}
exec ${launch}
`;
}

const crashNames = new Map([[4, 'SIGILL'], [7, 'SIGBUS'], [11, 'SIGSEGV']]);

function crashSignal(info) {
  const number = info.type === 'signal' ? info.signal : info.type === 'exit' ? info.code - 128 : undefined;
  return crashNames.has(number) ? number : undefined;
}

export function exitMessage(info) {
  if (info.message) return info.message;
  if (info.type === 'exit' && info.code === 0) return '';
  const number = crashSignal(info);
  if (number) return `Android stopped on ${crashNames.get(number)} (signal ${number}). Open Runtime console for the crash log.`;
  const reason = info.type === 'signal' ? `signal ${info.signal}` : info.type === 'exit' ? `code ${info.code}` : 'a lost connection to the guest';
  return `The app exited with ${reason}. Open Runtime console for details.`;
}

// ART 9 can log its fatal signal and then hang while unwinding in emulation.
// Detect the diagnostic even when it straddles two pipe reads.
function fatalSignal(text) {
  const match = /(?:^|\n)Fatal signal (4|7|11) \((SIGILL|SIGBUS|SIGSEGV)\)/.exec(text);
  if (match && crashNames.get(Number(match[1])) === match[2]) return Number(match[1]);
}

export async function finishWithin(promise, ms) {
  let timer;
  try {
    return await Promise.race([
      promise.then(
        () => true,
        () => false
      ),
      new Promise(resolve => {
        timer = setTimeout(() => resolve(false), ms);
      })
    ]);
  } finally {
    clearTimeout(timer);
  }
}

// A rejected pipe or terminated kernel must always resolve the lifecycle.
// The UI owns shutdown. Never retry a voluntary exit or replay user input.
export async function launchActivity(vm, settings) {
  const { signal, onLog, onRetry, onExit, hasFrame } = settings;
  let mode = settings.mode;
  let closed = false;
  let current;
  let fatal;
  let crashTimer;
  let watchdog;
  let feeder;
  let writer;

  function kill(proc) {
    try {
      proc?.kill('SIGKILL');
    } catch {
      // Already gone.
    }
  }

  async function pump(stream, proc) {
    const decoder = new TextDecoder();
    let tail = '';
    for await (const chunk of stream) {
      if (closed || current !== proc) break;
      const text = decoder.decode(chunk, { stream: true }).replaceAll('\0', '');
      if (!text) continue;
      onLog(text);
      if (fatal) continue;
      const lines = tail + text;
      tail = lines.slice(-96);
      fatal = fatalSignal(lines);
      if (!fatal) continue;
      if (!hasFrame()) {
        kill(proc);
        continue;
      }
      // A hung ART unwinder after launch used to leave a frozen canvas
      // forever. Allow a short diagnostic dump, then release the guest.
      crashTimer = setTimeout(() => {
        if (closed || current !== proc) return;
        kill(proc);
        finish({ type: 'signal', signal: fatal });
      }, 1000);
    }
  }

  async function start() {
    signal.throwIfAborted();
    const proc = await vm.spawn('sh', ['-c', guestCommand(settings, mode)], { pty: false });
    if (closed || signal.aborted) {
      kill(proc);
      signal.throwIfAborted();
      return;
    }
    current = proc;
    fatal = undefined;
    const pipes = Promise.all([pump(proc.stdout, proc), pump(proc.stderr, proc)]);
    Promise.all([proc.ended, pipes])
      .then(async ([info]) => {
        if (closed) return;
        clearTimeout(crashTimer);
        const crashed = fatal || crashSignal(info);
        if (!signal.aborted && !hasFrame() && settings.auto && mode === 'aot' && crashed) {
          mode = 'interpreter';
          onRetry();
          await start();
          return;
        }
        finish(fatal ? { type: 'signal', signal: fatal } : info);
      })
      .catch(error => finish({ message: error.message || 'Lost the Android process.' }));
  }

  function finish(info) {
    if (closed) return;
    closed = true;
    clearTimeout(watchdog);
    clearTimeout(crashTimer);
    void writer?.close().catch(() => {});
    onExit(info);
  }

  try {
    signal.throwIfAborted();
    feeder = await vm.spawn('sh', ['-c', 'cat >> /tmp/input.txt'], { pty: false });
    feeder.stdout.cancel().catch(() => {});
    feeder.stderr.cancel().catch(() => {});
    writer = feeder.stdin.getWriter();
    await start();
    signal.throwIfAborted();
  } catch (error) {
    closed = true;
    kill(current);
    kill(feeder);
    void writer?.abort().catch(() => {});
    throw error;
  }

  if (!closed)
    watchdog = setTimeout(() => {
      if (closed || hasFrame()) return;
      kill(current);
      finish({ message: 'Android did not draw a frame in time. Check Runtime console and try Interpreter mode.' });
    }, settings.timeout);
  return {
    sendCommand(line) {
      if (closed) return;
      // A stream writer preserves order, including a press followed by a
      // release in the same animation frame.
      writer.write(line + '\n').catch(() => {
        if (closed) return;
        kill(current);
        finish({ message: 'The Android input connection closed. Restart the app.' });
      });
    },
    async stop() {
      if (closed) return;
      closed = true;
      clearTimeout(watchdog);
      clearTimeout(crashTimer);
      const closing = writer.write('close\n').then(() => writer.close());
      if (!(await finishWithin(Promise.all([closing, current?.ended, feeder.ended]), 1100))) {
        kill(current);
        kill(feeder);
        await finishWithin(Promise.all([current?.ended, feeder.ended]), 400);
      }
    }
  };
}
