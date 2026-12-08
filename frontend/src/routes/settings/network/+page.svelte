<script lang="ts">
  import { onMount } from 'svelte';
  import WifiSettings from '#lib/components/WifiSettings.svelte';
  import { settingsStore } from '#lib/state/settings.svelte.ts';
  import { CantinaRequestError, errorMessage, HttpWsTransport } from '#lib/state/transport.ts';
  import type { DeviceView, NetworkView } from '#lib/types/cantina.ts';
  import Button from '#lib/ui/Button.svelte';
  import Disclosure from '#lib/ui/Disclosure.svelte';
  import Section from '#lib/ui/Section.svelte';

  const api = new HttpWsTransport();
  const NA = '—';

  let device = $state<DeviceView | null>(null);
  let failure = $state('');
  let loading = $state(false);

  async function loadInterfaces(): Promise<void> {
    if (loading) {
      return;
    }
    loading = true;
    try {
      device = await api.getDevice();
      failure = '';
    } catch (error) {
      if (error instanceof CantinaRequestError && error.status === 401) {
        void settingsStore.refresh();
      } else {
        failure = errorMessage(error);
      }
    } finally {
      loading = false;
    }
  }

  function netSummary(net: NetworkView, isWifi: boolean): string {
    if (!net.connected) {
      return 'Not connected';
    }
    if (isWifi) {
      const signal = net.signal_percent === null ? '' : ` · ${String(net.signal_percent)} % signal`;
      return `${net.ssid ?? 'Connected'}${signal}`;
    }
    return net.speed_mbps === null ? 'Connected' : `${String(net.speed_mbps)} Mb/s`;
  }

  onMount(() => {
    void loadInterfaces();
  });
</script>

<Section title="Interfaces" caption="Current Ethernet and Wi-Fi addresses on this Pi.">
  {#snippet actions()}
    <Button variant="ghost" size="sm" disabled={loading} onclick={loadInterfaces}>
      {loading ? 'Refreshing…' : 'Refresh'}
    </Button>
  {/snippet}

  <div class="body">
    {#if failure}
      <p class="error" role="alert">{failure}</p>
    {:else if device === null}
      <p class="help">Loading…</p>
    {:else}
      <div class="interfaces">
        {#each [['Ethernet', device.lan, false], ['Wi-Fi', device.wifi, true]] as const as [title, net, isWifi] (title)}
          <div class="tile">
            <p class="label">{title}</p>
            {#if net === null}
              <p class="dim">Not present</p>
            {:else}
              <p class="address" class:dim={!net.connected}>
                {net.connected ? (net.ipv4[0] ?? 'No IPv4 address') : 'Not connected'}
              </p>
              {#if net.connected}
                <p class="caption">{netSummary(net, isWifi)}</p>
              {/if}
              <Disclosure label="Details">
                <dl>
                  <dt>IPv4</dt><dd>{net.ipv4.join(', ') || NA}</dd>
                  <dt>IPv6</dt><dd>{net.ipv6.join(', ') || NA}</dd>
                  <dt>MAC</dt><dd>{net.mac ?? NA}</dd>
                  <dt>Link speed</dt>
                  <dd>{net.speed_mbps === null ? NA : `${String(net.speed_mbps)} Mb/s`}</dd>
                </dl>
              </Disclosure>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  </div>
</Section>

<WifiSettings onExpired={() => void settingsStore.refresh()} />

<style>
  .body {
    padding: 0.95rem 1.1rem 1.1rem;
  }

  p {
    margin: 0;
  }

  .interfaces {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
    gap: 0.75rem;
  }

  .tile {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
    padding: 0.9rem;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
  }

  .label {
    font-size: 0.72rem;
    font-weight: 600;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--fg-dim);
  }

  .address {
    font-family: var(--font-mono);
    font-size: 1.05rem;
  }

  .dim,
  .caption {
    color: var(--fg-dim);
  }

  .caption {
    font-size: 0.8rem;
  }

  dl {
    display: grid;
    grid-template-columns: 6rem 1fr;
    gap: 0.35rem 0.75rem;
    margin: 0.25rem 0 0;
    font-size: 0.85rem;
  }

  dt {
    color: var(--fg-muted);
  }

  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .help {
    font-size: 0.85rem;
    color: var(--fg-dim);
  }

  .error {
    font-size: 0.85rem;
    color: var(--status-error);
  }
</style>
