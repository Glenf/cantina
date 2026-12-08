import { describe, expect, it } from 'vite-plus/test';
import { validateDeviceName } from '#lib/state/settings.svelte.ts';

describe('validateDeviceName', () => {
  it('accepts valid names matching the backend rule', () => {
    expect(validateDeviceName('Cantina')).toBeNull();
    expect(validateDeviceName('Living Room 2.0')).toBeNull();
    expect(validateDeviceName('studio_pi-1')).toBeNull();
  });

  it('rejects empty, over-long, or non-ASCII/punctuation names', () => {
    expect(validateDeviceName('')).not.toBeNull();
    expect(validateDeviceName('a'.repeat(51))).not.toBeNull();
    expect(validateDeviceName('Bad/Name')).not.toBeNull();
    expect(validateDeviceName('Kök')).not.toBeNull();
  });
});
