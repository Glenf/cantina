export const BANDS = 48;

/**
 * Fills `out` with simulated band levels in 0..1 at time `t` (seconds), scaled by `energy`.
 * Cantina has no audio analysis: this is a stand-in that moves like music, not a measurement.
 */
export function bandLevels(t: number, energy: number, out: Float32Array): void {
  const beat = Math.exp(-((t * 1.6) % 1) * 3.2);
  for (let i = 0; i < BANDS; i++) {
    const tilt = 1 - (i / BANDS) * 0.65;
    const a = 0.5 + 0.5 * Math.sin(t * (0.9 + i * 0.17) + i * 1.9);
    const b = 0.55 + 0.45 * Math.sin(t * 2.3 + i * 0.5);
    const kick = i < 10 ? beat * 0.55 : 0;
    out[i] = Math.min(1, (a * b * 0.75 + kick) * tilt) * energy;
  }
}
