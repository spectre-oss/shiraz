// SPDX-License-Identifier: GPL-3.0-only
import { REPO_URL } from '#lib/seo.js';

export const githubRelease = tag => `${REPO_URL}/releases/tag/${tag}`;
export const download = (tag, name) => `${REPO_URL}/releases/download/${tag}/${encodeURIComponent(name)}`;
export const buildLog = id => `${REPO_URL}/actions/runs/${id}`;
export const size = bytes => (bytes < 1024 * 1024 ? `${Math.ceil(bytes / 1024)} KiB` : `${(bytes / 1048576).toFixed(1)} MiB`);
export const date = day => new Date(day).toLocaleDateString('en-GB', { dateStyle: 'medium', timeZone: 'UTC' });
export const isCli = file => file.name === 'shiraz' || file.name === 'shiraz-aarch64';
export const architecture = file => (file.name === 'shiraz' ? 'x86_64' : 'ARM64');
