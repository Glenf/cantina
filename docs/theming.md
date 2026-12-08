# Theming

How the web interface gets its look, and how to add a **Theme**. Terms (Theme, Mode, Appearance) are defined in [GLOSSARY.md](../../GLOSSARY.md).

## How it works

- A **Theme** is one folder, `frontend/src/lib/themes/<id>/`. The folder name is the Theme id. The registry (`frontend/src/lib/themes/index.ts`) finds every folder that has a `theme.ts`, so there is no list to edit.
- A **Mode** is `light` or `dark`. A Theme defines both Modes at once: every colour token is a `light-dark()` pair in oklch. The Mode only sets `color-scheme` on `<html>`.
- A browser with no stored Mode is **undetermined** and follows the device. The appearance menu has no "system" choice. It shows "Following device · Light/Dark" until the user picks a Mode.
- The **Appearance** is stored per browser in `localStorage`: `cantina.theme` (Theme id) and `cantina.mode` (`light` or `dark`; missing means undetermined).
- On `<html>`: `data-theme="<id>"` always, and `data-mode="light|dark"` only when the Mode is picked.
- The inline script in `frontend/src/app.html` copies the stored values onto `<html>` before the page draws. It has no list of Theme ids. An unknown id matches no Theme rule, so the default Theme's tokens apply. The Appearance store (`frontend/src/lib/state/appearance.svelte.ts`) checks the stored values after the page loads.
- `<meta name="theme-color">` is set at runtime from the resolved `--bg`, converted to hex, because browsers do not reliably accept oklch there. A Theme does not set it.

## Cascade layers

`app.html` declares the order before any stylesheet loads:

```css
@layer ui-sdk, reset, tokens.shared, tokens.theme, base, components;
```

- `tokens.shared` (`frontend/src/app.css`): Source colours, status colours, derived tokens, shadows, fonts, radii.
- `tokens.theme` (each `theme.css`): the Theme's tokens. This layer comes after `tokens.shared`, so a Theme overrides any shared token without needing more specific selectors.

Svelte component styles are not in a layer, so they win over all layers.

## Add a Theme

1. Create `frontend/src/lib/themes/<id>/theme.ts`:

   ```ts
   import type { ThemeManifest } from '#lib/themes/index.ts';
   import './theme.css';

   export default {
     label: 'My Theme', // shown in the appearance menu
     swatch: 'oklch(0.7 0.12 200)', // dot next to the label
   } satisfies ThemeManifest;
   ```

2. Create `frontend/src/lib/themes/<id>/theme.css` with every required token:

   ```css
   @layer tokens.theme {
     :root[data-theme='<id>'] {
       --bg: light-dark(oklch(…), oklch(…));
       /* …the other required tokens… */
     }
   }
   ```

3. Run `vp test --run` in `frontend/`. The Theme contract test (`frontend/src/lib/themes/themes.test.ts`) fails if a field or a required token is missing.

### Required tokens

Each one is a `light-dark(<light>, <dark>)` pair.

| Token | Use |
|---|---|
| `--bg` | Page background; also the browser bar colour |
| `--bg-elevated` | Popovers, cards on the page |
| `--bg-surface` | Controls, wells |
| `--bg-glow-top`, `--bg-glow-bot` | Ambient glows behind the player (use alpha) |
| `--fg` | Main text |
| `--fg-muted`, `--fg-dim` | Secondary and tertiary text |
| `--accent` | Brand colour: play button, volume, focus ring |
| `--accent-fg` | Text and icons on `--accent` |

### Optional overrides

These have shared defaults in `app.css`. Most are derived from the required tokens:

| Token | Default |
|---|---|
| `--accent-hover` | `--accent`, 0.06 darker (light) or 0.04 lighter (dark) |
| `--accent-glow` | `--accent` at 34 % / 42 % alpha |
| `--bg-surface-hover` | `--bg-surface`, shifted toward the text colour |
| `--border-subtle`, `--border-strong` | `--fg` at 10–22 % alpha (Imperial overrides with solid colours) |
| `--shadow-ink` | Opaque shadow colour; `--shadow-card` and `--shadow-art` add alpha |
| `--shadow-card`, `--shadow-art` | Drop shadows built from `--shadow-ink` |
| `--source-airplay` | Source colour |
| `--status-online` | Connected indicator (Hi-Fi); follows `--status-ok` |
| `--status-offline`, `--status-error` | Errors and offline dots (`--status-error` follows `--status-offline`) |
| `--status-ok`, `--status-warn` | Healthy/saved states and warnings |
| `--link` | Inline links and text actions (follows `--accent`) |
| `--control-h` | Touch-friendly control height (`2.75rem`) |
| `--radius-sm`, `--radius-md`, `--radius-lg` | Corner radii |

Rules for colour values:

- Write new colours in oklch.
- Derive a variant with relative colour syntax (`oklch(from var(--accent) l c h / 0.4)`) or `color-mix(in oklch, …)`, not with a new literal.
- `light-dark()` only takes colours. Lengths, such as shadow offsets, are the same for both Modes.

## Motion

Each built-in Theme has one piece of motion, chosen by Theme id like the other markup differences (see Limits). All of it is decorative (`aria-hidden`), follows the playback state, and stops under `prefers-reduced-motion`.

| Theme | Component | What moves |
|---|---|---|
| Lounge | `LoungeAtmosphere.svelte` | Drifting lamp glows and rising dust behind the page. Also the fallback for an unknown Theme id. |
| Hi-Fi | `HifiRecord.svelte` (inside `NowPlaying`) | A record turns. With cover art the record peeks out from behind the sleeve. |
| Imperial | `ImperialSpectrum.svelte` | An LED spectrum along the bottom edge, drawn on a canvas at 30 fps. |

- Playing is full energy, paused holds still, stopped is a slow idle.
- The Imperial spectrum is **simulated** (`utils/spectrum.ts`): Cantina does not analyse audio. It moves like music but does not follow it.
- Canvas cannot resolve `var()` or `light-dark()`, so `ImperialSpectrum` reads its colours from a probe element and re-reads them when `data-theme` or `data-mode` changes.

## Limits

- The player components still choose some markup, icon sizes and wording by Theme id (`theme === 'imperial'`). A new Theme gets the default (Lounge) markup and changes only the tokens above. Moving those differences into the Theme folder is a separate change.
- Themes are added at build time. Uploading a Theme at runtime is not supported.

## Browser support

`light-dark()`, oklch and relative colour syntax are Baseline Widely Available. The derivation pattern (relative colour and `color-mix()` from a `light-dark()` value) was tested in Chromium 159, Firefox 159 and WebKit 27.2.
