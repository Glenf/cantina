<script lang="ts">
  import { ArrowLeft, Cpu, Lock, Radio, Speaker, Wifi } from '@lucide/svelte';
  import { onMount } from 'svelte';
  import type { Snippet } from 'svelte';
  import { resolve } from '$app/paths';
  import { page } from '$app/state';
  import AppearanceMenu from '#lib/components/AppearanceMenu.svelte';
  import PinGate from '#lib/components/PinGate.svelte';
  import { settingsStore } from '#lib/state/settings.svelte.ts';
  import IconButton from '#lib/ui/IconButton.svelte';
  import Toaster from '#lib/ui/Toaster.svelte';
  import TopBar from '#lib/ui/TopBar.svelte';

  interface Props {
    children: Snippet;
  }

  let { children }: Props = $props();

  const NAV = [
    { path: '/settings/cantina' as const, label: 'Cantina', icon: Speaker },
    { path: '/settings/sources' as const, label: 'Sources', icon: Radio },
    { path: '/settings/network' as const, label: 'Network', icon: Wifi },
    { path: '/settings/system' as const, label: 'System', icon: Cpu },
  ];

  const overviewHref = resolve('/settings');
  const currentPath = $derived(page.url.pathname.replace(/\/$/, '') || '/');
  const activeSection = $derived(NAV.find((item) => currentPath.endsWith(item.path)) ?? null);
  const isOverview = $derived(activeSection === null);

  onMount(() => {
    void settingsStore.refresh();
  });
</script>

<div class="settings-stage">
  <TopBar>
    {#snippet start()}
      {#if isOverview}
        <IconButton href={resolve('/')} label="Back to player">
          <ArrowLeft size={16} />
        </IconButton>
        <h1 class="ui-topbar-title">Settings</h1>
      {:else}
        <span class="back-desktop">
          <IconButton href={resolve('/')} label="Back to player">
            <ArrowLeft size={16} />
          </IconButton>
        </span>
        <span class="back-mobile">
          <IconButton href={overviewHref} label="Back to settings">
            <ArrowLeft size={16} />
          </IconButton>
        </span>
        <h1 class="ui-topbar-title title-desktop">Settings</h1>
        <h1 class="ui-topbar-title title-mobile">{activeSection?.label ?? 'Settings'}</h1>
      {/if}
    {/snippet}

    {#snippet end()}
      <AppearanceMenu />
      {#if settingsStore.unlocked}
        <IconButton label="Lock settings" onclick={() => settingsStore.lock()}>
          <Lock size={16} />
        </IconButton>
      {/if}
    {/snippet}
  </TopBar>

  {#if settingsStore.session === null}
    {#if !settingsStore.failure}<p class="help">Loading…</p>{/if}
  {:else if !settingsStore.unlocked}
    <main class="gate-wrap">
      <PinGate
        creating={!settingsStore.session.pin_set}
        lockedUntil={settingsStore.session.locked_until ?? null}
        clockOffsetMs={settingsStore.clockOffsetMs}
        onSubmit={(pin) => settingsStore.unlock(pin)}
      />
    </main>
  {:else}
    <div class="settings-shell">
      <nav class="rail" aria-label="Settings sections">
        <a
          class="rail-link rail-overview"
          href={overviewHref}
          aria-current={isOverview ? 'page' : undefined}
        >
          Overview
        </a>
        {#each NAV as item (item.path)}
          {@const Icon = item.icon}
          <a
            class="rail-link"
            href={resolve(item.path)}
            aria-current={activeSection?.path === item.path ? 'page' : undefined}
          >
            <Icon size={15} aria-hidden="true" />
            <span>{item.label}</span>
          </a>
        {/each}
      </nav>

      <main class="settings-content">
        {@render children()}
      </main>
    </div>
  {/if}

  {#if settingsStore.failure}
    <p class="error" role="alert">{settingsStore.failure}</p>
  {/if}
</div>

<Toaster />

<style>
  .settings-stage {
    width: min(920px, 100%);
    min-height: calc(100dvh - 2 * clamp(1rem, 3vw, 2.25rem));
    display: flex;
    flex-direction: column;
    gap: 1.5rem;
  }

  .back-mobile,
  .title-mobile {
    display: none;
  }

  .gate-wrap {
    flex: 1;
    display: grid;
    place-items: center;
  }

  .settings-shell {
    display: grid;
    grid-template-columns: 165px minmax(0, 1fr);
    gap: 1.5rem;
    align-items: start;
    flex: 1;
  }

  .rail {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    position: sticky;
    top: 1.25rem;
  }

  .rail-link {
    display: flex;
    align-items: center;
    gap: 0.6rem;
    min-height: 2.45rem;
    padding: 0 0.75rem;
    border-radius: var(--radius-sm);
    color: var(--fg-muted);
    text-decoration: none;
    font-size: 0.9rem;
    transition:
      background var(--transition-fast),
      color var(--transition-fast);
  }

  .rail-overview {
    font-size: 0.78rem;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--fg-dim);
    margin-bottom: 0.25rem;
  }

  .rail-link:hover {
    color: var(--fg);
    background: var(--bg-surface-hover);
  }

  .rail-link[aria-current='page'] {
    color: var(--fg);
    background: var(--bg-surface);
    box-shadow: inset 2px 0 0 var(--accent);
    font-weight: 600;
  }

  .settings-content {
    display: flex;
    flex-direction: column;
    gap: 1.25rem;
    min-width: 0;
  }

  .help {
    margin: 0;
    font-size: 0.85rem;
    color: var(--fg-dim);
  }

  .error {
    margin: 0;
    font-size: 0.85rem;
    color: var(--status-error);
  }

  @media (max-width: 639px) {
    .back-desktop,
    .title-desktop {
      display: none;
    }

    .back-mobile,
    .title-mobile {
      display: inline-flex;
    }

    .settings-shell {
      grid-template-columns: 1fr;
    }

    .rail {
      display: none;
    }
  }
</style>
