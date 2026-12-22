// SPDX-License-Identifier: GPL-3.0-only
import { versions } from '#lib/server/releases.js';
import { SITE_URL } from '#lib/seo.js';

export const prerender = true;

export function GET() {
  const paths = versions.map(({ tag }) => `  <url><loc>${SITE_URL}/releases/${tag}/</loc></url>`);
  return new Response(
    `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
${paths.join('\n')}
</urlset>\n`,
    { headers: { 'Content-Type': 'application/xml; charset=utf-8' } }
  );
}
