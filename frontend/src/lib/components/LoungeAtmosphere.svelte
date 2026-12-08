<script lang="ts">
  import type { PlaybackState } from '#lib/types/cantina.ts';

  interface Props {
    playback: PlaybackState;
  }

  let { playback }: Props = $props();

  // Fixed values so the motes don't reshuffle on re-render.
  const motes = Array.from({ length: 22 }, (_, i) => ({
    x: (i * 37 + 11) % 100,
    size: 2 + ((i * 7) % 4),
    duration: 14 + ((i * 5) % 14),
    delay: -((i * 3.7) % 20),
  }));
</script>

<!-- Lamp-lit room: drifting light and rising dust. Decorative, sits behind the player. -->
<div class="atmosphere" data-state={playback} aria-hidden="true">
  <div class="glow g1"></div>
  <div class="glow g2"></div>
  <div class="glow g3"></div>
  {#each motes as m, i (i)}
    <span
      class="mote"
      style:left="{m.x}%"
      style:width="{m.size}px"
      style:height="{m.size}px"
      style:animation-duration="{m.duration}s"
      style:animation-delay="{m.delay}s"
    ></span>
  {/each}
</div>

<style>
  .atmosphere {
    --energy: 1;
    position: fixed;
    inset: 0;
    z-index: 0;
    pointer-events: none;
    overflow: hidden;
  }

  .atmosphere[data-state='paused'] {
    --energy: 0.45;
  }

  .atmosphere[data-state='stopped'] {
    --energy: 0.6;
  }

  .atmosphere > * {
    transition: opacity 1.4s ease;
  }

  .atmosphere[data-state='paused'] > * {
    animation-play-state: paused;
  }

  .glow {
    position: absolute;
    border-radius: 50%;
    filter: blur(70px);
    will-change: transform;
  }

  .g1 {
    width: 46vmax;
    height: 46vmax;
    left: -10vmax;
    top: -14vmax;
    background: var(--accent);
    opacity: calc(0.22 * var(--energy));
    animation: drift-1 26s ease-in-out infinite alternate;
  }

  .g2 {
    width: 40vmax;
    height: 40vmax;
    right: -12vmax;
    bottom: -16vmax;
    background: color-mix(in oklch, var(--accent) 60%, var(--status-offline));
    opacity: calc(0.2 * var(--energy));
    animation: drift-2 34s ease-in-out infinite alternate;
  }

  .g3 {
    width: 28vmax;
    height: 28vmax;
    left: 38vw;
    top: 30vh;
    background: var(--accent-glow);
    opacity: calc(0.3 * var(--energy));
    animation: drift-3 19s ease-in-out infinite alternate;
  }

  .mote {
    position: absolute;
    bottom: -10px;
    border-radius: 50%;
    background: var(--accent);
    box-shadow: 0 0 10px var(--accent);
    opacity: 0;
    animation: rise linear infinite;
  }

  @keyframes drift-1 {
    to {
      transform: translate(22vw, 16vh) scale(1.15);
    }
  }

  @keyframes drift-2 {
    to {
      transform: translate(-26vw, -12vh) scale(0.9);
    }
  }

  @keyframes drift-3 {
    to {
      transform: translate(-18vw, 14vh) scale(1.3);
    }
  }

  @keyframes rise {
    0% {
      transform: translate(0, 0);
      opacity: 0;
    }
    10% {
      opacity: calc(0.7 * var(--energy));
    }
    50% {
      transform: translate(18px, -55vh);
      opacity: calc(0.35 * var(--energy));
    }
    100% {
      transform: translate(-14px, -110vh);
      opacity: 0;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .atmosphere > * {
      animation: none;
    }
  }
</style>
