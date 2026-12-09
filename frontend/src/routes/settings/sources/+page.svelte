<script lang="ts">
  import { untrack } from 'svelte';
  import { cantina } from '#lib/state/cantina.svelte.ts';
  import type { PairedDevicesView } from '#lib/types/cantina.ts';
  import { settingsStore } from '#lib/state/settings.svelte.ts';
  import { CantinaRequestError, errorMessage, HttpWsTransport } from '#lib/state/transport.ts';
  import Button from '#lib/ui/Button.svelte';
  import Confirm from '#lib/ui/Confirm.svelte';
  import Row from '#lib/ui/Row.svelte';
  import Section from '#lib/ui/Section.svelte';
  import Switch from '#lib/ui/Switch.svelte';
  import { formatDuration } from '#lib/utils/format.ts';

  const api = new HttpWsTransport();

  const announcedName = $derived(settingsStore.view?.device_name || 'Cantina');
  const airplayAvailable = $derived(cantina.state?.sources.airplay.available ?? null);
  const bluetooth = $derived(cantina.state?.sources.bluetooth ?? null);

  let switching = $state(false);
  let failure = $state('');
  let now = $state(Date.now());
  const pairingUntil = $derived(bluetooth?.enabled ? (bluetooth.pairing_until ?? null) : null);

  // Seconds left by the server's clock (device clock plus offset), as the PIN lock-out counts.
  const pairingLeft = $derived(
    pairingUntil === null
      ? 0
      : Math.max(0, Math.ceil(pairingUntil - (now + settingsStore.clockOffsetMs) / 1000)),
  );
  const pairingCountdown = $derived(formatDuration(pairingLeft * 1000));

  $effect(() => {
    if (pairingUntil === null) {
      return;
    }
    now = Date.now();
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });

  type PairedDevice = PairedDevicesView['devices'][number];
  /** `null` until the first list arrives. */
  let devices = $state<ReadonlyArray<PairedDevice> | null>(null);
  /** The phone waiting for the person to confirm forgetting it. */
  let confirming = $state<PairedDevice | null>(null);
  const pairingOpen = $derived(pairingLeft > 0);

  // Loads the list on arrival, when a pairing window closes, and when the Bluetooth state changes:
  // a newly paired phone connecting shows up without waiting for the window to end.
  const bluetoothState = $derived(bluetooth?.state);
  $effect(() => {
    if (!pairingOpen || bluetoothState !== 'stopped') {
      untrack(() => void loadDevices());
    }
  });

  function loadDevices(): Promise<void> {
    return run(async () => (devices = (await api.getPairedDevices()).devices));
  }

  function forget(device: PairedDevice): Promise<void> {
    confirming = null;
    return run(async () => (devices = (await api.forgetPairedDevice(device.id)).devices));
  }

  /** Runs a Settings request; a lost session sends the user back to the PIN. */
  async function run<T>(request: () => Promise<T>): Promise<void> {
    switching = true;
    failure = '';
    try {
      await request();
    } catch (error) {
      if (error instanceof CantinaRequestError && error.status === 401) {
        void settingsStore.refresh();
      } else {
        failure = errorMessage(error);
      }
    } finally {
      switching = false;
    }
  }

  /** The switch shows the server's state: it moves when the player state says it changed. */
  function setBluetooth(enabled: boolean): Promise<void> {
    return run(() => api.setSourceEnabled('bluetooth', enabled));
  }
</script>

<Section
  title="Receivers"
  caption="AirPlay announces your Cantina name on the network. Bluetooth stays off until you switch it on."
>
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
  <Row label="Bluetooth">
    <span class="status">
      <span
        class="dot"
        class:ready={bluetooth?.enabled === true && bluetooth.available}
        class:off={bluetooth?.enabled === true && !bluetooth.available}
        aria-hidden="true"
      ></span>
      <span>
        {#if bluetooth === null}
          …
        {:else if !bluetooth.enabled}
          Off
        {:else}
          {bluetooth.available ? 'Ready' : 'Unavailable'}
        {/if}
      </span>
    </span>
    <Switch
      label="Enabled"
      bind:checked={() => bluetooth?.enabled ?? false, (on) => void setBluetooth(on)}
      disabled={switching || bluetooth?.can_disable !== true}
    />
  </Row>
  <Row
    label="Pairing"
    description={pairingLeft > 0
      ? `Phones can find “${announcedName}” and pair without a code.`
      : 'Lets a new phone find Cantina for three minutes.'}
  >
    {#if pairingLeft > 0}
      <span class="status" role="status">
        <span class="dot ready" aria-hidden="true"></span>
        <span>Open, {pairingCountdown} left</span>
      </span>
    {:else}
      <Button
        size="sm"
        disabled={switching || bluetooth?.enabled !== true || !bluetooth.available}
        onclick={() => run(() => api.openBluetoothPairing())}
      >
        Pair a phone
      </Button>
    {/if}
  </Row>
  {#each devices ?? [] as device (device.id)}
    <Row label={device.name} description="Paired phone">
      <Button
        variant="link"
        size="sm"
        disabled={switching}
        ariaLabel="Forget {device.name}"
        onclick={() => {
          confirming = device;
        }}
      >
        Forget
      </Button>
    </Row>
  {:else}
    <Row
      label="Paired phones"
      description={devices === null ? 'Loading…' : 'No phone has paired with Cantina.'}
    >
      <span></span>
    </Row>
  {/each}
  {#if failure}
    <p class="error" role="alert">{failure}</p>
  {/if}
</Section>

<Confirm
  open={confirming !== null}
  title="Forget this phone?"
  description={`“${confirming?.name ?? ''}” disconnects and must pair again to play through Cantina.`}
  confirmLabel="Forget"
  danger
  onConfirm={() => confirming && void forget(confirming)}
  onCancel={() => (confirming = null)}
/>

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

  .error {
    margin: 0;
    padding: 0.7rem 1.1rem;
    font-size: 0.85rem;
    color: var(--status-error);
  }
</style>
