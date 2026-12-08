<script lang="ts">
  import { Button } from '@ui-sdk/svelte/button';
  import { Pause, Play, SkipBack, SkipForward } from '@lucide/svelte';
  import type { PlaybackState, SourceCapabilities } from '#lib/types/cantina.ts';

  interface Props {
    playback: PlaybackState;
    capabilities: SourceCapabilities | null;
    theme: string;
    onPlayPause: () => Promise<void>;
    onPrevious: () => Promise<void>;
    onNext: () => Promise<void>;
  }

  let { playback, capabilities, theme, onPlayPause, onPrevious, onNext }: Props = $props();

  let canPlayPause = $derived(capabilities?.can_play_pause ?? false);
  let canPrevious = $derived(capabilities?.can_previous ?? false);
  let canNext = $derived(capabilities?.can_next ?? false);
  let isPlaying = $derived(playback === 'playing');
</script>

<div class="transport" data-theme={theme} role="group" aria-label="Playback controls">
  <Button
    class="transport-btn"
    aria-label="Previous track"
    disabled={!canPrevious}
    onclick={() => onPrevious()}
  >
    <span class="btn-face">
      <span class="key-lamp" aria-hidden="true"></span>
      <SkipBack size={theme === 'lounge' ? 20 : 18} />
    </span>
  </Button>

  <Button
    class="transport-btn primary"
    data-playing={isPlaying ? 'true' : 'false'}
    aria-label={isPlaying ? 'Pause' : 'Play'}
    disabled={!canPlayPause}
    onclick={() => onPlayPause()}
  >
    <span class="btn-face">
      <span class="key-lamp" aria-hidden="true"></span>
      {#if isPlaying}
        <Pause size={theme === 'lounge' ? 24 : 21} />
      {:else}
        <Play size={theme === 'lounge' ? 24 : 21} />
      {/if}
    </span>
  </Button>

  <Button
    class="transport-btn"
    aria-label="Next track"
    disabled={!canNext}
    onclick={() => onNext()}
  >
    <span class="btn-face">
      <span class="key-lamp" aria-hidden="true"></span>
      <SkipForward size={theme === 'lounge' ? 20 : 18} />
    </span>
  </Button>
</div>

<style>
  .transport {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 1.15rem;
  }

  .transport[data-theme='imperial'],
  .transport[data-theme='hifi'] {
    gap: 0.75rem;
  }

  .key-lamp {
    display: none;
  }

  /* Default: Cantina Lounge (circular floating pills) */
  .transport :global(.transport-btn) {
    width: 2.85rem;
    height: 2.85rem;
    min-width: 0;
    padding: 0;
    border-radius: var(--radius-full);
    border: 1px solid var(--border-subtle);
    background: color-mix(in oklch, var(--fg) 4%, transparent);
    color: var(--fg);
    display: inline-grid;
    place-items: center;
    cursor: pointer;
    transition:
      background var(--transition-fast),
      border-color var(--transition-fast),
      transform var(--transition-fast);
  }

  .btn-face {
    width: 100%;
    height: 100%;
    display: inline-grid;
    place-items: center;
  }

  .transport :global(.transport-btn.primary) {
    width: 3.6rem;
    height: 3.6rem;
    border-color: transparent;
    background: var(--accent);
    color: var(--accent-fg);
    box-shadow: 0 10px 30px -10px var(--accent-glow);
  }

  .transport :global(.transport-btn:hover:not(:disabled)) {
    background: var(--bg-surface-hover);
    border-color: var(--accent);
  }

  .transport :global(.transport-btn.primary:hover:not(:disabled)) {
    background: var(--accent-hover);
  }

  .transport :global(.transport-btn:active:not(:disabled)) {
    transform: scale(0.96);
  }

  .transport :global(.transport-btn:disabled) {
    background: transparent;
    border-color: var(--border-subtle);
    color: color-mix(in oklch, var(--fg) 24%, transparent);
    box-shadow: none;
    cursor: not-allowed;
  }

  /* Hi-Fi: tactile anodized keycaps */
  .transport[data-theme='hifi'] :global(.transport-btn) {
    width: 3.3rem;
    height: 2.85rem;
    border-radius: var(--radius-md);
    border-color: var(--border-subtle);
    background: linear-gradient(180deg, var(--bg-surface-hover) 0%, var(--bg-surface) 100%);
    box-shadow: 0 2px 6px oklch(from var(--shadow-ink) l c h / 0.16);
  }

  .transport[data-theme='hifi'] :global(.transport-btn.primary) {
    width: 4.9rem;
    height: 3.2rem;
    background: var(--accent);
    color: var(--accent-fg);
    border-color: color-mix(in oklch, var(--accent) 55%, transparent);
    box-shadow: 0 6px 20px -6px var(--accent-glow);
  }

  .transport[data-theme='hifi'] :global(.transport-btn:disabled) {
    background: var(--bg-elevated);
    color: color-mix(in oklch, var(--fg) 26%, transparent);
    box-shadow: inset 0 1px 3px oklch(from var(--shadow-ink) l c h / 0.16);
  }

  /* Imperial: chamfered backlit switch bank with 1px outer chamfered frame */
  .transport[data-theme='imperial'] :global(.transport-btn) {
    width: 3.45rem;
    height: 2.9rem;
    padding: 1px;
    border: 0;
    border-radius: 0;
    background: var(--border-strong);
    box-shadow: none;
    clip-path: polygon(
      8px 0,
      100% 0,
      100% calc(100% - 8px),
      calc(100% - 8px) 100%,
      0 100%,
      0 8px
    );
  }

  .transport[data-theme='imperial'] .btn-face {
    position: relative;
    background: linear-gradient(180deg, var(--bg-surface-hover) 0%, var(--bg-surface) 100%);
    clip-path: polygon(
      7px 0,
      100% 0,
      100% calc(100% - 7px),
      calc(100% - 7px) 100%,
      0 100%,
      0 7px
    );
  }

  .transport[data-theme='imperial'] :global(.transport-btn.primary) {
    width: 5.25rem;
    height: 3.25rem;
    background: var(--border-strong);
    color: var(--fg);
  }

  .transport[data-theme='imperial'] .key-lamp {
    display: block;
    position: absolute;
    top: 0;
    left: 22%;
    right: 22%;
    height: 2px;
    background: var(--source-airplay);
  }

  .transport[data-theme='imperial'] :global(.transport-btn.primary .key-lamp) {
    background: var(--accent);
  }

  .transport[data-theme='imperial'] :global(.transport-btn.primary[data-playing='true']) {
    background: color-mix(in oklch, var(--accent) 75%, transparent);
    color: var(--accent);
  }

  .transport[data-theme='imperial'] :global(.transport-btn.primary[data-playing='true'] .btn-face) {
    background: color-mix(in oklch, var(--accent) 14%, var(--bg-elevated));
  }

  .transport[data-theme='imperial'] :global(.transport-btn:hover:not(:disabled)) {
    background: var(--accent);
  }

  .transport[data-theme='imperial'] :global(.transport-btn:disabled) {
    background: var(--border-subtle);
    color: color-mix(in oklch, var(--fg) 26%, transparent);
  }

  .transport[data-theme='imperial'] :global(.transport-btn:disabled .btn-face) {
    background: var(--bg-elevated);
  }

  .transport[data-theme='imperial'] :global(.transport-btn:disabled .key-lamp) {
    background: var(--border-subtle);
  }
</style>
