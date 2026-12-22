<script>
  // SPDX-License-Identifier: GPL-3.0-only
  import { page } from '$app/state';
  import { resolve } from '$app/paths';
  import GitHubLink from '#lib/GitHubLink.svelte';

  const onRunRoute = $derived(page.route.id === '/run' || /(?:^|\/)run\/?$/.test(page.url.pathname));
  const links = [
    { href: resolve('/run/'), label: 'Run', id: '/run', reload: true },
    { href: resolve('/') + '#builder', label: 'Builder' },
    { href: resolve('/store/'), label: 'Store', id: '/store' },
    { href: resolve('/releases/'), label: 'Releases', id: '/releases' },
    { href: resolve('/storage/'), label: 'Storage', id: '/storage' },
    { href: resolve('/compatibility/'), label: 'Compatibility', id: '/compatibility' },
    { href: resolve('/compare/'), label: 'Compare', id: '/compare' }
  ];

  let menu;
  function close() {
    menu.open = false;
  }
  function dismiss(event) {
    if (menu.open && !menu.contains(event.target)) close();
  }
  function escape(event) {
    if (event.key === 'Escape' && menu.open) {
      close();
      menu.querySelector('summary').focus();
    }
  }
</script>

<svelte:window onpointerdown={dismiss} onfocusin={dismiss} onkeydown={escape} />

{#snippet pages()}
  {#each links as link}
    {@const active = link.id && (page.route.id === link.id || page.route.id?.startsWith(link.id + '/'))}
    <a href={link.href} data-sveltekit-reload={link.reload || onRunRoute ? '' : undefined} aria-current={active ? 'page' : undefined} onclick={close}>{link.label}</a>
  {/each}
{/snippet}

<nav aria-label="Main navigation">
  <div class="wide-links">{@render pages()}</div>
  <details bind:this={menu}>
    <summary>
      Menu <svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
    </summary>
    <div class="compact-links">{@render pages()}</div>
  </details>
  <GitHubLink />
</nav>

<style>
  .wide-links {
    display: flex;
    gap: 2px;
  }
  details {
    display: none;
    position: relative;
    z-index: 20;
  }
  summary {
    display: flex;
    gap: 6px;
    align-items: center;
    padding: 8px;
    min-height: 44px;
    cursor: pointer;
    font-weight: 500;
  }
  summary::-webkit-details-marker {
    display: none;
  }
  details[open] svg {
    transform: rotate(180deg);
  }
  .compact-links {
    position: absolute;
    top: calc(100% + 10px);
    right: -44px;
    display: grid;
    padding: 10px;
    background: var(--wine-deep);
    border: 1px solid var(--line-strong);
    box-shadow: 0 18px 42px -10px rgb(0 0 0 / 0.55);
    border-radius: 20px;
    width: min(212px, 70vw);
    max-height: calc(100dvh - 100px);
    overflow: auto;
  }
  @media (max-width: 1090px) {
    .wide-links {
      display: none;
    }
    details {
      display: block;
    }
  }
  @media (max-width: 360px) {
    summary {
      font-size: 13px;
      padding-inline: 5px;
      gap: 2px;
    }
    .compact-links {
      width: 166px;
    }
  }
</style>
