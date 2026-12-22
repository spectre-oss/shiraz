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
  let fallback;
  let trigger;
  function close() {
    menu.hidePopover?.();
    fallback.open = false;
  }
  function dismiss(event) {
    if (event.target !== trigger && !menu.contains(event.target) && !fallback.contains(event.target)) close();
  }
  function resize() {
    // An open popover stays in the browser's top layer across breakpoints.
    if (!trigger.offsetWidth && !fallback.offsetWidth) close();
  }
</script>

<svelte:window onfocusin={dismiss} onresize={resize} />

{#snippet pages()}
  {#each links as link}
    {@const active = link.id && (page.route.id === link.id || page.route.id?.startsWith(link.id + '/'))}
    <a href={link.href} data-sveltekit-reload={link.reload || onRunRoute ? '' : undefined} aria-current={active ? 'page' : undefined} onclick={close}>{link.label}</a>
  {/each}
{/snippet}

{#snippet label()}
  Menu <svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
{/snippet}

<nav aria-label="Main navigation">
  <button bind:this={trigger} type="button" popovertarget="navigation-links">{@render label()}</button>
  <div id="navigation-links" popover="auto" bind:this={menu}>{@render pages()}</div>
  <!-- Older browsers can still open the links without JavaScript. -->
  <details bind:this={fallback}>
    <summary>{@render label()}</summary>
    <div>{@render pages()}</div>
  </details>
  <GitHubLink />
</nav>

<style>
  button,
  details {
    display: none;
  }
  [popover] {
    display: flex;
    position: static;
    gap: 2px;
    color: inherit;
    background: none;
    border: 0;
    margin: 0;
    padding: 0;
    width: auto;
    overflow: visible;
  }
  button,
  summary {
    gap: 6px;
    align-items: center;
    padding: 8px;
    min-height: 44px;
    cursor: pointer;
    font-weight: 500;
    background: none;
    border: 0;
    color: inherit;
  }
  summary {
    display: flex;
  }
  summary::-webkit-details-marker {
    display: none;
  }
  details[open] svg {
    transform: rotate(180deg);
  }
  nav:has(:popover-open) button svg {
    transform: rotate(180deg);
  }
  @media (max-width: 1090px) {
    details {
      display: block;
    }
    @supports selector(:popover-open) {
      details {
        display: none;
      }
      button {
        display: flex;
      }
    }
    [popover] {
      display: none;
    }
    [popover]:popover-open {
      display: grid;
    }
    [popover],
    details > div {
      position: fixed;
      inset: 78px var(--gutter) auto auto;
      z-index: 20;
      padding: 10px;
      background: var(--wine-deep);
      border: 1px solid var(--line-strong);
      box-shadow: 0 18px 42px -10px rgb(0 0 0 / 0.55);
      border-radius: 20px;
      width: min(212px, 70vw);
      max-height: calc(100dvh - 100px);
      overflow: auto;
    }
    details > div {
      display: grid;
    }
  }
  @media (max-width: 360px) {
    button,
    summary {
      font-size: 13px;
      padding-inline: 5px;
      gap: 2px;
    }
    [popover],
    details > div {
      width: 166px;
    }
  }
</style>
