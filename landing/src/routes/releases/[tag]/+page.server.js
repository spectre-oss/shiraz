// SPDX-License-Identifier: GPL-3.0-only
import { error } from '@sveltejs/kit';
import { versions } from '#lib/server/releases.js';

export const entries = () => versions.map(({ tag }) => ({ tag }));

export function load({ params }) {
  const index = versions.findIndex(item => item.tag === params.tag);
  if (index < 0) error(404, 'Unknown Shiraz release');
  return {
    release: versions[index],
    newer: versions[index - 1]?.tag ?? null,
    older: versions[index + 1]?.tag ?? null
  };
}
