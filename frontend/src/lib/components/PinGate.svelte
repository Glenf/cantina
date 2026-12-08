<!-- PIN keypad: enters the settings PIN, or creates the first one (typed twice). -->
<script lang="ts">
  import { Lock } from '@lucide/svelte';
  import { formatDuration } from '#lib/utils/format.ts';
  import { pinKey } from '#lib/utils/pinKey.ts';

  interface Props {
    creating: boolean;
    /** Unix seconds when the wrong-PIN lock-out ends, or null. */
    lockedUntil: number | null;
    /** Server clock minus this device's clock, in ms. */
    clockOffsetMs: number;
    /** Resolves to an error message, or null when the PIN was accepted. */
    onSubmit: (pin: string) => Promise<string | null>;
  }

  let { creating, lockedUntil, clockOffsetMs, onSubmit }: Props = $props();

  let pin = $state('');
  let first = $state<string | null>(null);
  let error = $state('');
  let busy = $state(false);
  let now = $state(Date.now());

  // Seconds left, by the server's clock (device clock plus offset); the server decides when a PIN is accepted again.
  let remaining = $derived(
    lockedUntil === null ? 0 : Math.max(0, Math.ceil(lockedUntil - (now + clockOffsetMs) / 1000)),
  );
  let wait = $derived(formatDuration(remaining * 1000));

  $effect(() => {
    if (lockedUntil === null) {
      return;
    }
    now = Date.now();
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });

  let title = $derived(
    creating
      ? first === null
        ? 'Choose a settings PIN'
        : 'Repeat the PIN'
      : 'Enter the settings PIN',
  );

  async function submit(): Promise<void> {
    error = '';
    if (creating && first === null) {
      first = pin;
      pin = '';
      return;
    }
    if (creating && pin !== first) {
      error = 'PINs do not match. Start again.';
      pin = '';
      first = null;
      return;
    }
    busy = true;
    const failure = await onSubmit(pin);
    busy = false;
    pin = '';
    first = null;
    if (failure !== null) {
      error = failure;
    }
  }

  function press(digit: string): void {
    if (pin.length < 8) {
      pin += digit;
    }
  }

  function erase(): void {
    pin = pin.slice(0, -1);
  }

  // Physical keyboard: same actions as the buttons; nothing while locked (keypad hidden).
  function onkeydown(event: KeyboardEvent): void {
    const action =
      remaining > 0
        ? null
        : pinKey({
            key: event.key,
            ctrlKey: event.ctrlKey,
            metaKey: event.metaKey,
            altKey: event.altKey,
            target: document.activeElement,
          });
    if (action === null) {
      return;
    }
    event.preventDefault();
    if (action === 'delete') {
      erase();
    } else if (action === 'ok') {
      if (!event.repeat && pin.length >= 4 && !busy) {
        void submit();
      }
    } else {
      press(action.digit);
    }
  }
</script>

<svelte:window {onkeydown} />

<div class="gate">
  <div class="head">
    <Lock size={22} />
    <div>
      <p class="title">{title}</p>
      <p class="hint">
        {#if creating}
          No PIN is set yet. Use 4 to 8 digits. The PIN protects settings; playback stays open to
          everyone.
        {:else}
          Playback works without a PIN. Forgot it? On the Pi, run <code>cantina-server set-pin</code>.
        {/if}
      </p>
    </div>
  </div>

  {#if remaining > 0}
    <p class="error" role="alert">Too many wrong PINs. Try again in {wait}.</p>
  {:else}
    <form
      onsubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <output class="dots" aria-label="PIN length">{'●'.repeat(pin.length) || ' '}</output>
      <div class="keys">
        {#each ['1', '2', '3', '4', '5', '6', '7', '8', '9'] as digit (digit)}
          <button type="button" onclick={() => press(digit)}>{digit}</button>
        {/each}
        <button type="button" onclick={erase} aria-label="Delete">⌫</button>
        <button type="button" onclick={() => press('0')}>0</button>
        <button type="submit" class="go" disabled={pin.length < 4 || busy}>OK</button>
      </div>
    </form>
  {/if}

  {#if error && remaining === 0}
    <p class="error" role="alert">{error}</p>
  {/if}
</div>

<style>
  .gate {
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }

  .head {
    display: flex;
    gap: 0.75rem;
    align-items: flex-start;
    color: var(--fg-muted);
  }

  .title {
    margin: 0;
    color: var(--fg);
    font-weight: 600;
  }

  .hint {
    margin: 0.2rem 0 0;
    font-size: 0.82rem;
  }

  code {
    font-family: var(--font-mono);
    font-size: 0.78rem;
  }

  .dots {
    display: block;
    text-align: center;
    letter-spacing: 0.5em;
    font-size: 1.3rem;
    min-height: 1.8rem;
  }

  .keys {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 0.6rem;
    max-width: 18rem;
    margin: 0 auto;
  }

  .keys button {
    height: 3.4rem;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    font-size: 1.2rem;
    cursor: pointer;
  }

  .keys button:hover {
    background: var(--bg-surface-hover);
  }

  .keys .go {
    border: 0;
    background: var(--accent);
    color: var(--accent-fg);
    font-weight: 600;
  }

  .go:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .error {
    margin: 0;
    font-size: 0.82rem;
    color: var(--status-offline);
  }
</style>
