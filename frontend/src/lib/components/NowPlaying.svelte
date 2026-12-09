<script lang="ts">
  import { untrack } from 'svelte';
  import { fade } from 'svelte/transition';
  import HifiRecord from '#lib/components/HifiRecord.svelte';
  import type { PlaybackState, SourceId, TrackMetadata } from '#lib/types/cantina.ts';
  import { formatDuration, progressPercent } from '#lib/utils/format.ts';

  interface Props {
    activeSource: SourceId | null;
    playback: PlaybackState;
    track: TrackMetadata | null;
    connected: boolean;
    theme: string;
    /** The enabled Sources a listener can play from, such as "AirPlay or Bluetooth". */
    playFrom: string;
  }

  let { activeSource, playback, track, connected, theme, playFrom }: Props = $props();

  let hasProgress = $derived(
    track !== null && (track.position_ms !== null || track.duration_ms !== null),
  );
  let percent = $derived(
    progressPercent(track?.position_ms ?? null, track?.duration_ms ?? null),
  );

  let idleHeadline = $derived(
    theme === 'imperial' ? 'AWAITING SIGNAL' : theme === 'hifi' ? 'Standby' : 'House is quiet',
  );
  let offlineHeadline = $derived(theme === 'imperial' ? 'LINK LOST' : 'Reconnecting…');
  let bylineSeparator = $derived(theme === 'imperial' ? ' // ' : theme === 'hifi' ? ' — ' : ' · ');

  /** How long a missing cover keeps the last one on screen; a source may send the cover just after the track. */
  const ART_HOLD_MS = 300;
  const ART_FADE_MS = 220;

  /** The cover on screen. Trails `track.artwork_url`: a new cover shows once it has loaded. */
  let shownArt = $state<string | null>(null);

  $effect(() => {
    const url = track?.artwork_url ?? null;
    if (url === untrack(() => shownArt)) {
      return;
    }
    if (url === null) {
      const timer = setTimeout(() => (shownArt = null), ART_HOLD_MS);
      return () => clearTimeout(timer);
    }
    let current = true;
    const preload = new Image();
    preload.src = url;
    preload
      .decode()
      .catch(() => {})
      .then(() => {
        if (current) {
          shownArt = url;
        }
      });
    return () => {
      current = false;
    };
  });

  /** New cover fades in over the old one, which stays put underneath until the fade ends. */
  const fadeIn = (node: Element) =>
    fade(node, {
      duration: matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : ART_FADE_MS,
    });
  const stayUnder = (_node: Element) => ({ duration: ART_FADE_MS });
</script>

<section
  class="now-playing"
  data-theme={theme}
  data-source={activeSource ?? 'idle'}
  data-state={playback}
>
  <div class="artwork-outer" data-has-art={shownArt ? 'true' : 'false'}>
    <div class="artwork-frame" data-has-art={shownArt ? 'true' : 'false'}>
      {#if shownArt}
        {#key shownArt}
          <img
            class="artwork"
            src={shownArt}
            alt={track ? `${track.album || track.title} cover art` : ''}
            in:fadeIn
            out:stayUnder
          />
        {/key}
      {:else if theme === 'imperial'}
        <svg viewBox="0 0 240 240" class="standby-svg" aria-hidden="true">
          <defs>
            <radialGradient id="np-imp-glow" cx="50%" cy="50%" r="50%">
              <stop offset="0%" stop-color="var(--source-airplay)" stop-opacity="0.16" />
              <stop offset="55%" stop-color="var(--accent)" stop-opacity="0.06" />
              <stop offset="100%" stop-color="var(--bg-elevated)" stop-opacity="0" />
            </radialGradient>
          </defs>
          <rect width="240" height="240" fill="url(#np-imp-glow)" />
          <line
            x1="120"
            y1="20"
            x2="120"
            y2="220"
            stroke="var(--source-airplay)"
            stroke-opacity="0.18"
            stroke-width="1"
          />
          <line
            x1="20"
            y1="120"
            x2="220"
            y2="120"
            stroke="var(--source-airplay)"
            stroke-opacity="0.18"
            stroke-width="1"
          />
          <polygon
            points="120,24 188,52 216,120 188,188 120,216 52,188 24,120 52,52"
            fill="none"
            stroke="var(--source-airplay)"
            stroke-opacity="0.28"
            stroke-width="1"
          />
          <circle
            cx="120"
            cy="120"
            r="68"
            fill="none"
            stroke="var(--accent)"
            stroke-opacity="0.28"
            stroke-width="1"
          />
          <circle
            cx="120"
            cy="120"
            r="44"
            fill="none"
            stroke="var(--source-airplay)"
            stroke-opacity="0.34"
            stroke-width="1"
            stroke-dasharray="4 5"
          />
          <circle
            cx="120"
            cy="120"
            r="16"
            fill="none"
            stroke="var(--accent)"
            stroke-opacity="0.78"
            stroke-width="1.4"
          />
          <path
            d="M 44 120 L 68 120 L 78 98 L 91 142 L 104 108 L 120 120 L 136 132 L 149 98 L 162 142 L 172 120 L 196 120"
            fill="none"
            stroke="var(--accent)"
            stroke-opacity="0.86"
            stroke-width="1.65"
            stroke-linejoin="round"
          />
          <path
            d="M 22 44 L 22 22 L 44 22 M 196 22 L 218 22 L 218 44 M 22 196 L 22 218 L 44 218 M 196 218 L 218 218 L 218 196"
            fill="none"
            stroke="var(--source-airplay)"
            stroke-opacity="0.58"
            stroke-width="1.35"
          />
        </svg>
      {:else}
        <svg viewBox="0 0 260 260" class="standby-svg" aria-hidden="true">
          <defs>
            <radialGradient id="np-lounge-dusk" cx="50%" cy="46%" r="54%">
              <stop offset="0%" stop-color="var(--accent)" stop-opacity="0.24" />
              <stop offset="55%" stop-color="var(--accent)" stop-opacity="0.09" />
              <stop offset="100%" stop-color="var(--bg)" stop-opacity="0" />
            </radialGradient>
            <linearGradient id="np-sun-main" x1="0%" y1="0%" x2="0%" y2="100%">
              <stop
                offset="0%"
                style:stop-color="oklch(from var(--accent) calc(l + 0.1) calc(c * 0.77) calc(h + 8))"
              />
              <stop offset="100%" stop-color="var(--accent)" />
            </linearGradient>
            <linearGradient id="np-sun-sub" x1="0%" y1="0%" x2="0%" y2="100%">
              <stop offset="0%" stop-color="var(--accent)" />
              <stop
                offset="100%"
                style:stop-color="oklch(from var(--accent) calc(l - 0.29) c calc(h - 34))"
              />
            </linearGradient>
          </defs>
          <circle cx="130" cy="130" r="126" fill="url(#np-lounge-dusk)" />
          <circle
            cx="130"
            cy="130"
            r="118"
            fill="none"
            stroke="var(--fg-muted)"
            stroke-opacity="0.24"
            stroke-width="1"
          />
          <circle
            cx="130"
            cy="130"
            r="96"
            fill="none"
            stroke="var(--fg-muted)"
            stroke-opacity="0.14"
            stroke-width="1"
          />
          <circle cx="110" cy="112" r="24" fill="url(#np-sun-main)" opacity="0.9" />
          <circle cx="152" cy="130" r="14" fill="url(#np-sun-sub)" opacity="0.84" />
          <path
            d="M 30 168 Q 92 152 146 164 T 230 162"
            fill="none"
            stroke="var(--fg-muted)"
            stroke-opacity="0.45"
            stroke-width="1.4"
          />
          <path
            d="M 46 184 Q 112 174 176 184 T 216 182"
            fill="none"
            stroke="var(--fg-muted)"
            stroke-opacity="0.24"
            stroke-width="1"
          />
        </svg>
      {/if}
    </div>
    {#if theme === 'hifi'}
      <HifiRecord {playback} hasArt={shownArt !== null} />
    {/if}
  </div>

  <div class="copy">
    {#if track}
      <h1 class="title">{track.title}</h1>
      <p class="byline">
        {track.artist}{track.album ? `${bylineSeparator}${track.album}` : ''}
      </p>
    {:else if !connected}
      <h1 class="title">{offlineHeadline}</h1>
      <p class="byline">Waiting for Cantina audio receiver</p>
    {:else}
      <h1 class="title">{idleHeadline}</h1>
      <p class="byline">Play from {playFrom}</p>
    {/if}
  </div>

  <!-- Always reserves height so idle <-> playing never causes a vertical layout jump. -->
  <div
    class="progress-block"
    data-visible={hasProgress ? 'true' : 'false'}
    aria-label="Track progress"
    aria-hidden={!hasProgress}
  >
    <div class="progress-track">
      <div class="progress-fill" style:width="{hasProgress ? percent : 0}%"></div>
    </div>
    <div class="time-row">
      <span>{formatDuration(track?.position_ms ?? null)}</span>
      <span>{formatDuration(track?.duration_ms ?? null)}</span>
    </div>
  </div>
</section>

<style>
  .now-playing {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 1.25rem;
    width: min(520px, 100%);
    text-align: center;
  }

  .artwork-outer {
    position: relative;
    isolation: isolate;
    width: clamp(208px, 31vw, 252px);
    height: clamp(208px, 31vw, 252px);
    flex-shrink: 0;
  }

  .artwork-frame {
    width: 100%;
    height: 100%;
    border-radius: var(--radius-full);
    overflow: hidden;
    display: grid;
    place-items: center;
    border: 1px solid transparent;
    box-shadow: var(--shadow-art);
    transition:
      border-radius 240ms ease,
      border-color 240ms ease;
  }

  .artwork-frame[data-has-art='true'] {
    border-radius: var(--radius-lg);
    border-color: var(--border-subtle);
  }

  .now-playing[data-theme='hifi'] .artwork-frame {
    border-radius: var(--radius-lg);
    background: var(--bg-elevated);
    border-color: var(--border-subtle);
  }

  .now-playing[data-theme='imperial'] .artwork-outer {
    padding: 1px;
    background: var(--border-strong);
    clip-path: polygon(
      18px 0,
      calc(100% - 18px) 0,
      100% 18px,
      100% calc(100% - 18px),
      calc(100% - 18px) 100%,
      18px 100%,
      0 calc(100% - 18px),
      0 18px
    );
    filter: drop-shadow(0 24px 36px oklch(from var(--shadow-ink) l c h / 0.3));
  }

  .now-playing[data-theme='imperial'] .artwork-frame {
    border-radius: 0;
    border: 0;
    box-shadow: none;
    background: var(--bg-elevated);
    clip-path: polygon(
      17px 0,
      calc(100% - 17px) 0,
      100% 17px,
      100% calc(100% - 17px),
      calc(100% - 17px) 100%,
      17px 100%,
      0 calc(100% - 17px),
      0 17px
    );
  }

  .artwork,
  .standby-svg {
    /* One grid cell, so an incoming cover stacks over the outgoing one. */
    grid-area: 1 / 1;
    width: 100%;
    height: 100%;
    display: block;
    object-fit: cover;
  }

  .copy {
    display: flex;
    flex-direction: column;
    gap: 0.38rem;
    width: 100%;
    min-width: 0;
  }

  .title {
    margin: 0;
    font-size: clamp(1.55rem, 3.3vw, 2.2rem);
    font-weight: 650;
    letter-spacing: -0.025em;
    line-height: 1.15;
    height: 1.15em;
    color: var(--fg);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .now-playing[data-theme='imperial'] .title {
    font-weight: 700;
    letter-spacing: 0.04em;
  }

  .byline {
    margin: 0;
    font-size: 0.96rem;
    line-height: 1.4;
    height: 1.4em;
    color: var(--fg-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .progress-block {
    width: min(390px, 100%);
    height: 1.85rem;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 0.35rem;
    opacity: 0;
    visibility: hidden;
    pointer-events: none;
    transition: opacity 220ms ease;
  }

  .progress-block[data-visible='true'] {
    opacity: 1;
    visibility: visible;
    pointer-events: auto;
  }

  .progress-track {
    height: 3px;
    border-radius: var(--radius-full);
    background: var(--border-subtle);
    overflow: hidden;
  }

  .now-playing[data-theme='imperial'] .progress-track {
    border-radius: 0;
  }

  .progress-fill {
    height: 100%;
    border-radius: inherit;
    background: var(--accent);
    transition: width 350ms linear;
  }

  .time-row {
    display: flex;
    justify-content: space-between;
    font-family: var(--font-mono);
    font-size: 0.7rem;
    color: var(--fg-dim);
    font-variant-numeric: tabular-nums;
  }
</style>
