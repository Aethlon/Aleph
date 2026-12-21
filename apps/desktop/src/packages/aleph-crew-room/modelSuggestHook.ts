import { useEffect, useMemo, useState } from 'react';
import {
  filterModelsForProvider,
  modelLooksFree,
  providerIsUsable,
  providerList,
  providerListModels,
  type ProviderInfo,
} from '../../lib/api/providers';

export interface ModelSuggestion {
  provider: string;
  providerLabel: string;
  model: string;
  label: string;
  reason: string;
  free: boolean;
}

function providerLabel(info: ProviderInfo): string {
  return info.name?.trim() || info.provider;
}

function priority(provider: string): number {
  if (provider === 'opencode-go') return 0;
  if (provider === 'opencode') return 1;
  return 2;
}

/**
 * Auto-detect the configured providers and suggest usable models without
 * making the user open a catalog first. Free models from a configured
 * provider are ranked ahead of paid ones; the currently selected model is
 * never suggested back.
 */
export function useModelSuggestions(limit = 6) {
  const [suggestions, setSuggestions] = useState<ModelSuggestion[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let disposed = false;
    setLoading(true);
    setError(null);
    (async () => {
      try {
        const all = await providerList();
        const usable = (Array.isArray(all) ? all : [])
          .filter((info) => info.provider && info.has_key && providerIsUsable(info))
          .sort((a, b) => priority(a.provider) - priority(b.provider))
          .slice(0, 5);
        const results = await Promise.allSettled(
          usable.map(async (info) => {
            const response = await providerListModels(info.provider);
            const listable = response.source !== 'error' && response.source !== 'unavailable';
            const rows = listable ? filterModelsForProvider(info.provider, response.models ?? []) : [];
            return { info, rows };
          }),
        );
        if (disposed) return;
        const next: ModelSuggestion[] = [];
        const seen = new Set<string>();
        for (const result of results) {
          if (result.status !== 'fulfilled') continue;
          const { info, rows } = result.value;
          const ranked = [...rows]
            .filter((row) => !row.deprecated)
            .sort((a, b) => Number(Boolean(modelLooksFree(b))) - Number(Boolean(modelLooksFree(a))));
          for (const row of ranked) {
            const key = `${info.provider}:${row.id}`;
            if (seen.has(key)) continue;
            seen.add(key);
            const free = Boolean(modelLooksFree(row));
            next.push({
              provider: info.provider,
              providerLabel: providerLabel(info),
              model: row.id,
              label: row.name?.trim() || row.id,
              reason: free ? 'Free · ready' : 'Ready',
              free,
            });
            if (next.length >= limit) break;
          }
          if (next.length >= limit) break;
        }
        setSuggestions(next);
        if (next.length === 0) setError('No configured provider has a usable model yet.');
      } catch {
        if (disposed) return;
        setSuggestions([]);
        setError('Could not detect configured models.');
      } finally {
        if (!disposed) setLoading(false);
      }
    })();
    return () => {
      disposed = true;
    };
  }, [limit]);

  return { suggestions, loading, error };
}

export function useFilteredSuggestions(
  suggestions: ModelSuggestion[],
  provider: string,
  model: string,
): ModelSuggestion[] {
  return useMemo(
    () =>
      suggestions
        .filter((entry) => !provider.trim() || entry.provider === provider.trim())
        .filter((entry) => entry.model !== model.trim())
        .slice(0, 4),
    [suggestions, provider, model],
  );
}
