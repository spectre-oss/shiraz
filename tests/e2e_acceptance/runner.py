#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""CLI runner for Shiraz 4-tier E2E acceptance suite (host & Poco F1)."""

from __future__ import annotations

import argparse
import ast
from collections import defaultdict
import json
import os
from pathlib import Path
import sys
import time
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple
import unittest

sys.dont_write_bytecode = True

ACCEPT_DIR = Path(__file__).resolve().parent
if str(ACCEPT_DIR) not in sys.path:
    sys.path.insert(0, str(ACCEPT_DIR))

import harness  # noqa: E402

REQUIRED_FEATURES = harness.VALID_FEATURES
MIN_TIER1_PER_FEATURE = 5
MIN_TIER2_PER_FEATURE = 5
MIN_TIER3_TOTAL = 16
MIN_TIER4_TOTAL = 8
MIN_TOTAL_TESTS = 184


def _iter_tests(suite: unittest.TestSuite) -> List[unittest.TestCase]:
    found: List[unittest.TestCase] = []
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            found.extend(_iter_tests(item))
        else:
            found.append(item)
    return found


def resolve_target(explicit_target: Optional[str]) -> str:
    """Resolve effective target ('host', 'device', 'all') from CLI and env."""
    if explicit_target is not None:
        return explicit_target
    live = os.environ.get('SHIRAZ_LIVE_POCO', '').strip().lower()
    if live in ('1', 'true', 'yes'):
        return 'all'
    return 'host'


def parse_feature_filters(raw_features: Optional[Sequence[str]]) -> Tuple[str, ...]:
    if not raw_features:
        return ()
    selected: List[str] = []
    for item in raw_features:
        for part in item.split(','):
            norm = part.strip().upper()
            if not norm:
                continue
            if norm not in REQUIRED_FEATURES:
                raise ValueError(f'Unknown feature {part!r}; expected F1..F16')
            if norm not in selected:
                selected.append(norm)
    return tuple(selected)


def check_acceptance_hygiene(directory: Path = ACCEPT_DIR) -> List[Tuple[str, str]]:
    """Verify tests/e2e_acceptance hygiene, no __init__.py, and no __pycache__."""
    violations: List[Tuple[str, str]] = []
    init_file = directory / '__init__.py'
    if init_file.exists():
        violations.append((init_file.as_posix(), '__init__.py is forbidden in e2e_acceptance'))
    for cache_dir in sorted(directory.rglob('__pycache__')):
        if cache_dir.is_dir():
            violations.append((cache_dir.as_posix(), '__pycache__ directory is forbidden'))
    resolved_dir = directory.resolve()
    resolved_root = harness.SHIRAZ_ROOT.resolve()
    if resolved_dir.is_relative_to(resolved_root):
        violations.extend(harness.check_repo_hygiene(resolved_dir))
        return violations

    scripts_dir = str(harness.SHIRAZ_ROOT / 'scripts')
    if scripts_dir not in sys.path:
        sys.path.insert(0, scripts_dir)
    import commit_guard

    for item in sorted(directory.rglob('*')):
        rel_parts = item.relative_to(directory).parts
        if '__pycache__' in rel_parts:
            continue
        rel = item.relative_to(directory).as_posix()
        if item.is_symlink():
            violations.append((rel, 'symlink forbidden'))
            continue
        if item.is_dir():
            if item.name.lower() in commit_guard.FORBIDDEN_DIRS:
                violations.append((rel, f'forbidden directory name {item.name!r}'))
            continue
        mode = '100755' if os.access(item, os.X_OK) else '100644'
        data = item.read_bytes()
        reason = commit_guard.unsafe(rel, data, mode)
        if reason:
            violations.append((rel, reason))
        if item.suffix == '.py':
            text = data.decode('utf-8', errors='replace')
            first_two = text.splitlines()[:2]
            if not any(ln == '# SPDX-License-Identifier: GPL-3.0-only' for ln in first_two):
                violations.append((rel, 'missing SPDX-License-Identifier header'))
            try:
                ast.parse(text, filename=rel)
            except SyntaxError as exc:
                violations.append((rel, f'Python syntax error: {exc}'))
            for lineno, line in enumerate(text.splitlines(), start=1):
                if len(line) > 100:
                    violations.append((rel, f'line {lineno} exceeds 100 chars ({len(line)})'))
                    break
    return violations


def discover_tests(
    directory: Path = ACCEPT_DIR,
    tier_filter: Optional[int] = None,
    feature_filter: Optional[Sequence[str]] = None,
) -> Tuple[
    unittest.TestSuite,
    Dict[int, int],
    Dict[str, Dict[int, int]],
    List[str],
]:
    """Discover `test_tier*.py`, validate tags, and compute tier/feature coverage."""
    loader = unittest.TestLoader()
    raw_suite = loader.discover(
        start_dir=str(directory),
        pattern='test_tier*.py',
        top_level_dir=str(directory),
    )
    all_cases = _iter_tests(raw_suite)

    failed_test_cls = getattr(unittest.loader, '_FailedTest', None)
    import_errors: List[str] = []
    for case in all_cases:
        is_failed = (
            failed_test_cls is not None and isinstance(case, failed_test_cls)
        ) or case.__class__.__name__ == '_FailedTest'
        if is_failed:
            exc = getattr(case, '_exception', None)
            detail = str(exc).strip() if exc is not None else 'failed to load test module'
            import_errors.append(f'{case.id()}: {detail}')
    if import_errors:
        raise ImportError('\n'.join(import_errors))

    tier_counts: Dict[int, int] = defaultdict(int)
    feature_tier_counts: Dict[str, Dict[int, int]] = defaultdict(lambda: defaultdict(int))
    untagged: List[str] = []
    selected = unittest.TestSuite()
    feat_set = set(feature_filter or ())

    for case in all_cases:
        t, feats, tgt = harness.get_test_metadata(case)
        if t is None or not feats or tgt not in harness.VALID_TARGETS:
            untagged.append(case.id())
        if t is not None:
            tier_counts[t] += 1
        if t is not None and feats:
            for feat in feats:
                feature_tier_counts[feat][t] += 1
        tier_ok = tier_filter is None or t == tier_filter
        feat_ok = not feat_set or any(f in feat_set for f in feats)
        if tier_ok and feat_ok:
            selected.addTest(case)

    return (
        selected,
        dict(tier_counts),
        {k: dict(v) for k, v in feature_tier_counts.items()},
        untagged,
    )


def check_thresholds(
    tier_counts: Mapping[int, int],
    feature_tier_counts: Mapping[str, Mapping[int, int]],
    *,
    strict: bool,
) -> List[str]:
    """Validate Tier 1-4 and per-feature F1..F16 coverage thresholds."""
    if not strict:
        return []
    errors: List[str] = []
    for t_level, minimum in ((1, MIN_TIER1_PER_FEATURE), (2, MIN_TIER2_PER_FEATURE)):
        for feat in REQUIRED_FEATURES:
            cnt = feature_tier_counts.get(feat, {}).get(t_level, 0)
            if cnt < minimum:
                errors.append(f'Feature {feat} Tier {t_level} count {cnt} < {minimum}')
    if tier_counts.get(3, 0) < MIN_TIER3_TOTAL:
        errors.append(f'Tier 3 count {tier_counts.get(3, 0)} < {MIN_TIER3_TOTAL}')
    if tier_counts.get(4, 0) < MIN_TIER4_TOTAL:
        errors.append(f'Tier 4 count {tier_counts.get(4, 0)} < {MIN_TIER4_TOTAL}')
    total = sum(tier_counts.values())
    if total < MIN_TOTAL_TESTS:
        errors.append(f'Total test count {total} < {MIN_TOTAL_TESTS}')
    return errors


def _harness_smoke_check() -> None:
    """Fast deterministic sanity check for stdlib harness builders and parsers."""
    with harness.TempWorkspace(prefix='shiraz-accept-smoke-') as ws:
        rgba = bytes([12, 128, 220, 255] * 4)
        png = harness.build_png_rgba(2, 2, rgba, filter_type=1)
        decoded = harness.parse_png_rgba(png)
        assert decoded.width == 2 and decoded.height == 2 and decoded.data == rgba
        ppm_path = ws.root / 'frame.ppm'
        ppm_path.write_bytes(b'P6\n1 1\n255\n\x20\x40\x60')
        ppm = harness.load_image_rgba(ppm_path)
        assert ppm.data == b'\x20\x40\x60\xff'
        apk = harness.build_apk(ws.root / 'smoke.apk')
        assert apk.is_file()


def _write_json_report(path: Optional[str], report: Mapping[str, Any]) -> None:
    if not path:
        return
    dest = Path(path)
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        '--tier',
        choices=('1', '2', '3', '4', 'all'),
        default='all',
        help='Tier to execute (default: all)',
    )
    parser.add_argument(
        '--target',
        choices=('host', 'device', 'all'),
        default=None,
        help='Target environment (default: host, or all if SHIRAZ_LIVE_POCO=1)',
    )
    parser.add_argument(
        '--feature',
        action='append',
        default=None,
        help='Filter by feature F1..F16 (repeatable or comma-separated)',
    )
    parser.add_argument(
        '--dry-run',
        action='store_true',
        help='Validate hygiene, discovery, thresholds, and harness smoke checks only',
    )
    parser.add_argument(
        '--check-thresholds',
        action='store_true',
        help='Enforce full Tier 1-4 and F1..F16 coverage thresholds (>=184 tests)',
    )
    parser.add_argument(
        '--self-test',
        action='store_true',
        help='Run offline harness, device_probe, and runner self-tests',
    )
    parser.add_argument(
        '--json-report',
        help='Optional path to write structured JSON execution report',
    )
    parser.add_argument('-v', '--verbose', action='store_true', help='Verbose test output')
    args = parser.parse_args(argv)

    try:
        feature_filter = parse_feature_filters(args.feature)
    except ValueError as exc:
        print(f'ARGUMENT ERROR: {exc}', file=sys.stderr)
        return 2

    resolved_target = resolve_target(args.target)
    os.environ['SHIRAZ_E2E_TARGET'] = resolved_target

    violations = check_acceptance_hygiene(ACCEPT_DIR)
    if violations:
        for path, reason in violations:
            print(f'HYGIENE VIOLATION: {path}: {reason}', file=sys.stderr)
        return 2

    if args.self_test:
        loader = unittest.TestLoader()
        self_suite = loader.discover(
            start_dir=str(ACCEPT_DIR),
            pattern='test_harness_selftest.py',
            top_level_dir=str(ACCEPT_DIR),
        )
        t0 = time.perf_counter()
        result = unittest.TextTestRunner(verbosity=2 if args.verbose else 1).run(self_suite)
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        report: Dict[str, Any] = {
            'mode': 'self-test',
            'target': resolved_target,
            'hygiene_clean': True,
            'tests_run': result.testsRun,
            'failures': len(result.failures),
            'errors': len(result.errors),
            'skipped': len(result.skipped),
            'elapsed_ms': round(elapsed_ms, 2),
            'was_successful': result.wasSuccessful(),
        }
        _write_json_report(args.json_report, report)
        return 0 if result.wasSuccessful() else 1

    tier_filter = None if args.tier == 'all' else int(args.tier)
    try:
        suite, tier_counts, feature_tier_counts, untagged = discover_tests(
            ACCEPT_DIR,
            tier_filter=tier_filter,
            feature_filter=feature_filter,
        )
    except ImportError as exc:
        print(f'IMPORT ERROR: {exc}', file=sys.stderr)
        return 2
    if untagged:
        for test_id in untagged:
            print(f'UNTAGGED TEST: {test_id}', file=sys.stderr)
        return 2

    threshold_errors = check_thresholds(
        tier_counts,
        feature_tier_counts,
        strict=args.check_thresholds,
    )
    if threshold_errors:
        for err in threshold_errors:
            print(f'THRESHOLD ERROR: {err}', file=sys.stderr)
        return 2

    total_selected = suite.countTestCases()
    covered_features = sorted(feature_tier_counts.keys())
    report = {
        'mode': 'dry-run' if args.dry_run else 'run',
        'tier': args.tier,
        'target': resolved_target,
        'features_filter': list(feature_filter),
        'selected_count': total_selected,
        'tier_counts': tier_counts,
        'feature_tier_counts': feature_tier_counts,
        'features_covered_count': len(covered_features),
        'hygiene_clean': True,
    }

    if args.dry_run:
        _harness_smoke_check()
        print(
            f'DRY-RUN OK: discovered={total_selected}, tier_counts={tier_counts}, '
            f'features_covered={len(covered_features)}/16, target={resolved_target}, '
            'hygiene=clean'
        )
        _write_json_report(args.json_report, report)
        return 0

    if total_selected == 0:
        print(
            f'No acceptance tests selected (tier={args.tier}, features={list(feature_filter)})',
            file=sys.stderr,
        )
        return 2

    t0 = time.perf_counter()
    result = unittest.TextTestRunner(verbosity=2 if args.verbose else 1).run(suite)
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
    _write_json_report(args.json_report, report)
    return 0 if result.wasSuccessful() else 1


if __name__ == '__main__':
    raise SystemExit(main())
