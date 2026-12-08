<!-- Audio output group: where the sound leaves the Pi. Picking an Output switches at once. -->
<script lang="ts">
  import { CircleHelp, Headphones, Monitor, Speaker, Usb, Volume2 } from '@lucide/svelte';
  import { onMount } from 'svelte';
  import { CantinaRequestError, errorMessage, HttpWsTransport } from '#lib/state/transport.ts';
  import type { AudioView, OutputKind } from '#lib/types/cantina.ts';
  import Section from '#lib/ui/Section.svelte';

  interface Props {
    /** Called when the server says the session has ended (401). */
    onExpired: () => void;
  }

  let { onExpired }: Props = $props();

  const api = new HttpWsTransport();
  const ICONS: Readonly<Record<OutputKind, typeof Speaker>> = {
    jack: Headphones,
    hdmi: Monitor,
    usb: Usb,
    dac: Volume2,
    other: Speaker,
  };

  let audio = $state<AudioView | null>(null);
  let failure = $state('');
  /** `failure` came from a switch; a later quiet re-read must not hide it. */
  let switchFailed = false;
  let pending = $state(false);
  /** The radio that is checked; moves before the request and goes back if it fails. */
  let picked = $state('');

  /** Shows a list read from the server; a stale read error goes away with it. */
  function show(view: AudioView): void {
    if (!switchFailed) {
      failure = '';
    }
    audio = view;
    picked = view.outputs.find((o) => o.active)?.id ?? '';
  }

  function fail(error: unknown): void {
    if (error instanceof CantinaRequestError && error.status === 401) {
      onExpired();
    } else {
      failure = errorMessage(error);
    }
  }

  async function load(): Promise<void> {
    try {
      show(await api.getAudio());
    } catch (error) {
      fail(error);
    }
  }

  /** Bumped when a switch starts; a re-read that began earlier is stale. */
  let switches = 0;

  /** Quiet re-read: keeps the list on failure; only a 401 is surfaced. */
  async function refresh(): Promise<void> {
    if (pending) {
      return;
    }
    const started = switches;
    try {
      const view = await api.getAudio();
      if (!pending && switches === started) {
        show(view);
      }
    } catch (error) {
      if (error instanceof CantinaRequestError && error.status === 401) {
        onExpired();
      }
    }
  }

  async function choose(id: string): Promise<void> {
    if (pending || id === picked) {
      return;
    }
    const before = picked;
    picked = id;
    switches += 1;
    pending = true;
    failure = '';
    switchFailed = false;
    try {
      show(await api.putAudio(id));
    } catch (error) {
      picked = before;
      fail(error);
      switchFailed = failure !== '';
    } finally {
      pending = false;
    }
  }

  function onVisible(): void {
    if (document.visibilityState === 'visible') {
      void refresh();
    }
  }

  onMount(() => {
    void load();
    const timer = setInterval(onVisible, 5000);
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
  });
</script>

<Section title="Audio output" caption="Where the sound plays. Each Output keeps its own volume.">
  <div class="body">
    {#if audio === null}
      {#if failure}
        <p class="error" role="alert">{failure}</p>
      {:else}
        <p class="help">Loading…</p>
      {/if}
    {:else}
      <fieldset disabled={pending}>
        <legend>Output</legend>
        {#each audio.outputs as output (output.id)}
          {@const Icon = ICONS[output.kind]}
          <label class="option" class:off={!output.connected}>
            <input
              type="radio"
              name="audio-output"
              value={output.id}
              checked={picked === output.id}
              disabled={!output.connected}
              onchange={() => void choose(output.id)}
            />
            <Icon size={18} aria-hidden="true" />
            <span class="name">{output.label}</span>
            {#if !output.connected}
              <span class="note">Not connected</span>
            {/if}
          </label>
        {/each}
      </fieldset>
      {#if failure}
        <p class="error" role="alert">{failure}</p>
      {/if}
      <p class="help">
        <CircleHelp size={14} aria-hidden="true" /> HDMI not listed? Restart the Pi with HDMI connected.
      </p>
      <p class="note">The list updates every few seconds.</p>
    {/if}
  </div>
</Section>

<style>
  .body {
    display: flex;
    flex-direction: column;
    gap: 0.7rem;
    padding: 0.95rem 1.1rem 1.1rem;
  }

  p {
    margin: 0;
  }

  fieldset {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
    margin: 0;
    padding: 0;
    border: 0;
    min-width: 0;
  }

  legend {
    padding: 0;
    margin-bottom: 0.4rem;
    font-size: 0.72rem;
    font-weight: 600;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--fg-dim);
  }

  .option {
    display: flex;
    align-items: center;
    gap: 0.65rem;
    padding: 0.65rem 0.8rem;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    cursor: pointer;
  }

  .option:has(input:checked) {
    border-color: var(--accent);
  }

  .option:has(input:focus-visible) {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .option.off {
    opacity: 0.55;
    cursor: not-allowed;
  }

  input {
    accent-color: var(--accent);
    margin: 0;
  }

  .name {
    flex: 1;
  }

  .note,
  .help {
    font-size: 0.8rem;
    color: var(--fg-dim);
  }

  .help {
    display: flex;
    align-items: center;
    gap: 0.35rem;
  }

  .error {
    font-size: 0.85rem;
    color: var(--status-error);
  }
</style>
