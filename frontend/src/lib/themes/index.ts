/**
 * Theme registry: every folder under `src/lib/themes/` with a `theme.ts` is a Theme, and
 * the folder name is its id. See docs/theming.md.
 */

export interface ThemeManifest {
  /** Name shown in the appearance menu. */
  label: string;
  /** Any CSS colour; the dot next to the label. */
  swatch: string;
}

export interface Theme extends ThemeManifest {
  id: string;
}

export const DEFAULT_THEME_ID = 'lounge';

const modules = import.meta.glob<ThemeManifest>('./*/theme.ts', {
  eager: true,
  import: 'default',
});

/** Default Theme first, then by label. */
export const THEMES: ReadonlyArray<Theme> = Object.entries(modules)
  .map(([path, manifest]) => ({ id: path.split('/')[1] ?? path, ...manifest }))
  .toSorted((a, b) =>
    a.id === DEFAULT_THEME_ID ? -1 : b.id === DEFAULT_THEME_ID ? 1 : a.label.localeCompare(b.label),
  );

export function isThemeId(value: unknown): value is string {
  return THEMES.some((theme) => theme.id === value);
}
