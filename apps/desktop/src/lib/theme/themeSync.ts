import { isThemeId } from '../../../../../packages/aleph-ui/theme';
import {
  alephThemeGet,
  alephThemeSet,
  type AlephThemePreference,
  type AlephThemeUpdate,
} from '../api/alephTheme';

/**
 * Desktop <-> Aleph dashboard theme sync.
 *
 * The local `haru-storage` theme remains the offline source of truth. Built-in
 * theme changes are queued per authenticated user and pushed to the dashboard;
 * custom themes stay desktop-local and are never replaced by a remote value.
 * Startup/login and focus reconcile by reading the dashboard first, so a local
 * default never overwrites a saved account preference before it is read.
 */

export const THEME_SYNC_QUEUE_PREFIX = 'haru-theme-sync-queue:v1:';

export interface QueuedTheme {
  theme: string;
  queuedAt: number;
}

export function themeSyncQueueKey(userId: string): string {
  return `${THEME_SYNC_QUEUE_PREFIX}${encodeURIComponent(userId)}`;
}

function defaultStorage(): Storage | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
}

export function readQueuedTheme(
  userId: string,
  storage: Storage | null = defaultStorage(),
): QueuedTheme | null {
  if (!storage || !userId.trim()) return null;
  try {
    const raw = storage.getItem(themeSyncQueueKey(userId));
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<QueuedTheme> | null;
    if (!parsed || typeof parsed.theme !== 'string' || !isThemeId(parsed.theme)) return null;
    const queuedAt = typeof parsed.queuedAt === 'number' && Number.isFinite(parsed.queuedAt)
      ? parsed.queuedAt
      : 0;
    return { theme: parsed.theme, queuedAt };
  } catch {
    return null;
  }
}

export function writeQueuedTheme(
  userId: string,
  entry: QueuedTheme,
  storage: Storage | null = defaultStorage(),
): void {
  if (!storage || !userId.trim() || !isThemeId(entry.theme)) return;
  try {
    storage.setItem(themeSyncQueueKey(userId), JSON.stringify(entry));
  } catch {
    /* storage unavailable or full: sync still attempts the live request */
  }
}

export function clearQueuedTheme(
  userId: string,
  storage: Storage | null = defaultStorage(),
): void {
  if (!storage || !userId.trim()) return;
  try {
    storage.removeItem(themeSyncQueueKey(userId));
  } catch {
    /* ignore */
  }
}

export interface ThemeSyncOptions {
  userId: string;
  getLocalTheme: () => string;
  applyLocalTheme: (theme: string) => void;
  getRemoteTheme?: () => Promise<AlephThemePreference>;
  putRemoteTheme?: (theme: string) => Promise<AlephThemeUpdate>;
  storage?: Storage | null;
  now?: () => number;
  onError?: (error: unknown) => void;
}

export interface ThemeSyncController {
  /** Read/flush against the dashboard. Safe to call on focus, login and online. */
  reconcile(): Promise<void>;
  /** Record a local theme change (called only for user/store changes). */
  notifyLocalTheme(theme: string): void;
  dispose(): void;
}

export function createThemeSyncController(options: ThemeSyncOptions): ThemeSyncController {
  const userId = options.userId.trim();
  const storage = options.storage === undefined ? defaultStorage() : options.storage;
  const getRemoteTheme = options.getRemoteTheme ?? alephThemeGet;
  const putRemoteTheme = options.putRemoteTheme ?? alephThemeSet;
  const now = options.now ?? (() => Date.now());
  const onError = options.onError ?? (() => {});

  let disposed = false;
  let running: Promise<void> | null = null;
  let rerunRequested = false;
  let epoch = 0;

  const run = async (): Promise<void> => {
    if (!userId) return;
    const runEpoch = epoch;
    const pending = readQueuedTheme(userId, storage);

    if (pending) {
      // An offline local change belongs to this user and wins over the remote
      // value until it has been accepted by the dashboard.
      try {
        await putRemoteTheme(pending.theme);
      } catch (error) {
        onError(error);
        return;
      }
      if (disposed || epoch !== runEpoch) return;
      const current = readQueuedTheme(userId, storage);
      if (current && current.theme === pending.theme && current.queuedAt === pending.queuedAt) {
        clearQueuedTheme(userId, storage);
      }
      return;
    }

    const localBefore = options.getLocalTheme();
    // Custom themes (and any non-built-in id) are desktop-local: preserve them
    // without reading or writing the account preference.
    if (!isThemeId(localBefore)) return;

    let remote: AlephThemePreference;
    try {
      remote = await getRemoteTheme();
    } catch (error) {
      onError(error);
      return;
    }
    if (disposed || epoch !== runEpoch) return;

    // A local change arrived while the GET was in flight. Do not apply the
    // stale remote value; the queued local change will be flushed by the rerun.
    if (readQueuedTheme(userId, storage)) return;

    const localNow = options.getLocalTheme();
    if (!isThemeId(localNow)) return;

    if (remote.theme !== null) {
      if (isThemeId(remote.theme) && remote.theme !== localNow) {
        options.applyLocalTheme(remote.theme);
      }
      return;
    }

    // The account has no saved preference yet: seed it from the local built-in
    // theme, but only after the GET confirmed the server side is empty. A seed
    // failure is left for the next focus/login to retry instead of creating a
    // pending change that could overwrite a newer remote preference.
    try {
      await putRemoteTheme(localNow);
    } catch (error) {
      onError(error);
    }
  };

  const schedule = (fromLocalChange: boolean): Promise<void> => {
    if (disposed) return Promise.resolve();
    if (running) {
      if (fromLocalChange) rerunRequested = true;
      return running;
    }
    running = run().finally(() => {
      running = null;
      if (!disposed && rerunRequested) {
        rerunRequested = false;
        void schedule(false);
      }
    });
    return running;
  };

  return {
    reconcile() {
      return schedule(false);
    },
    notifyLocalTheme(theme: string) {
      if (disposed || !userId) return;
      if (!isThemeId(theme)) return;
      writeQueuedTheme(userId, { theme, queuedAt: now() }, storage);
      void schedule(true);
    },
    dispose() {
      disposed = true;
      rerunRequested = false;
      epoch += 1;
    },
  };
}
