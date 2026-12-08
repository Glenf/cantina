import { expect, test } from 'vite-plus/test';
import { serverClockOffsetMs } from '#lib/state/transport.ts';

const now = Date.parse('2026-01-01T12:00:00Z');

test('skewed server clock gives the offset', () => {
  expect(serverClockOffsetMs('Thu, 01 Jan 2026 11:50:00 GMT', now)).toBe(-600_000);
  expect(serverClockOffsetMs('Thu, 01 Jan 2026 12:10:00 GMT', now)).toBe(600_000);
});

test('missing header gives 0', () => {
  expect(serverClockOffsetMs(null, now)).toBe(0);
});

test('garbage header gives 0', () => {
  expect(serverClockOffsetMs('not a date', now)).toBe(0);
});
