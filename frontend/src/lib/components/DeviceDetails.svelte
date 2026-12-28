<!-- Read-only Pi details: read on open and on Refresh; Live re-reads every 2 s while the page is visible. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { cantina } from '#lib/state/cantina.svelte.ts';
  import { CantinaRequestError, errorMessage, HttpWsTransport } from '#lib/state/transport.ts';
  import type { DeviceView, NetworkView } from '#lib/types/cantina.ts';
  import Button from '#lib/ui/Button.svelte';
  import Disclosure from '#lib/ui/Disclosure.svelte';
  import Row from '#lib/ui/Row.svelte';
  import Section from '#lib/ui/Section.svelte';
  import Switch from '#lib/ui/Switch.svelte';
  import { formatBytes, formatUptime } from '#lib/utils/format.ts';

  interface Props {
    /** Called when the server says the session has ended (401). */
    onExpired: () => void;
    /** Whether to include the Ethernet and Wi-Fi interface tiles (moved to Network in /settings). */
    showNetworks?: boolean;
  }

  let { onExpired, showNetworks = true }: Props = $props();

  const LIVE_INTERVAL_MS = 2000;
  const api = new HttpWsTransport();

  let device = $state<DeviceView | null>(null);
  let failure = $state('');
  let live = $state(false);
  let loading = false;

  async function load(): Promise<void> {
    if (loading) {
      return;
    }
    loading = true;
    try {
      device = await api.getDevice();
      failure = '';
    } catch (error) {
      if (error instanceof CantinaRequestError && error.status === 401) {
        live = false;
        onExpired();
      } else {
        failure = errorMessage(error);
      }
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    void load();
  });

  $effect(() => {
    if (!live) {
      return;
    }
    const timer = setInterval(() => {
      if (document.visibilityState === 'visible') {
        void load();
      }
    }, LIVE_INTERVAL_MS);
    return () => {
      clearInterval(timer);
    };
  });

  const NA = '—';
  /** What each systemd unit does, for people who do not know the unit names. */
  const UNIT_LABELS = new Map([
    ['cantina', 'Cantina server'],
    ['shairport-sync', 'AirPlay'],
    ['nqptp', 'AirPlay timing'],
    ['pipewire', 'Audio server'],
    ['wireplumber', 'Audio routing'],
  ]);

  const bytes = (n: number | null | undefined): string => formatBytes(n ?? null) ?? NA;
  const share = (part: number, whole: number | null): number =>
    whole === null || whole <= 0 ? 0 : Math.min(100, (part / whole) * 100);
  const percent = (n: number | null): string =>
    n === null ? NA : `${n < 10 ? n.toFixed(1) : String(Math.round(n))} %`;
  const sum = (values: Array<number | null>): number =>
    values.reduce<number>((total, v) => total + (v ?? 0), 0);

  function netSummary(net: NetworkView, wifi: boolean): string {
    if (!net.connected) {
      return 'Not connected';
    }
    if (wifi) {
      const signal = net.signal_percent === null ? '' : ` · ${String(net.signal_percent)} % signal`;
      return `${net.ssid ?? 'Connected'}${signal}`;
    }
    return net.speed_mbps === null ? 'Connected' : `${String(net.speed_mbps)} Mb/s`;
  }

  let stats = $derived.by(() => {
    if (device === null) {
      return null;
    }
    const { cpu, memory, services } = device;
    // ponytail: a service whose memory cannot be read counts as "everything else".
    const cantinaCpu = sum(services.map((s) => s.cpu_percent));
    const cantinaMem = sum(services.map((s) => s.memory_bytes));
    const temp = cpu.temperature_c;
    return {
      cantinaCpu,
      cantinaMem,
      otherCpu: cpu.usage_percent === null ? null : Math.max(0, cpu.usage_percent - cantinaCpu),
      otherMem: memory.used_bytes === null ? null : Math.max(0, memory.used_bytes - cantinaMem),
      tempLevel: temp === null ? 'na' : temp >= 80 ? 'bad' : temp >= 70 ? 'warn' : 'ok',
    };
  });
</script>

{#snippet bar(segments: Array<[kind: string, percent: number, label: string]>)}
  <div class="bar" role="img" aria-label={segments.map(([, p, l]) => `${l} ${percent(p)}`).join(', ')}>
    {#each segments as [kind, width, label] (label)}
      <span class={kind} style:width="{width}%"></span>
    {/each}
  </div>
{/snippet}

<Section title="System">
  {#snippet actions()}
    <Button variant="ghost" size="sm" onclick={load}>Refresh</Button>
    <Switch label="Live" bind:checked={live} />
  {/snippet}

  <div class="body">
    {#if device === null || stats === null}
      {#if !failure}<p class="help">Loading…</p>{/if}
    {:else}
      {@const { board, cpu, memory, disk, lan, wifi, services } = device}
      <header class="identity">
        <div>
          <p class="model">{board.model ?? 'Unknown board'}</p>
          <p class="dim">
            {board.os ?? NA} · up {formatUptime(board.uptime_seconds) ?? NA}
          </p>
        </div>
        <div class="chips">
          <span class="chip {stats.tempLevel}">
            {cpu.temperature_c === null ? NA : `${cpu.temperature_c.toFixed(0)} °C`}
          </span>
          <span class="chip" class:off={!lan?.connected}>LAN</span>
          <span class="chip" class:off={!wifi?.connected}>Wi-Fi</span>
        </div>
      </header>

      <div class="tiles">
        <div class="tile">
          <p class="label">CPU</p>
          <p class="big">{percent(cpu.usage_percent)}</p>
          {@render bar([
            ['cantina', stats.cantinaCpu, 'Cantina'],
            ['other', stats.otherCpu ?? 0, 'Other'],
          ])}
          <p class="caption">
            <i class="dot"></i>Cantina {percent(stats.cantinaCpu)} · {cpu.cores ?? NA} cores · load
            {cpu.load?.map((l) => l.toFixed(2)).join(' ') ?? NA}
          </p>
        </div>
        <div class="tile">
          <p class="label">Memory</p>
          <p class="big">{bytes(memory.used_bytes)} <span>of {bytes(memory.total_bytes)}</span></p>
          {@render bar([
            ['cantina', share(stats.cantinaMem, memory.total_bytes), 'Cantina'],
            ['other', share(stats.otherMem ?? 0, memory.total_bytes), 'Other'],
          ])}
          <p class="caption">
            <i class="dot"></i>Cantina {bytes(stats.cantinaMem)} · swap {bytes(memory.zram_used_bytes)}
          </p>
        </div>
        <div class="tile">
          <p class="label">Storage</p>
          <p class="big">{bytes(disk?.free_bytes)} <span>free</span></p>
          {@render bar([['other', share(disk?.used_bytes ?? 0, disk?.total_bytes ?? null), 'Used']])}
          <p class="caption">{bytes(disk?.used_bytes)} used of {bytes(disk?.total_bytes)}</p>
        </div>
        <div class="tile">
          <p class="label">Temperature</p>
          <p class="big {stats.tempLevel}">
            {cpu.temperature_c === null ? NA : `${cpu.temperature_c.toFixed(1)} °C`}
          </p>
          {@render bar([[stats.tempLevel, share(cpu.temperature_c ?? 0, 85), 'Temperature']])}
          <p class="caption">{cpu.model ?? NA}</p>
        </div>
      </div>

      {#if services.length > 0}
        <h3>Cantina</h3>
        <table>
          <thead>
            <tr><th>Service</th><th>CPU</th><th>Memory</th></tr>
          </thead>
          <tbody>
            {#each services as s (s.unit)}
              <tr>
                <td>{UNIT_LABELS.get(s.unit) ?? s.unit} <span class="unit">{s.unit}</span></td>
                <td>{percent(s.cpu_percent)}</td>
                <td>{bytes(s.memory_bytes)}</td>
              </tr>
            {/each}
            <tr class="total">
              <td>Cantina total</td>
              <td>{percent(stats.cantinaCpu)}</td>
              <td>{bytes(stats.cantinaMem)}</td>
            </tr>
            <tr class="rest">
              <td>Everything else</td>
              <td>{percent(stats.otherCpu)}</td>
              <td>{bytes(stats.otherMem)}</td>
            </tr>
          </tbody>
        </table>
        <p class="caption">
          Memory splits shared libraries between the services that use them, so the rows add up.
        </p>
      {/if}

      {#if showNetworks}
        <div class="networks">
          {#each [['Ethernet', lan, false], ['Wi-Fi', wifi, true]] as const as [title, net, isWifi] (title)}
            <div class="tile">
              <p class="label">{title}</p>
              {#if net === null}
                <p class="dim">Not present</p>
              {:else}
                <p class="address" class:dim={!net.connected}>
                  {net.connected ? (net.ipv4[0] ?? 'No IPv4 address') : 'Not connected'}
                </p>
                {#if net.connected}<p class="caption">{netSummary(net, isWifi)}</p>{/if}
                <Disclosure label="Details">
                  <dl>
                    <dt>IPv4</dt><dd>{net.ipv4.join(', ') || NA}</dd>
                    <dt>IPv6</dt><dd>{net.ipv6.join(', ') || NA}</dd>
                    <dt>MAC</dt><dd>{net.mac ?? NA}</dd>
                    <dt>Link speed</dt><dd>{net.speed_mbps === null ? NA : `${String(net.speed_mbps)} Mb/s`}</dd>
                  </dl>
                </Disclosure>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    {/if}

    {#if failure}<p class="error" role="alert">{failure}</p>{/if}
  </div>
  <Row label="Cantina version">{cantina.info?.server_version ?? NA}</Row>
</Section>

<style>
  .body {
    display: flex;
    flex-direction: column;
    gap: 0.9rem;
    padding: 0.95rem 1.1rem 1.1rem;
  }

  p {
    margin: 0;
  }

  .identity {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
  }

  h3,
  .label {
    margin: 0;
    font-size: 0.72rem;
    font-weight: 600;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--fg-dim);
  }

  h3 {
    margin-top: 0.35rem;
  }

  .model {
    font-size: 1.1rem;
    font-weight: 600;
  }

  .dim,
  .caption,
  .big span,
  .unit {
    color: var(--fg-dim);
  }

  .caption {
    font-size: 0.8rem;
  }

  .chips {
    display: flex;
    gap: 0.4rem;
  }

  .chip {
    padding: 0.2rem 0.6rem;
    border-radius: var(--radius-full);
    font-size: 0.78rem;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
  }

  .chip.off {
    color: var(--fg-dim);
    text-decoration: line-through;
  }

  .tiles,
  .networks {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(170px, 1fr));
    gap: 0.75rem;
  }

  .networks {
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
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

  .big {
    font-size: 1.45rem;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  .big span {
    font-size: 0.88rem;
    font-weight: 400;
  }

  .address {
    font-family: var(--font-mono);
    font-size: 1.05rem;
  }

  .ok {
    color: var(--status-ok);
  }

  .warn {
    color: var(--status-warn);
  }

  .bad {
    color: var(--status-error);
  }

  .bar {
    display: flex;
    height: 0.5rem;
    overflow: hidden;
    border-radius: var(--radius-full);
    background: var(--bg-elevated);
  }

  .bar span {
    transition: width var(--transition-fast);
  }

  .bar .cantina,
  .dot {
    background: var(--accent);
  }

  .bar .other {
    background: var(--fg-dim);
  }

  .bar .ok {
    background: var(--status-ok);
  }

  .bar .warn {
    background: var(--status-warn);
  }

  .bar .bad {
    background: var(--status-error);
  }

  .dot {
    display: inline-block;
    width: 0.55rem;
    height: 0.55rem;
    margin-right: 0.35rem;
    border-radius: 50%;
  }

  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.9rem;
    font-variant-numeric: tabular-nums;
  }

  th {
    padding: 0.4rem;
    text-align: left;
    font-size: 0.75rem;
    font-weight: 500;
    color: var(--fg-dim);
  }

  td {
    padding: 0.5rem 0.4rem;
    border-top: 1px solid var(--border-subtle);
  }

  th:not(:first-child),
  td:not(:first-child) {
    text-align: right;
  }

  .unit {
    margin-left: 0.4rem;
    font-family: var(--font-mono);
    font-size: 0.75rem;
  }

  .total td {
    font-weight: 600;
  }

  .rest td {
    color: var(--fg-muted);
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
    color: var(--fg-muted);
    font-size: 0.9rem;
  }

  .error {
    font-size: 0.85rem;
    color: var(--status-error);
  }
</style>
