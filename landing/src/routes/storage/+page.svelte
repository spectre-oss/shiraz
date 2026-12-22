<script>
  // SPDX-License-Identifier: GPL-3.0-only
  import { resolve } from '$app/paths';
  import GuidePage from '#lib/GuidePage.svelte';
  import Command from '#lib/Command.svelte';

  const inputExample = `SHIRAZ_PIPEWIRE_CAMERA_TARGET='camera-name' \\
SHIRAZ_PIPEWIRE_MIC_TARGET='mic-name' \\
./shiraz run app.apk`;

  const profiles = [
    { name: 'Standalone CLI', path: 'shiraz/data/apps/<package>/', note: 'For a local APK opened with shiraz run.' },
    { name: 'AppImage', path: 'shiraz-apps/<package>/', note: 'The profile stays in your home directory when you move or replace the AppImage.' },
    { name: 'Store', path: 'shiraz/store/<profile>/data/apps/<package>/', note: 'The repository and signing certificates identify the profile. A verified app update keeps it.' }
  ];
  const directories = [
    { title: 'Settings', variable: 'XDG_CONFIG_HOME', fallback: '~/.config', files: ['shiraz/config.json'], note: 'The CLI reads your preferences here. Google services are off by default.' },
    {
      title: 'Run logs',
      variable: 'XDG_STATE_HOME',
      fallback: '~/.local/state',
      files: ['shiraz/<package>/runs/', 'shiraz-apps/<package>/runs/'],
      note: 'Each new run gets a folder with stdout.log and stderr.log. The first path is for the standalone CLI, including store apps. The second is for AppImages.'
    },
    {
      title: 'Cache',
      variable: 'XDG_CACHE_HOME',
      fallback: '~/.cache',
      files: ['shiraz/standalone/', 'shiraz/store/android-v1.json', 'shiraz-apps/<package>/'],
      note: 'The unpacked runtime, downloaded store index and temporary AppImage files can be rebuilt. After clearing the index, run shiraz store sync before browsing offline.'
    }
  ];
</script>

<GuidePage
  title="App data and logs"
  description="Where Shiraz saves local APKs, AppImage profiles, store installations, logs and settings on Linux. Find your XDG paths and choose what to back up."
  path="/storage/"
>
  <div class="guide-top">
    <div class="flow">
      <div class="overline">Linux storage</div>
      <h1>
        App data
        <br />
        and logs
      </h1>
      <p class="lead">Each app has its own profile. The standalone CLI prints the path at launch. New AppImages also show it in the window every time you open them.</p>
    </div>
    <section class="panel flow">
      <h2>Find the exact path</h2>
      <p>
        In an AppImage, press <kbd>Ctrl</kbd>
        +
        <kbd>Shift</kbd>
        +
        <kbd>P</kbd>
        to reopen Privacy and see the app data folder.
      </p>
      <p>
        To check the paths without opening the app, replace <code>MyApp.AppImage</code>
        with your filename.
      </p>
      <Command text="./MyApp.AppImage --diagnose" label="Copy diagnostics command" />
      <p class="caption">
        Look for <strong>Data</strong>,
        <strong>Cache</strong>
        and
        <strong>Logs</strong>. Older builds may still keep logs under the cache.
      </p>
    </section>
  </div>

  <section class="guide-section flow">
    <h2>What to back up</h2>
    <p class="lead">
      Close the app first. Back up the entire profile, including hidden files. For <a href={resolve('/store/')}>store apps</a>, keep the whole
      <code>shiraz/store/</code>
      folder to preserve installation records, verified APKs and profiles together.
    </p>
    <p>
      <code>XDG_DATA_HOME</code>
      defaults to
      <code>~/.local/share</code>. Replace
      <code>&lt;package&gt;</code>
      with the Android package name, such as
      <code>chat.delta</code>.
    </p>
    <ul class="row-list">
      {#each profiles as profile}
        <li class="split">
          <h3>{profile.name}</h3>
          <div class="flow">
            <code>~/.local/share/{profile.path}</code>
            <p>{profile.note}</p>
          </div>
        </li>
      {/each}
    </ul>
    <p class="caption">
      A store profile name is a hash. Opening a historical version puts its profile under <code>shiraz/store/historical/&lt;apk-hash&gt;/</code>. A local APK and a store install can have the same
      package name and separate data.
    </p>
  </section>

  <section class="guide-section flow">
    <h2>Other folders</h2>
    <p>
      Shiraz follows the <a href="https://specifications.freedesktop.org/basedir/latest/">freedesktop XDG Base Directory Specification</a>. An absolute environment setting replaces the default base
      shown here. Empty or relative values fall back to the default. The tilde stands for your home directory.
    </p>
    <ul class="row-list">
      {#each directories as dir}
        <li class="split">
          <div class="flow">
            <h3>{dir.title}</h3>
            <code>{dir.variable}</code>
          </div>
          <div class="flow">
            <div class="paths">
              {#each dir.files as file}<code>{dir.fallback}/{file}</code>{/each}
            </div>
            <p>{dir.note}</p>
          </div>
        </li>
      {/each}
    </ul>
    <p>Only clear cache folders while Shiraz is closed. Review logs before sharing them. An app can write private messages, file paths or account information to a log.</p>
  </section>

  <section class="guide-section split" id="camera-and-voice">
    <div class="flow">
      <h2>Camera and voice</h2>
      <p>
        Open Privacy with <kbd>Ctrl</kbd>
        +
        <kbd>Shift</kbd>
        +
        <kbd>P</kbd>
        to check recent access. If the preview is blank or a recording is silent, look for a device warning in
        <code>stderr.log</code>
        for that run.
      </p>
    </div>
    <div class="flow">
      <h3>Check the desktop inputs</h3>
      <p>
        The standalone Linux CLI tries the default recording source on your local PulseAudio socket first. This also works with PipeWire’s PulseAudio interface.
        For silent voice notes, check the selected input and its level in your desktop sound settings. A source ending in <code>.monitor</code> captures speaker output.
      </p>
      <Command text="pactl get-default-source" label="Copy microphone check command" />
      <p>On PipeWire with WirePlumber, list the devices available to the desktop. Under Audio and Video, look for Sources. The asterisk marks the default.</p>
      <Command text="wpctl status -n" label="Copy device list command" />
      <p>
        Check the camera cover, microphone mute switch and selected input in your desktop settings. If there is no camera, the standalone CLI can offer <strong>Choose an image</strong>. The app gets
        pixels from the image you select.
      </p>
      <h3>Choose a source for one launch</h3>
      <p>Replace the example names with the node names from the list, excluding the numeric IDs. Leave out either setting to use the desktop default for that device.</p>
      <Command text={inputExample} label="Copy input selection example" />
      <p class="caption">An explicit choice prevents automatic fallback to a different source. You still need to grant the app permission.</p>
    </div>
  </section>

  <section class="guide-section split">
    <h2>Custom locations</h2>
    <div class="flow">
      <p>
        For the standalone CLI, an absolute <code>SHIRAZ_DATA_ROOT</code>
        replaces
        <code>~/.local/share/shiraz</code>. It changes the parent of both
        <code>data/apps/</code>
        and
        <code>store/</code>.
      </p>
      <p>
        For an AppImage, <code>--data-dir</code>
        selects the exact profile directory. Give each app its own directory. Changing the path leaves existing files where they are.
      </p>
      <p>
        <a href="https://docs.appimage.org/user-guide/portable-mode.html">AppImage portable mode</a>
        can redirect the home or configuration directory. Flatpak supplies its own XDG paths. The launch notice shows the path used by the running app.
      </p>
      <div class="byline">
        <a href={resolve('/releases/')}>Get the latest release</a>
        <a href={resolve('/store/')}>Store guide</a>
      </div>
    </div>
  </section>
</GuidePage>

<style>
  kbd {
    display: inline-block;
    font: 14px/1.6 var(--mono);
    color: var(--ink);
    padding: 1px 6px;
    border: 1px solid var(--line-strong);
    border-bottom-width: 3px;
    border-radius: 6px;
    background: var(--wine-deep);
  }
  .paths {
    display: grid;
    gap: 6px;
  }
  .row-list .flow {
    gap: 10px;
  }
  .row-list .flow > code,
  .paths code {
    font-size: clamp(14px, 1.4vw, 17px);
  }
  .row-list h3 + code {
    color: var(--ink-soft);
  }
</style>
