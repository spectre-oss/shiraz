// SPDX-License-Identifier: GPL-3.0-only
import { versions } from '#lib/server/releases.js';

export function load() {
  return {
    latest: versions[0] ?? null,
    archive: versions.map(({ tag, date, run, changes, assets, preview, offline }) => ({
      tag,
      date,
      run,
      preview,
      offline,
      summary: changes[0]?.title ?? '',
      count: assets.length
    }))
  };
}
