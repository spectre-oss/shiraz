// SPDX-License-Identifier: GPL-3.0-only
// Only the site build talks to the release API. The browser receives the index
// or a single version, never a GitHub token or the unfiltered response.
import { execFileSync } from 'node:child_process';
import { setTimeout as delay } from 'node:timers/promises';

const API = 'https://api.github.com/repos/spectre-oss/shiraz';
const version = /^v\d+\.\d+\.\d+$/;
const commit = /^[0-9a-f]{40}$/;
const releaseBump = 'chore(release): bump version to ';

export async function github(path) {
  if (process.env.SHIRAZ_OFFLINE) return null;
  const token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const response = await fetch(API + path, {
        headers: { accept: 'application/vnd.github+json', ...(token ? { authorization: `Bearer ${token}` } : {}) },
        redirect: 'error',
        signal: AbortSignal.timeout(10000)
      });
      if (response.ok) return await response.json();
      if (response.status < 500 && response.status !== 429) return null;
    } catch {
      /* Retry temporary DNS, transport and parsing errors. */
    }
    if (attempt < 2) await delay(500 * (attempt + 1));
  }
  return null;
}

async function pages(request, path, key) {
  const all = [];
  for (let page = 1; ; page++) {
    const data = await request(`${path}${path.includes('?') ? '&' : '?'}per_page=100&page=${page}`);
    const rows = key ? data?.[key] : data;
    if (!Array.isArray(rows)) return null;
    all.push(...rows);
    if (rows.length < 100 || (key && all.length >= data.total_count)) return all;
  }
}

function git(...args) {
  try {
    return execFileSync('git', args, { cwd: new URL('../../', import.meta.url), encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trimEnd();
  } catch {
    return ''; // Source archives and shallow clones may have no local history.
  }
}

function localTags() {
  const refs = git('for-each-ref', '--format=%(refname:strip=2)%09%(creatordate:iso8601-strict)', 'refs/tags/v*');
  return refs.split('\n').map(line => {
    const [tag_name, published_at] = line.split('\t');
    return { tag_name, published_at, offline: true };
  });
}

// Keep hashes and names only. Download and build URLs are constructed on the
// site from checked identifiers, never copied from arbitrary Markdown.
function assetsFor(assets) {
  const files = (assets ?? []).filter(asset => asset?.state === 'uploaded' && /^[a-zA-Z0-9][a-zA-Z0-9._+-]{0,199}$/.test(asset.name) && Number.isSafeInteger(asset.size) && asset.size > 0);
  const names = new Set(files.map(asset => asset.name));
  return files
    .filter(asset => !asset.name.endsWith('.sha256'))
    .map(({ name, size, digest }) => ({
      name,
      size,
      checksum: names.has(name + '.sha256'),
      sha256: /^sha256:[a-f0-9]{64}$/.test(digest) ? digest.slice(7) : null
    }));
}

function history(tag, previous) {
  const ref = `refs/tags/${tag}`;
  const [sha, parent, subject] = git('log', '-1', '--format=%H%x09%P%x09%s', ref, '--').split('\t');
  if (!commit.test(sha)) return { changes: [] };
  const range = previous ? `refs/tags/${previous}..${ref}` : ref;
  const log = git('log', '-n', '30', '--no-merges', '--invert-grep', '--grep=^chore(release):', '--format=%H%x09%s', range, '--');
  const changes = log
    .split('\n')
    .filter(line => commit.test(line.slice(0, 40)))
    .map(line => ({
      sha: line.slice(0, 40),
      title: line.slice(41, 281)
    }));
  // The workflow starts from the parent, then creates the version commit.
  return { sha, trigger: subject === releaseBump + tag.slice(1) ? parent : null, changes };
}

export function releaseIndex(rows, runs, getHistory = history) {
  const jobs = new Map();
  for (const run of runs ?? []) {
    if (run?.conclusion === 'success' && commit.test(run.head_sha) && Number.isSafeInteger(run.id) && !jobs.has(run.head_sha)) {
      jobs.set(run.head_sha, run.id);
    }
  }
  const versions = rows
    .filter(row => row && !row.draft && version.test(row.tag_name) && Number.isFinite(Date.parse(row.published_at)))
    .sort((a, b) => Date.parse(b.published_at) - Date.parse(a.published_at));
  return versions.map((row, i) => {
    const tag = row.tag_name;
    const past = getHistory(tag, versions[i + 1]?.tag_name);
    const sha = past.sha ?? (commit.test(row.target_commitish) ? row.target_commitish : null);
    const recorded = row.body?.match(/\(https:\/\/github\.com\/spectre-oss\/shiraz\/actions\/runs\/(\d{1,16})\)/)?.[1];
    return {
      tag,
      date: new Date(row.published_at).toISOString().slice(0, 10),
      preview: Boolean(row.prerelease),
      offline: Boolean(row.offline),
      assets: assetsFor(row.assets),
      sha,
      changes: past.changes,
      run: recorded ?? jobs.get(sha) ?? jobs.get(past.trigger) ?? null
    };
  });
}

export async function releases(request = github, required = process.env.SHIRAZ_RELEASES_REQUIRED === '1') {
  const [rows, runs] = await Promise.all([
    request ? pages(request, '/releases') : null,
    request ? pages(request, '/actions/workflows/browser-appimage.yml/runs?status=success', 'workflow_runs') : null
  ]);
  const result = releaseIndex(rows ?? localTags(), runs);
  if (required && (!rows || !result.length)) throw Error('Could not load the published Shiraz releases from GitHub');
  return result;
}
