# Shiraz E2E Acceptance Suite (`tests/e2e_acceptance/`)

Opaque-box, requirement-driven 4-tier acceptance suite covering features **F1–F16** across host Rust binaries/crates/fixtures and live Poco F1 verification.

## Isolation & Repository Hygiene

- **No `__init__.py`:** `tests/e2e_acceptance/` intentionally omits `__init__.py` so `python3 -m unittest discover -s tests` (`make test`, `make check`, CI) does not recurse into it and `rust/tests/e2e/` (`331` tests) remains untouched.
- **No `__pycache__`:** Always run with `PYTHONDONTWRITEBYTECODE=1` (`runner.py` and `test_harness_selftest.py` also set `sys.dont_write_bytecode = True`).
- **Pure Python stdlib:** Zero external runtime Python dependencies (`pytest`, `PIL`, `numpy`, `ruff` are not required).
- **Hygiene & `commit_guard.py`:** Every `.py` file must carry `# SPDX-License-Identifier: GPL-3.0-only` within lines 1–2, obey `<= 100` characters per line (`ruff.toml` `E4`/`E9`/`F` rules), parse cleanly with `ast.parse`, and avoid `FORBIDDEN_DIRS` (`build`, `data`, `dist`, `runs`, `docs`, `secrets`, `credentials`, `__pycache__`) and `FORBIDDEN_SUFFIXES`.

## Tiers & Coverage Thresholds (N = 16 Features: F1–F16)

| Tier | Scope | Minimum Threshold |
|------|-------|-------------------|
| Tier 1 | Unit/smoke/CLI/contract checks per feature (`F1`–`F16`) | `>= 5` per feature (`>= 80`) |
| Tier 2 | Boundary/error/integration/metric checks per feature (`F1`–`F16`) | `>= 5` per feature (`>= 80`) |
| Tier 3 | Cross-feature pairwise interaction tests (`F1`–`F16`) | `>= 16` |
| Tier 4 | Realistic end-to-end host & Poco F1 application scenarios | `>= 8` |
| **Total** | Full acceptance suite (`--check-thresholds`) | **`>= 184`** |

### Feature Index (`F1`–`F16`)

- `F1`: Permanent Rust `~/.local/bin/shiraz-*` switch (`/run/current-system/sw/bin/` untouched)
- `F2`: Sync `/home/spectre/shiraz` & `VERSION` + daemon restart + `$HOME/shiraz` fallback
- `F3`: Clean git commits & `commit_guard.py` compliance
- `F4`: OsmAnd~ zero-copy DMA-BUF on Linux
- `F5`: OsmAnd~ frame pacing, vsync alignment & RSS/warm-launch non-regression
- `F6`: Delta Chat: chat item click delay & touch/ripple feedback
- `F7`: Delta Chat: image rendering, EXIF orientation & crop
- `F8`: Delta Chat: menu & modal opening multi-frame animations
- `F9`: Delta Chat: profile creation shadow rendering
- `F10`: Delta Chat: search button `spectre-keyboard` focus persistence
- `F11`: Delta Chat: Saved Messages text input & submit
- `F12`: Native system resource backend cross-platform boundary architecture
- `F13`: Native resource connection tracking (`in-use` vs `idle`) & stop control
- `F14`: Delta Chat voice message mic capture & Poco F1 PipeWire/UCM2 fix
- `F15`: APK signer (`ECDSA`/`Ed25519`/`v3.1`) & Firefox Nightly/Beta compatibility
- `F16`: Firefox Nightly/Beta APK install, launch & rendered window verification

## Usage

Run from `/home/spectre/spectreos/codes/shiraz-core`:

```bash
# Offline infrastructure self-tests (harness, image/audio/log parsers, mock agent, runner)
PYTHONDONTWRITEBYTECODE=1 python3 tests/e2e_acceptance/runner.py --self-test -v

# Dry-run discovery, metadata & hygiene verification (without strict >=184 gate)
PYTHONDONTWRITEBYTECODE=1 python3 tests/e2e_acceptance/runner.py --dry-run

# Dry-run with strict >=184 tier/feature coverage threshold enforcement
PYTHONDONTWRITEBYTECODE=1 python3 tests/e2e_acceptance/runner.py --dry-run --check-thresholds

# Host-only execution (device tests skip cleanly)
PYTHONDONTWRITEBYTECODE=1 python3 tests/e2e_acceptance/runner.py --tier 1 --target host -v

# Feature-filtered execution
PYTHONDONTWRITEBYTECODE=1 python3 tests/e2e_acceptance/runner.py --feature F12 --feature F13 -v

# Live Poco F1 + host execution (device must be unlocked)
PYTHONDONTWRITEBYTECODE=1 SHIRAZ_LIVE_POCO=1 \
  python3 tests/e2e_acceptance/runner.py --tier all --target all --check-thresholds --json-report report.json
```

## Environment Variables

- `SHIRAZ_LIVE_POCO=1`: Enables `@target("device")` tests when `--target` is not explicitly `host`.
- `SHIRAZ_E2E_TARGET`: Set automatically by `runner.py` (`host`, `device`, or `all`); overrides `SHIRAZ_LIVE_POCO` if set to `host`.
- `SHIRAZ_DEVICE_HOST`: SSH destination for Poco F1 (default: `spectre@100.76.194.73`).
- `SHIRAZ_SSH_KEY`: SSH private key path (default: `~/Keys/poco-f1`).
- `SHIRAZ_REMOTE_CTL`: Optional remote `shiraz-ctl` binary path override (defaults to `~/.local/bin/shiraz-ctl`).
- `SHIRAZ_REMOTE_RUNTIME_DIR`: Optional remote `XDG_RUNTIME_DIR` override (default: `/run/user/1000`).
- `SHIRAZ_RUST_PROFILE`: Rust build profile for host CLI/daemon tests (`debug` or `release`, default: `debug`).
- `SHIRAZ_FRAME_STATS`, `SHIRAZ_TRACE_FRAMES`, `SHIRAZ_PRESENT_SNAPSHOT`: Runtime telemetry/snapshot environment flags inspected by `harness.py`.

## Authoring Device Tests (`@target("device")`)

- Open live Poco F1 connections (`PhoneDebugClient`, `ssh_run`, `preflight_unlocked_screen`) inside `setUp` or test methods — **never** at module import time or in `setUpClass`.
- Class-level `@target("device")` gates both `setUp` and `setUpClass` (if defined on the class) via `device_probe.require_device_target()`. Subclasses that override `setUp` must call `super().setUp()` (or carry `@target("device")` themselves).
- `device_probe.find_latest_session_logs(package)` searches both `~/.local/share/shiraz/host-sessions` and `~/shiraz/build/host-sessions` by default unless `base_dir` is passed explicitly.
