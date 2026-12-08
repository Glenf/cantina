import { DEFAULT_THEME_ID, isThemeId } from '#lib/themes/index.ts';

export type Mode = 'light' | 'dark';

// app.html reads the same keys before the page draws.
export const THEME_STORAGE_KEY = 'cantina.theme';
export const MODE_STORAGE_KEY = 'cantina.mode';

export const MODES: ReadonlyArray<{ id: Mode; label: string }> = [
  { id: 'dark', label: 'Dark' },
  { id: 'light', label: 'Light' },
];

const DEVICE_DARK = '(prefers-color-scheme: dark)';

/** A stored Theme id, or the default Theme when it is missing or no longer exists. */
export function parseTheme(raw: string | null | undefined): string {
  return isThemeId(raw) ? raw : DEFAULT_THEME_ID;
}

/** A stored Mode, or `undefined` (undetermined) when none was picked. */
export function parseMode(raw: string | null | undefined): Mode | undefined {
  return raw === 'light' || raw === 'dark' ? raw : undefined;
}

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Private browsing or blocked storage: keep the choice for this tab only.
  }
}

/** The resolved `--bg` as hex: `<meta name="theme-color">` does not reliably take oklch. */
function backgroundHex(): string | undefined {
  const probe = document.createElement('span');
  probe.style.cssText = 'display:none;color:var(--bg)';
  document.body.append(probe);
  const color = getComputedStyle(probe).color;
  probe.remove();

  const context = document.createElement('canvas').getContext('2d');
  if (context === null) {
    return undefined;
  }
  context.fillStyle = color;
  context.fillRect(0, 0, 1, 1);
  const [r = 0, g = 0, b = 0] = context.getImageData(0, 0, 1, 1).data;
  return `#${[r, g, b].map((channel) => channel.toString(16).padStart(2, '0')).join('')}`;
}

export class AppearanceStore {
  #theme = $state(DEFAULT_THEME_ID);
  #mode = $state<Mode | undefined>();
  #deviceMode = $state<Mode>('dark');

  constructor() {
    if (typeof window === 'undefined') {
      return;
    }
    this.#theme = parseTheme(read(THEME_STORAGE_KEY));
    this.#mode = parseMode(read(MODE_STORAGE_KEY));

    const deviceDark = window.matchMedia(DEVICE_DARK);
    this.#deviceMode = deviceDark.matches ? 'dark' : 'light';
    deviceDark.addEventListener('change', (event) => {
      this.#deviceMode = event.matches ? 'dark' : 'light';
      this.#apply();
    });

    window.addEventListener('storage', (event: StorageEvent) => {
      if (event.key === null) {
        // Another tab cleared storage.
        this.#theme = DEFAULT_THEME_ID;
        this.#mode = undefined;
      } else if (event.key === THEME_STORAGE_KEY) {
        this.#theme = parseTheme(event.newValue);
      } else if (event.key === MODE_STORAGE_KEY) {
        this.#mode = parseMode(event.newValue);
      } else {
        return;
      }
      this.#apply();
    });

    this.#apply();
  }

  get theme(): string {
    return this.#theme;
  }

  /** The Mode this browser picked, or `undefined` while undetermined. */
  get mode(): Mode | undefined {
    return this.#mode;
  }

  /** The Mode on screen: the picked one, else the device's. */
  get resolvedMode(): Mode {
    return this.#mode ?? this.#deviceMode;
  }

  setTheme(id: string): void {
    if (this.#theme === id || !isThemeId(id)) {
      return;
    }
    this.#theme = id;
    write(THEME_STORAGE_KEY, id);
    this.#apply();
  }

  setMode(mode: Mode): void {
    if (this.#mode === mode) {
      return;
    }
    this.#mode = mode;
    write(MODE_STORAGE_KEY, mode);
    this.#apply();
  }

  #apply(): void {
    const root = document.documentElement;
    root.dataset['theme'] = this.#theme;
    if (this.#mode === undefined) {
      delete root.dataset['mode'];
    } else {
      root.dataset['mode'] = this.#mode;
    }

    // app.html has one tag per device scheme for the first paint; from here one colour fits.
    const metas = document.querySelectorAll<HTMLMetaElement>('meta[name="theme-color"]');
    const hex = metas.length === 0 ? undefined : backgroundHex();
    if (hex === undefined) {
      return;
    }
    for (const meta of metas) {
      meta.removeAttribute('media');
      meta.content = hex;
    }
  }
}

export const appearance = new AppearanceStore();
