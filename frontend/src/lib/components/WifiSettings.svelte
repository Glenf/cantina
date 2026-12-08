<!-- Wi-Fi group: the network the Pi is on, the networks nearby (choose one to join it) and the saved ones. -->
<script lang="ts">
  import { Lock } from '@lucide/svelte';
  import { toast } from '@ui-sdk/svelte/toast';
  import { onMount } from 'svelte';
  import { CantinaRequestError, errorMessage, HttpWsTransport } from '#lib/state/transport.ts';
  import {
    CONNECT_LIMIT_MS,
    confirmText,
    isNetworkFailure,
    needsConfirm,
    switchingText,
    waitForCantina,
  } from '#lib/state/wifiSwitch.ts';
  import type { WifiNetworkView, WifiView } from '#lib/types/cantina.ts';
  import Button from '#lib/ui/Button.svelte';
  import Confirm from '#lib/ui/Confirm.svelte';
  import PasswordField from '#lib/ui/PasswordField.svelte';
  import Row from '#lib/ui/Row.svelte';
  import Section from '#lib/ui/Section.svelte';

  interface Props {
    /** Called when the server says the session has ended (401). */
    onExpired: () => void;
  }

  let { onExpired }: Props = $props();

  const api = new HttpWsTransport();

  let wifi = $state<WifiView | null>(null);
  let failure = $state('');
  let joinError = $state('');
  let scanning = $state(false);
  /** The network being joined; every other Wi-Fi action waits for it. */
  let joining = $state<string | null>(null);
  /** The secured, unsaved network whose password is being asked for. */
  let asking = $state<string | null>(null);
  let password = $state('');
  /** Why the password prompt is open again, shown next to it. */
  let askError = $state('');
  /** The saved network being forgotten; blocks the other Wi-Fi actions too. */
  let forgetting = $state<string | null>(null);
  /** A connect or Forget waiting for the person to confirm losing the current network. */
  let confirming = $state<
    { action: 'connect'; ssid: string; secret?: string | undefined } | { action: 'forget'; ssid: string; id: string } | null
  >(null);
  /** The network Cantina is switching to after the connect request got no answer. */
  let switching = $state<string | null>(null);
  /** Result of a switch, shown once Cantina answers again. */
  let notice = $state('');
  /** Ends the retry loop when the component is destroyed. */
  const destroyed = new AbortController();
  let busy = $derived(
    scanning || joining !== null || forgetting !== null || switching !== null || confirming !== null,
  );

  async function load(): Promise<void> {
    if (busy) {
      return;
    }
    scanning = true;
    try {
      wifi = await api.getWifi();
      failure = '';
    } catch (error) {
      if (error instanceof CantinaRequestError && error.status === 401) {
        onExpired();
      } else {
        // Never show an old list next to the error.
        wifi = null;
        failure = errorMessage(error);
      }
    } finally {
      scanning = false;
    }
  }

  /** Asks first when the connect may cut off this browser, otherwise joins. */
  function requestJoin(ssid: string, secret?: string): void {
    if (busy) {
      return;
    }
    if (wifi !== null && needsConfirm(wifi, 'connect', ssid)) {
      confirming = { action: 'connect', ssid, secret };
    } else {
      void join(ssid, secret);
    }
  }

  function requestForget(id: string, ssid: string): void {
    if (busy) {
      return;
    }
    if (wifi !== null && needsConfirm(wifi, 'forget', ssid)) {
      confirming = { action: 'forget', ssid, id };
    } else {
      void forget(id, ssid);
    }
  }

  function proceed(): void {
    const pending = confirming;
    confirming = null;
    if (pending?.action === 'connect') {
      void join(pending.ssid, pending.secret);
    } else if (pending) {
      void forget(pending.id, pending.ssid);
    }
  }

  /** The browser lost the server: keep asking until it answers, then show where Cantina ended up. */
  async function follow(ssid: string): Promise<void> {
    const outcome = await waitForCantina(
      ssid,
      {
        getWifi: (signal) => api.getWifi(signal),
        sleep: (ms) =>
          new Promise((resolve) => {
            setTimeout(resolve, ms);
          }),
      },
      destroyed.signal,
    );
    switching = null;
    if (outcome.kind === 'expired') {
      onExpired();
    } else if (outcome.kind === 'connected' || outcome.kind === 'not_joined') {
      wifi = outcome.wifi;
      asking = null;
      password = '';
      askError = '';
      if (outcome.kind === 'connected') {
        notice = `Connected to ${ssid}`;
        toast(`Connected to ${ssid}`);
      } else {
        joinError = `Could not join ${ssid}`;
      }
    }
  }

  async function join(ssid: string, secret?: string): Promise<void> {
    if (busy) {
      return;
    }
    joining = ssid;
    notice = '';
    let failed = false;
    let lost = false;
    try {
      wifi = await api.connectWifi(ssid, secret, AbortSignal.timeout(CONNECT_LIMIT_MS));
      failure = '';
      joinError = '';
      asking = null;
      password = '';
      askError = '';
    } catch (error) {
      const problem = error instanceof CantinaRequestError ? error.problem : null;
      if (error instanceof CantinaRequestError && error.status === 401) {
        onExpired();
        return;
      }
      if (isNetworkFailure(error)) {
        lost = true;
        switching = ssid;
        return;
      }
      failed = true;
      if (problem?.code === 'wifi_wrong_password') {
        asking = ssid;
        password = '';
        askError = `Wrong password for ${ssid}`;
      } else if (problem?.code === 'wifi_connect_failed') {
        joinError = `Could not join ${ssid}: ${problem.detail}`;
      } else {
        joinError = errorMessage(error);
      }
    } finally {
      joining = null;
      if (lost) {
        void follow(ssid);
      }
    }
    if (failed) {
      // The Pi may be back on its previous network, or on none: show what it is on now.
      await load();
    }
  }

  async function forget(id: string, ssid: string): Promise<void> {
    if (busy) {
      return;
    }
    forgetting = id;
    notice = '';
    try {
      wifi = await api.forgetWifi(id);
      failure = '';
      joinError = '';
    } catch (error) {
      if (error instanceof CantinaRequestError && error.status === 401) {
        onExpired();
        return;
      }
      joinError = `Could not forget ${ssid}: ${errorMessage(error)}`;
    } finally {
      forgetting = null;
    }
  }

  function choose(net: WifiNetworkView): void {
    joinError = '';
    askError = '';
    notice = '';
    if (net.secured && !net.saved) {
      asking = net.ssid;
      password = '';
    } else {
      asking = null;
      requestJoin(net.ssid);
    }
  }

  function cancel(): void {
    asking = null;
    password = '';
    askError = '';
  }

  onMount(() => {
    void load();
    return () => destroyed.abort();
  });
</script>

<Section title="Wi-Fi" caption="Joining or forgetting a network takes effect immediately.">
  {#snippet actions()}
    {#if wifi?.present !== false}
      <Button variant="ghost" size="sm" disabled={busy} onclick={load}>
        {scanning ? 'Scanning…' : 'Scan'}
      </Button>
    {/if}
  {/snippet}

  {#if failure}
    <p class="pad error" role="alert">{failure}</p>
  {:else if wifi === null}
    <p class="pad help">Loading…</p>
  {:else if !wifi.present}
    <p class="pad">This Cantina has no Wi-Fi</p>
  {:else}
    <Row label="Connected to">
      <span class="value">{wifi.current ?? 'Not connected'}</span>
    </Row>

    {#if switching !== null}
      <p class="pad help" role="status">{switchingText(wifi, switching)}</p>
    {/if}
    {#if notice}
      <p class="pad ok" role="status">{notice}</p>
    {/if}
    {#if joining !== null}
      <p class="pad help" role="status">Joining {joining}…</p>
    {/if}
    {#if forgetting !== null}
      <p class="pad help" role="status">Forgetting…</p>
    {/if}
    {#if joinError}
      <p class="pad error" role="alert">{joinError}</p>
    {/if}

    <div class="sub">
      <h3>Nearby networks</h3>
      {#if wifi.networks.length === 0}
        <p class="help">No networks found.</p>
      {:else}
        <ul>
          {#each wifi.networks as net (net.ssid)}
            <li class="net">
              <button type="button" class="choice" disabled={busy} onclick={() => choose(net)}>
                <span class="name">{net.ssid}</span>
                {#if net.secured}<Lock size={14} aria-label="Secured" />{/if}
                {#if net.in_use}<span class="tag current">Current</span>{/if}
                {#if net.saved}<span class="tag">Saved</span>{/if}
                <span class="signal">{net.signal_percent} %</span>
              </button>
            </li>
            {#if asking === net.ssid}
              <li>
                <form
                  onsubmit={(event) => {
                    event.preventDefault();
                    requestJoin(net.ssid, password);
                  }}
                >
                  <PasswordField
                    bind:value={password}
                    placeholder="Password for {net.ssid}"
                    ariaLabel="Password for {net.ssid}"
                    disabled={busy}
                    error={askError}
                  />
                  <Button type="submit" variant="primary" size="sm" disabled={busy || password === ''}>
                    Connect
                  </Button>
                  <Button variant="ghost" size="sm" disabled={busy} onclick={cancel}>Cancel</Button>
                </form>
              </li>
            {/if}
          {/each}
        </ul>
      {/if}
    </div>

    <div class="sub">
      <h3>Saved networks</h3>
      {#if wifi.saved.length === 0}
        <p class="help">No saved networks.</p>
      {:else}
        <ul>
          {#each wifi.saved as net (net.id)}
            <li>
              <span class="name">{net.ssid}</span>
              <span class="forget">
                <Button
                  variant="link"
                  size="sm"
                  disabled={busy}
                  ariaLabel="Forget {net.ssid}"
                  onclick={() => requestForget(net.id, net.ssid)}
                >
                  Forget
                </Button>
              </span>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {/if}
</Section>

<Confirm
  open={confirming !== null && wifi !== null}
  title={confirming?.action === 'forget' ? 'Forget current network?' : 'Switch Wi-Fi network?'}
  description={confirming !== null && wifi !== null
    ? confirmText(wifi, confirming.action, confirming.ssid)
    : ''}
  confirmLabel={confirming?.action === 'forget' ? 'Forget' : 'Switch'}
  danger={confirming?.action === 'forget'}
  onConfirm={proceed}
  onCancel={() => (confirming = null)}
/>

<style>
  p {
    margin: 0;
  }

  .pad {
    padding: 0.7rem 1.1rem;
    border-top: 1px solid var(--border-subtle);
  }

  .pad:first-child {
    border-top: 0;
  }

  .sub {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
    padding: 0.8rem 1.1rem;
    border-top: 1px solid var(--border-subtle);
  }

  h3 {
    margin: 0;
    font-size: 0.72rem;
    font-weight: 600;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--fg-dim);
  }

  .value {
    flex: 1;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
  }

  li {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    min-height: var(--control-h);
    border-bottom: 1px solid var(--border-subtle);
  }

  li:last-child {
    border-bottom: 0;
  }

  .net {
    padding: 0;
  }

  .choice {
    display: flex;
    flex: 1;
    align-items: center;
    gap: 0.5rem;
    min-height: var(--control-h);
    padding: 0 0.25rem;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
    transition: background var(--transition-fast);
  }

  .choice:hover:not(:disabled) {
    background: var(--bg-surface-hover);
  }

  .choice:disabled {
    opacity: 0.4;
    cursor: default;
  }

  form {
    display: flex;
    flex: 1;
    flex-wrap: wrap;
    align-items: flex-start;
    gap: 0.5rem;
    padding: 0.5rem 0;
  }

  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .signal {
    margin-left: auto;
    color: var(--fg-dim);
    font-family: var(--font-mono);
    font-size: 0.8rem;
  }

  .tag {
    padding: 0.12rem 0.5rem;
    border-radius: var(--radius-full);
    font-size: 0.72rem;
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
    color: var(--fg-muted);
  }

  .tag.current {
    border-color: color-mix(in oklch, var(--status-ok) 45%, transparent);
    color: var(--status-ok);
  }

  .help {
    font-size: 0.8rem;
    color: var(--fg-dim);
  }

  .ok {
    font-size: 0.85rem;
    color: var(--status-ok);
  }

  .forget {
    margin-left: auto;
  }

  .error {
    font-size: 0.85rem;
    color: var(--status-error);
  }
</style>
