import { describe, expect, it } from 'vite-plus/test';
import { BANDS, bandLevels } from '#lib/utils/spectrum.ts';

describe('bandLevels', () => {
  it('stays within 0..1 and moves over time', () => {
    const a = new Float32Array(BANDS);
    const b = new Float32Array(BANDS);
    bandLevels(1.3, 1, a);
    bandLevels(4.7, 1, b);
    expect([...a, ...b].every((v) => v >= 0 && v <= 1)).toBe(true);
    expect(a).not.toEqual(b);
  });

  it('is silent at zero energy', () => {
    const out = new Float32Array(BANDS);
    bandLevels(2.2, 0, out);
    expect(out.every((v) => v === 0)).toBe(true);
  });
});
