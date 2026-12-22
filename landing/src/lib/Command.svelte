<script>
  // SPDX-License-Identifier: GPL-3.0-only
  import { onDestroy, onMount } from 'svelte';
  let { text, label = 'Copy command' } = $props();
  let ready = $state(false);
  let state = $state('');
  let timeout;
  let code;

  // The static HTML can be visible before the browser loads this component.
  onMount(() => {
    ready = true;
  });

  async function copy() {
    clearTimeout(timeout);
    try {
      await navigator.clipboard.writeText(text);
      state = 'Copied';
    } catch {
      const selection = window.getSelection();
      selection?.selectAllChildren(code);
      state = 'Copy manually';
    }
    timeout = setTimeout(() => {
      state = '';
    }, 2500);
  }
  onDestroy(() => clearTimeout(timeout));
</script>

<div class="command">
  <code bind:this={code}>{text}</code>
  <button type="button" disabled={!ready} aria-label={label} onclick={copy}>
    <svg class="icon" viewBox="0 0 24 24" aria-hidden="true">
      <rect x="8" y="8" width="13" height="13" rx="3" />
      <path d="M16 5V4a2 2 0 0 0-2-2H5a3 3 0 0 0-3 3v9a2 2 0 0 0 2 2h1" />
    </svg>
    <span aria-live="polite">{state || 'Copy'}</span>
  </button>
</div>

<style>
  .command {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 12px 10px 20px;
    border: 1px solid var(--line);
    border-radius: 16px;
    background: var(--wine-deep);
  }
  code {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    padding-block: 10px;
    min-width: 0;
    line-height: 1.7;
    color: var(--ink);
  }
  button {
    flex-shrink: 0;
    display: flex;
    align-items: center;
    gap: 7px;
    color: var(--saffron);
    font-size: 14px;
    padding: 10px;
    border: 0;
    border-radius: 12px;
    background: transparent;
  }
  button:disabled {
    cursor: wait;
    opacity: 0.6;
  }
  button:enabled:hover {
    background: #ffffff10;
  }
  @media (max-width: 500px) {
    .command {
      flex-wrap: wrap;
      gap: 0;
      padding: 8px 12px;
    }
    button {
      margin-left: auto;
    }
  }
</style>
