import { describe, expect, it } from 'vite-plus/test';
import { parseMode, parseTheme } from '#lib/state/appearance.svelte.ts';
import { DEFAULT_THEME_ID } from '#lib/themes/index.ts';

describe('stored Appearance parsing', () => {
  it('keeps a known Theme id', () => {
    expect(parseTheme('imperial')).toBe('imperial');
  });

  it('falls back to the default Theme when the id is missing or unknown', () => {
    expect(parseTheme(null)).toBe(DEFAULT_THEME_ID);
    expect(parseTheme('')).toBe(DEFAULT_THEME_ID);
    expect(parseTheme('deleted-theme')).toBe(DEFAULT_THEME_ID);
  });

  it('keeps a picked Mode', () => {
    expect(parseMode('light')).toBe('light');
    expect(parseMode('dark')).toBe('dark');
  });

  it('treats a missing or invalid Mode as undetermined', () => {
    expect(parseMode(null)).toBeUndefined();
    expect(parseMode('system')).toBeUndefined();
    expect(parseMode('sepia')).toBeUndefined();
  });
});
