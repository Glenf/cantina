// Theme contract: every folder in src/lib/themes/ must pass this. See docs/theming.md.
import { describe, expect, it } from 'vite-plus/test';
import { DEFAULT_THEME_ID, THEMES } from '#lib/themes/index.ts';

/** Colour tokens with no shared default: every Theme sets these. */
const REQUIRED_TOKENS = [
  '--bg',
  '--bg-elevated',
  '--bg-surface',
  '--bg-glow-top',
  '--bg-glow-bot',
  '--fg',
  '--fg-muted',
  '--fg-dim',
  '--accent',
  '--accent-fg',
] as const;

const stylesheets = import.meta.glob<string>('./*/theme.css', {
  eager: true,
  query: '?raw',
  import: 'default',
});
const manifests = import.meta.glob('./*/theme.ts');
const folderOf = (path: string): string => path.split('/')[1] ?? path;
const folders = [
  ...new Set([...Object.keys(stylesheets), ...Object.keys(manifests)].map(folderOf)),
].toSorted();

function declaration(css: string, token: string): string | undefined {
  return new RegExp(`(?:^|[\\s;{])${token}:\\s*([^;]+);`).exec(css)?.[1];
}

describe('theme registry', () => {
  it('lists every theme folder, default first', () => {
    expect(THEMES.map((theme) => theme.id).toSorted()).toEqual(folders);
    expect(THEMES[0]?.id).toBe(DEFAULT_THEME_ID);
  });
});

describe.each(folders)('theme %s', (id) => {
  const css = stylesheets[`./${id}/theme.css`] ?? '';

  it('has a label and a swatch', () => {
    const theme = THEMES.find((entry) => entry.id === id);
    expect(theme?.label.trim()).not.toBe('');
    expect(theme?.swatch.trim()).not.toBe('');
  });

  it('puts its tokens in the theme layer, on :root with its id', () => {
    expect(css).toContain('@layer tokens.theme');
    expect(css).toContain(`:root[data-theme='${id}']`);
  });

  it.each(REQUIRED_TOKENS)('sets %s as a light-dark() pair', (token) => {
    expect(declaration(css, token)).toMatch(/^light-dark\(/);
  });
});
