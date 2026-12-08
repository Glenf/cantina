<script lang="ts">
  import type { PlaybackState } from '#lib/types/cantina.ts';
  import { BANDS, bandLevels } from '#lib/utils/spectrum.ts';

  interface Props {
    playback: PlaybackState;
  }

  let { playback }: Props = $props();

  let canvas: HTMLCanvasElement;
  let target = $derived(playback === 'playing' ? 1 : playback === 'paused' ? 0.08 : 0.2);

  const COLUMNS = 40;
  const CELL = 7;
  const FRAME_MS = 1000 / 30; // the appliance is a Raspberry Pi: 30 fps is plenty

  $effect(() => {
    const ctx = canvas.getContext('2d');
    if (!ctx) {
      return;
    }

    // Canvas can't resolve var() or light-dark(), so read the resolved colours off a probe.
    const probe = document.createElement('span');
    probe.style.display = 'none';
    canvas.parentElement?.append(probe);
    const colors = { accent: '', signal: '' };
    const readColors = (): void => {
      probe.style.color = 'var(--accent)';
      colors.accent = getComputedStyle(probe).color;
      probe.style.color = 'var(--source-airplay)';
      colors.signal = getComputedStyle(probe).color;
    };
    readColors();
    // A Theme or Mode change (data-theme / data-mode on <html>) or a device flip re-reads them.
    const scheme = matchMedia('(prefers-color-scheme: dark)');
    scheme.addEventListener('change', readColors);
    const observer = new MutationObserver(readColors);
    observer.observe(document.documentElement, { attributes: true });

    let w = 0;
    let h = 0;
    const fit = (): void => {
      const dpr = devicePixelRatio || 1;
      w = canvas.clientWidth;
      h = canvas.clientHeight;
      canvas.width = w * dpr;
      canvas.height = h * dpr;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    };
    fit();
    addEventListener('resize', fit);

    const raw = new Float32Array(BANDS);
    const level = new Float32Array(BANDS);
    const peak = new Float32Array(BANDS);
    let energy = target;
    let last = performance.now();
    let drawn = 0;
    let raf = 0;
    const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;

    const tick = (now: number): void => {
      if (!reduce) {
        raf = requestAnimationFrame(tick);
      }
      if (now - drawn < FRAME_MS) {
        return;
      }
      drawn = now;
      const dt = Math.min(0.1, (now - last) / 1000);
      last = now;
      energy += (target - energy) * Math.min(1, dt * 2.5);

      bandLevels(now / 1000, energy, raw);
      raw.forEach((v, i) => {
        const l = (level[i] ?? 0) + (v - (level[i] ?? 0)) * 0.35;
        level[i] = l;
        peak[i] = Math.max(l, (peak[i] ?? 0) - 0.008);
      });

      ctx.clearRect(0, 0, w, h);
      const colWidth = w / COLUMNS;
      const rowsMax = (h / (CELL + 2)) * 0.8;
      for (let c = 0; c < COLUMNS; c++) {
        const band = Math.round((c / (COLUMNS - 1)) * (BANDS - 1));
        const rows = Math.round((level[band] ?? 0) * rowsMax);
        for (let r = 0; r < rows; r++) {
          ctx.globalAlpha = 0.18 + (r / rows) * 0.5;
          ctx.fillStyle = r > rows - 3 ? colors.signal : colors.accent;
          ctx.fillRect(c * colWidth + 1, h - (r + 1) * (CELL + 2), colWidth - 3, CELL);
        }
        ctx.globalAlpha = 0.8;
        ctx.fillStyle = colors.signal;
        ctx.fillRect(
          c * colWidth + 1,
          h - (Math.round((peak[band] ?? 0) * rowsMax) + 1) * (CELL + 2),
          colWidth - 3,
          2,
        );
      }
      ctx.globalAlpha = 1;
    };
    raf = requestAnimationFrame(tick);

    return () => {
      cancelAnimationFrame(raf);
      removeEventListener('resize', fit);
      scheme.removeEventListener('change', readColors);
      observer.disconnect();
      probe.remove();
    };
  });
</script>

<!-- Console spectrum along the bottom edge. Levels are simulated; decorative only. -->
<div class="spectrum" aria-hidden="true">
  <canvas bind:this={canvas}></canvas>
</div>

<style>
  .spectrum {
    position: fixed;
    inset: auto 0 0;
    z-index: 0;
    height: 46vh;
    pointer-events: none;
    mask-image: linear-gradient(to top, #000 55%, transparent);
  }

  canvas {
    display: block;
    width: 100%;
    height: 100%;
  }
</style>
