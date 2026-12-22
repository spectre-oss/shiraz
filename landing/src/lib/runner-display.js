// SPDX-License-Identifier: GPL-3.0-only

// kwfb can report a page dirty on every guest redraw even if the bytes
// have not changed. Compare complete frames, including a one-pixel caret.
function samePixels(a, b) {
  if (a.width !== b.width || a.height !== b.height) return false;
  const left = new Uint32Array(a.data.buffer, a.data.byteOffset, a.data.byteLength / 4);
  const right = new Uint32Array(b.data.buffer, b.data.byteOffset, b.data.byteLength / 4);
  for (let i = 0; i < left.length; i++) {
    if (left[i] !== right[i]) return false;
  }
  return true;
}

export function createFrameReader() {
  let front = null;
  let spare;
  let blackSince;
  let cleared;
  return {
    get pending() {
      return blackSince !== undefined;
    },
    get current() {
      return front;
    },
    get buffer() {
      return spare;
    },
    changed(frame, now = performance.now()) {
      // Some transports report only dirty frames. Keep the candidate while
      // the mode switch settles, even if the next probe reports no changes.
      frame ??= cleared;
      if (!frame?.data || !frame.width || !frame.height) return false;
      // kwfb supplies a cleared surface during a mode switch. Keep the
      // previous frame until the replacement arrives. An intentionally
      // black app is still displayed after the short grace period.
      if (!front || front.width !== frame.width || front.height !== frame.height) {
        const pixels = new Uint32Array(frame.data.buffer, frame.data.byteOffset, frame.data.byteLength / 4);
        if (!pixels.some(pixel => (pixel & 0x00ffffff) !== 0)) {
          blackSince ??= now;
          if (now - blackSince < 120) {
            cleared = frame;
            spare = frame.data;
            return false;
          }
        }
      }
      blackSince = undefined;
      cleared = undefined;
      if (front && samePixels(front, frame)) {
        spare = frame.data;
        return false;
      }
      spare = front?.data;
      front = frame;
      return true;
    }
  };
}

// A single rAF owns reading and painting. An idle /dev/fb0 needs only a
// few probes per second. Input and mode changes wake it immediately.
export function followDisplay(vm, { draw, drawGpu }) {
  const reader = createFrameReader();
  let active = false;
  let stopped = false;
  let raf = 0;
  let timer = 0;
  let lastFrame = -1;
  let busyUntil = 0;
  const worker = typeof vm.frameSeq === 'number';

  function cancel() {
    clearTimeout(timer);
    cancelAnimationFrame(raf);
    raf = timer = 0;
  }

  function schedule() {
    if (!raf && !stopped && (active || drawGpu)) raf = requestAnimationFrame(paint);
  }

  function wake() {
    if (stopped) return;
    busyUntil = performance.now() + 450;
    if (timer) {
      clearTimeout(timer);
      timer = 0;
      vm.requestFrame?.();
    }
    schedule();
  }

  function paint(now) {
    raf = 0;
    if (stopped) return;
    if (drawGpu && vm.gl?.gpu?.scanout) {
      drawGpu(vm.gl.gpu);
      schedule();
      return;
    }
    if (!active) {
      if (drawGpu) schedule();
      return;
    }
    if (reader.pending || !worker || lastFrame !== vm.frameSeq) {
      lastFrame = vm.frameSeq;
      // frame() already requests the next buffer in worker mode.
      const fb = vm.frame(reader.buffer);
      if (reader.changed(fb, now)) {
        busyUntil = now + 450;
        draw(reader.current);
      }
    } else {
      vm.requestFrame();
    }
    if (now < busyUntil) schedule();
    else
      timer = setTimeout(() => {
        timer = 0;
        schedule();
      }, 64);
  }

  return {
    wake,
    mode(open) {
      active = Boolean(open);
      if (!active && !drawGpu) cancel();
      else {
        vm.requestFrame?.();
        wake();
      }
    },
    stop() {
      stopped = true;
      cancel();
    }
  };
}
