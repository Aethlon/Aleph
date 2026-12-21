import { useCallback, useEffect, useRef, useState } from 'react';
import {
  describeModelProviderError,
  filterModelsForProvider,
  invalidateProviderModelCatalog,
  noteModelCatalogError,
  providerListModels,
  providerModelCatalogRevision,
  type ModelProviderIssue,
  type ProviderModelMetadata,
  type ProviderModelRoute,
} from './api/providers';
import { MODEL_CATALOG } from './models';

export interface ProviderModelInfo {
  id: string;
  name?: string;
  context?: number;
  supports_thinking: boolean;
  thinking_levels: string[];
  /** Wire APIs the provider serves for this model (empty = unknown). */
  routes?: ProviderModelRoute[];
  /** Optional catalog metadata, retained verbatim for later surfaces. */
  metadata?: ProviderModelMetadata | null;
  /**
   * The provider's own price answer: true when every published text price is
   * zero, absent when it published no cost information (unknown). Never
   * guessed from the id.
   */
  free?: boolean | null;
  /** The provider marks this model retired; pickers hide it. */
  deprecated?: boolean;
  /** Successor id when the provider's payload names one. */
  replacement?: string;
}

/**
 * Preset ids the live OpenCode catalog has retired. `MODEL_CATALOG` is a
 * static offline fallback and cannot ask upstream, so retirements are pinned
 * here and filtered by the same rule as a live `deprecated` row. Keep this in
 * sync with `RETIRED_PRESET_MODELS` in `provider_models.rs`.
 */
export const RETIRED_PRESET_MODEL_IDS: ReadonlySet<string> = new Set([
  'opencode:qwen3.6-plus-free',
  'opencode-go:cat-jam-free',
  'opencode-go:hy3',
  'opencode-go:glm-5.2',
]);

export function isRetiredPresetModel(provider: string, id: string): boolean {
  return RETIRED_PRESET_MODEL_IDS.has(
    `${provider.trim().toLowerCase()}:${id.trim().toLowerCase()}`,
  );
}

export const PROVIDER_THINKING_LEVELS = ['none', 'low', 'medium', 'high', 'xhigh', 'max'] as const;

export type ProviderModelsSource = 'live' | 'preset' | 'error' | 'unavailable';

const CACHE_TTL_MS = 60_000;

const cacheKey = (provider: string) =>
  `${provider.trim().toLowerCase()}:${providerModelCatalogRevision()}`;

interface CacheEntry {
  ts: number;
  models: ProviderModelInfo[];
  source: ProviderModelsSource;
  issue: ModelProviderIssue | null;
  /** Last successful fresh fetch; 0 when the catalog never synced. */
  syncedAt: number;
}

const cache = new Map<string, CacheEntry>();

export function presetModelsFor(provider: string): ProviderModelInfo[] {
  return filterModelsForProvider(
    provider,
    MODEL_CATALOG.filter((m) => m.provider === provider).map((m) => ({
      id: m.id,
      name: m.name,
      context: m.contextWindow,
      supports_thinking: /reasoner|r1|o3|o4|thinking|deepseek-v3/i.test(m.id),
      thinking_levels: [],
      deprecated: isRetiredPresetModel(m.provider, m.id),
    })),
  );
}

export function useProviderModels(provider: string) {
  const cached = cache.get(cacheKey(provider));
  const cachedFresh = cached && Date.now() - cached.ts < CACHE_TTL_MS ? cached : undefined;

  const [models, setModels] = useState<ProviderModelInfo[]>(() => cachedFresh?.models ?? []);
  const [source, setSource] = useState<ProviderModelsSource>(
    () => cachedFresh?.source ?? 'preset',
  );
  const [issue, setIssue] = useState<ModelProviderIssue | null>(
    () => cachedFresh?.issue ?? null,
  );
  const [lastSyncedAt, setLastSyncedAt] = useState<number>(() => cachedFresh?.syncedAt ?? 0);
  const [loading, setLoading] = useState(false);
  const seqRef = useRef(0);
  const inFlightRef = useRef<Promise<void> | null>(null);

  /**
   * Sync the catalog, bounded by the cache TTL unless forced.
   *
   * A call within the TTL returns the cached entry without touching the
   * backend; concurrent non-forced calls share one request; a forced call
   * supersedes an older one and is sent to the backend with `force: true`.
   * The sequence guard drops any response that arrives after a newer one, and
   * `lastSyncedAt` only moves on a successful fresh fetch - never on a cache
   * hit or an error.
   */
  const refresh = useCallback(
    (force = false): Promise<void> => {
      const key = cacheKey(provider);
      const hit = cache.get(key);
      if (!force && hit && Date.now() - hit.ts < CACHE_TTL_MS) {
        setModels(hit.models);
        setSource(hit.source);
        setIssue(hit.issue);
        // Restore the real last success; a cache hit never advances it.
        setLastSyncedAt(hit.syncedAt);
        return Promise.resolve();
      }
      if (!force && inFlightRef.current) return inFlightRef.current;

      const seq = ++seqRef.current;
      setLoading(true);
      const request = providerListModels(provider, { force })
        .then((res) => {
          if (seq !== seqRef.current) return;
          const list = res?.models ?? [];
          const src: ProviderModelsSource =
            res?.source === 'live' ||
            res?.source === 'preset' ||
            res?.source === 'error' ||
            res?.source === 'unavailable'
              ? res.source
              : 'preset';
          const nextIssue = describeModelProviderError(provider, res?.error);
          // A 410 means the catalog still lists a retired id; drop it once.
          if (noteModelCatalogError(provider, res?.error)) {
            invalidateProviderModelCatalog(provider);
          }
          let modelsList = filterModelsForProvider(provider, list);
          let sourceFinal = src;
          if (src === 'unavailable' || src === 'error') {
            // A blocked credential or a failed read has no safe fallback: the
            // static catalog may offer a model this key is not entitled to.
            modelsList = [];
          } else if (nextIssue?.kind === 'go-entitlement') {
            // A plan gate is not a missing list: substituting presets would
            // keep offering models the subscription cannot run.
            modelsList = [];
            sourceFinal = 'error';
          }
          const now = Date.now();
          // Only a fresh, error-free list is a successful sync. An error or a
          // blocked credential keeps the previous success time.
          const success =
            !res?.error && (sourceFinal === 'live' || sourceFinal === 'preset');
          const syncedAt = success ? now : (cache.get(key)?.syncedAt ?? 0);
          cache.set(key, {
            ts: now,
            models: modelsList,
            source: sourceFinal,
            issue: nextIssue,
            syncedAt,
          });
          setModels(modelsList);
          setSource(sourceFinal);
          setIssue(nextIssue);
          if (success) setLastSyncedAt(syncedAt);
        })
        .catch(() => {
          if (seq !== seqRef.current) return;
          // Never fall back to static rows when the read itself failed.
          const now = Date.now();
          cache.set(key, {
            ts: now,
            models: [],
            source: 'error',
            issue: null,
            syncedAt: cache.get(key)?.syncedAt ?? 0,
          });
          setModels([]);
          setSource('error');
          setIssue(null);
        })
        .finally(() => {
          if (seq !== seqRef.current) return;
          setLoading(false);
          inFlightRef.current = null;
        });
      inFlightRef.current = request;
      return request;
    },
    [provider],
  );

  useEffect(() => {
    const hit = cache.get(cacheKey(provider));
    if (hit && Date.now() - hit.ts < CACHE_TTL_MS) {
      setModels(hit.models);
      setSource(hit.source);
      setIssue(hit.issue);
      setLastSyncedAt(hit.syncedAt);
      return;
    }
    void refresh();
  }, [provider, refresh]);

  useEffect(() => {
    const handler = (event: Event) => {
      const changed = (event as CustomEvent<{ provider?: string }>).detail?.provider;
      if (!changed || changed.trim().toLowerCase() === provider.trim().toLowerCase()) {
        // Credentials changed: the cached catalog is no longer trusted.
        void refresh(true);
      }
    };
    window.addEventListener('haru:provider-models-invalidated', handler);
    return () => window.removeEventListener('haru:provider-models-invalidated', handler);
  }, [provider, refresh]);

  // Bounded stale refresh: coming back to the window re-syncs only when the
  // cached entry is older than the TTL, so focus cannot become a fetch loop.
  useEffect(() => {
    const onActive = () => {
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return;
      void refresh();
    };
    window.addEventListener('focus', onActive);
    document.addEventListener('visibilitychange', onActive);
    return () => {
      window.removeEventListener('focus', onActive);
      document.removeEventListener('visibilitychange', onActive);
    };
  }, [refresh]);

  return { models, source, loading, issue, refresh, lastSyncedAt };
}
