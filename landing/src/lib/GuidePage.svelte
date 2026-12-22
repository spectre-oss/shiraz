<script>
  // SPDX-License-Identifier: GPL-3.0-only
  import { resolve } from '$app/paths';
  import SiteNav from '#lib/SiteNav.svelte';
  import Footer from '#lib/Footer.svelte';
  import { ROBOTS_INDEX, SITE_URL, SOCIAL_IMAGE } from '#lib/seo.js';
  import '../styles.css';
  import '../guides.css';

  let { title, description, path, children } = $props();
  const home = resolve('/').replace(/\/$/, '') + '/';
</script>

<svelte:head>
  <title>{title} · Shiraz</title>
  <meta name="description" content={description} />
  <meta name="robots" content={ROBOTS_INDEX} />
  <link rel="canonical" href={SITE_URL + path} />
  <meta property="og:url" content={SITE_URL + path} />
  <meta property="og:type" content="website" />
  <meta property="og:site_name" content="Shiraz" />
  <meta property="og:title" content={title + ' · Shiraz'} />
  <meta property="og:description" content={description} />
  <meta property="og:image" content={SOCIAL_IMAGE} />
  <meta name="twitter:card" content="summary_large_image" />
</svelte:head>

<a class="skip-link" href="#guide">Skip to content</a>
<header id="top" class="compat-header wrap">
  <a class="brand" href={home} aria-label="Shiraz home">
    <img src={home + 'spectre.svg'} width="42" height="42" alt="" />
    <span>shiraz</span>
  </a>
  <SiteNav />
</header>
<main id="guide" class="guide wrap">{@render children()}</main>
<Footer />
