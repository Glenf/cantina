<script lang="ts">
  import type { PlaybackState } from '#lib/types/cantina.ts';

  interface Props {
    playback: PlaybackState;
    /** With cover art the record peeks out from behind the sleeve; without it, it fills the well. */
    hasArt: boolean;
  }

  let { playback, hasArt }: Props = $props();
</script>

<!-- Lives inside NowPlaying's `.artwork-outer` (position: relative; isolation: isolate). -->
<div class="record" data-state={playback} data-art={hasArt} aria-hidden="true">
  <div class="disc">
    <div class="label"></div>
  </div>
</div>

<style>
  .record {
    position: absolute;
    inset: 0;
    pointer-events: none;
  }

  .disc {
    position: absolute;
    inset: 3%;
    z-index: 1;
    border-radius: 50%;
    background:
      radial-gradient(circle at 30% 25%, oklch(from var(--fg) l c h / 0.14), transparent 40%),
      repeating-radial-gradient(circle, oklch(0.16 0.005 70) 0 2px, oklch(0.22 0.006 70) 2px 3px);
    box-shadow: 0 10px 30px oklch(from var(--shadow-ink) l c h / 0.5);
    animation: spin 5.4s linear infinite;
    transition: translate 700ms cubic-bezier(0.3, 0, 0.2, 1);
  }

  .record[data-art='true'] .disc {
    z-index: -1;
    translate: 24% 0;
  }

  .record[data-state='paused'] .disc {
    animation-play-state: paused;
  }

  .record[data-state='stopped'] .disc {
    animation-duration: 40s;
  }

  .label {
    position: absolute;
    inset: 36%;
    border-radius: 50%;
    background: conic-gradient(
      var(--accent),
      oklch(from var(--accent) calc(l - 0.12) c h),
      var(--accent)
    );
    box-shadow: inset 0 0 0 5px oklch(from var(--accent) calc(l + 0.1) c h);
  }

  .label::after {
    content: '';
    position: absolute;
    inset: 42%;
    border-radius: 50%;
    background: var(--bg);
  }




  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .disc {
      animation: none;
    }
  }
</style>
