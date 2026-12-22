// SPDX-License-Identifier: GPL-3.0-only
import test from 'node:test';
import assert from 'node:assert/strict';
import { releaseIndex, releases } from './releases.mjs';

const sha = 'a'.repeat(40);
const trigger = 'b'.repeat(40);
const changes = [{ sha: trigger, title: 'Release the CLI' }];
const published_at = '2026-03-10T10:00:00Z';
const latest = { tag_name: 'v1.2.3', published_at, target_commitish: sha, prerelease: true };
const older = { tag_name: 'v1.2.1', published_at: '2026-03-01T10:00:00Z' };
const file = { name: 'shiraz', state: 'uploaded', size: 12, digest: 'sha256:' + 'f'.repeat(64) };

test('only published version tags, completed downloads and their actual checksums are listed', () => {
  const assets = [
    file,
    { ...file, name: 'shiraz.sha256' },
    { ...file, name: 'shiraz-aarch64', state: 'starter' },
    { ...file, name: '../secrets' },
    { ...file, name: 'bad/asset' },
    { ...file, name: 'empty', size: 0 }
  ];
  const rows = [older, { ...latest, draft: true }, { ...latest, assets }, { ...latest, tag_name: 'media-1' }, { ...latest, tag_name: 'v1.2.3/../../' }, { ...latest, published_at: null }];
  const runs = [
    { head_sha: trigger, id: 82, conclusion: 'failure' },
    { head_sha: trigger, id: 80, conclusion: 'success' }
  ];
  const result = releaseIndex(rows, runs, tag => (tag === latest.tag_name ? { sha, trigger, changes } : { changes: [] }));
  assert.deepEqual(
    result.map(r => r.tag),
    ['v1.2.3', 'v1.2.1']
  );
  assert.deepEqual(result[0].assets, [{ name: 'shiraz', size: 12, checksum: true, sha256: 'f'.repeat(64) }]);
  assert.equal(result[0].run, 80);
  assert.equal(result[0].preview, true);
  assert.deepEqual(result[0].changes, changes);
  assert.equal(result[1].run, null);
  assert.deepEqual(result[1].assets, []);
});

test('accepts a pinned workflow link from this repository only', () => {
  const entries = ['spectre-oss/shiraz', 'spectre-oss/other'].map(repo => ({
    ...latest,
    body: `[Build log](https://github.com/${repo}/actions/runs/891234)`
  }));
  assert.deepEqual(
    releaseIndex(entries, null, () => ({ changes: [] })).map(r => r.run),
    ['891234', null]
  );
});

test('follows release pagination and refuses to deploy a partial or empty archive', async () => {
  const first = Array.from({ length: 100 }, () => ({ ...latest, draft: true }));
  const request = async path => (path.startsWith('/actions/') ? null : path.endsWith('page=1') ? first : [latest]);
  assert.deepEqual(
    (await releases(request, true)).map(r => r.tag),
    [latest.tag_name]
  );
  await assert.rejects(
    releases(async path => (path.endsWith('page=1') ? first : null), true),
    /Could not load/
  );
  await assert.rejects(
    releases(async () => [], true),
    /Could not load/
  );
});
