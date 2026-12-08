export type PinKey = { digit: string } | 'delete' | 'ok';

/** Maps a keydown to a PIN keypad action, or null when the key is not ours (modifiers, text fields, Enter on a link or button, other keys). */
export function pinKey(event: {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  /** The focused element (document.activeElement). */
  target: { closest: (selector: string) => object | null } | null;
}): PinKey | null {
  if (event.ctrlKey || event.metaKey || event.altKey) {
    return null;
  }
  if (event.target?.closest('input, textarea, [contenteditable]:not([contenteditable="false"])')) {
    return null;
  }
  if (/^[0-9]$/.test(event.key)) {
    return { digit: event.key };
  }
  if (event.key === 'Backspace') {
    return 'delete';
  }
  // Enter on a focused link or button keeps its own action (the back link, the appearance menu).
  if (event.key === 'Enter' && !event.target?.closest('a, button, [role="menuitem"]')) {
    return 'ok';
  }
  return null;
}
