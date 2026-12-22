<script>
  // SPDX-License-Identifier: GPL-3.0-only
  import { resolve } from '$app/paths';
  import GuidePage from '#lib/GuidePage.svelte';
  import CliDownload from '#lib/CliDownload.svelte';
  import { REPO_URL } from '#lib/seo.js';
  import { buildLog, date, download, githubRelease, isCli, size } from '#lib/release-links.js';

  let { data } = $props();
  const release = $derived(data.release);
  const tag = $derived(release.tag);
  const root = resolve('/releases/');
  const groups = [
    { title: 'Standalone CLI', match: isCli },
    { title: 'Builder and runtime files', match: file => !isCli(file) }
  ];
</script>

<GuidePage title={'Release ' + tag} path={'/releases/' + tag + '/'} description={'Download Shiraz ' + tag + '. View files, checksums, changes, source code and build details for this version.'}>
  <div class="guide-top">
    <div class="flow">
      <div class="overline"><a href={root}>All releases</a></div>
      <h1>{tag}</h1>
      <div class="byline">
        <span class="tag">{release.offline ? 'Local Git tag' : release.preview ? 'Pre-release' : 'Release'}</span>
        <time datetime={release.date}>{date(release.date)}</time>
        {#if release.sha}<a href={REPO_URL + '/commit/' + release.sha}><code>{release.sha.slice(0, 8)}</code></a>{/if}
      </div>
      <div class="byline">
        <a href="#changes">Changes</a>
        {#if release.run}<a href={buildLog(release.run)}>Build log</a>{/if}
        <a href={githubRelease(tag)}>GitHub release notes</a>
      </div>
      {#if data.newer}<p class="caption">
          You’re viewing an older release. <a href={root}>Get the latest version</a>
          .
        </p>{/if}
    </div>
    <CliDownload {release} />
  </div>

  <section id="changes" class="guide-section">
    <div class="spread">
      <h2>Changes</h2>
      <div class="byline">
        {#if data.older}<a href={REPO_URL + '/compare/' + data.older + '...' + tag}>Compare with {data.older}</a>{/if}
        <a href={REPO_URL + '/commits/' + tag + '/'}>Commit history</a>
      </div>
    </div>
    {#if release.changes.length}
      <ul class="row-list">
        {#each release.changes as change}
          <li class="change">
            <a href={REPO_URL + '/commit/' + change.sha}><code>{change.sha.slice(0, 8)}</code></a>
            <span>{change.title}</span>
          </li>
        {/each}
      </ul>
      {#if release.changes.length === 30}<p class="caption">Showing the most recent 30 changes. See the commit history for more.</p>{/if}
    {:else}
      <p class="caption">For the full log, see this tag’s commit history.</p>
    {/if}
  </section>

  <section class="guide-section">
    <h2>All downloads</h2>
    {#each groups as group}
      {@const files = release.assets.filter(group.match)}
      {#if files.length}
        <div class="group">
          <h3>{group.title}</h3>
          {#if group.match !== isCli}
            <p class="caption">
              The <a href={resolve('/') + '#builder'}>browser builder</a>
               combines a base with your APK. A base by itself has no app to run.
            </p>
          {/if}
          <ul class="row-list">
            {#each files as file}
              <li>
                <div class="spread">
                  <a class="filename" href={download(tag, file.name)}>{file.name}</a>
                  <div class="byline">
                    <span>{size(file.size)}</span>
                    {#if file.checksum}<a href={download(tag, file.name + '.sha256')} aria-label={'Download checksum for ' + file.name}>SHA-256 file</a>{/if}
                  </div>
                </div>
                {#if file.sha256}<p class="caption">
                    SHA-256 <code>{file.sha256}</code>
                  </p>{/if}
              </li>
            {/each}
          </ul>
        </div>
      {/if}
    {/each}
    <div class="group flow">
      <h3>Source code</h3>
      <div class="byline">
        <a href={REPO_URL + '/archive/refs/tags/' + tag + '.tar.gz'}>tar.gz</a>
        <a href={REPO_URL + '/archive/refs/tags/' + tag + '.zip'}>zip</a>
        <a href={REPO_URL + '/tree/' + tag}>Browse source</a>
        <a href={REPO_URL + '/tree/' + tag + '/LICENSES'}>Licenses</a>
      </div>
    </div>
  </section>

  <nav class="guide-section spread" aria-label="Release history">
    {#if data.older}<a href={root + data.older + '/'}>← Older · {data.older}</a>{/if}
    <a href={root}>All releases</a>
    {#if data.newer}<a href={root + data.newer + '/'}>Newer · {data.newer} →</a>{/if}
  </nav>
</GuidePage>

<style>
  .change {
    display: flex;
    gap: 24px;
    align-items: baseline;
  }
  .group {
    margin-top: 36px;
  }
  .group p,
  #changes p {
    margin-top: 12px;
    max-width: none;
  }
  .filename {
    font: 500 16px/1.5 var(--mono);
  }
  .group .caption code {
    font-size: 13px;
    color: var(--ink-soft);
    word-break: break-all;
  }
  @media (max-width: 600px) {
    .change {
      display: grid;
      gap: 3px;
    }
    .group .spread {
      gap: 4px;
    }
  }
</style>
