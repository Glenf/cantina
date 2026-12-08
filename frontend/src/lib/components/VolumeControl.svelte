<script lang="ts">
  import {
    Slider,
    SliderControl,
    SliderIndicator,
    SliderThumb,
    SliderTrack,
  } from '@ui-sdk/svelte/slider';
  import { Toggle } from '@ui-sdk/svelte/toggle';
  import { Volume2, VolumeX } from '@lucide/svelte';
  import type { VolumeState } from '#lib/types/cantina.ts';

  interface Props {
    volume: VolumeState;
    theme: string;
    onSetVolume: (level: number) => Promise<void>;
    onSetMute: (muted: boolean) => Promise<void>;
  }

  let { volume, theme, onSetVolume, onSetMute }: Props = $props();

  const SCALE_TICKS = [0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100];
  const LED_SEGMENTS = Array.from({ length: 20 }, (_, i) => (i + 1) * 5);

  let draggingValue = $state<number | null>(null);
  let displayedLevel = $derived(draggingValue ?? volume.level);
  let effectiveLevel = $derived(volume.muted ? 0 : displayedLevel);

  function extractScalar(value: number | Array<number>): number {
    if (Array.isArray(value)) {
      return value[0] ?? 0;
    }
    return value;
  }

  function handleValueChange(value: number | Array<number>): void {
    draggingValue = Math.round(extractScalar(value));
  }

  function handleValueCommit(value: number | Array<number>): void {
    const target = Math.round(extractScalar(value));
    draggingValue = null;
    void onSetVolume(target);
  }

  function handleMuteChange(pressed: boolean): void {
    void onSetMute(pressed);
  }

  function segmentZone(threshold: number): 'amber' | 'hot' | 'peak' {
    if (threshold >= 90) {
      return 'peak';
    }
    if (threshold >= 75) {
      return 'hot';
    }
    return 'amber';
  }
</script>

<div class="volume-row" data-theme={theme} data-muted={volume.muted ? 'true' : 'false'}>
  <Toggle
    class="mute-btn"
    aria-label={volume.muted ? 'Unmute audio' : 'Mute audio'}
    pressed={volume.muted}
    onPressedChange={handleMuteChange}
  >
    <span class="mute-face">
      {#if volume.muted || displayedLevel === 0}
        <VolumeX size={theme === 'imperial' ? 16 : 18} />
      {:else}
        <Volume2 size={theme === 'imperial' ? 16 : 18} />
      {/if}
    </span>
  </Toggle>

  {#if theme === 'imperial'}
    <div class="led-frame">
      <div class="led-rail" role="group" aria-label="Master volume">
        {#each LED_SEGMENTS as threshold (threshold)}
          {@const lit = effectiveLevel >= threshold - 2}
          <button
            type="button"
            class="led-seg"
            data-lit={lit ? 'true' : 'false'}
            data-zone={segmentZone(threshold)}
            aria-label="Set volume to {threshold} percent"
            onclick={() => void onSetVolume(threshold)}
          ></button>
        {/each}
      </div>
    </div>
  {:else}
    <div class="slider-column">
      <div class="slider-wrap">
        <Slider
          min={0}
          max={100}
          step={1}
          value={displayedLevel}
          onValueChange={handleValueChange}
          onValueCommit={handleValueCommit}
        >
          <SliderControl class="vol-control">
            <SliderTrack class="vol-track">
              <SliderIndicator class="vol-indicator" />
              <SliderThumb class="vol-thumb" aria-label="Master volume" />
            </SliderTrack>
          </SliderControl>
        </Slider>
      </div>
      {#if theme === 'hifi'}
        <div class="tick-row" aria-hidden="true">
          {#each SCALE_TICKS as tick (tick)}
            <span class="tick" data-major={tick % 50 === 0 ? 'true' : 'false'}></span>
          {/each}
        </div>
      {/if}
    </div>
  {/if}
</div>

<style>
  .volume-row {
    width: 100%;
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    gap: 0.85rem;
    padding-right: 0.35rem;
  }

  .volume-row[data-theme='imperial'] {
    padding-right: 0;
  }

  /* Default: Cantina Lounge mute ghost button */
  .volume-row :global(.mute-btn) {
    padding: 0;
    border: 0;
    border-radius: var(--radius-full);
    background: transparent;
    color: var(--fg-muted);
    cursor: pointer;
    transition:
      background var(--transition-fast),
      color var(--transition-fast);
  }

  .mute-face {
    width: 2.25rem;
    height: 2.25rem;
    display: inline-grid;
    place-items: center;
  }

  .volume-row :global(.mute-btn:hover) {
    background: var(--bg-surface-hover);
    color: var(--fg);
  }

  .volume-row :global(.mute-btn[data-pressed]) {
    color: var(--status-offline);
  }

  /* Hi-Fi mute keycap */
  .volume-row[data-theme='hifi'] :global(.mute-btn) {
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: linear-gradient(180deg, var(--bg-surface-hover) 0%, var(--bg-surface) 100%);
  }

  .volume-row[data-theme='hifi'] :global(.mute-btn[data-pressed]) {
    border-color: color-mix(in oklch, var(--status-offline) 45%, transparent);
    background: color-mix(in oklch, var(--status-offline) 12%, var(--bg-elevated));
  }

  /* Imperial chamfered mute key */
  .volume-row[data-theme='imperial'] :global(.mute-btn) {
    padding: 1px;
    border-radius: 0;
    background: var(--border-strong);
    clip-path: polygon(
      6px 0,
      100% 0,
      100% calc(100% - 6px),
      calc(100% - 6px) 100%,
      0 100%,
      0 6px
    );
  }

  .volume-row[data-theme='imperial'] .mute-face {
    width: 2.2rem;
    height: 2.05rem;
    background: var(--bg-elevated);
    clip-path: polygon(
      5px 0,
      100% 0,
      100% calc(100% - 5px),
      calc(100% - 5px) 100%,
      0 100%,
      0 5px
    );
  }

  .volume-row[data-theme='imperial'] :global(.mute-btn:hover) {
    background: var(--accent);
    color: var(--fg);
  }

  .volume-row[data-theme='imperial'] :global(.mute-btn[data-pressed]) {
    background: color-mix(in oklch, var(--status-offline) 65%, transparent);
    color: var(--status-offline);
  }

  .volume-row[data-theme='imperial'] :global(.mute-btn[data-pressed] .mute-face) {
    background: color-mix(in oklch, var(--status-offline) 14%, var(--bg-elevated));
  }

  /* Slider column (Lounge & Hi-Fi) */
  .slider-column {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    min-width: 0;
  }

  .slider-wrap {
    min-width: 0;
  }

  .slider-wrap :global(.vol-control) {
    display: flex;
    align-items: center;
    height: 2.1rem;
    cursor: pointer;
    touch-action: none;
  }

  .slider-wrap :global(.vol-track) {
    position: relative;
    width: 100%;
    height: 3px;
    border-radius: var(--radius-full);
    background: var(--border-subtle);
  }

  .slider-wrap :global(.vol-indicator) {
    position: absolute;
    inset-block: 0;
    border-radius: var(--radius-full);
    background: var(--accent);
  }

  .volume-row[data-muted='true'] .slider-wrap :global(.vol-indicator) {
    opacity: 0.25;
  }

  .slider-wrap :global(.vol-thumb) {
    width: 13px;
    height: 13px;
    border-radius: var(--radius-full);
    background: var(--accent);
    box-shadow: 0 0 12px var(--accent-glow);
    cursor: grab;
  }

  /* Hi-Fi machined fader trough & notched cap */
  .volume-row[data-theme='hifi'] .slider-wrap :global(.vol-track) {
    height: 6px;
    background: var(--bg-elevated);
    border: 1px solid var(--border-subtle);
  }

  .volume-row[data-theme='hifi'] .slider-wrap :global(.vol-thumb) {
    width: 13px;
    height: 21px;
    border-radius: 3px;
    background: var(--fg);
    border: 1px solid var(--bg);
    box-shadow: 0 3px 8px oklch(from var(--shadow-ink) l c h / 0.45);
  }

  .tick-row {
    display: flex;
    justify-content: space-between;
    padding-inline: 2px;
  }

  .tick {
    width: 1px;
    height: 4px;
    background: var(--border-subtle);
  }

  .tick[data-major='true'] {
    height: 6px;
    background: var(--border-strong);
  }

  /* Imperial chamfered 20-segment LED volume rail */
  .led-frame {
    padding: 1px;
    background: var(--border-strong);
    clip-path: polygon(
      6px 0,
      100% 0,
      100% calc(100% - 6px),
      calc(100% - 6px) 100%,
      0 100%,
      0 6px
    );
  }

  .led-rail {
    display: grid;
    grid-template-columns: repeat(20, minmax(0, 1fr));
    gap: 4px;
    height: 1.95rem;
    padding: 0.32rem 0.42rem;
    background: var(--bg-elevated);
    clip-path: polygon(
      5px 0,
      100% 0,
      100% calc(100% - 5px),
      calc(100% - 5px) 100%,
      0 100%,
      0 5px
    );
  }

  .led-seg {
    border: 0;
    padding: 0;
    background: var(--bg-surface-hover);
    cursor: pointer;
    transition: background 90ms ease;
  }

  .led-seg:hover {
    background: var(--border-strong);
  }

  .led-seg[data-lit='true'][data-zone='amber'] {
    background: var(--accent);
    box-shadow: 0 0 8px color-mix(in oklch, var(--accent) 35%, transparent);
  }

  .led-seg[data-lit='true'][data-zone='hot'] {
    --led-hot: color-mix(in oklch, var(--accent), var(--status-offline));
    background: var(--led-hot);
    box-shadow: 0 0 8px oklch(from var(--led-hot) l c h / 0.38);
  }

  .led-seg[data-lit='true'][data-zone='peak'] {
    background: var(--status-offline);
    box-shadow: 0 0 8px color-mix(in oklch, var(--status-offline) 45%, transparent);
  }
</style>
