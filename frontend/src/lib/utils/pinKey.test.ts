import { describe, expect, it } from 'vite-plus/test';
import { pinKey } from '#lib/utils/pinKey.ts';

const ev = (key: string, extra: Partial<Parameters<typeof pinKey>[0]> = {}) => ({
  key,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  target: null,
  ...extra,
});

describe('pinKey', () => {
  it('maps digits, Backspace and Enter', () => {
    expect(pinKey(ev('7'))).toEqual({ digit: '7' });
    expect(pinKey(ev('Backspace'))).toBe('delete');
    expect(pinKey(ev('Enter'))).toBe('ok');
    expect(pinKey(ev('a'))).toBeNull();
  });
  it('ignores modifiers', () => {
    expect(pinKey(ev('r', { ctrlKey: true }))).toBeNull();
    expect(pinKey(ev('1', { metaKey: true }))).toBeNull();
    expect(pinKey(ev('1', { altKey: true }))).toBeNull();
  });
  it('ignores text fields', () => {
    const input = { closest: (selector: string) => (selector.includes('input') ? {} : null) };
    expect(pinKey(ev('1', { target: input }))).toBeNull();
  });
  it('leaves Enter to a focused link or button', () => {
    const link = { closest: (selector: string) => (selector.startsWith('a,') ? {} : null) };
    expect(pinKey(ev('Enter', { target: link }))).toBeNull();
    expect(pinKey(ev('5', { target: link }))).toEqual({ digit: '5' });
  });
});
