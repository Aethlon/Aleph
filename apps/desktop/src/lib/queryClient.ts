/**
 * Centralised TanStack Query client.
 *
 * Why this exists: in v0.1.0 every panel kept its own state in components
 * that were unmounted on tab switch (`{activeTab === 'git' && <GitPanel />}`),
 * which threw away the data. v1.0 keeps panels mounted via `display: none`
 * AND caches every server-derived value here so:
 *
 *   • Switching back to a panel renders cached data instantly (no spinner)
 *   • Background refetch keeps it fresh
 *   • Mutations can do optimistic updates (branch checkout etc.)
 *
 * The cache uses a 60-second staleTime — long enough to avoid refetch
 * thrashing when bouncing between panels, short enough that you see fresh
 * data when you sit on a panel.
 */

import { QueryClient, QueryCache, MutationCache } from '@tanstack/react-query';
import { useStore } from '../store';

/**
 * A failed background refetch keeps serving the last good value, so without a
 * global error surface a dead backend looks exactly like "still loading".
 * Both caches below route into the toast system; the cooldown map keeps a
 * retrying query (retry: 1 + refetchOnWindowFocus: 'always') from turning a
 * single dead endpoint into a toast loop.
 */
const ERROR_TOAST_COOLDOWN_MS = 10_000;
const errorToastAt = new Map<string, number>();

function notifyOnce(key: string, message: string) {
  const now = Date.now();
  const last = errorToastAt.get(key) ?? 0;
  if (now - last < ERROR_TOAST_COOLDOWN_MS) return;
  errorToastAt.set(key, now);
  try {
    useStore.getState().addNotification(message, 'error');
  } catch {
    /* store not ready (unit tests / early boot) */
  }
}

function errorText(error: unknown): string {
  if (error instanceof Error) return error.message;
  const s = String(error ?? '');
  return s.length > 0 ? s : 'Unknown error';
}

export const queryClient = new QueryClient({
  queryCache: new QueryCache({
    onError: (error, query) => {
      const scope = query.meta?.label ?? query.queryKey.join('/') ?? 'query';
      notifyOnce(`q:${scope}:${errorText(error)}`, `${scope} failed to load — ${errorText(error)}`);
    },
  }),
  mutationCache: new MutationCache({
    onError: (error, _vars, _ctx, mutation) => {
      const scope = mutation.meta?.label
        ?? (mutation.options.mutationKey ? mutation.options.mutationKey.join('/') : undefined)
        ?? 'Request';
      notifyOnce(`m:${scope}:${errorText(error)}`, `${scope} failed — ${errorText(error)}`);
    },
  }),
  defaultOptions: {
    queries: {
      // Most server data is fine for ~60s. Specific hooks override.
      staleTime: 60_000,
      // Hold cached data for 30 minutes after the last consumer unmounts.
      gcTime: 30 * 60_000,
      // Refetch when the window regains focus — but don't blow away the
      // cache while doing it (placeholderData keeps last value visible).
      refetchOnWindowFocus: 'always',
      // Window tabs are only visually hidden, not unmounted, so this never
      // matters — but defaults to false so we don't hammer Tauri commands
      // every time the OS thinks the window has been "shown".
      refetchOnReconnect: 'always',
      retry: 1,
      // Tauri commands are in-process, so there is no network layer to go
      // offline - never pause a query waiting for a reconnect.
      networkMode: 'always',
    },
    mutations: {
      retry: 0,
      networkMode: 'always',
    },
  },
});

/**
 * Generic cache invalidation helper used after a workspace path change.
 * Per-key invalidation is preferred where possible.
 */
export function invalidateWorkspace() {
  queryClient.invalidateQueries({ queryKey: ['fs'] });
  queryClient.invalidateQueries({ queryKey: ['git'] });
}
