<script lang="ts">
  import { ChevronRight, Cpu, Radio, Speaker, Wifi } from '@lucide/svelte';
  import { resolve } from '$app/paths';
  import { cantina } from '#lib/state/cantina.svelte.ts';
  import { settingsStore } from '#lib/state/settings.svelte.ts';
  import Section from '#lib/ui/Section.svelte';

  const view = $derived(settingsStore.view);

  const sourcesSummary = $derived(
    cantina.state?.sources.airplay.available === false ? 'AirPlay unavailable' : 'AirPlay ready',
  );

  const items = $derived([
    {
      path: '/settings/cantina' as const,
      title: 'Cantina',
      summary: view?.device_name || 'Cantina',
      icon: Speaker,
    },
    {
      path: '/settings/sources' as const,
      title: 'Sources',
      summary: sourcesSummary,
      icon: Radio,
    },
    {
      path: '/settings/network' as const,
      title: 'Network',
      summary: 'Wi-Fi and Ethernet',
      icon: Wifi,
    },
    {
      path: '/settings/system' as const,
      title: 'System',
      summary: 'Health, services, settings PIN',
      icon: Cpu,
    },
  ]);
</script>

<Section title="Overview" caption="Choose a section to inspect or change settings.">
  <nav class="overview-list" aria-label="Settings overview">
    {#each items as item (item.path)}
      {@const Icon = item.icon}
      <a class="overview-row" href={resolve(item.path)}>
        <span class="overview-icon" aria-hidden="true">
          <Icon size={18} />
        </span>
        <span class="overview-text">
          <span class="overview-title">{item.title}</span>
          <span class="overview-summary">{item.summary}</span>
        </span>
        <ChevronRight size={16} class="overview-chevron" aria-hidden="true" />
      </a>
    {/each}
  </nav>
</Section>

<style>
  .overview-list {
    display: flex;
    flex-direction: column;
  }

  .overview-row {
    display: flex;
    align-items: center;
    gap: 0.85rem;
    min-height: 3.6rem;
    padding: 0.75rem 1.1rem;
    border-top: 1px solid var(--border-subtle);
    color: inherit;
    text-decoration: none;
    transition: background var(--transition-fast);
  }

  .overview-row:first-child {
    border-top: 0;
  }

  .overview-row:hover {
    background: var(--bg-surface-hover);
  }

  .overview-icon {
    width: 2rem;
    height: 2rem;
    flex: none;
    display: inline-grid;
    place-items: center;
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    color: var(--fg-muted);
  }

  .overview-text {
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
    flex: 1;
    min-width: 0;
  }

  .overview-title {
    font-size: 0.95rem;
    font-weight: 600;
    color: var(--fg);
  }

  .overview-summary {
    font-size: 0.8rem;
    color: var(--fg-dim);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .overview-row :global(.overview-chevron) {
    color: var(--fg-dim);
    flex: none;
  }
</style>
