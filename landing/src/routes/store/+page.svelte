<script>
  // SPDX-License-Identifier: GPL-3.0-only
  import { resolve } from '$app/paths';
  import GuidePage from '#lib/GuidePage.svelte';
  import Command from '#lib/Command.svelte';

  const actions = [
    ['search', 'Search for an app'],
    ['versions', 'See versions and APKs'],
    ['install', 'Install an APK'],
    ['run', 'Run an app'],
    ['updates', 'Check for an update'],
    ['update', 'Apply an update']
  ];
  let action = $state('search');
  let query = $state('calculator');
  let repository = $state('FossifyOrg/Calculator');
  let version = $state('');
  let offline = $state(false);
  let arm = $state(false);
  const binary = $derived(arm ? './shiraz-aarch64' : './shiraz');
  const search = $derived(action === 'search');
  const canChooseVersion = $derived(['install', 'run', 'update'].includes(action));
  const repo = $derived(repository.trim());
  const tag = $derived(version.trim());
  const term = $derived(query.trim());
  const valid = $derived(search ? term.length && !term.startsWith('-') : /^[A-Za-z0-9][A-Za-z0-9-]*\/[A-Za-z0-9_][A-Za-z0-9._-]*$/.test(repo));
  // These values go into a command the reader can paste into a POSIX shell.
  function quote(text) {
    return "'" + text.replaceAll("'", "'\\''") + "'";
  }
  const command = $derived(`${binary} store ${action} ${search ? quote(term) : repo}` + (canChooseVersion && tag ? ' --version ' + quote(tag) : '') + (search && offline ? ' --offline' : ''));
</script>

<GuidePage title="Shiraz Store" description="Find Android apps with Komi Store, choose GitHub release APKs, search offline and manage updates with the Shiraz Linux CLI." path="/store/">
  <div class="guide-top">
    <div class="flow">
      <div class="overline">Linux CLI</div>
      <h1>Shiraz Store</h1>
      <p class="lead">
        Discover Android apps through <a href="https://github.com/komi-store/komi-store">Komi Store</a>
        . Choose an APK from the developer’s GitHub releases and open it with Shiraz.
      </p>
      <div class="byline">
        <a class="button primary" href={resolve('/releases/')}>Get the CLI</a>
        <a href="#walkthrough">Try it step by step</a>
      </div>
      <p class="caption">
        You can browse without a GitHub account. Check the publisher and <a href={resolve('/compatibility/')}>app compatibility</a>
         before you install.
      </p>
    </div>

    <section class="panel flow" aria-labelledby="composer">
      <h2 id="composer">Build a command</h2>
      <label>
        What do you want to do?
        <select bind:value={action}>
          {#each actions as [value, label]}<option {value}>{label}</option>{/each}
        </select>
      </label>
      {#if search}
        <label>
          Search term
          <input type="search" bind:value={query} maxlength="160" placeholder="calculator" />
        </label>
        <label class="choice">
          <input type="checkbox" bind:checked={offline} />
          Search the downloaded catalog
        </label>
      {:else}
        <label>
          GitHub owner/repository
          <input type="text" bind:value={repository} maxlength="140" spellcheck="false" placeholder="FossifyOrg/Calculator" />
        </label>
        {#if canChooseVersion}
          <label>
            Exact release tag (optional)
            <input type="text" bind:value={version} maxlength="128" placeholder="e.g. 1.3.0" spellcheck="false" />
          </label>
        {/if}
      {/if}
      <label class="choice">
        <input type="checkbox" bind:checked={arm} />
        Use the ARM64 filename
      </label>
      {#if valid && !(canChooseVersion && tag.startsWith('-'))}
        {#key command}<Command text={command} label="Copy generated command" />{/key}
      {:else}
        <p role="status">{search ? 'Enter a search term that starts with a word.' : 'Enter an owner/repository pair and a valid tag if needed.'}</p>
      {/if}
      <p class="caption">
        This form stays in your browser. Copy the command into a terminal in your download folder.{#if search && offline}
          Run <code>{binary} store sync</code>
           first.{/if}
      </p>
    </section>
  </div>

  <div class="guide-section split" id="walkthrough">
    <div class="flow">
      <h2>Find an app</h2>
      <p>
        Komi Store was previously called GitHub Store. A live search sends the search term to <a href="https://api.github-store.org/v1">its discovery service</a>
        . Browse a category or search by name.
      </p>
    </div>
    <div class="flow">
      <Command text={`${binary} store list --category new-releases --limit 10\n${binary} store search calculator`} label="Copy discovery commands" />
      <h3>Prefer to search offline?</h3>
      <p>
        Sync downloads the public Android lists and topics from the <a href="https://github.com/komi-store/komi-store-backend-data">Komi Store database</a>
        . The snapshot covers part of the live catalog. Offline search keeps the query on your computer.
      </p>
      <Command
        text={`${binary} store sync\n${binary} store source\n${binary} store list --offline --category privacy\n${binary} store search calculator --offline`}
        label="Copy offline search commands"
      />
    </div>
  </div>

  <section class="guide-section split">
    <div class="flow">
      <h2>Choose a version</h2>
      <p>Copy the repository name from the results. The versions list shows release tags and files on GitHub. An asterisk marks the preferred APK for your CPU.</p>
    </div>
    <div class="flow">
      <Command text={`${binary} store versions FossifyOrg/Calculator`} label="Copy versions command" />
      <p>
        For a first install, <code>run</code>
         picks the newest stable APK among the first 30 releases. Later runs reopen that verified installation.
      </p>
      <Command text={`${binary} store run FossifyOrg/Calculator`} label="Copy run command" />
      <p>
        For a specific release, use its exact tag, including any leading <code>v</code>
        . Add
        <code>--asset</code>
         with the filename to select an edition. Shiraz supports single APKs up to 512 MiB.
      </p>
      <Command text={`${binary} store install FossifyOrg/Calculator --version 1.3.0`} label="Copy pinned install command" />
      <p class="caption">
        Opening an older build with <code>run --version</code>
         uses a separate profile. The installed version stays selected.
      </p>
    </div>
  </section>

  <section class="guide-section split">
    <div class="flow">
      <h2>Check for updates</h2>
      <p>Review installed versions and candidates before applying an update. These commands leave the app closed.</p>
    </div>
    <div class="flow">
      <Command text={`${binary} store installed\n${binary} store updates\n${binary} store update FossifyOrg/Calculator`} label="Copy update commands" />
      <p>
        Shiraz checks the APK signature and any GitHub SHA-256 digest. For a replacement, it checks that the package and signing certificates match and the Android version code increases. A failed
        update keeps the existing version selected.
      </p>
      <p>
        Use <code>store update --all</code>
        to update every tracked app. Each successful update keeps its
        <a href={resolve('/storage/')}>app data</a>
        .
      </p>
    </div>
  </section>

  <section class="guide-section split">
    <div class="flow">
      <h2>Run offline</h2>
      <p>
        <code>--offline</code>
        stops store requests. The app itself normally has internet access. Add
        <code>--no-network</code>
         to restrict the app too.
      </p>
    </div>
    <div class="flow">
      <Command text={`${binary} store run FossifyOrg/Calculator --offline --no-network`} label="Copy offline run command" />
      <p>
        GitHub hosts the APKs. Each app has its own license. Use <code>store source</code>
        for catalog provenance and
        <code>store license</code>
         for credits and licensing.
      </p>
      <div class="byline">
        <a href="https://github.com/komi-store/komi-store">Komi Store</a>
        <a href="https://github.com/komi-store/komi-store-backend-data">Catalog source</a>
        <a href="https://github.com/spectre-oss/shiraz/tree/main/LICENSES">Shiraz notices</a>
      </div>
    </div>
  </section>
</GuidePage>

<style>
  .choice {
    display: flex;
    align-items: center;
    gap: 10px;
    cursor: pointer;
  }
  .choice input {
    width: 18px;
    height: 18px;
    accent-color: var(--saffron);
    margin: 0;
  }
  #walkthrough {
    scroll-margin-top: 20px;
  }
</style>
