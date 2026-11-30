# Shiraz Opaque-Box End-to-End & Differential Parity Suite

This directory implements the requirement-driven 4-tier E2E test suite for the incremental Rust rewrite of Shiraz (`rust/`), derived from `docs/spec/01-09` and the Python reference implementation under `src/shiraz/` and `tests/`.

## Layout

- `__init__.py` — Package marker
- `runner.py` — `unittest` CLI runner with tier filtering, mode switching, threshold auditing, and `commit_guard` / line-length hygiene checks
- `fixtures.py` — Pure Python stdlib dynamic fixture generators (APK/ZIP, DEX, AXML/XML, `resources.arsc`, ELF32/64, PNG/WebP/JPG, `1ZHS`, `WarmPool`, `SyncDispatch`, `.spr`, `SHZMAP2`, `SHZF`, sysfs `big.LITTLE`/`devfreq`, NixOS `/proc/self/maps` + `_shiraz-env.sh`, device profiles, sandbox `plan.json`, isolated XDG workspaces)
- `adapters.py` — Mode adapter (`python`, `rust`, `parity`, `dry-run`), `@tier`/`@feature` tagging decorators, multicall `argv[0]` CLI executor, `shiraz-sandbox-exec` driver, `shiraz-daemon` lifecycle handle, Landlock ABI probe, and `commit_guard` validator
- `test_tier1_core_host.py` — Tier 1 primary behavior tests (Features 2–14, 20)
- `test_tier1_apk_services_runtime.py` — Tier 1 primary behavior tests (Features 15–19, 21–30)
- `test_tier2_core_host.py` — Tier 2 boundary & corner-case tests (Features 2–14, 20)
- `test_tier2_apk_services_runtime.py` — Tier 2 boundary & corner-case tests (Features 15–19, 21–30)
- `test_tier3_pairwise.py` — Tier 3 cross-feature pairwise interaction tests (>=29 tests)
- `test_tier4_scenarios.py` — Tier 4 real-world workload scenarios (>=7 scenarios)

## Usage

```bash
# Dry-run: test discovery, hygiene checks, threshold counts, and fixture smoke checks
/usr/bin/python3 rust/tests/e2e/runner.py --dry-run

# Run Tier 1 against Python reference
/usr/bin/python3 rust/tests/e2e/runner.py --tier 1 --mode python -v

# Run Tier 2 against Python reference
/usr/bin/python3 rust/tests/e2e/runner.py --tier 2 --mode python -v

# Run all discovered tiers against Rust binaries or differential parity
/usr/bin/python3 rust/tests/e2e/runner.py --tier all --mode rust -v
/usr/bin/python3 rust/tests/e2e/runner.py --tier all --mode parity -v
```

## Repository Hygiene (`scripts/commit_guard.py` & `ruff.toml`)

- Every `.py` file must include `# SPDX-License-Identifier: GPL-3.0-only`, keep lines `<= 100` characters, and remain `ruff` clean (`E4`/`E9`/`F` + formatting).
- Zero static binaries (`.apk`, `.dex`, `.so`, `.sqlite`, `.zip`, `.jar`, `.png`, etc.), zero literal NUL bytes, zero symlinks, zero `> 1 MiB` files, and zero forbidden directories (`data`, `build`, `dist`, `runs`, `docs`, `__pycache__`) may be committed under `rust/tests/e2e/`.
- All binary fixtures and Unix sockets are synthesized dynamically inside `tempfile.TemporaryDirectory` at test runtime and cleaned up on teardown.
