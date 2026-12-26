// SPDX-License-Identifier: GPL-3.0-only
import test from 'node:test';
import assert from 'node:assert/strict';
import { createFrameReader } from '../src/lib/runner-display.js';
import { exitMessage, guestCommand, launchActivity } from '../src/lib/runner-activity.js';
import { keyboardEventToLiveCommands, publishedDiskIdentity, runtimeReadPlan } from '../src/lib/unkernel-runner.js';

test('skip identical frames while preserving the previous buffer and one-pixel edits', () => {
  const reader = createFrameReader();
  const frame = data => ({ width: 3, height: 2, data });
  const a = new Uint8ClampedArray(24).fill(255);
  const b = a.slice();
  assert.ok(reader.changed(frame(a)));
  assert.equal(reader.buffer, undefined);
  assert.equal(reader.changed(frame(b)), false);
  assert.equal(reader.buffer, b);
  reader.buffer[20]--;
  assert.ok(reader.changed(frame(b)));
  assert.equal(reader.buffer, a);
  assert.ok(reader.changed(frame(a)));
  assert.equal(reader.changed({ width: 2, height: 3, data: b }), true);
});

test('hold a cleared framebuffer on rotation but allow genuinely black content', () => {
  const reader = createFrameReader();
  const black = { width: 2, height: 1, data: new Uint8ClampedArray([0, 0, 0, 255, 0, 0, 0, 255]) };
  const full = { ...black, width: 1, height: 2, data: new Uint8ClampedArray(8).fill(255) };
  assert.ok(reader.changed(full, 0));
  assert.equal(reader.changed(black, 10), false);
  assert.equal(reader.pending, true);
  assert.equal(reader.changed(null, 100), false);
  assert.equal(reader.current, full);
  assert.equal(reader.changed(null, 131), true);
  assert.equal(reader.current, black);
  assert.equal(reader.pending, false);
  assert.ok(reader.changed(full, 140));
  assert.equal(reader.changed(black, 180), false);
  assert.ok(reader.changed({ ...black, data: full.data.slice() }, 192));
  assert.equal(reader.pending, false);
  assert.equal(reader.changed(null, 200), false);
  assert.ok(reader.changed(black, 208), 'ordinary frame must not be delayed');
});

test('only same-origin release disks have a stable identity across Pages deployments', () => {
  const origin = 'https://shiraz.foo';
  const url = new URL('/nested/base/Shiraz-Browser-Runtime-1.2.3-aarch64.erofs', origin);
  const source = { version: '1.2.3', sha256: 'a'.repeat(64), size: 108 * 1024 * 1024, format: 'erofs' };
  assert.deepEqual(publishedDiskIdentity(source, url, origin), { ignoreValidator: true, sha256: source.sha256 });
  for (const changes of [{ version: '1.2.4' }, { sha256: 'incomplete' }, { size: 0 }, { format: 'ext4' }]) {
    assert.deepEqual(publishedDiskIdentity({ ...source, ...changes }, url, origin), {});
  }
  for (const other of [new URL(url.pathname, 'https://other.invalid'), new URL('custom.erofs', url), new URL('?override=1', url)]) {
    assert.deepEqual(publishedDiskIdentity(source, other, origin), {});
  }
});

test('read only on demand for constrained devices and unrecognized images', () => {
  const mib = 1024 * 1024;
  const source = { format: 'erofs', size: 108 * mib };
  const device = { connection: { downlink: 10, effectiveType: '4g' }, deviceMemory: 8 };
  assert.equal(runtimeReadPlan(source, device).prefetch, 64 * mib);
  assert.equal(runtimeReadPlan(source, { connection: { downlink: 6 } }).prefetch, 36 * mib);
  for (const options of [
    {},
    { ...device, deviceMemory: 2 },
    { connection: { downlink: 2 } },
    { connection: { downlink: 10, saveData: true } },
    { connection: { downlink: 10, effectiveType: '3g' } }
  ]) {
    assert.deepEqual(runtimeReadPlan(source, options), { chunkSize: mib / 4, prefetch: false });
  }
  assert.equal(runtimeReadPlan({ ...source, size: 40 * mib }, device).prefetch, false);
  assert.equal(runtimeReadPlan({ ...source, format: 'ext4' }, device).prefetch, false);
});

test('key input has no line terminator or extra command and respects browser shortcuts', () => {
  const down = key => keyboardEventToLiveCommands({ key }, true);
  assert.deepEqual(down('ArrowRight'), ['keydown "Right"']);
  assert.deepEqual(keyboardEventToLiveCommands({ key: 'Enter' }, false), ['keyup "Return"']);
  assert.deepEqual(down('😃'), ['text "😃"']);
  assert.deepEqual(down('و'), ['text "و"']);
  assert.deepEqual(down('"'), ['text "\\\""']);
  for (const s of ['\n', '\r', '\0', 'Tab', 'Control', 'toString']) assert.deepEqual(down(s), []);
  assert.deepEqual(keyboardEventToLiveCommands({ key: 'ArrowLeft', altKey: true }, true), []);
});

test('clean exit, nonzero exit, signal and boot failures remain distinguishable', () => {
  assert.equal(exitMessage({ type: 'exit', code: 0 }), '');
  assert.match(exitMessage({ type: 'exit', code: 10 }), /code 10/);
  assert.match(exitMessage({ type: 'signal', signal: 11 }), /signal 11/);
  assert.equal(exitMessage({ message: 'Lost the worker' }), 'Lost the worker');
});

const defaults = {
  mode: 'aot',
  auto: true,
  signal: new AbortController().signal,
  runtimeCaps: { hasAotLauncher: true, directConsole: true },
  persistData: true,
  width: 360,
  height: 640,
  heapMiB: 256,
  initHeapMiB: 32,
  timeout: 2000,
  onLog() {},
  hasFrame: () => false
};

test('older launchers follow a fresh log directory, new launchers stream directly', () => {
  const old = guestCommand({ ...defaults, runtimeCaps: {}, persistData: false }, 'interpreter');
  assert.match(old, /XDG_STATE_HOME.*stderr\.log/);
  assert.match(old, /XDG_CACHE_HOME.*stderr\.log/);
  assert.match(old, /mktemp/);
  assert.doesNotMatch(old, /XDG_DATA_HOME=\/data/);
  const fresh = guestCommand(defaults, 'aot');
  assert.doesNotMatch(fresh, /tail -n/);
  assert.match(fresh, /SHIRAZ_BROWSER_RUNTIME=1/);
  // With an explicit ELF loader, /proc/self/exe is under usr/lib. The
  // launcher needs the root of the writable merged runtime and APK tree.
  assert.match(fresh, /^export SHIRAZ_APPDIR=\/tmp\/shiraz$/m);
  assert.match(fresh, /exec .*shiraz-app --no-sandbox/);
});

test('browser input leaves ART fault handlers and the Linux virtual tty intact', () => {
  for (const useVirgl of [true, false]) {
    for (const runtimeCaps of [{}, defaults.runtimeCaps]) {
      const command = guestCommand({ ...defaults, runtimeCaps, useVirgl }, 'aot');
      assert.match(command, /export SDL_NO_SIGNAL_HANDLERS=1 SDL_INPUT_LINUX_KEEP_KBD=1/);
    }
  }
});

function guest() {
  const launches = [];
  const input = [];
  const exits = [];
  const retries = [];
  let feederClosed = false;
  function process() {
    const ended = Promise.withResolvers();
    let out, err;
    return {
      stdout: new ReadableStream({
        start(c) {
          out = c;
        }
      }),
      stderr: new ReadableStream({
        start(c) {
          err = c;
        }
      }),
      ended: ended.promise,
      log(s) {
        err.enqueue(new TextEncoder().encode(s));
      },
      exit(info) {
        out.close();
        err.close();
        ended.resolve(info);
      },
      kill() {
        this.exit({ type: 'signal', signal: 9 });
      }
    };
  }
  const done = Promise.withResolvers();
  const vm = {
    async spawn(cmd, argv) {
      assert.equal(cmd, 'sh');
      if (argv[1].startsWith('cat')) {
        const finished = Promise.withResolvers();
        return {
          stdout: new ReadableStream(),
          stderr: new ReadableStream(),
          stdin: new WritableStream({
            write(s) {
              input.push(s);
              if (s === 'close\n') launches.at(-1)?.exit({ type: 'exit', code: 0 });
            },
            close() {
              feederClosed = true;
              finished.resolve();
            }
          }),
          kill() {
            feederClosed = true;
            finished.resolve();
          },
          ended: finished.promise
        };
      }
      const proc = process();
      launches.push(Object.assign(proc, { command: argv[1] }));
      return proc;
    }
  };
  return {
    launches,
    input,
    exits,
    retries,
    done: done.promise,
    get feederClosed() {
      return feederClosed;
    },
    start(opts) {
      return launchActivity(vm, {
        ...defaults,
        onExit(info) {
          exits.push(info);
          done.resolve(info);
        },
        onRetry() {
          retries.push(true);
        },
        ...opts
      });
    }
  };
}

test('split fatal log kills a hung boot and retries once, before the first frame only', async () => {
  const host = guest();
  await host.start();
  const first = host.launches[0];
  first.log('starting\nFatal sig');
  first.log('nal 11 (SIGSEGV) in thread\n');
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(host.launches.length, 2);
  assert.match(host.launches[1].command, /SHIRAZ_ART_MODE=interpreter/);
  host.launches[1].exit({ type: 'signal', signal: 11 });
  assert.equal((await host.done).signal, 11);
  assert.equal(host.retries.length, 1);
  assert.equal(host.exits.length, 1);
});

test('a split SIGBUS at startup retries once and preserves the fault instead of reporting SIGKILL', async () => {
  const host = guest();
  await host.start();
  host.launches[0].log('***\nFatal signal 7 (SI');
  host.launches[0].log('GBUS), code -6 (SI_TKILL)\n');
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(host.launches.length, 2);
  host.launches[1].log('Fatal signal 7 (SIGBUS), code 2 (BUS_ADRERR)\n');
  assert.match(exitMessage(await host.done), /SIGBUS \(signal 7\)/);
  assert.match(exitMessage({ type: 'exit', code: 135 }), /SIGBUS/);
  assert.equal(host.retries.length, 1);
  assert.equal(host.exits.length, 1);
});

test('a hanging native crash after a frame closes once without replaying input', async () => {
  const host = guest();
  const logs = [];
  await host.start({ hasFrame: () => true, onLog: text => logs.push(text) });
  host.launches[0].log('Fatal signal 7 (SIGBUS), code 1 (BUS_ADRALN)\n');
  host.launches[0].log('Registers:\n');
  const info = await host.done;
  assert.equal(info.signal, 7);
  assert.match(logs.join(''), /Registers/);
  assert.deepEqual(host.retries, []);
  assert.equal(host.exits.length, 1);
});

test('an ordinary log mentioning a signal does not cancel a launch', async () => {
  const host = guest();
  await host.start();
  host.launches[0].log('I/app: Fatal signal 7 (SIGBUS)\nFatal signal 7 (SIGSEGV)\n');
  host.launches[0].exit({ type: 'exit', code: 0 });
  assert.equal(exitMessage(await host.done), '');
  assert.deepEqual(host.retries, []);
});

test('never replay a running app, a manually selected mode or a clean exit', async () => {
  for (const [options, code] of [
    [{ hasFrame: () => true }, 139],
    [{ auto: false }, 139],
    [{}, 0]
  ]) {
    const host = guest();
    await host.start(options);
    host.launches[0].exit({ type: 'exit', code });
    assert.equal((await host.done).code, code);
    assert.deepEqual(host.retries, []);
  }
});

test('keep press/release order and stop without a stray exit notification', async () => {
  const host = guest();
  const session = await host.start();
  for (const line of ['down 1 2', 'up 1 2', ...keyboardEventToLiveCommands({ key: 'A' }, true)]) session.sendCommand(line);
  await session.stop();
  await session.stop();
  assert.deepEqual(host.input, ['down 1 2\n', 'up 1 2\n', 'text "A"\n', 'close\n']);
  assert.ok(host.feederClosed);
  assert.deepEqual(host.exits, []);
});

test('timeout stops an unresponsive launch, abort prevents spawning', async () => {
  const host = guest();
  await host.start({ timeout: 15 });
  assert.match((await host.done).message, /did not draw/);
  assert.deepEqual(host.retries, []);
  const cancelled = guest();
  await assert.rejects(cancelled.start({ signal: AbortSignal.abort() }), { name: 'AbortError' });
  assert.equal(cancelled.launches.length, 0);
});
