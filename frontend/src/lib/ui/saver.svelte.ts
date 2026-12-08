/**
 * Per-field save state machine for immediate-save settings.
 *
 * - Serializes saves per field: if a new value is committed while a save is in flight,
 *   the newest value runs next once the current request finishes.
 * - Delays showing `saving` by `savingDelayMs` (default 300 ms) to avoid flicker on fast local saves.
 * - Clears `saved` back to `idle` after `savedDurationMs` (default 2500 ms).
 */

export type SavePhase = 'idle' | 'edited' | 'saving' | 'saved' | 'failed';

export interface SaverOptions {
  savingDelayMs?: number;
  savedDurationMs?: number;
}

export interface Saver<T> {
  readonly phase: SavePhase;
  readonly error: string;
  readonly busy: boolean;
  /** Marks the field as having unsubmitted edits (commit-on-leave). */
  markEdited: () => void;
  /** Commits a value to the server. Serializes overlapping commits; latest value wins. */
  commit: (value: T) => Promise<boolean>;
  /** Retries the last failed value. */
  retry: () => Promise<boolean>;
  /** Clears edited/failed state back to idle. */
  reset: () => void;
  /** Cancels pending timers; call on unmount. */
  dispose: () => void;
}

export function createSaver<T>(
  saveFn: (value: T) => Promise<void>,
  describeError: (error: unknown) => string,
  options: SaverOptions = {},
): Saver<T> {
  const savingDelayMs = options.savingDelayMs ?? 300;
  const savedDurationMs = options.savedDurationMs ?? 2500;

  let phase = $state<SavePhase>('idle');
  let error = $state('');
  let busy = $state(false);

  let inFlight = false;
  let queued: { value: T } | null = null;
  let lastFailed: { value: T } | null = null;
  let savingTimer: ReturnType<typeof setTimeout> | null = null;
  let savedTimer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;

  function clearTimers(): void {
    if (savingTimer !== null) {
      clearTimeout(savingTimer);
      savingTimer = null;
    }
    if (savedTimer !== null) {
      clearTimeout(savedTimer);
      savedTimer = null;
    }
  }

  async function run(value: T): Promise<boolean> {
    if (disposed) {
      return false;
    }
    if (inFlight) {
      queued = { value };
      return false;
    }

    inFlight = true;
    busy = true;
    error = '';
    lastFailed = null;
    clearTimers();

    if (savingDelayMs === 0) {
      phase = 'saving';
    } else {
      savingTimer = setTimeout(() => {
        savingTimer = null;
        if (inFlight && !disposed) {
          phase = 'saving';
        }
      }, savingDelayMs);
    }

    let ok = false;
    try {
      await saveFn(value);
      ok = true;
    } catch (error_) {
      if (!disposed) {
        lastFailed = { value };
        error = describeError(error_);
        phase = 'failed';
      }
    } finally {
      if (savingTimer !== null) {
        clearTimeout(savingTimer);
        savingTimer = null;
      }
      inFlight = false;
    }

    if (disposed) {
      return ok;
    }

    if (queued !== null) {
      const next = queued.value;
      queued = null;
      return run(next);
    }

    busy = false;
    if (ok) {
      phase = 'saved';
      savedTimer = setTimeout(() => {
        savedTimer = null;
        if (!disposed && phase === 'saved') {
          phase = 'idle';
        }
      }, savedDurationMs);
    }
    return ok;
  }

  return {
    get phase() {
      return phase;
    },
    get error() {
      return error;
    },
    get busy() {
      return busy;
    },
    markEdited() {
      if (inFlight) {
        return;
      }
      clearTimers();
      error = '';
      phase = 'edited';
    },
    commit(value: T) {
      return run(value);
    },
    async retry() {
      if (lastFailed === null) {
        return false;
      }
      return run(lastFailed.value);
    },
    reset() {
      clearTimers();
      queued = null;
      lastFailed = null;
      error = '';
      if (!inFlight) {
        phase = 'idle';
      }
    },
    dispose() {
      disposed = true;
      clearTimers();
      queued = null;
      lastFailed = null;
    },
  };
}
