<script>
  // SPDX-License-Identifier: GPL-3.0-only
  import { resolve } from '$app/paths';
  import { architecture, download, githubRelease, isCli, size } from '#lib/release-links.js';
  import Command from '#lib/Command.svelte';

  let { release } = $props();
  const files = $derived(release.assets.filter(isCli).sort((a, b) => a.name.length - b.name.length));
  const checked = $derived(files.filter(file => file.checksum));
  const bin = $derived(checked.length > 1 ? 'shiraz' : checked[0]?.name);
  let arm = $state(false);
  const filename = $derived(arm && checked.length > 1 ? 'shiraz-aarch64' : bin);
  const example = $derived(`sha256sum -c ${filename}.sha256 &&\nchmod +x ${filename} &&\n./${filename} --help`);
</script>

<section class="panel flow" aria-label="Standalone downloads">
  {#if files.length}
    <div class="spread">
      <h2>Standalone CLI</h2>
      <span class="tag">Linux</span>
    </div>
    <p>One executable with the Rust CLI and Android runtime. Choose the CPU of the computer running Shiraz.</p>
    <div class="downloads">
      {#each files as file}
        <div class="platform">
          <a class="button primary" href={download(release.tag, file.name)} aria-label={'Download ' + file.name + ' for Linux ' + architecture(file)}>
            <svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4" /></svg>
            {architecture(file)}
          </a>
          <div class="file-meta">
            <code>{file.name}</code>
            <p class="caption">
              {size(file.size)}
              {#if file.checksum}
                · <a href={download(release.tag, file.name + '.sha256')} aria-label={'SHA-256 checksum for ' + file.name}>SHA-256</a>{/if}
            </p>
          </div>
        </div>
      {/each}
    </div>
    {#if checked.length}
      <details>
        <summary>Verify and run</summary>
        <div class="flow">
          <p class="caption">
            Save the binary and its SHA-256 file in the same folder. Open a terminal there. Run <code>uname -m</code>
             if you’re unsure which CPU you have.
          </p>
          {#if checked.length > 1}
            <label>
              Architecture
              <select bind:value={arm}>
                <option value={false}>x86_64</option>
                <option value={true}>ARM64 (aarch64)</option>
              </select>
            </label>
          {/if}
          <Command text={example} label="Copy verification commands" />
          <p class="caption">
            To open an APK, use <code>./{filename} run app.apk</code>
            . You can also
            <a href={resolve('/store/')}>find an app in the store</a>
            .
          </p>
        </div>
      </details>
    {/if}
  {:else}
    <h2>{release.offline ? 'Source tag' : 'Release files'}</h2>
    <p>
      {release.offline
        ? 'This offline build only has local Git history. Check GitHub for the published downloads.'
        : 'This version shipped without a standalone Linux CLI. See all of its files on GitHub.'}
    </p>
    <div><a class="button primary" href={githubRelease(release.tag)}>Open {release.tag} on GitHub</a></div>
  {/if}
</section>

<style>
  .downloads {
    display: grid;
    gap: 16px;
  }
  .platform {
    display: flex;
    gap: 10px 24px;
    align-items: center;
    flex-wrap: wrap;
  }
  .platform .button {
    min-width: 158px;
  }
  .file-meta {
    min-width: 0;
  }
  .file-meta code {
    font-weight: 600;
  }
  details {
    border-top: 1px solid var(--line);
  }
  summary {
    padding-top: 16px;
    cursor: pointer;
    color: var(--saffron);
    font-weight: 600;
  }
  details .flow {
    margin-top: 16px;
  }
  @media (max-width: 480px) {
    .platform .button {
      width: 100%;
    }
    .file-meta {
      display: flex;
      width: 100%;
      justify-content: space-between;
      flex-wrap: wrap;
      gap: 4px;
    }
  }
</style>
