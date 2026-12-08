/** Formats milliseconds as `m:ss` for track progress readouts. */
export function formatDuration(ms: number | null): string {
  if (ms === null || !Number.isFinite(ms) || ms < 0) {
    return '0:00';
  }
  const totalSeconds = Math.floor(ms / 1000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${String(minutes)}:${String(seconds).padStart(2, '0')}`;
}

/** Clamps playback progress ratio into `[0, 100]` percent. */
export function progressPercent(positionMs: number | null, durationMs: number | null): number {
  if (positionMs === null || durationMs === null || durationMs <= 0) {
    return 0;
  }
  const ratio = (positionMs / durationMs) * 100;
  return Math.max(0, Math.min(100, ratio));
}

/** Formats a byte count as MB below 1 GB and as GB (one decimal) above; powers of 1024. */
export function formatBytes(bytes: number | null): string | null {
  if (bytes === null) {
    return null;
  }
  const mb = bytes / 1024 ** 2;
  return mb < 1024 ? `${String(Math.round(mb))} MB` : `${(mb / 1024).toFixed(1)} GB`;
}

/** Formats uptime seconds as `3 d 4 h`, `4 h 30 min` or `12 min`. */
export function formatUptime(seconds: number | null): string | null {
  if (seconds === null) {
    return null;
  }
  const days = Math.floor(seconds / 86_400);
  const hours = Math.floor((seconds % 86_400) / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  if (days > 0) {
    return `${String(days)} d ${String(hours)} h`;
  }
  return hours > 0 ? `${String(hours)} h ${String(minutes)} min` : `${String(minutes)} min`;
}
