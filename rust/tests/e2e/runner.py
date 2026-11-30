#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""CLI runner for Shiraz 4-tier opaque-box E2E and differential parity suite."""

from __future__ import annotations

import argparse
from collections import defaultdict
import json
from pathlib import Path
import sys
import time
from typing import Any, Dict, List, Optional, Tuple
import unittest

E2E_DIR = Path(__file__).resolve().parent
if str(E2E_DIR) not in sys.path:
    sys.path.insert(0, str(E2E_DIR))

import adapters  # noqa: E402
import fixtures  # noqa: E402

REQUIRED_FEATURES = tuple(range(2, 31))


def _iter_tests(suite: unittest.TestSuite) -> List[unittest.TestCase]:
    found: List[unittest.TestCase] = []
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            found.extend(_iter_tests(item))
        else:
            found.append(item)
    return found


def discover_tests(
    tier_filter: Optional[int],
) -> Tuple[unittest.TestSuite, Dict[int, int], Dict[int, Dict[int, int]], List[str]]:
    """Discover `test_tier*.py` and filter by tier while computing feature counts."""
    loader = unittest.TestLoader()
    raw_suite = loader.discover(start_dir=str(E2E_DIR), pattern='test_tier*.py')
    all_cases = _iter_tests(raw_suite)

    tier_counts: Dict[int, int] = defaultdict(int)
    feature_tier_counts: Dict[int, Dict[int, int]] = defaultdict(lambda: defaultdict(int))
    untagged: List[str] = []
    selected = unittest.TestSuite()

    for case in all_cases:
        t, f = adapters.get_test_tags(case)
        if t is None or f is None:
            untagged.append(case.id())
        if t is not None:
            tier_counts[t] += 1
        if t is not None and f is not None:
            feature_tier_counts[f][t] += 1
        if tier_filter is None or t == tier_filter:
            selected.addTest(case)

    return (
        selected,
        dict(tier_counts),
        {k: dict(v) for k, v in feature_tier_counts.items()},
        untagged,
    )


def _fixture_smoke_check() -> None:
    """Fast deterministic sanity check for dynamic stdlib fixture builders."""
    with fixtures.TempWorkspace(prefix='shiraz-smoke-') as ws:
        dex = fixtures.build_dex()
        assert dex.startswith(b'dex\n035\x00') and len(dex) >= 112
        xml = fixtures.build_plain_manifest_xml()
        assert b'package="sample.app"' in xml
        axml = fixtures.build_axml_manifest()
        assert axml[:4] == b'\x03\x00\x08\x00'
        arsc = fixtures.build_arsc_table(
            ['Hello'], [fixtures.build_arsc_type_chunk(1, {0: (3, 0, False)})]
        )
        assert arsc[:4] == b'\x02\x00\x0c\x00'
        elf = fixtures.build_elf(bits=64)
        assert elf[:4] == b'\x7fELF'
        png = fixtures.build_png()
        assert png.startswith(b'\x89PNG\r\n\x1a\n')
        apk = fixtures.build_apk(ws.root / 'smoke.apk', arsc_bytes=arsc)
        assert apk.is_file()
        frame = fixtures.encode_1zhs({'ok': True})
        decoded, fd_count = fixtures.decode_1zhs(frame)
        assert decoded == {'ok': True} and fd_count == 0
        wp = fixtures.encode_warm_pool(data_dir='/d', app_lib_dir='/l', cp_apk='/a')
        assert fixtures.decode_warm_pool(wp)['data_dir'] == '/d'
        spr = fixtures.encode_spr({'s': 'v', 'i': 42, 'b': True})
        assert fixtures.decode_spr(spr)['i'] == 42


def _check_thresholds(
    tier_filter: Optional[int],
    tier_counts: Dict[int, int],
    feature_tier_counts: Dict[int, Dict[int, int]],
    strict: bool,
) -> List[str]:
    errors: List[str] = []
    tiers_to_check: List[int] = []
    if tier_filter in (1, 2):
        tiers_to_check = [tier_filter]
    elif strict or (1 in tier_counts and 2 in tier_counts):
        tiers_to_check = [1, 2]

    for t in tiers_to_check:
        for feat in REQUIRED_FEATURES:
            cnt = feature_tier_counts.get(feat, {}).get(t, 0)
            if cnt < 5:
                errors.append(f'Feature #{feat} Tier {t} count {cnt} < 5')
    if strict:
        if tier_counts.get(3, 0) < 29:
            errors.append(f'Tier 3 count {tier_counts.get(3, 0)} < 29')
        if tier_counts.get(4, 0) < 7:
            errors.append(f'Tier 4 count {tier_counts.get(4, 0)} < 7')
        total = sum(tier_counts.values())
        if total < 326:
            errors.append(f'Total test count {total} < 326')
    return errors


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        '--tier',
        choices=('1', '2', '3', '4', 'all'),
        default='all',
        help='Tier to execute (default: all)',
    )
    parser.add_argument(
        '--mode',
        choices=adapters.VALID_MODES,
        default=None,
        help='Execution mode (default: SHIRAZ_E2E_MODE or python)',
    )
    parser.add_argument(
        '--dry-run',
        action='store_true',
        help='Validate discovery, hygiene, thresholds, and fixture smoke checks only',
    )
    parser.add_argument('-v', '--verbose', action='store_true', help='Verbose test output')
    parser.add_argument('--json-report', help='Optional path to write structured JSON summary')
    parser.add_argument(
        '--check-thresholds',
        action='store_true',
        help='Enforce full Tier 1-4 coverage thresholds',
    )
    args = parser.parse_args(argv)

    adapters.ensure_python_path()
    mode = 'dry-run' if args.dry_run else (args.mode or adapters.get_active_mode())
    adapters.set_active_mode(mode)
    tier_filter = None if args.tier == 'all' else int(args.tier)

    violations = adapters.check_repo_hygiene()
    if violations:
        for path, reason in violations:
            print(f'HYGIENE VIOLATION: {path}: {reason}', file=sys.stderr)
        return 2

    wiring_violations = adapters.check_mode_wiring()
    if wiring_violations:
        for path, reason in wiring_violations:
            print(f'MODE WIRING VIOLATION: {path}: {reason}', file=sys.stderr)
        return 2

    suite, tier_counts, feature_tier_counts, untagged = discover_tests(tier_filter)
    if untagged:
        for test_id in untagged:
            print(f'UNTAGGED TEST: {test_id}', file=sys.stderr)
        return 2

    threshold_errors = _check_thresholds(
        tier_filter, tier_counts, feature_tier_counts, strict=args.check_thresholds
    )
    if threshold_errors:
        for err in threshold_errors:
            print(f'THRESHOLD ERROR: {err}', file=sys.stderr)
        return 2

    total_selected = suite.countTestCases()
    if tier_filter is not None and total_selected == 0:
        print(f'No tests discovered for tier {tier_filter}', file=sys.stderr)
        return 2

    report: Dict[str, Any] = {
        'mode': mode,
        'tier': args.tier,
        'selected_count': total_selected,
        'tier_counts': tier_counts,
        'feature_tier_counts': feature_tier_counts,
        'hygiene_clean': True,
    }

    if mode == 'dry-run':
        _fixture_smoke_check()
        print(
            f'DRY-RUN OK: discovered={total_selected}, tier_counts={tier_counts}, '
            f'features_covered={len(feature_tier_counts)}/29, hygiene=clean'
        )
        if args.json_report:
            Path(args.json_report).write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
        return 0

    t0 = time.perf_counter()
    runner = unittest.TextTestRunner(verbosity=2 if args.verbose else 1)
    result = runner.run(suite)
    elapsed_ms = (time.perf_counter() - t0) * 1000.0

    report.update(
        {
            'tests_run': result.testsRun,
            'failures': len(result.failures),
            'errors': len(result.errors),
            'skipped': len(result.skipped),
            'elapsed_ms': round(elapsed_ms, 2),
            'was_successful': result.wasSuccessful(),
        }
    )
    if args.json_report:
        Path(args.json_report).write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
    return 0 if result.wasSuccessful() else 1


if __name__ == '__main__':
    raise SystemExit(main())
