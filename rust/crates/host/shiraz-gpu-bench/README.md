# shiraz-gpu-bench

nanobench-style GPU 2D benchmark for the Shiraz Rust renderer
(`skia-rs-gpu::OpenGL2DRenderer`). Methodology and JSON layout follow Google Skia's
`bench/nanobench.cpp` (BSD-3-Clause, see `LICENSES/SKIA-NOTICE.txt`).

Headless: creates an EGL pbuffer/GLES context (Mesa surfaceless platform first), renders
deterministic UI-like scenes into a 1080x2192 FBO, calls `glFinish`, and reports
min/median/mean/p95 ms. A time-based warmup lets DVFS (Adreno devfreq) ramp clocks.

```
cargo build -p shiraz-gpu-bench --release                    # desktop
RUSTFLAGS="-C link-arg=-L<p4a-libm-dir>" \
  cargo build -p shiraz-gpu-bench --release --target aarch64-unknown-linux-gnu   # Pixel
shiraz-gpu-bench --samples 30 --warmup-ms 800 --json out.json [--filter rrect] [--size WxH]
SHIRAZ_GPU_NOBATCH=1 shiraz-gpu-bench ...   # A/B: disable the SDF/quad batcher
./compare.py before.json after.json [min_ms|median_ms|p95_ms]
```

On NixOS devices run it through the private loader, as `shiraz-daemon` does, with
`SHIRAZ_EGL_LIBRARY` pointing at libglvnd's `libEGL.so.1`.

Scenes: fill_rect_1000, fill_rect_alpha_200_large (fill rate), rrect_500, oval_300,
path_star_100 (stencil-then-cover), stroke_circle_200, lingrad_100, icons_tinted_300,
fullscreen_blit_10 (compositor bandwidth), clip_rrect_50 (stencil clip), ui_frame_mix.
Prefer `min_ms` for comparisons on phones (thermal/DVFS noise inflates median/p95).

## Results: Pixel 4a (Adreno 618 / Mesa freedreno), 1080x2192, best-of-2 interleaved runs, min_ms

| scene | before (no batching) | after (SDF quad batching) | speedup |
|---|---|---|---|
| fill_rect_1000 | 10.45 | 3.09 | 3.4x |
| fill_rect_alpha_200_large | 12.95 | 8.67 | 1.5x |
| rrect_500 | 26.74 | 4.32 | 6.2x |
| oval_300 | 10.10 | 3.31 | 3.1x |
| path_star_100 | 7.31 | 6.49 | 1.1x |
| stroke_circle_200 | 8.41 | 7.01 | 1.2x |
| lingrad_100 | 5.89 | 5.38 | 1.1x |
| icons_tinted_300 | 7.67 | 2.73 | 2.8x |
| fullscreen_blit_10 | 6.88 | 6.90 | 1.0x (bandwidth bound) |
| clip_rrect_50 | 9.17 | 9.94 | 0.9x (noise; was 36.6 before stencil work) |
| ui_frame_mix | 7.88 | 5.06 | 1.6x |

Raw JSON in `results/`. 60 fps = 16.7 ms/frame budget.

## Round 2 (Pixel 4a, FD618): + flat-mesh batching, 8-texture batching, mesh/fan caches

Best-of-2 interleaved runs, min_ms, `SHIRAZ_GPU_NOBATCH=1` vs default:

| scene | no batching | batched | speedup |
|---|---|---|---|
| fill_rect_1000 | 11.30 | 3.20 | 3.5x |
| rrect_500 | 27.35 | 3.99 | 6.9x |
| oval_300 | 16.27 | 3.41 | 4.8x |
| convex_poly_300 | 14.92 | 2.87 | 5.2x |
| icons_tinted_300 / icons_multitex_300 | 8.2 / 8.1 | 2.9 / 2.8 | 2.8x / 2.9x |
| stroke_circle_200 | 13.92 | 6.88 | 2.0x |
| ui_frame_mix | 8.03 | 5.33 | 1.5x |
| fill_rect_alpha_200_large | 12.91 | 8.74 | 1.5x |
| path_star_100, concave_star_matrix_100, clip_rrect_50, lingrad_100 | 5.9-8.7 | 5.9-9.4 | ~1.0x (stencil/driver bound) |

Stroke numbers vary 7-13 ms between runs (GPU clock/thermal); prefer filtered re-runs for those.

## Round 3 (Pixel 4a, FD618, GPU clock locked at 700 MHz via `--lock-gpu`)

Best-of-2 interleaved runs, min_ms. "no-opt" = `SHIRAZ_GPU_NOBATCH=1` (also disables batching, SDF, mesh batching, atlas).

| scene | no-opt | now | speedup |
|---|---|---|---|
| rrect_500 | 25.96 | 4.25 | 6.1x |
| fill_rect_1000 | 9.87 | 3.00 | 3.3x |
| icons_tinted_300 / icons_multitex_300 | 7.56 / 7.62 | 2.78 / 2.94 | 2.7x / 2.6x |
| convex_poly_300 | 7.05 | 2.82 | 2.5x |
| oval_300 | 7.91 | 3.25 | 2.4x |
| concave_star_matrix_100 (atlas) | 5.91 | 2.76 | 2.2x |
| path_star_100 (atlas) | 6.54 | 3.25 | 2.0x |
| ui_frame_mix | 7.29 | 5.20 | 1.4x |
| fill_rect_alpha_200_large | 12.01 | 8.78 | 1.4x |
| stroke_circle_200 / stroke_icon_matrix_200 | 11.0 / 9.3 | 10.5 / 9.6 | ~1.0x |
| lingrad_100, clip_rrect_50 | 6.0 / 8.9 | 6.1 / 9.4 | ~1.0x |
| fullscreen_blit_10 | 6.85 | 6.86 | 1.0x (memory bandwidth bound) |

Locked vs. unlocked GPU clock gave the same numbers: these scenes are CPU/driver bound, not GPU-clock bound.

## Round 4 (Pixel 4a, GPU locked, best of 2, min_ms; "before" = `SHIRAZ_GPU_NOBATCH=1`)

| scene | before | now | x |
|---|---|---|---|
| stroke_oval_sdf_200 (analytic SDF ring) | 7.00 | 3.23 | 2.2 |
| stroke_rrect_200 (analytic SDF ring) | 6.06 | 3.38 | 1.8 |
| lingrad_100 (axis-aligned strips, batched) | 5.84 | 3.01 | 1.9 |
| ui_frame_mix | 7.88 | 5.23 | 1.5 |
| stroke_circle_200 / stroke_icon_matrix_200 (generic path strokes) | 11.09 / 9.92 | 10.84 / 10.07 | 1.0 |
| clip_rrect_50 | 8.76 | 9.42 | 0.93 (no gain) |
| fullscreen blits | 6.7 | 7.0 | 1.0 (bandwidth bound) |

## Round 5: CPU-assisted path/stroke masks (Pixel 4a, GPU locked, min_ms; A/B with `SHIRAZ_GPU_CPUMASK=0`)

Exact-area coverage rasterised on the CPU into the atlas (Skia SoftwarePathRenderer idea), uploaded with
`glTexSubImage2D`, drawn as batched tinted quads. No GPU render-pass break / stencil on a cache miss.

| scene | cpu off | cpu on | x |
|---|---|---|---|
| path_unique_100 (all cache misses) | 7.94 | 4.56 | 1.7 |
| stroke_icon_matrix_200 | 9.9 | 3.1 | 3.2 |
| stroke_circle_200 (generic path stroke) | 6.7 | 3.3 | 2.0 |
| everything else | | | 1.0 (noise +-10-15%) |
