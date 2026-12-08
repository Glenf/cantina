import { afterEach, beforeEach, describe, expect, it, vi } from 'vite-plus/test';
import { createSaver } from '#lib/ui/saver.svelte.ts';

describe('createSaver', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('transitions from edited to saved and back to idle after the display duration', async () => {
    const saved: Array<string> = [];
    const saver = createSaver<string>(
      async (v) => {
        saved.push(v);
      },
      String,
      { savingDelayMs: 300, savedDurationMs: 2500 },
    );

    expect(saver.phase).toBe('idle');
    saver.markEdited();
    expect(saver.phase).toBe('edited');

    const ok = await saver.commit('Living Room');
    expect(ok).toBe(true);
    expect(saved).toEqual(['Living Room']);
    expect(saver.phase).toBe('saved');

    vi.advanceTimersByTime(2500);
    expect(saver.phase).toBe('idle');
    saver.dispose();
  });

  it('shows saving only after savingDelayMs', async () => {
    let resolveSave!: () => void;
    const saver = createSaver<string>(
      () =>
        new Promise<void>((resolve) => {
          resolveSave = resolve;
        }),
      String,
      { savingDelayMs: 300, savedDurationMs: 1000 },
    );

    const promise = saver.commit('Kitchen');
    expect(saver.busy).toBe(true);
    expect(saver.phase).toBe('idle');

    vi.advanceTimersByTime(300);
    expect(saver.phase).toBe('saving');

    resolveSave();
    await promise;
    expect(saver.phase).toBe('saved');
    expect(saver.busy).toBe(false);
    saver.dispose();
  });

  it('serializes overlapping commits so the newest value wins', async () => {
    const calls: Array<string> = [];
    let releaseFirst!: () => void;
    const saver = createSaver<string>((value) => {
      calls.push(value);
      if (calls.length === 1) {
        return new Promise<void>((resolve) => {
          releaseFirst = resolve;
        });
      }
      return Promise.resolve();
    }, String);

    const first = saver.commit('One');
    void saver.commit('Two');
    void saver.commit('Three');

    releaseFirst();
    await first;

    expect(calls).toEqual(['One', 'Three']);
    expect(saver.phase).toBe('saved');
    saver.dispose();
  });

  it('captures errors and retries the last failed value', async () => {
    let attempts = 0;
    const saver = createSaver<string>(
      async () => {
        attempts += 1;
        if (attempts === 1) {
          throw new Error('Network down');
        }
      },
      (err) => (err instanceof Error ? err.message : String(err)),
    );

    expect(await saver.commit('Studio')).toBe(false);
    expect(saver.phase).toBe('failed');
    expect(saver.error).toBe('Network down');

    expect(await saver.retry()).toBe(true);
    expect(saver.phase).toBe('saved');
    expect(saver.error).toBe('');
    saver.dispose();
  });
});
