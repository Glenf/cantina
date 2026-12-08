<script lang="ts">
  import { cantina } from '#lib/state/cantina.svelte.ts';
  import { settingsStore } from '#lib/state/settings.svelte.ts';
  import Row from '#lib/ui/Row.svelte';
  import Section from '#lib/ui/Section.svelte';

  const announcedName = $derived(settingsStore.view?.device_name || 'Cantina');
  const airplayAvailable = $derived(cantina.state?.sources.airplay.available ?? null);
</script>

<Section title="Receivers" caption="AirPlay announces your Cantina name on the network.">
  <Row label="AirPlay">
    <span class="status">
      <span
        class="dot"
        class:ready={airplayAvailable === true}
        class:off={airplayAvailable === false}
        aria-hidden="true"
      ></span>
      <span>{airplayAvailable === false ? 'Unavailable' : 'Ready'}</span>
    </span>
    <span class="tag">announces “{announcedName}”</span>
  </Row>
</Section>

<style>
  .status {
    display: inline-flex;
    align-items: center;
    gap: 0.45rem;
    flex: 1;
  }

  .dot {
    width: 7px;
    height: 7px;
    border-radius: var(--radius-full);
    background: var(--fg-dim);
  }

  .dot.ready {
    background: var(--status-ok);
  }

  .dot.off {
    background: var(--status-error);
  }

  .tag {
    padding: 0.14rem 0.55rem;
    border-radius: var(--radius-full);
    font-size: 0.76rem;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--fg-muted);
  }
</style>
