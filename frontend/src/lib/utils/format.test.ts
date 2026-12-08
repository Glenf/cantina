import { describe, expect, it } from 'vite-plus/test';
import { formatBytes, formatDuration, formatUptime, progressPercent } from '#lib/utils/format.ts';

describe('formatDuration', () => {
  it('formats zero and sub-minute values with leading zero seconds', () => {
    expect(formatDuration(0)).toBe('0:00');
    expect(formatDuration(9000)).toBe('0:09');
  });

  it('formats multi-minute tracks accurately', () => {
    expect(formatDuration(243_000)).toBe('4:03');
  });

  it('handles null and negative durations safely', () => {
    expect(formatDuration(null)).toBe('0:00');
    expect(formatDuration(-500)).toBe('0:00');
  });
});

describe('progressPercent', () => {
  it('computes clamped percentages', () => {
    expect(progressPercent(50_000, 200_000)).toBe(25);
    expect(progressPercent(300_000, 200_000)).toBe(100);
    expect(progressPercent(null, 200_000)).toBe(0);
    expect(progressPercent(10_000, 0)).toBe(0);
  });
});

describe('formatBytes', () => {
  it('uses MB below one GB and GB above', () => {
    expect(formatBytes(926 * 1024 ** 2)).toBe('926 MB');
    expect(formatBytes(1024 ** 3)).toBe('1.0 GB');
    expect(formatBytes(29_000_000_000)).toBe('27.0 GB');
    expect(formatBytes(null)).toBeNull();
  });
});

describe('formatUptime', () => {
  it('shows the two largest units', () => {
    expect(formatUptime(3 * 86_400 + 4 * 3600 + 1800)).toBe('3 d 4 h');
    expect(formatUptime(4 * 3600 + 1800)).toBe('4 h 30 min');
    expect(formatUptime(720)).toBe('12 min');
    expect(formatUptime(null)).toBeNull();
  });
});
