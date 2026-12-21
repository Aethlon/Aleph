import { useCallback, useEffect, useState } from 'react';
import { scmBranches, scmChangedFiles, scmWorktrees } from '../../lib/api/scm';
import { EMPTY_GIT_FACTS, type GitTargetFacts } from './sessionTarget';

/**
 * Per-repository branch / worktree / dirty facts for the session target row.
 *
 * The row used to fire three git commands every time the menu opened and then
 * blanked the menu into "Reading branches..." while they ran. This store keeps
 * the last snapshot per normalized repository, deduplicates in-flight reads,
 * serves the cached snapshot immediately, and refreshes in the background.
 *
 * A cached snapshot is allowed to describe what the UI *shows*. It is never
 * the authority for a checkout: `refreshRepoFacts(..., { force: true })` feeds
 * the safety check right before the action, and git itself remains the final
 * word.
 */

export interface RepoFactsSnapshot extends GitTargetFacts {
  /** Epoch ms of the last successful read; 0 while only a loading shell exists. */
  updatedAt: number;
  /** A background read is in flight while cached facts are still on screen. */
  refreshing: boolean;
}

export const EMPTY_REPO_FACTS: RepoFactsSnapshot = {
  ...EMPTY_GIT_FACTS,
  updatedAt: 0,
  refreshing: false,
};

/** Older than this and the next consumer triggers a background refresh. */
const FRESH_FOR_MS = 30_000;
/**
 * Retained repository snapshots. Each one holds a repo's full branch and
 * worktree lists, and nothing evicted them as the user moved across projects;
 * a session only ever inspects a handful, so an LRU is enough.
 */
export const REPO_FACTS_CACHE_CAP = 32;

const cache = new Map<string, RepoFactsSnapshot>();
const inFlight = new Map<string, Promise<RepoFactsSnapshot>>();
const generations = new Map<string, number>();
const listeners = new Set<(key: string | null) => void>();

/** Mark a cached repository as most recently used and enforce the cap. */
function touchRepoFacts(key: string) {
  const value = cache.get(key);
  if (value) {
    cache.delete(key);
    cache.set(key, value);
  }
  while (cache.size > REPO_FACTS_CACHE_CAP) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined || oldest === key) break;
    cache.delete(oldest);
  }
}

export function repoFactsKey(path: string | null | undefined): string | null {
  if (!path || !path.trim()) return null;
  return path.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

function describeError(cause: unknown): string {
  const text = cause instanceof Error ? cause.message : String(cause ?? '');
  return text.replace(/\s+/g, ' ').trim() || 'Git did not return a reason.';
}

function emit(key: string | null) {
  for (const listener of listeners) listener(key);
}

export function readRepoFacts(path: string | null | undefined): RepoFactsSnapshot | null {
  const key = repoFactsKey(path);
  if (!key) return null;
  const value = cache.get(key);
  if (value) touchRepoFacts(key);
  return value ?? null;
}

export function isRepoFactsRefreshing(path: string | null | undefined): boolean {
  const key = repoFactsKey(path);
  return Boolean(key && inFlight.has(key));
}

export function subscribeRepoFacts(listener: (key: string | null) => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function markRefreshing(key: string, refreshing: boolean, previous?: RepoFactsSnapshot) {
  const current = cache.get(key) ?? previous ?? { ...EMPTY_REPO_FACTS, status: 'loading' };
  cache.set(key, { ...current, refreshing });
}

/**
 * Load one repository's facts.
 *
 * - a fresh cached snapshot is returned without touching git
 * - concurrent callers share one in-flight read per repository
 * - a forced read still joins an already-running read; the caller can rely on
 *   git's own revalidation for the operation itself
 */
export async function loadRepoFacts(
  path: string | null | undefined,
  options: { force?: boolean } = {},
): Promise<RepoFactsSnapshot> {
  const key = repoFactsKey(path);
  if (!key || !path) return EMPTY_REPO_FACTS;

  const cached = cache.get(key);
  if (
    !options.force &&
    cached &&
    cached.status !== 'error' &&
    cached.updatedAt > 0 &&
    Date.now() - cached.updatedAt < FRESH_FOR_MS &&
    !inFlight.has(key)
  ) {
    return cached;
  }

  const pending = inFlight.get(key);
  if (pending) return pending;

  const generation = generations.get(key) ?? 0;
  markRefreshing(key, true);
  emit(key);

  const request = Promise.all([
    scmBranches(path),
    scmWorktrees(path),
    scmChangedFiles(path),
  ])
    .then(([branches, worktrees, changes]): RepoFactsSnapshot => ({
      status: 'ready',
      branches,
      worktrees,
      dirtyCount: changes.length,
      error: null,
      updatedAt: Date.now(),
      refreshing: false,
    }))
    .catch((cause): RepoFactsSnapshot => ({
      ...EMPTY_REPO_FACTS,
      status: 'error',
      error: describeError(cause),
      updatedAt: Date.now(),
      refreshing: false,
    }))
    .then((snapshot) => {
      // A checkout/worktree event may have invalidated this read while it was
      // in flight; never write an older result over the newer generation.
      if ((generations.get(key) ?? 0) === generation) {
        cache.set(key, snapshot);
        touchRepoFacts(key);
      }
      return cache.get(key) ?? snapshot;
    })
    .finally(() => {
      inFlight.delete(key);
      emit(key);
    });

  inFlight.set(key, request);
  return request;
}

/**
 * Drop a repository's snapshot. Active consumers refetch through their
 * subscription; other repositories stay cached until they are next opened.
 * With no path, every repository is invalidated (used for coarse events).
 */
export function invalidateRepoFacts(path?: string | null) {
  if (path === undefined || path === null) {
    for (const key of cache.keys()) {
      generations.set(key, (generations.get(key) ?? 0) + 1);
    }
    cache.clear();
    emit(null);
    return;
  }
  const key = repoFactsKey(path);
  if (!key) return;
  generations.set(key, (generations.get(key) ?? 0) + 1);
  cache.delete(key);
  emit(key);
}

/** Test seam: clear all module state without touching git. */
export function clearRepoFactsCache() {
  cache.clear();
  inFlight.clear();
  generations.clear();
  listeners.clear();
}

export interface UseRepoFactsResult {
  facts: RepoFactsSnapshot;
  refreshing: boolean;
  /** Force a read before a safety-sensitive action. */
  refresh: (force?: boolean) => Promise<RepoFactsSnapshot>;
}

export function useRepoFacts(projectPath: string | null): UseRepoFactsResult {
  const key = repoFactsKey(projectPath);
  const [facts, setFacts] = useState<RepoFactsSnapshot>(() => {
    if (!key) return EMPTY_REPO_FACTS;
    return readRepoFacts(projectPath) ?? { ...EMPTY_REPO_FACTS, status: 'loading', refreshing: true };
  });

  useEffect(() => {
    if (!key || !projectPath) {
      setFacts(EMPTY_REPO_FACTS);
      return;
    }

    let alive = true;
    const apply = () => {
      if (!alive) return;
      const next = readRepoFacts(projectPath);
      if (next) {
        setFacts(next);
        return;
      }
      setFacts({ ...EMPTY_REPO_FACTS, status: 'loading', refreshing: true });
      void loadRepoFacts(projectPath);
    };

    apply();
    // A fresh cache still gets a background refresh; a stale one refreshes
    // immediately, and both keep the existing snapshot on screen.
    void loadRepoFacts(projectPath);

    const unsubscribe = subscribeRepoFacts((changedKey) => {
      if (changedKey === null || changedKey === key) apply();
    });
    return () => {
      alive = false;
      unsubscribe();
    };
  }, [key, projectPath]);

  const refresh = useCallback(
    async (force = true) => {
      if (!projectPath) return EMPTY_REPO_FACTS;
      const next = await loadRepoFacts(projectPath, { force });
      if (repoFactsKey(projectPath) === key) setFacts(next);
      return next;
    },
    [key, projectPath],
  );

  return {
    facts,
    refreshing: facts.refreshing || isRepoFactsRefreshing(projectPath),
    refresh,
  };
}
