/** Small formatters shared by the runtime timeline rows. */

/** `HH:MM:SS` in local time; empty for a missing timestamp. */
export function formatRuntimeTime(ts: number): string {
  if (!Number.isFinite(ts) || ts <= 0) return '';
  const date = new Date(ts);
  const pad = (value: number) => String(value).padStart(2, '0');
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

/** Full ISO stamp for the `title` attribute. */
export function runtimeTimeTitle(ts: number): string | undefined {
  if (!Number.isFinite(ts) || ts <= 0) return undefined;
  try {
    return new Date(ts).toISOString();
  } catch {
    return undefined;
  }
}

/** Compact duration: `840 ms`, `2.4 s`, `1m 12s`. */
export function formatRuntimeDuration(ms: number | undefined): string {
  if (ms === undefined || !Number.isFinite(ms) || ms < 0) return '';
  if (ms < 1000) return `${Math.round(ms)} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)} s`;
  const minutes = Math.floor(ms / 60_000);
  const seconds = Math.round((ms % 60_000) / 1000);
  return `${minutes}m ${seconds}s`;
}

/** First 10 characters of a hash, for a row summary. */
export function shortRuntimeHash(hash: string | undefined): string {
  if (!hash) return '';
  return hash.length > 10 ? hash.slice(0, 10) : hash;
}
