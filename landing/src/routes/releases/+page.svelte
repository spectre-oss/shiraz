<script>
  // SPDX-License-Identifier: GPL-3.0-only
  import { resolve } from '$app/paths';
  import GuidePage from '#lib/GuidePage.svelte';
  import CliDownload from '#lib/CliDownload.svelte';
  import { REPO_URL } from '#lib/seo.js';
  import { buildLog, date, githubRelease } from '#lib/release-links.js';

  let { data } = $props();
  const latest = $derived(data.latest);
  let query = $state('');
  const term = $derived(query.trim().toLowerCase());
  const matches = $derived(data.archive.filter(item => [item.tag, item.date, item.summary].some(value => value.toLowerCase().includes(term))));
  const root = resolve('/releases/');
</script>

<GuidePage title="Releases and downloads" description="Download the standalone Shiraz CLI for Linux, verify checksums and browse past releases, changes and build logs." path="/releases/">
  <div class="guide-top">
    <div class="flow">
      <div class="overline">Shiraz for Linux</div>
      <h1>Releases</h1>
      {#if latest}
        <div class="byline">
          <h2><a href={root + latest.tag + '/'}>{latest.tag}</a></h2>
          {#if latest.preview}<span class="tag">Pre-release</span>{/if}
          <time datetime={latest.date}>{date(latest.date)}</time>
        </div>
        <p class="lead">
          Run a local APK or install one from the <a href={resolve('/store/')}>store</a>
          . Support varies by app. Check
          <a href={resolve('/compatibility/')}>compatibility</a>
           before you start.
        </p>
        <div class="byline">
          <a href={root + latest.tag + '/'}>All downloads and changes</a>
          {#if latest.run}<a href={buildLog(latest.run)}>Build log</a>{/if}
        </div>
      {/if}
    </div>
    {#if latest}
      <CliDownload release={latest} />
    {:else}
      <p class="lead">
        Release metadata is unavailable in this build. <a href={REPO_URL + '/releases'}>Browse releases on GitHub</a>
        .
      </p>
    {/if}
  </div>

  {#if latest}
    <section class="guide-section" aria-labelledby="archive-title">
      <div class="spread">
        <h2 id="archive-title">Version history</h2>
        <label>
          <span class="visually-hidden">Search releases</span>
          <input type="search" placeholder="Version, date or change" bind:value={query} />
        </label>
      </div>
      <p class="caption count" role="status">{matches.length} {matches.length === 1 ? 'version' : 'versions'}{term ? ' found' : ''}</p>
      <ul class="row-list">
        {#each matches as item (item.tag)}
          <li>
            <div class="version">
              <a href={root + item.tag + '/'}>{item.tag}</a>
              <time datetime={item.date}>{date(item.date)}</time>
            </div>
            <div>
              <p>{item.summary || 'View release details'}</p>
              <p class="caption">{item.offline ? 'Local Git tag' : item.preview ? 'Pre-release' : 'Release'}{item.count ? ' · ' + item.count + (item.count === 1 ? ' download' : ' downloads') : ''}</p>
            </div>
            <div class="byline">
              <a href={root + item.tag + '/'} aria-label={'Files and changes for ' + item.tag}>Files and changes</a>
              {#if item.run}
                <a href={buildLog(item.run)} aria-label={'Build log for ' + item.tag}>Build log</a>
              {:else}
                <a href={githubRelease(item.tag)}>GitHub</a>
              {/if}
            </div>
          </li>
        {:else}
          <li>
            <p>
              No matching versions. <button
                type="button"
                onclick={() => {
                  query = '';
                }}
              >
                Clear search
              </button>
            </p>
          </li>
        {/each}
      </ul>
      <p class="caption end">
        Downloads and build logs are hosted on <a href={REPO_URL + '/releases'}>GitHub</a>
        . Older build logs can expire.
      </p>
    </section>
  {/if}
</GuidePage>

<style>
  .guide-top h2 {
    font-size: clamp(24px, 2.4vw, 32px);
  }
  label {
    width: min(100%, 340px);
  }
  .count {
    margin-top: 12px;
  }
  .version {
    display: grid;
  }
  .version a {
    font: 600 18px var(--mono);
  }
  time {
    font-size: 15px;
  }
  li {
    display: grid;
    grid-template-columns: 134px 1fr auto;
    align-items: center;
    gap: 12px 32px;
  }
  li p:first-child {
    color: var(--ink);
  }
  .end {
    margin-top: 24px;
  }
  button {
    color: var(--saffron);
    text-decoration: underline;
    background: none;
    border: 0;
  }
  @media (max-width: 860px) {
    li {
      grid-template-columns: minmax(0, 1fr);
    }
    .version {
      display: flex;
      justify-content: space-between;
      gap: 12px;
    }
  }
</style>
